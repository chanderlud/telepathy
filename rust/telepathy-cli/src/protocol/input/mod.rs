//! Reads command lines from stdin.

use std::io::{self, BufRead};

/// The core sends a chat of up to 8 MiB, and base64 makes its send_chat command a
/// third longer.
pub const MAX_LINE_LENGTH: usize = 16 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum InputLine {
    /// The line without its line ending.
    Text(String),
    NotUtf8,
    /// More than the limit came before the line ending. None of it was kept.
    TooLong,
}

/// Reads one line of at most `limit` bytes, not counting its line ending. Returns
/// `None` at the end of the input. A last line needs no line ending.
pub fn read_line(input: &mut impl BufRead, limit: usize) -> io::Result<Option<InputLine>> {
    let mut line = Vec::new();
    let mut too_long = false;
    let mut read_any = false;
    let mut ended = false;
    while !ended {
        let available = match input.fill_buf() {
            Ok(available) => available,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if available.is_empty() {
            break;
        }
        read_any = true;
        let line_ending = available.iter().position(|byte| *byte == b'\n');
        let content = &available[..line_ending.unwrap_or(available.len())];
        // One byte over the limit can still be the carriage return of the line ending.
        if line.len() + content.len() > limit + 1 {
            too_long = true;
            line = Vec::new();
        } else if !too_long {
            line.extend_from_slice(content);
        }
        ended = line_ending.is_some();
        let consumed = content.len() + usize::from(ended);
        input.consume(consumed);
    }
    if !read_any {
        return Ok(None);
    }
    if ended && line.last() == Some(&b'\r') {
        line.pop();
    }
    if too_long || line.len() > limit {
        return Ok(Some(InputLine::TooLong));
    }
    Ok(Some(match String::from_utf8(line) {
        Ok(text) => InputLine::Text(text),
        Err(_) => InputLine::NotUtf8,
    }))
}

#[cfg(test)]
mod tests;
