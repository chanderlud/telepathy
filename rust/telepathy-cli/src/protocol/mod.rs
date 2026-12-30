//! The lines on stdin and stdout, which docs/CLI.md describes.

mod commands;
mod events;
mod input;
mod output;

pub use commands::{ChatAttachment, Command, Envelope};
pub use events::{Event, OutputTurn};
pub use input::{InputLine, MAX_LINE_LENGTH, read_line};
pub use output::{OutputLine, spawn_writer};
