# telepathy-audio

[![crates.io](https://img.shields.io/crates/v/telepathy-audio.svg)](https://crates.io/crates/telepathy-audio)
[![docs.rs](https://docs.rs/telepathy-audio/badge.svg)](https://docs.rs/telepathy-audio)
[![MIT license](https://img.shields.io/crates/l/telepathy-audio.svg)](https://github.com/chanderlud/telepathy/blob/master/rust/telepathy-audio/LICENSE)

Real-time voice capture and playback for desktop, mobile and the web. It opens the
microphone and speakers, and does the work between a device and your network code:

- **Noise suppression** with RNNoise, through [nnnoiseless](https://docs.rs/nnnoiseless)
- **Resampling** between the rate of each device and the rate you ask for
- **Encoding** with the SEA codec, at 74 to 410 kbit/s for 48 kHz mono
- **Silence detection**, volume, mute and level meters that you can change and read while a
  stream runs
- **Sound files**, played from WAV or SEA

It is the audio layer of [Telepathy](https://github.com/chanderlud/telepathy), a
peer-to-peer voice chat app.

## Install

```sh
cargo add telepathy-audio
```

Linux builds need the ALSA development files, which are `libasound2-dev` on Debian and
Ubuntu and `alsa-lib-devel` on Fedora. The minimum Rust version is 1.90, and
[the web](#web) needs nightly.

## Quick start

This plays the microphone on the speakers. Use headphones, or the microphone picks up the
speakers.

```rust,no_run
use std::sync::mpsc;
use std::time::Duration;
use telepathy_audio::RnnModel;
use telepathy_audio::adapters::{MpscSink, MpscSource};
use telepathy_audio::devices::CpalAudioHost;
use telepathy_audio::io::{AudioInputBuilder, AudioOutputBuilder};

fn main() -> Result<(), telepathy_audio::Error> {
    let host = CpalAudioHost::new();
    let (sender, receiver) = mpsc::channel();

    let _input = AudioInputBuilder::new()
        .denoise(RnnModel::default())
        .sink(MpscSink::new(sender))
        .build(&host)?;

    let _output = AudioOutputBuilder::new()
        .source(MpscSource::new(receiver))
        .build(&host)?;

    // The streams run until their handles are dropped.
    std::thread::sleep(Duration::from_secs(10));
    Ok(())
}
```

## Frames

A stream carries frames of 480 mono samples, which last 10 ms at 48 kHz. Each frame is a
`Bytes`.

| Stream | Frame |
| --- | --- |
| Raw | 960 bytes, as `i16` samples in the byte order of the machine |
| Encoded | 92 to 512 bytes, depending on the `residual_bits` you choose |

The output must be told what the input sends:

- **Sample rate.** An input sends 48 kHz with noise suppression, and otherwise the rate of
  the device or of `output_sample_rate`. An output expects 48 kHz unless you set
  `sample_rate`.
- **Codec.** Call `codec` on both, or on neither.

An input captures the first channel of its device, and an output plays on every channel.

## Send encoded audio

```rust,no_run
use std::sync::mpsc;
use telepathy_audio::adapters::MpscSource;
use telepathy_audio::devices::CpalAudioHost;
use telepathy_audio::io::{AudioInputBuilder, AudioOutputBuilder, CodecBitrateMode};

fn main() -> Result<(), telepathy_audio::Error> {
    let host = CpalAudioHost::new();

    let _input = AudioInputBuilder::new()
        .output_sample_rate(48_000)
        .codec(CodecBitrateMode::Vbr, 5.0)
        .callback(|frame| println!("Send {} bytes to the peer", frame.len()))
        .build(&host)?;

    // Pass each frame that arrives from the peer to `_received`.
    let (_received, frames) = mpsc::channel();
    let _output = AudioOutputBuilder::new()
        .sample_rate(48_000)
        .codec(true)
        .source(MpscSource::new(frames))
        .build(&host)?;
    Ok(())
}
```

All frames of a stream have the same size, and each one decodes without the others. A lost
frame leaves a gap of 10 ms and does not damage the next one. These are the sizes at 48 kHz:

| `residual_bits` | CBR | VBR |
| --- | --- | --- |
| 1.0 | 92 bytes, 74 kbit/s | 121 bytes, 97 kbit/s |
| 3.0 | 212 bytes, 170 kbit/s | 181 bytes, 145 kbit/s |
| 5.0 | 332 bytes, 266 kbit/s | 301 bytes, 241 kbit/s |
| 8.0 | 512 bytes, 410 kbit/s | 481 bytes, 385 kbit/s |

To use another channel than `std::sync::mpsc`, implement
[`AudioDataSink`](https://docs.rs/telepathy-audio/latest/telepathy_audio/io/trait.AudioDataSink.html) and
[`AudioDataSource`](https://docs.rs/telepathy-audio/latest/telepathy_audio/io/trait.AudioDataSource.html) for it.

## Control a running stream

The `_shared` methods of the builders take atomics that you keep a copy of:

```rust,no_run
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use telepathy_audio::AtomicF32;
use telepathy_audio::devices::CpalAudioHost;
use telepathy_audio::io::AudioInputBuilder;

fn main() -> Result<(), telepathy_audio::Error> {
    let muted = Arc::new(AtomicBool::new(false));
    let level = Arc::new(AtomicF32::new(0.0));

    let _input = AudioInputBuilder::new()
        .muted_shared(&muted)
        .rms_shared(&level)
        .callback(|_frame| {})
        .build(&CpalAudioHost::new())?;

    muted.store(true, Relaxed);
    // Reading the level resets it, so the next one covers the time since this one.
    println!("Level: {}", level.swap(0.0, Relaxed));
    Ok(())
}
```

`on_error` reports problems of the device, and `on_exit` tells you when the stream has
stopped working.

## Play a sound

[`AudioPlayer`](https://docs.rs/telepathy-audio/latest/telepathy_audio/player/struct.AudioPlayer.html) plays WAV and SEA files. Native builds
need a Tokio runtime.

```rust,no_run
use telepathy_audio::player::AudioPlayer;

async fn play_ringtone() -> Result<(), Box<dyn std::error::Error>> {
    let player = AudioPlayer::new(-6.0); // Decibels
    let sound = player.play(std::fs::read("ringtone.wav")?).await?;

    // The sound plays to its end unless you cancel it.
    sound.cancel();
    Ok(())
}
```

## Platforms

| Platform | What your app needs |
| --- | --- |
| Windows | Nothing |
| macOS | `NSMicrophoneUsageDescription` in `Info.plist` |
| Linux | ALSA |
| iOS | `NSMicrophoneUsageDescription`, and an `AVAudioSession` that allows recording |
| Android | API level 26, and the `RECORD_AUDIO` permission, granted before you open an input |
| Web | The setup below |

### Web

Streams run on web workers that share memory, which stable Rust cannot build yet. You need:

1. **Nightly Rust** with the `rust-src` component, and these settings in
   `.cargo/config.toml`:

   ```toml
   [build]
   target = "wasm32-unknown-unknown"

   [target.wasm32-unknown-unknown]
   rustflags = [
       "-Ctarget-feature=+atomics,+bulk-memory,+simd128",
       "-Clink-args=--shared-memory --max-memory=1073741824 --import-memory",
       "-Clink-args=--export=__heap_base --export=__wasm_init_tls",
       "-Clink-args=--export=__tls_size --export=__tls_align --export=__tls_base",
   ]

   [unstable]
   build-std = ["std", "panic_abort"]
   ```

2. **The `no-modules` target** of `wasm-pack` or `wasm-bindgen`. For the `web` target, add
   `wasm_thread = "0.3"` to your own dependencies, which turns on its `es_modules` feature.
3. **These headers** on the page, without which browsers do not share memory:

   ```text
   Cross-Origin-Opener-Policy: same-origin
   Cross-Origin-Embedder-Policy: require-corp
   ```

An input also needs a [`WebAudioWrapper`](https://docs.rs/telepathy-audio/latest/wasm32-unknown-unknown/telepathy_audio/struct.WebAudioWrapper.html),
which opens the microphone. Create it on the main thread while you handle a click, because
a browser can keep audio suspended until the user interacts with the page:

```rust,ignore
use telepathy_audio::devices::CpalAudioHost;
use telepathy_audio::io::{AudioInputBuilder, AudioInputHandle};
use telepathy_audio::{Error, Stream, WebAudioWrapper};

async fn start_capture() -> Result<AudioInputHandle<Stream>, Error> {
    let microphone = WebAudioWrapper::new().await?;
    AudioInputBuilder::new()
        .web_audio_wrapper(microphone)
        .callback(|_frame| { /* Runs on a web worker. */ })
        .build(&CpalAudioHost::new())
}
```

The microphone runs at 48 kHz if the browser allows it, and otherwise at the browser's own
rate. Set `output_sample_rate` if you need a fixed one.

## Faster noise suppression

Telepathy builds with a [fork of nnnoiseless](https://github.com/chanderlud/nnnoiseless/tree/wasm-optimization)
that has SIMD code for x86-64, ARM64 and WebAssembly. A crate on crates.io cannot depend on
a git repository, so you get the original unless you add this to the `Cargo.toml` of your
workspace. The fork needs Rust 1.98.

```toml
[patch.crates-io]
nnnoiseless = { git = "https://github.com/chanderlud/nnnoiseless", branch = "wasm-optimization" }
```

## Examples

Run them from a [checkout](https://github.com/chanderlud/telepathy/tree/master/rust/telepathy-audio/examples)
with `cargo run --example <name>`.

| Example | What it shows |
| --- | --- |
| `list_devices` | The devices and the IDs that select them |
| `callback_only` | Capture with a callback |
| `loopback` | Capture with noise suppression, and playback |
| `custom_channel` | Encoded frames over your own channel type |
| `play_file` | Playback of a WAV or SEA file |
| `sea_encode`, `sea_decode` | The codec without an audio device |

## Versions

Before 1.0, a release with breaking changes raises the minor version. The
[changelog](https://github.com/chanderlud/telepathy/blob/master/rust/telepathy-audio/CHANGELOG.md)
lists them. Items that are hidden from the documentation can change in any release.

## License

MIT, see [LICENSE](https://github.com/chanderlud/telepathy/blob/master/rust/telepathy-audio/LICENSE).
The `sea` module is a modified copy of [sea-codec](https://github.com/Daninet/sea-codec) by
Dani Biró, also MIT, see
[LICENSE-SEA-CODEC](https://github.com/chanderlud/telepathy/blob/master/rust/telepathy-audio/LICENSE-SEA-CODEC).
