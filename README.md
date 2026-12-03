# Focus Tube

Step-one prototype for a native Linux YouTube player. Iced opens a Wayland window. The Rust player can open a local media file or replay an offline video-on-demand SABR capture with separate audio and video tracks. The speed control runs from 0.5× to 4× and keeps the original audio pitch.

Live YouTube resolution and streaming, subscriptions, SponsorBlock, and the final distraction controls are pending.

## Build and run

Use Rust 1.100.1, NASM, and the system ALSA development package. A Wayland session and a PulseAudio-compatible output are needed for interactive playback.

```sh
cargo build --locked
cargo run --locked -- /path/to/clip.webm
cargo run --locked -- --replay-sabr /path/to/response.ump VIDEO_ITAG AUDIO_ITAG
```

The replay expects a continuous VOD capture with both initialization segments and all following ordered media segments for both selected formats. It accepts a maximum of 64 MiB. The input is parsed as local bytes.

## Playback probes

```sh
cargo run --locked -- --probe /path/to/clip.webm 4 2
cargo run --locked -- --probe-sabr /path/to/response.ump VIDEO_ITAG AUDIO_ITAG 4 2
cargo run --locked -- --allocator
```

The first two commands use a software audio sink to report playback rate, decoded frames, frame lag relative to the audio clock, and the estimated pitch of a sine-wave test fixture. They accept the rate and seek position in seconds. Use a fixture with audio and video and enough material after the seek point. The allocator probe reports which shared library supplies `malloc`.

## Flatpak

The manifest targets `org.freedesktop.Platform//26.08` with Wayland, network, PulseAudio, and GPU access. Generate `flatpak/cargo-sources.json` from the checked-in lockfile with the [Flatpak Cargo source generator](https://github.com/flatpak/flatpak-builder-tools/tree/master/cargo), then build with `flatpak-builder`. This manifest is a draft pending an end-to-end sandbox run.

```sh
python3 /path/to/flatpak-cargo-generator.py Cargo.lock -o flatpak/cargo-sources.json
flatpak-builder --user --install build-flatpak flatpak/io.github.secure_code_jpg.youtube_rust.yml
```

For an allocator test, place your compatible hardened_malloc shared library in the app’s private data directory after its first run. Pass its sandbox-visible path explicitly.

```sh
app_id=io.github.secure_code_jpg.youtube_rust
flatpak run --env="LD_PRELOAD=$HOME/.var/app/$app_id/data/libhardened_malloc.so" "$app_id" --allocator
```
