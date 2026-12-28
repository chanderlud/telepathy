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
mod tests {
    use super::{InputLine, read_line};
    use std::io::{self, BufReader, Cursor, Read};

    const LIMIT: usize = 8;

    /// Fails every other read the way a signal interrupts one.
    struct Interrupted<R> {
        inner: R,
        interrupt_next: bool,
    }

    impl<R: Read> Read for Interrupted<R> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.interrupt_next = !self.interrupt_next;
            if !self.interrupt_next {
                return Err(io::ErrorKind::Interrupted.into());
            }
            self.inner.read(buffer)
        }
    }

    fn lines(input: &[u8]) -> Vec<InputLine> {
        // The small buffer hands every line over in several pieces.
        let mut input = BufReader::with_capacity(3, Cursor::new(input));
        let mut lines = Vec::new();
        while let Some(line) = read_line(&mut input, LIMIT).expect("a cursor cannot fail") {
            lines.push(line);
        }
        lines
    }

    fn text(line: &str) -> InputLine {
        InputLine::Text(line.to_string())
    }

    #[test]
    fn lines_lose_their_ending_and_nothing_else() {
        assert_eq!(
            lines("{\"zoë\"}\n\r\n \r \r\n\nlast".as_bytes()),
            [
                text("{\"zoë\"}"),
                text(""),
                text(" \r "),
                text(""),
                text("last")
            ]
        );
        assert_eq!(lines(b""), []);
        assert_eq!(lines(b"\n"), [text("")]);
        assert_eq!(lines(b"\r"), [text("\r")]);
    }

    #[test]
    fn a_line_that_is_not_utf8_does_not_end_the_input() {
        assert_eq!(
            lines(b"caf\xe9\n{}\n\xff"),
            [InputLine::NotUtf8, text("{}"), InputLine::NotUtf8]
        );
    }

    #[test]
    fn a_line_over_the_limit_is_dropped_up_to_its_ending() {
        assert_eq!(
            lines(b"12345678\n123456789\nnext\n123456789 and more \xff\n\n123456789"),
            [
                text("12345678"),
                InputLine::TooLong,
                text("next"),
                InputLine::TooLong,
                text(""),
                InputLine::TooLong
            ]
        );
    }

    #[test]
    fn the_line_ending_does_not_count_towards_the_limit() {
        assert_eq!(
            lines(b"12345678\r\n123456789\r\n1234567\r\r\n12345678\r\r\nnext\n12345678\r"),
            [
                text("12345678"),
                InputLine::TooLong,
                text("1234567\r"),
                InputLine::TooLong,
                text("next"),
                // Without a line feed the carriage return is part of the line.
                InputLine::TooLong
            ]
        );
    }

    #[test]
    fn an_interrupted_read_is_tried_again() {
        let mut input = BufReader::with_capacity(
            3,
            Interrupted {
                inner: Cursor::new(b"mute\nhang up"),
                interrupt_next: true,
            },
        );

        let first = read_line(&mut input, LIMIT).expect("the read is retried");
        let second = read_line(&mut input, LIMIT).expect("the read is retried");
        let end = read_line(&mut input, LIMIT).expect("the read is retried");

        assert_eq!(
            (first, second, end),
            (Some(text("mute")), Some(text("hang up")), None)
        );
    }
}
