//! `paste`: 파일들의 줄을 옆으로 이어 붙인다.

use std::io::{self, Read};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use super::text::{self, Guarded, Lines};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "paste",
    run,
    help: "\
Usage: paste [OPTION]... [FILE]...
Write lines consisting of the sequentially corresponding lines from
each FILE, separated by TABs, to standard output.
With no FILE, or when FILE is -, read standard input.

  -d, --delimiters=LIST   reuse characters from LIST instead of TABs
  -s, --serial            paste one file at a time instead of in parallel
  -z, --zero-terminated   line delimiter is NUL, not newline
      --help              display this help and exit
      --version           output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("d", "delimiters").value(),
    Spec::new("s", "serial"),
    Spec::new("z", "zero-terminated"),
];

/// `-d`의 목록을 구분자들로 푼다. `\0`은 빈 구분자다.
fn delimiters(list: &str) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut characters = list.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            out.push(character.to_string().into_bytes());
            continue;
        }
        out.push(match characters.next() {
            Some('n') => b"\n".to_vec(),
            Some('t') => b"\t".to_vec(),
            Some('0') => Vec::new(),
            Some('\\') | None => b"\\".to_vec(),
            Some(other) => other.to_string().into_bytes(),
        });
    }
    out
}

/// 입력 하나. 표준 입력은 `-`를 여러 번 적어도 하나를 돌려 가며 읽는다.
enum Source<'a> {
    Standard,
    File(Guarded<'a>, Lines),
    Ended,
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let delimiters = delimiters(parsed.value("delimiters").unwrap_or("\t"));
    if delimiters.is_empty() {
        // 빈 목록은 구분자 없이 붙인다.
        return run_with(context, &parsed.operands, &[Vec::new()], &parsed);
    }
    run_with(context, &parsed.operands, &delimiters, &parsed)
}

fn run_with(
    context: &mut ToolContext<'_>,
    operands: &[String],
    delimiters: &[Vec<u8>],
    parsed: &crate::domain::options::Parsed,
) -> io::Result<ExitStatus> {
    let end = if parsed.has("zero-terminated") {
        0
    } else {
        b'\n'
    };
    let names = text::inputs(operands);
    let mut status = ExitStatus::SUCCESS;
    let mut sources: Vec<Source<'_>> = Vec::new();
    for name in &names {
        if crate::domain::path::is_standard_input(name) {
            sources.push(Source::Standard);
            continue;
        }
        match text::open(context, name) {
            Ok(file) => sources.push(Source::File(file, Lines::new())),
            Err(error) => {
                context.error(format_args!("{name}: {}", describe(&error)));
                return Ok(FAILURE);
            }
        }
    }
    let mut standard = Lines::new();
    let mut line = Vec::new();
    let mut next =
        |source: &mut Source<'_>, stdin: &mut dyn Read, line: &mut Vec<u8>| -> io::Result<bool> {
            let got = match source {
                Source::Standard => standard.next(stdin, end, line)?,
                Source::File(file, lines) => lines.next(file, end, line)?,
                Source::Ended => false,
            };
            if !got {
                *source = Source::Ended;
            }
            Ok(got)
        };

    if parsed.has("serial") {
        for source in &mut sources {
            let mut out = Vec::new();
            let mut count = 0usize;
            loop {
                match next(source, &mut *context.stdin, &mut line) {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(error) => {
                        context.settle("read error", Err(error))?;
                        status = FAILURE;
                        break;
                    }
                }
                if count > 0 {
                    out.extend_from_slice(&delimiters[(count - 1) % delimiters.len()]);
                }
                out.extend_from_slice(text::chop(&line, end));
                count += 1;
            }
            out.push(end);
            context.stdout.write_all(&out)?;
        }
        return Ok(status);
    }

    loop {
        let mut out = Vec::new();
        let mut any = false;
        for (index, source) in sources.iter_mut().enumerate() {
            if index > 0 {
                out.extend_from_slice(&delimiters[(index - 1) % delimiters.len()]);
            }
            match next(source, &mut *context.stdin, &mut line) {
                Ok(true) => {
                    any = true;
                    out.extend_from_slice(text::chop(&line, end));
                }
                Ok(false) => {}
                Err(error) => {
                    context.settle("read error", Err(error))?;
                    return Ok(FAILURE);
                }
            }
        }
        if !any {
            return Ok(status);
        }
        out.push(end);
        context.stdout.write_all(&out)?;
    }
}
