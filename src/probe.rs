use std::ffi::{CStr, OsStr};
use std::hint::black_box;
use std::mem::MaybeUninit;
use std::thread;
use std::time::{Duration, Instant};

use alhazen_core::PlayerState;
use alhazen_core::audio::{AudioOutputConfig, NullOutput};

use crate::{Result, playback::Input};

const SAMPLE_RATE: u32 = 48_000;
const INTERVAL: Duration = Duration::from_millis(10);
const CHUNK_FRAMES: usize = 480;

pub fn allocator() -> Result<()> {
    let allocation = black_box(vec![42_u8; 1024]);
    let mut info = MaybeUninit::<libc::Dl_info>::uninit();
    // dladdr initializes the output on success and the object remains loaded until exit.
    let library = unsafe {
        let malloc = libc::dlsym(libc::RTLD_DEFAULT, c"malloc".as_ptr());
        if malloc.is_null() || libc::dladdr(malloc, info.as_mut_ptr()) == 0 {
            return Err("Could not resolve the active allocator".into());
        }
        let filename = info.assume_init().dli_fname;
        if filename.is_null() {
            return Err("The active allocator has no library path".into());
        }
        CStr::from_ptr(filename).to_string_lossy()
    };
    println!(
        "malloc={library}, rust_allocation_bytes={}",
        allocation.len()
    );
    Ok(())
}

pub fn parameters(speed: &OsStr, seek: &OsStr) -> Result<(f64, Duration)> {
    let speed: f64 = speed.to_str().ok_or("Invalid speed")?.parse()?;
    if !(0.5..=4.0).contains(&speed) {
        return Err("Speed must be between 0.5× and 4×".into());
    }
    let seek = Duration::try_from_secs_f64(seek.to_str().ok_or("Invalid seek time")?.parse()?)?;
    Ok((speed, seek))
}

pub fn run(input: Input, speed: f64, seek: Duration) -> Result<()> {
    let sink = NullOutput::new(SAMPLE_RATE, 1);
    let player = input.open(AudioOutputConfig::Null(sink.clone()))?;
    let position_limit = seek + Duration::from_secs_f64(speed * 1.5);
    if player
        .duration()
        .is_some_and(|duration| duration < position_limit)
    {
        return Err(
            "Use a longer fixture or seek earlier to allow a steady playback sample".into(),
        );
    }
    player.set_speed(speed);
    player.seek(seek);
    player.play();
    let start = Instant::now();
    let mut deadline = start;
    let mut steady_start = None;
    let mut previous_pts = None;
    let mut frames = 0;
    let mut worst_skew = Duration::ZERO;
    let mut signal = Vec::new();
    loop {
        if let PlayerState::Error(error) = player.state() {
            return Err(error.into());
        }
        if start.elapsed() > Duration::from_secs(8) {
            return Err("Playback probe timed out".into());
        }
        let samples = sink.pull(CHUNK_FRAMES);
        let clock = player.position();
        // Keep draining frames during warm-up, just as the window renderer does.
        // Otherwise the bounded video queue can stall the demuxer before measurement.
        let frame = player.current_frame();
        if clock >= seek + Duration::from_secs_f64(speed * 0.25)
            && let Some(frame) = frame
            && frame.pts() >= seek
        {
            let (time, media_time) = *steady_start.get_or_insert_with(|| (Instant::now(), clock));
            let pts = frame.pts();
            worst_skew = worst_skew.max(clock.abs_diff(pts));
            if previous_pts != Some(pts) {
                previous_pts = Some(pts);
                frames += 1;
            }
            signal.extend(samples);
            if time.elapsed() >= Duration::from_secs(1) {
                let ratio =
                    clock.saturating_sub(media_time).as_secs_f64() / time.elapsed().as_secs_f64();
                let audio_rms = (signal.iter().map(|sample| sample * sample).sum::<f32>()
                    / signal.len() as f32)
                    .sqrt();
                let positive_crossings = signal
                    .windows(2)
                    .filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0)
                    .count();
                let tone_hz =
                    positive_crossings as f64 * f64::from(SAMPLE_RATE) / signal.len() as f64;
                let (width, height) = player.video_size().ok_or("Video size is unavailable")?;
                let stats = player.stats();
                println!(
                    "source={width}x{height} seek={:.3}s rate={ratio:.2}x frames={frames} max_frame_clock_skew_ms={:.1} dropped={} audio_rms={audio_rms:.4} estimated_tone_hz={tone_hz:.1} decoder={}",
                    seek.as_secs_f64(),
                    worst_skew.as_secs_f64() * 1000.0,
                    stats.frames_dropped,
                    stats.video_backend.unwrap_or("unknown")
                );
                if frames < 5 || audio_rms < 0.005 || (ratio - speed).abs() > speed * 0.12 {
                    return Err(
                        "Playback probe did not sustain the requested rate with video and sound"
                            .into(),
                    );
                }
                if worst_skew > Duration::from_millis(100) {
                    return Err(
                        "Playback probe exceeded the 100 ms frame-to-audio clock target".into(),
                    );
                }
                return Ok(());
            }
        }
        deadline += INTERVAL;
        thread::sleep(deadline.saturating_duration_since(Instant::now()));
    }
}
