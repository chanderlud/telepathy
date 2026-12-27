//! Reads command lines from stdin.

use std::io::{self, BufRead};

#[derive(Debug, PartialEq, Eq)]
pub enum InputLine {
    /// The line without its line ending.
    Text(String),
    NotUtf8,
}

/// Returns `None` at the end of the input. A last line needs no line ending.
pub fn read_line(input: &mut impl BufRead) -> io::Result<Option<InputLine>> {
    let mut line = Vec::new();
    if input.read_until(b'\n', &mut line)? == 0 {
        return Ok(None);
    }
    if line.last() == Some(&b'\n') {
        line.pop();
        if line.last() == Some(&b'\r') {
            line.pop();
        }
    }
    Ok(Some(match String::from_utf8(line) {
        Ok(text) => InputLine::Text(text),
        Err(_) => InputLine::NotUtf8,
    }))
}

#[cfg(test)]
mod tests {
    use super::{InputLine, read_line};
    use std::io::Cursor;

    fn lines(input: &[u8]) -> Vec<InputLine> {
        let mut input = Cursor::new(input);
        let mut lines = Vec::new();
        while let Some(line) = read_line(&mut input).expect("a cursor cannot fail") {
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
            lines("{\"id\":\"zoë\"}\n\r\n \r \r\n\nlast".as_bytes()),
            [
                text("{\"id\":\"zoë\"}"),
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
}
