//! `nl`: 줄에 번호를 붙인다.

use std::io;

use zacosh_kernel::domain::ExitStatus;

use super::text::{self, Lines, Opening};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use zacosh_kernel::domain::regex::{Regex, Syntax};

pub(crate) const TOOL: Tool = Tool {
    name: "nl",
    run,
    help: "\
Usage: nl [OPTION]... [FILE]...
Write each FILE to standard output, with line numbers added.
With no FILE, or when FILE is -, read standard input.

  -b, --body-numbering=STYLE      use STYLE for numbering body lines
  -d, --section-delimiter=CC      use CC for logical page delimiters
  -f, --footer-numbering=STYLE    use STYLE for numbering footer lines
  -h, --header-numbering=STYLE    use STYLE for numbering header lines
  -i, --line-increment=NUMBER     line number increment at each line
  -l, --join-blank-lines=NUMBER   group of NUMBER empty lines counted as one
  -n, --number-format=FORMAT      insert line numbers according to FORMAT
  -p, --no-renumber               do not reset line numbers for each section
  -s, --number-separator=STRING   add STRING after (possible) line number
  -v, --starting-line-number=NUMBER  first line number for each section
  -w, --number-width=NUMBER       use NUMBER columns for line numbers
      --help                      display this help and exit
      --version                   output version information and exit

Default options are: -bt -d'\\:' -fn -hn -i1 -l1 -n'rn' -s<TAB> -v1 -w6

STYLE is one of:
  a      number all lines
  t      number only nonempty lines
  n      number no lines

FORMAT is one of:
  ln     left justified, no leading zeros
  rn     right justified, no leading zeros
  rz     right justified, leading zeros
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("b", "body-numbering").value(),
    Spec::new("d", "section-delimiter").value(),
    Spec::new("f", "footer-numbering").value(),
    Spec::new("h", "header-numbering").value(),
    Spec::new("i", "line-increment").value(),
    Spec::new("l", "join-blank-lines").value(),
    Spec::new("n", "number-format").value(),
    Spec::new("p", "no-renumber"),
    Spec::new("s", "number-separator").value(),
    Spec::new("v", "starting-line-number").value(),
    Spec::new("w", "number-width").value(),
];

enum Style {
    All,
    Nonempty,
    None,
    /// 기본 정규식과 맞는 줄만 (`pBRE`).
    Matching(Box<Regex>),
}

#[derive(Clone, Copy)]
enum Format {
    Left,
    Right,
    Zero,
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    // 머리말, 본문, 꼬리말의 번호 붙이는 방식.
    let mut styles = [Style::None, Style::Nonempty, Style::None];
    let mut format = Format::Right;
    let (mut start, mut increment, mut blank_group) = (1i64, 1i64, 1u64);
    let mut width = 6usize;
    let mut separator = "\t".to_string();
    let mut delimiter = "\\:".to_string();
    let mut renumber = true;
    for (key, value) in &parsed.options {
        let given = value.as_deref().unwrap_or_default();
        match *key {
            "header-numbering" | "body-numbering" | "footer-numbering" => {
                let style = match given {
                    "a" => Style::All,
                    "t" => Style::Nonempty,
                    "n" => Style::None,
                    pattern if pattern.starts_with('p') => {
                        match Regex::compile(&pattern[1..], Syntax::Basic) {
                            Ok(regex) => Style::Matching(Box::new(regex)),
                            Err(error) => {
                                context.error(format_args!("{error}"));
                                return Ok(FAILURE);
                            }
                        }
                    }
                    _ => {
                        let what = key.split('-').next().unwrap_or_default();
                        return Ok(context.usage_error(format_args!(
                            "invalid {what} numbering style: '{given}'"
                        )));
                    }
                };
                let section = match *key {
                    "header-numbering" => 0,
                    "body-numbering" => 1,
                    _ => 2,
                };
                styles[section] = style;
            }
            "number-format" => {
                format = match given {
                    "ln" => Format::Left,
                    "rn" => Format::Right,
                    "rz" => Format::Zero,
                    _ => {
                        return Ok(context.usage_error(format_args!(
                            "invalid line numbering format: '{given}'"
                        )));
                    }
                }
            }
            "line-increment" | "starting-line-number" => match given.parse::<i64>() {
                Ok(number) if *key == "line-increment" => increment = number,
                Ok(number) => start = number,
                Err(_) => {
                    let what = if *key == "line-increment" {
                        "line number increment"
                    } else {
                        "starting line number"
                    };
                    return Ok(context.usage_error(format_args!("invalid {what}: '{given}'")));
                }
            },
            "join-blank-lines" => match given.parse::<u64>() {
                Ok(number) if number > 0 => blank_group = number,
                _ => {
                    return Ok(context.usage_error(format_args!(
                        "invalid line number of blank lines: '{given}'"
                    )));
                }
            },
            "number-width" => match given.parse::<usize>() {
                Ok(number) if number > 0 => width = number,
                _ => {
                    return Ok(context
                        .usage_error(format_args!("invalid line number field width: '{given}'")));
                }
            },
            "number-separator" => separator = given.to_string(),
            "section-delimiter" => {
                // 한 글자만 주면 둘째 글자는 `:`다.
                delimiter = if given.chars().count() == 1 {
                    format!("{given}:")
                } else {
                    given.to_string()
                }
            }
            "no-renumber" => renumber = false,
            _ => {}
        }
    }
    let markers = [delimiter.repeat(3), delimiter.repeat(2), delimiter.clone()];
    let names = text::inputs(&parsed.operands);
    let mut section = 1usize;
    let mut number = start;
    let mut blanks = 0u64;
    text::for_each_input(context, &names, Opening::Plain, &mut |_, reader, writer| {
        let mut lines = Lines::new();
        let mut line = Vec::new();
        while lines.next(reader, b'\n', &mut line)? {
            let body = text::chop(&line, b'\n');
            // 구분 줄은 빈 줄로 나가고 다음 구역을 연다.
            if !delimiter.is_empty()
                && let Some(found) = markers.iter().position(|m| m.as_bytes() == body)
            {
                section = found;
                // 번호는 구역이 바뀔 때마다 다시 시작한다 (`-p`가 없으면).
                if renumber {
                    number = start;
                }
                blanks = 0;
                writer.write_all(b"\n")?;
                continue;
            }
            let numbered = match &styles[section] {
                Style::Matching(regex) => regex.is_match_bytes(body),
                Style::None => false,
                Style::Nonempty => !body.is_empty(),
                Style::All if body.is_empty() => {
                    blanks += 1;
                    blanks.is_multiple_of(blank_group)
                }
                Style::All => true,
            };
            if !body.is_empty() {
                blanks = 0;
            }
            let mut out = Vec::with_capacity(line.len() + width + separator.len());
            if numbered {
                // 너비는 사용자가 준 값이다. 서식 매크로의 너비에는 한도가 있어 손으로 채운다.
                let digits = number.to_string();
                let padding = width.saturating_sub(digits.len());
                let text = match format {
                    Format::Left => format!("{digits}{}", " ".repeat(padding)),
                    Format::Right => format!("{}{digits}", " ".repeat(padding)),
                    Format::Zero => match digits.strip_prefix('-') {
                        Some(rest) => format!("-{}{rest}", "0".repeat(padding)),
                        None => format!("{}{digits}", "0".repeat(padding)),
                    },
                };
                out.extend_from_slice(text.as_bytes());
                out.extend_from_slice(separator.as_bytes());
                number = number.wrapping_add(increment);
            } else {
                out.resize(width + separator.len(), b' ');
            }
            out.extend_from_slice(&line);
            writer.write_all(&out)?;
        }
        Ok(())
    })
}
