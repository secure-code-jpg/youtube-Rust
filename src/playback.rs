use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use alhazen_core::audio::AudioOutputConfig;
use alhazen_core::backend::Registry;
use alhazen_core::demux::{self, Demuxer, Packet, StreamInfo, StreamKind};
use alhazen_core::source::MemorySource;
use alhazen_core::{Error, Player, PlayerConfig, Source};

use crate::{Result, sabr};

#[derive(Clone, Debug)]
pub enum Input {
    File(PathBuf),
    Sabr {
        path: PathBuf,
        video_itag: u32,
        audio_itag: u32,
    },
}

impl Input {
    pub fn open(self, audio_output: AudioOutputConfig) -> Result<Player> {
        let config = PlayerConfig {
            audio_output,
            max_output_size: Some((1280, 720)),
            ..PlayerConfig::default()
        };
        let player = match self {
            Self::File(path) => Player::open(Source::File(path), config)?,
            Self::Sabr {
                path,
                video_itag,
                audio_itag,
            } => {
                let captures = sabr::read_tracks(&path, video_itag, audio_itag)?;
                let registry = Arc::new(Registry::with_options(
                    &config.ffmpeg,
                    config.prefer_hardware,
                ));
                let video = Track::open(&registry, captures.video, StreamKind::Video, 1)?;
                let audio = Track::open(&registry, captures.audio, StreamKind::Audio, 2)?;
                let demuxer = PairedTracks {
                    streams: [video.info.clone(), audio.info.clone()],
                    video,
                    audio,
                };
                Player::open_with_demuxer(
                    Box::new(demuxer),
                    true,
                    PlayerConfig {
                        registry: Some(registry),
                        ..config
                    },
                )?
            }
        };
        if !player.has_video() || !player.has_audio() {
            return Err(
                "The prototype requires a decodable video track and a working audio output.".into(),
            );
        }
        Ok(player)
    }
}

struct Track {
    demuxer: Box<dyn Demuxer>,
    info: StreamInfo,
    original_id: u32,
    next: Option<Packet>,
    ended: bool,
}

impl Track {
    fn open(registry: &Registry, bytes: Vec<u8>, kind: StreamKind, id: u32) -> Result<Self> {
        let label = format!("SABR {kind:?}");
        let mut source = Box::new(MemorySource::new(bytes, &label));
        let format = demux::probe(&mut *source)?.ok_or(Error::UnsupportedContainer)?;
        let demuxer = registry.open_demuxer(&Source::File(label.into()), format, source, None)?;
        let mut info = demuxer
            .streams()
            .iter()
            .find(|stream| stream.kind == kind)
            .ok_or("SABR track has an unexpected stream type")?
            .clone();
        let original_id = info.id;
        info.id = id;
        Ok(Self {
            demuxer,
            info,
            original_id,
            next: None,
            ended: false,
        })
    }

    fn prime(&mut self) -> alhazen_core::Result<()> {
        while self.next.is_none() && !self.ended {
            match self.demuxer.next_packet()? {
                Some(mut packet) if packet.stream == self.original_id => {
                    packet.stream = self.info.id;
                    self.next = Some(packet);
                }
                Some(_) => {}
                None => self.ended = true,
            }
        }
        Ok(())
    }

    fn seek(&mut self, target: Duration) -> alhazen_core::Result<Duration> {
        self.next = None;
        self.ended = false;
        self.demuxer.seek(target)
    }
}

struct PairedTracks {
    streams: [StreamInfo; 2],
    video: Track,
    audio: Track,
}

impl Demuxer for PairedTracks {
    fn streams(&self) -> &[StreamInfo] {
        &self.streams
    }

    fn next_packet(&mut self) -> alhazen_core::Result<Option<Packet>> {
        self.video.prime()?;
        self.audio.prime()?;
        let next_track = match (&self.video.next, &self.audio.next) {
            (Some(video), Some(audio)) if video.pts <= audio.pts => &mut self.video,
            (_, Some(_)) => &mut self.audio,
            _ => &mut self.video,
        };
        Ok(next_track.next.take())
    }

    fn seek(&mut self, target: Duration) -> alhazen_core::Result<Duration> {
        let keyframe = self.video.seek(target)?;
        self.audio
            .seek(keyframe.saturating_sub(self.audio.info.seek_preroll))?;
        Ok(keyframe)
    }
}
