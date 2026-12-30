//! `fold`: 긴 줄을 정한 폭에서 접는다.

use std::io;

use zacosh_kernel::domain::ExitStatus;

use super::text::{self, Lines, Opening};
use crate::application::{Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "fold",
    run,
    help: "\
Usage: fold [OPTION]... [FILE]...
Wrap input lines in each FILE, writing to standard output.
With no FILE, or when FILE is -, read standard input.

  -b, --bytes         count bytes rather than columns
  -s, --spaces        break at spaces
  -w, --width=WIDTH   use WIDTH columns instead of 80
      --help          display this help and exit
      --version       output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("b", "bytes"),
    Spec::new("s", "spaces"),
    Spec::new("w", "width").value(),
];

/// 줄 하나(줄바꿈 없이)를 접어 `out`에 쓴다.
fn fold(body: &[u8], width: usize, bytes: bool, spaces: bool, out: &mut Vec<u8>) {
    // 지금 출력 줄에 쌓인 글자들과 그 폭.
    let mut pieces: Vec<&[u8]> = Vec::new();
    let mut column = 0usize;
    let advance = |column: usize, piece: &[u8]| -> usize {
        if bytes {
            return column + piece.len();
        }
        match piece {
            b"\t" => (column / 8 + 1) * 8,
            b"\x08" => column.saturating_sub(1),
            b"\r" => 0,
            _ => column + text::character_width(piece),
        }
    };
    let units: Vec<&[u8]> = if bytes {
        body.chunks(1).collect()
    } else {
        text::characters(body).collect()
    };
    for piece in units {
        loop {
            let next = advance(column, piece);
            if next <= width || pieces.is_empty() {
                pieces.push(piece);
                column = next;
                break;
            }
            // 넘친다. 줄을 끊는다. `-s`면 마지막 공백 뒤에서 끊고 나머지는 다음 줄로 넘긴다.
            let cut = if spaces {
                pieces
                    .iter()
                    .rposition(|piece| *piece == b" " || *piece == b"\t")
                    .map_or(pieces.len(), |at| at + 1)
            } else {
                pieces.len()
            };
            for kept in &pieces[..cut] {
                out.extend_from_slice(kept);
            }
            out.push(b'\n');
            let carried: Vec<&[u8]> = pieces.split_off(cut);
            pieces.clear();
            column = 0;
            for moved in carried {
                column = advance(column, moved);
                pieces.push(moved);
            }
        }
    }
    for kept in &pieces {
        out.extend_from_slice(kept);
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let width = match parsed.value("width").map(str::parse::<usize>) {
        None => 80,
        Some(Ok(width)) if width > 0 => width,
        Some(_) => {
            let given = parsed.value("width").unwrap_or_default();
            // GNU는 0을 범위 밖의 수로 알린다.
            let range = if given == "0" {
                ": Numerical result out of range"
            } else {
                ""
            };
            context.error(format_args!("invalid number of columns: '{given}'{range}"));
            return Ok(ExitStatus::new(1));
        }
    };
    let (bytes, spaces) = (parsed.has("bytes"), parsed.has("spaces"));
    let names = text::inputs(&parsed.operands);
    text::for_each_input(context, &names, Opening::Plain, &mut |_, reader, writer| {
        let mut lines = Lines::new();
        let mut line = Vec::new();
        let mut out = Vec::new();
        while lines.next(reader, b'\n', &mut line)? {
            let body = text::chop(&line, b'\n');
            out.clear();
            fold(body, width, bytes, spaces, &mut out);
            if body.len() < line.len() {
                out.push(b'\n');
            }
            writer.write_all(&out)?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folded(text: &str, width: usize, bytes: bool, spaces: bool) -> String {
        let mut out = Vec::new();
        fold(text.as_bytes(), width, bytes, spaces, &mut out);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn lines_break_at_the_width() {
        assert_eq!(folded("abcdefgh", 3, false, false), "abc\ndef\ngh");
        assert_eq!(folded("abc", 3, false, false), "abc");
        assert_eq!(folded("", 3, false, false), "");
    }

    #[test]
    fn spaces_are_preferred_break_points() {
        assert_eq!(folded("aa bb cc dd", 6, false, true), "aa bb \ncc dd");
        assert_eq!(folded("abcdefgh ij", 5, false, true), "abcde\nfgh \nij");
    }

    #[test]
    fn wide_characters_take_two_columns() {
        assert_eq!(folded("가나다라", 4, false, false), "가나\n다라");
        assert_eq!(folded("가나", 3, true, false), "가\n나");
    }
}
