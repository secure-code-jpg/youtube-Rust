#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
compile_error!("This prototype requires Linux with glibc.");

mod playback;
mod probe;
mod sabr;
mod ui;

use std::alloc::System;
use std::error::Error;
use std::path::PathBuf;

use playback::Input;

#[global_allocator]
static ALLOCATOR: System = System;

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

fn main() -> Result<()> {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    match arguments.as_slice() {
        [mode] if mode == "--allocator" => probe::allocator(),
        [mode, file, speed, seek] if mode == "--probe" => {
            let (speed, seek) = probe::parameters(speed, seek)?;
            probe::run(Input::File(PathBuf::from(file)), speed, seek)
        }
        [mode, file, video, audio, speed, seek] if mode == "--probe-sabr" => {
            let (speed, seek) = probe::parameters(speed, seek)?;
            probe::run(capture(file, video, audio)?, speed, seek)
        }
        [mode, file, video, audio] if mode == "--replay-sabr" => {
            ui::run(Some(capture(file, video, audio)?))
        }
        [] => ui::run(None),
        [file] if !file.to_string_lossy().starts_with('-') => {
            ui::run(Some(Input::File(PathBuf::from(file))))
        }
        _ => Err(concat!(
            "Usage: focus-tube [FILE]\n",
            "       focus-tube --replay-sabr CAPTURE VIDEO_ITAG AUDIO_ITAG\n",
            "       focus-tube --probe FILE SPEED SEEK_SECONDS\n",
            "       focus-tube --probe-sabr CAPTURE VIDEO_ITAG AUDIO_ITAG SPEED SEEK_SECONDS\n",
            "       focus-tube --allocator"
        )
        .into()),
    }
}

fn capture(
    file: &std::ffi::OsStr,
    video: &std::ffi::OsStr,
    audio: &std::ffi::OsStr,
) -> Result<Input> {
    let video_itag = video.to_str().ok_or("Invalid video itag")?.parse()?;
    let audio_itag = audio.to_str().ok_or("Invalid audio itag")?.parse()?;
    Ok(Input::Sabr {
        path: PathBuf::from(file),
        video_itag,
        audio_itag,
    })
}
