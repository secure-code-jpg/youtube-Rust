//! Offline replay of complete VOD responses framed in YouTube's UMP format.
//! Framing and media fields follow the documentation in moderntube/innertube-rs,
//! docs/protocol/ump.md. This adapter makes no network requests.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use prost::Message;

use crate::Result;

const MAX_CAPTURE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PART_BYTES: usize = 16 * 1024 * 1024;
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_ACTIVE_SEGMENTS: usize = 64;
const MEDIA_HEADER: u32 = 20;
const MEDIA: u32 = 21;
const MEDIA_END: u32 = 22;

#[derive(Clone, PartialEq, Message)]
struct MediaHeader {
    #[prost(uint32, optional, tag = "1")]
    id: Option<u32>,
    #[prost(uint32, optional, tag = "3")]
    itag: Option<u32>,
    #[prost(uint64, optional, tag = "6")]
    start_range: Option<u64>,
    #[prost(uint32, optional, tag = "7")]
    compression: Option<u32>,
    #[prost(bool, tag = "8")]
    is_init: bool,
    #[prost(uint32, optional, tag = "9")]
    sequence: Option<u32>,
    #[prost(message, optional, tag = "13")]
    format: Option<FormatId>,
}

#[derive(Clone, PartialEq, Message)]
struct FormatId {
    #[prost(uint32, optional, tag = "1")]
    itag: Option<u32>,
}

pub struct Tracks {
    pub video: Vec<u8>,
    pub audio: Vec<u8>,
}

struct Segment {
    track: usize,
    header: MediaHeader,
    data: Vec<u8>,
}

#[derive(Default)]
struct Track {
    bytes: Vec<u8>,
    next_sequence: u32,
}

impl Track {
    fn commit(&mut self, segment: Segment) -> Result<()> {
        let header = segment.header;
        if segment.data.is_empty()
            || header
                .start_range
                .is_some_and(|offset| offset != self.bytes.len() as u64)
            || header.is_init != (self.next_sequence == 0)
            || (!header.is_init && header.sequence != Some(self.next_sequence))
        {
            return Err("The capture does not contain a complete, ordered SABR VOD track".into());
        }
        self.next_sequence += 1;
        self.bytes.extend(segment.data);
        Ok(())
    }
}

pub fn read_tracks(path: &Path, video_itag: u32, audio_itag: u32) -> Result<Tracks> {
    let mut input = Vec::new();
    File::open(path)?
        .take(MAX_CAPTURE_BYTES + 1)
        .read_to_end(&mut input)?;
    if input.len() as u64 > MAX_CAPTURE_BYTES {
        return Err("SABR capture exceeds 64 MiB".into());
    }
    parse_tracks(&input, [video_itag, audio_itag])
}

fn parse_tracks(mut input: &[u8], itags: [u32; 2]) -> Result<Tracks> {
    if itags[0] == 0 || itags[1] == 0 || itags[0] == itags[1] {
        return Err("Choose two distinct, positive SABR format IDs".into());
    }
    let mut active = BTreeMap::<u32, Option<Segment>>::new();
    let mut tracks = [Track::default(), Track::default()];
    while !input.is_empty() {
        let kind = read_varint(&mut input)?;
        let size = read_varint(&mut input)? as usize;
        if size > MAX_PART_BYTES {
            return Err("UMP part exceeds 16 MiB".into());
        }
        let (mut payload, rest) = input.split_at_checked(size).ok_or("Truncated UMP part")?;
        input = rest;
        match kind {
            MEDIA_HEADER => {
                if payload.len() > MAX_HEADER_BYTES || active.len() >= MAX_ACTIVE_SEGMENTS {
                    return Err("UMP headers exceed the replay limit".into());
                }
                let header = MediaHeader::decode(payload)?;
                let id = header.id.ok_or("UMP media header is missing an ID")?;
                if active.contains_key(&id) {
                    return Err("Duplicate active UMP media header ID".into());
                }
                let itag = header
                    .itag
                    .or_else(|| header.format.as_ref().and_then(|format| format.itag));
                let selected = itags.iter().position(|candidate| Some(*candidate) == itag);
                if selected.is_some() && header.compression.unwrap_or(0) != 0 {
                    return Err("Compressed SABR tracks are outside the replay prototype".into());
                }
                active.insert(
                    id,
                    selected.map(|track| Segment {
                        track,
                        header,
                        data: Vec::new(),
                    }),
                );
            }
            MEDIA => {
                let id = read_varint(&mut payload)?;
                if let Some(segment) = active
                    .get_mut(&id)
                    .ok_or("Media part has no active header")?
                {
                    segment.data.extend_from_slice(payload);
                }
            }
            MEDIA_END => {
                let id = read_varint(&mut payload)?;
                if !payload.is_empty() {
                    return Err("Unexpected bytes in UMP media end".into());
                }
                if let Some(segment) = active.remove(&id).ok_or("Media end has no active header")? {
                    tracks[segment.track].commit(segment)?;
                }
            }
            _ => {}
        }
    }
    if !active.is_empty() || tracks.iter().any(|track| track.next_sequence < 2) {
        return Err(
            "Incomplete SABR capture. Both tracks need an initialization and a media segment."
                .into(),
        );
    }
    let [video, audio] = tracks;
    Ok(Tracks {
        video: video.bytes,
        audio: audio.bytes,
    })
}

fn read_varint(input: &mut &[u8]) -> Result<u32> {
    let (&first, _) = input.split_first().ok_or("Missing UMP integer")?;
    let size = match first {
        0x00..=0x7f => 1,
        0x80..=0xbf => 2,
        0xc0..=0xdf => 3,
        0xe0..=0xef => 4,
        _ => 5,
    };
    let (bytes, rest) = input
        .split_at_checked(size)
        .ok_or("Truncated UMP integer")?;
    *input = rest;
    if let [_, a, b, c, d] = bytes {
        return Ok(u32::from_le_bytes([*a, *b, *c, *d]));
    }
    let leading_bits = if size == 1 { 7 } else { 8 - size };
    let mut value = u32::from(first & ((1 << leading_bits) - 1));
    for (index, &byte) in bytes[1..].iter().enumerate() {
        value |= u32::from(byte) << (leading_bits + index * 8);
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ump_varints_at_width_boundaries() {
        for (encoded, expected) in [
            (&[0x7f][..], 127),
            (&[0x80, 0x02], 128),
            (&[0xbf, 0xff], 16_383),
            (&[0xc0, 0x00, 0x02], 16_384),
            (&[0xe0, 0x00, 0x00, 0x02], 2_097_152),
            (&[0xf0, 0, 0, 0, 0x10], 268_435_456),
        ] {
            let mut input = encoded;
            assert_eq!(read_varint(&mut input).unwrap(), expected);
            assert!(input.is_empty());
        }
        assert!(read_varint(&mut &[0xe0, 0x00][..]).is_err());
    }

    #[test]
    fn rejects_missing_or_oversized_parts() {
        assert!(parse_tracks(&[MEDIA as u8, 2, 1, 0], [248, 251]).is_err());
        assert!(parse_tracks(&[MEDIA as u8, 0xf0, 0, 0, 0, 0x10], [248, 251]).is_err());
    }
}
