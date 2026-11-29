//! # SEA Codec - Streaming Audio Encoder/Decoder
//!
//! A low-complexity lossy audio codec using the LMS (Least Mean Squares) adaptive
//! filter algorithm, designed for real-time streaming audio in telepathy.
//!
//! ## Origin & License
//!
//! This module is based on the **SEA codec** (Simple Embedded Audio Codec) by
//! **Dani Biró**, originally published at <https://github.com/Daninet/sea-codec>
//! under the MIT License (Copyright © 2025 Dani Biró). The SEA codec itself draws
//! inspiration from the [QOA codec](https://qoaformat.org/).
//!
//! The original MIT license is fully compatible with this project's MIT license.
//!
//! ## Vendored & Modified
//!
//! This is a **vendored** (embedded) copy of the SEA codec, not an external
//! dependency. The following modifications were made to tailor it for real-time
//! streaming audio in telepathy-audio:
//!
//! - **Streaming API** — Converted from a file-based API to a frame-based streaming
//!   API suitable for real-time encoding and decoding.
//! - **Fixed Frame Size** — Hardcoded to 480 samples ([`nnnoiseless::FRAME_SIZE`])
//!   for consistent real-time processing.
//! - **Simplified Header** — Removed metadata support and the `total_frames` field,
//!   which are unnecessary in a streaming context.
//! - **Memory Management** — Integrated with [`bytes::BytesMut`] for efficient
//!   zero-copy buffer handling.
//! - **Removed File I/O** — Eliminated all file reading/writing in favour of
//!   in-memory encoding and decoding.
//! - **Decoder API** — Modified `samples_from_frame` to write into a fixed-size
//!   output buffer (`[i16; 480]`) instead of returning a `Vec`.
//!
//! ## Preserved from Upstream
//!
//! The wire format, decoder and fast VBR/CBR encoders are **unchanged**:
//!
//! - LMS adaptive filter
//! - Original quantization tables (QT / DQT)
//! - CBR and fast VBR encoding modes (default settings produce the same bytes)
//! - Bitpacking implementation
//! - Scale factor encoding
//!
//! ## Ported from Upstream v0.8.0 (opt-in)
//!
//! Setting `EncoderSettings::vbr_residual_beam_width` to 1..=6 enables the
//! upstream v0.8.0 VBR effort levels: periods are ranked by exact decoded error,
//! widths follow upstream's distribution and remainder handling, and each
//! period's residual symbols are refined with a bounded beam search
//! (`codec::encoder_vbr_beam`). The chunk format is unchanged, so peers on
//! earlier builds decode the result.
//!
//! Local deviations from upstream v0.8.0, kept deliberately:
//!
//! - Periods are analysed at the base residual width instead of base + 1
//!   (measured 0.1–0.9 dB better SNR here, and cheaper).
//! - Periods longer than 20 frames fall back to the scalar pass instead of
//!   panicking; periods shorter than 20 frames are supported (upstream reads
//!   past its buffer there).
//! - Overflow guards are compiled only into the beam path's scoring pass; the
//!   fast and CBR hot loops are untouched.
//!
//!
//! ## Usage
//!
//! This module is used internally by the audio processor
//! (`crate::internal::processor`) to compress captured audio frames before network
//! transmission and to decompress received frames for playback.
//!
//! ## Module Structure
//!
//! - [`encoder`] — Public streaming encoder API
//! - [`decoder`] — Public streaming decoder API
//! - [`codec`]   — Internal codec implementation (LMS, quantization, bitpacking,
//!   chunk format)
//!
//! ## References
//!
//! - [SEA codec repository](https://github.com/Daninet/sea-codec)
//! - [QOA codec format](https://qoaformat.org/)
//! - [SEA browser demo](https://daninet.github.io/sea-codec/)

pub mod codec;
pub mod decoder;
pub mod encoder;
