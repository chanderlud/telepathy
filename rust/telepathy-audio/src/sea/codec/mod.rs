pub mod bits;
mod chunk;
mod decoder;
mod encoder;
mod error;
pub mod file;
mod lms;
mod quantization;

pub use error::SeaError;

#[cfg(test)]
mod tests;
