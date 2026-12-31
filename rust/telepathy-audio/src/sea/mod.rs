//! The SEA codec, for use without an audio device.
//!
//! Streams encode and decode on their own when you call
//! [`AudioInputBuilder::codec`](crate::io::AudioInputBuilder::codec) and
//! [`AudioOutputBuilder::codec`](crate::io::AudioOutputBuilder::codec).
//!
//! ```
//! use telepathy_audio::sea::{EncoderSettings, SeaDecoder, SeaEncoder, SeaFileHeader};
//! use telepathy_audio::{BytesMut, FRAME_SIZE};
//!
//! # fn main() -> Result<(), telepathy_audio::sea::SeaError> {
//! let mut encoder = SeaEncoder::new(1, 48_000, EncoderSettings::default())?;
//! let mut encoded = BytesMut::new();
//! encoder.encode_frame([0; FRAME_SIZE], &mut encoded)?;
//!
//! let mut decoder = SeaDecoder::new(SeaFileHeader {
//!     version: 1,
//!     channels: 1,
//!     chunk_size: encoder.chunk_size(),
//!     frames_per_chunk: FRAME_SIZE as u16,
//!     sample_rate: 48_000,
//! })?;
//! let mut samples = [0; FRAME_SIZE];
//! decoder.decode_frame(&encoded, &mut samples)?;
//! # Ok(())
//! # }
//! ```
//!
//! # Origin
//!
//! This is a modified copy of the Simple Embedded Audio Codec by Dani Biró,
//! <https://github.com/Daninet/sea-codec>, used under the MIT License.
//! Copyright © 2025 Dani Biró.
//!
//! It works on single frames of 480 samples, and its file header has no metadata or
//! `total_frames`, so SEA files are not interchangeable with upstream's. The chunk
//! format is upstream's.
//!
//! [`EncoderSettings::vbr_residual_beam_width`] enables the VBR effort levels of
//! upstream v0.8.0, with these deliberate deviations:
//!
//! - Periods are analysed at the base residual width, where upstream uses base + 1.
//!   It is cheaper and measured 0.1 to 0.9 dB better SNR here.
//! - Periods longer than 20 frames use the scalar pass, where upstream panics.
//!   Shorter periods work, where upstream reads past its buffer.
//! - Only the beam path has overflow guards, to keep the fast and CBR loops fast.

#[doc(hidden)]
pub mod codec;
#[doc(hidden)]
pub mod decoder;
#[doc(hidden)]
pub mod encoder;

pub use codec::SeaError;
pub use codec::file::SeaFileHeader;
pub use decoder::SeaDecoder;
pub use encoder::{EncoderSettings, MAX_VBR_EFFORT, RECOMMENDED_VBR_EFFORT, SeaEncoder};
