//! `tac`: 줄의 순서를 뒤집어 쓴다.

use std::io::{self, Write};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use super::text;
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use zacosh_kernel::domain::regex::{Regex, Syntax};

pub(crate) const TOOL: Tool = Tool {
    name: "tac",
    run,
    help: "\
Usage: tac [OPTION]... [FILE]...
Write each FILE to standard output, last line first.
With no FILE, or when FILE is -, read standard input.

  -b, --before             attach the separator before instead of after
  -r, --regex              interpret the separator as a regular expression
  -s, --separator=STRING   use STRING as the separator instead of newline
      --help               display this help and exit
      --version            output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("b", "before"),
    Spec::new("r", "regex"),
    Spec::new("s", "separator").value(),
];

/// 구분자: 정해진 바이트열이거나 정규식(`-r`)이다.
enum Separator {
    Fixed(Vec<u8>),
    Pattern(Box<Regex>),
}

impl Separator {
    /// 구분자들의 자리, 앞에서부터.
    ///
    /// GNU처럼 끝에서부터 거꾸로 찾는다: 뒤쪽에서 시작하는 것이 먼저고, 이미 찾은 구분자와 겹치지 않는다.
    /// 그래서 `--*`는 `---`를 하나가 아니라 셋으로 본다.
    fn positions(&self, bytes: &[u8]) -> Vec<(usize, usize)> {
        let mut found = Vec::new();
        let mut limit = bytes.len();
        match self {
            Self::Fixed(text) => {
                let mut at = bytes.len();
                while at > 0 {
                    at -= 1;
                    if at + text.len() <= limit && &bytes[at..at + text.len()] == text {
                        found.push((at, at + text.len()));
                        limit = at;
                    }
                }
            }
            Self::Pattern(regex) => {
                // 일치가 시작할 수 있는 자리를 모두 모은다.
                let mut starts = Vec::new();
                let mut from = 0;
                while from <= bytes.len()
                    && let Some((start, _)) = regex.find(bytes, from)
                {
                    starts.push(start);
                    from = start + 1;
                }
                for start in starts.into_iter().rev() {
                    if start >= limit {
                        continue;
                    }
                    if let Some((at, end)) = regex.find(&bytes[..limit], start)
                        && at == start
                        && end > start
                    {
                        found.push((start, end));
                        limit = start;
                    }
                }
            }
        }
        found.reverse();
        found
    }
}

/// 구분자로 나눈 레코드들을 뒤에서부터 쓴다.
fn reverse(
    bytes: &[u8],
    separator: &Separator,
    before: bool,
    writer: &mut dyn Write,
) -> io::Result<()> {
    // 레코드가 시작하는 자리들.
    let mut starts = vec![0usize];
    for (start, end) in separator.positions(bytes) {
        let boundary = if before { start } else { end };
        if boundary != 0 && boundary != bytes.len() {
            starts.push(boundary);
        }
    }
    starts.dedup();
    let mut end = bytes.len();
    for start in starts.iter().rev() {
        writer.write_all(&bytes[*start..end])?;
        end = *start;
    }
    Ok(())
}

/// GNU `tac`이 출력을 모으는 버퍼의 크기.
const OWN_BUFFER: usize = 8192;

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let text = parsed.value("separator").unwrap_or("\n");
    if text.is_empty() {
        context.error(format_args!("separator cannot be empty"));
        return Ok(FAILURE);
    }
    let separator = if parsed.has("regex") {
        // GNU tac의 정규식은 Emacs식이다: `+`와 `?`가 역슬래시 없이 반복 기호다.
        match Regex::compile(&super::find::emacs_to_basic(text), Syntax::Basic) {
            Ok(regex) => Separator::Pattern(Box::new(regex)),
            Err(error) => {
                context.error(format_args!("{error}"));
                return Ok(FAILURE);
            }
        }
    } else {
        Separator::Fixed(text.as_bytes().to_vec())
    };
    let before = parsed.has("before");
    let mut status = ExitStatus::SUCCESS;
    // GNU는 출력을 자기 버퍼에 모아서, 파일을 열지 못한 오류가 앞 파일의 출력보다 먼저 나온다.
    let mut pending: Vec<u8> = Vec::new();
    for name in text::inputs(&parsed.operands) {
        match text::read_all(context, &name) {
            Ok(bytes) => {
                reverse(&bytes, &separator, before, &mut pending)?;
                let whole = pending.len() / OWN_BUFFER * OWN_BUFFER;
                context.stdout.write_all(&pending[..whole])?;
                pending.drain(..whole);
            }
            Err(error) => {
                context.error(format_args!(
                    "failed to open '{name}' for reading: {}",
                    describe(&error)
                ));
                status = FAILURE;
            }
        }
    }
    context.stdout.write_all(&pending)?;
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reversed(text: &str, separator: &str, before: bool) -> String {
        let mut out = Vec::new();
        reverse(
            text.as_bytes(),
            &Separator::Fixed(separator.as_bytes().to_vec()),
            before,
            &mut out,
        )
        .unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn records_keep_their_separators() {
        assert_eq!(reversed("a\nb\nc\n", "\n", false), "c\nb\na\n");
        assert_eq!(reversed("a\nb", "\n", false), "ba\n");
        assert_eq!(reversed("a,b,c", ",", false), "cb,a,");
        assert_eq!(reversed("a\nb\n", "\n", true), "\n\nba");
        assert_eq!(reversed("", "\n", false), "");
    }
}
