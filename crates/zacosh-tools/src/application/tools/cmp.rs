//! `cmp`: 두 파일을 바이트 단위로 견준다.

use std::io::{self, Read, Write};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use super::text;
use crate::application::{Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "cmp",
    run,
    help: "\
Usage: cmp [OPTION]... FILE1 [FILE2 [SKIP1 [SKIP2]]]
Compare two files byte by byte.

The optional SKIP1 and SKIP2 specify the number of bytes to skip
at the beginning of each file (zero by default).

Mandatory arguments to long options are mandatory for short options too.
  -b, --print-bytes          print differing bytes
  -i, --ignore-initial=SKIP         skip first SKIP bytes of both inputs
  -i, --ignore-initial=SKIP1:SKIP2  skip first SKIP1 bytes of FILE1 and
                                      first SKIP2 bytes of FILE2
  -l, --verbose              output byte numbers and differing byte values
  -n, --bytes=LIMIT          compare at most LIMIT bytes
  -s, --quiet, --silent      suppress all normal output
      --help                 display this help and exit
  -v, --version              output version information and exit

SKIP values may be followed by the following multiplicative suffixes:
kB 1000, K 1024, MB 1,000,000, M 1,048,576,
GB 1,000,000,000, G 1,073,741,824, and so on for T, P, E, Z, Y.

If a FILE is '-' or missing, read standard input.
Exit status is 0 if inputs are the same, 1 if different, 2 if trouble.
",
    usage_status: 2,
};

const SPECS: &[Spec] = &[
    Spec::new("b", "print-bytes"),
    Spec::new("i", "ignore-initial").value(),
    Spec::new("l", "verbose"),
    Spec::new("n", "bytes").value(),
    Spec::new("s", "quiet"),
    Spec::long("silent"),
];

const DIFFERENT: ExitStatus = ExitStatus::new(1);
const TROUBLE: ExitStatus = ExitStatus::new(2);

/// 바이트 하나를 `cat -v`처럼 보이게 적는다.
fn visible(byte: u8) -> String {
    let mut out = String::new();
    let mut low = byte;
    if byte >= 128 {
        out.push_str("M-");
        low = byte - 128;
    }
    match low {
        0..=31 => {
            out.push('^');
            out.push(char::from(low + 64));
        }
        127 => out.push_str("^?"),
        other => out.push(char::from(other)),
    }
    out
}

/// 입력 하나: 읽어 둔 버퍼와 함께.
struct Side<'r> {
    reader: &'r mut dyn Read,
    buffer: Vec<u8>,
    at: usize,
    filled: usize,
}

impl Side<'_> {
    fn next(&mut self) -> io::Result<Option<u8>> {
        if self.at == self.filled {
            self.filled = loop {
                match self.reader.read(&mut self.buffer) {
                    Ok(count) => break count,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) => return Err(error),
                }
            };
            self.at = 0;
            if self.filled == 0 {
                return Ok(None);
            }
        }
        let byte = self.buffer[self.at];
        self.at += 1;
        Ok(Some(byte))
    }

    /// 앞의 `count` 바이트를 버린다.
    fn skip(&mut self, count: u64) -> io::Result<()> {
        for _ in 0..count {
            if self.next()?.is_none() {
                break;
            }
        }
        Ok(())
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let print_bytes = parsed.has("print-bytes");
    let verbose = parsed.has("verbose");
    let silent = parsed.has("quiet") || parsed.has("silent");
    let mut skips = [0u64; 2];
    if let Some(value) = parsed.value("ignore-initial") {
        let (first, second) = value.split_once(':').unwrap_or((value, value));
        for (skip, part) in skips.iter_mut().zip([first, second]) {
            match text::size(part) {
                Some(count) => *skip = count,
                None => {
                    return Ok(context
                        .usage_error(format_args!("invalid --ignore-initial value '{value}'")));
                }
            }
        }
    }
    let limit = match parsed.value("bytes") {
        None => None,
        Some(value) => match text::size(value) {
            Some(limit) => Some(limit),
            None => return Ok(context.usage_error(format_args!("invalid --bytes value '{value}'"))),
        },
    };
    let Some(first) = parsed.operands.first() else {
        return Ok(context.usage_error(format_args!("missing operand after 'cmp'")));
    };
    let second = parsed.operands.get(1).map_or("-", String::as_str);
    for (skip, operand) in skips.iter_mut().zip(parsed.operands.iter().skip(2)) {
        match text::size(operand) {
            Some(count) => *skip = count,
            None => {
                return Ok(
                    context.usage_error(format_args!("invalid --ignore-initial value '{operand}'"))
                );
            }
        }
    }
    if let Some(extra) = parsed.operands.get(4) {
        return Ok(context.usage_error(format_args!("extra operand '{extra}'")));
    }
    if verbose && silent {
        return Ok(context.usage_error(format_args!("options -l and -s are incompatible")));
    }
    let names = [first.as_str(), second];
    // 같은 파일이면 읽지 않아도 같다.
    if names[0] == names[1] && skips[0] == skips[1] && names[0] != "-" {
        if let Err(error) = context.files.metadata(&context.resolve(names[0])) {
            context.error(format_args!("{}: {}", names[0], describe(&error)));
            return Ok(TROUBLE);
        }
        return Ok(ExitStatus::SUCCESS);
    }
    let mut files = Vec::new();
    let mut sizes = Vec::new();
    for name in names {
        if crate::domain::path::is_standard_input(name) {
            files.push(None);
            sizes.push(None);
            continue;
        }
        match text::open(context, name) {
            Ok(file) => {
                files.push(Some(file));
                sizes.push(
                    context
                        .files
                        .metadata(&context.resolve(name))
                        .ok()
                        .map(|metadata| metadata.size),
                );
            }
            Err(error) => {
                context.error(format_args!("{name}: {}", describe(&error)));
                return Ok(TROUBLE);
            }
        }
    }
    // `-l`이 바이트 번호를 적는 폭: 견줄 수 있는 가장 큰 번호의 자릿수.
    let width = {
        let mut most = limit.unwrap_or(u64::MAX);
        for (size, skip) in sizes.iter().zip(skips) {
            if let Some(size) = size {
                most = most.min(size.saturating_sub(skip));
            }
        }
        if most == u64::MAX {
            most = i64::MAX as u64;
        }
        most.max(1).to_string().len()
    };
    let mut second_file = files.pop().flatten();
    let mut first_file = files.pop().flatten();
    // 표준 입력은 한쪽만 쓸 수 있다. 두 번째가 `-`가 아니면 첫 번째가 가진다.
    let mut nothing = io::empty();
    let (first_reader, second_reader): (&mut dyn Read, &mut dyn Read) =
        match (&mut first_file, &mut second_file) {
            (Some(first), Some(second)) => (first, second),
            (Some(first), None) => (first, &mut *context.stdin),
            (None, Some(second)) => (&mut *context.stdin, second),
            (None, None) => (&mut *context.stdin, &mut nothing),
        };
    let mut sides = [
        Side {
            reader: first_reader,
            buffer: vec![0; 64 * 1024],
            at: 0,
            filled: 0,
        },
        Side {
            reader: second_reader,
            buffer: vec![0; 64 * 1024],
            at: 0,
            filled: 0,
        },
    ];
    let outcome = compare(
        &mut sides,
        skips,
        limit,
        &mut *context.stdout,
        &Report {
            names,
            print_bytes,
            verbose,
            silent,
            width,
        },
    );
    match outcome {
        Ok(Outcome::Same) => Ok(ExitStatus::SUCCESS),
        Ok(Outcome::Different) => Ok(DIFFERENT),
        Ok(Outcome::Ended(message)) => {
            context.stdout.flush()?;
            if !silent {
                context.error(format_args!("{message}"));
            }
            Ok(DIFFERENT)
        }
        Err((index, error)) if error.to_string() != "Interrupted" && index < 2 => {
            context.error(format_args!("{}: {}", names[index], describe(&error)));
            Ok(TROUBLE)
        }
        Err((_, error)) => Err(error),
    }
}

struct Report<'n> {
    names: [&'n str; 2],
    print_bytes: bool,
    verbose: bool,
    silent: bool,
    width: usize,
}

enum Outcome {
    Same,
    Different,
    /// 한쪽이 먼저 끝났다. 알릴 말이 들어 있다.
    Ended(String),
}

/// 견준다. 오류는 어느 쪽에서 났는지와 함께 돌려준다 (2는 출력).
fn compare(
    sides: &mut [Side<'_>; 2],
    skips: [u64; 2],
    limit: Option<u64>,
    out: &mut dyn Write,
    report: &Report<'_>,
) -> Result<Outcome, (usize, io::Error)> {
    for (index, skip) in skips.into_iter().enumerate() {
        sides[index].skip(skip).map_err(|error| (index, error))?;
    }
    let mut number: u64 = 0;
    let mut line: u64 = 1;
    let mut different = false;
    // 바로 앞의 바이트가 줄바꿈이었는가.
    let mut ended_line = false;
    loop {
        if limit.is_some_and(|limit| number >= limit) {
            break;
        }
        let first = sides[0].next().map_err(|error| (0, error))?;
        let second = sides[1].next().map_err(|error| (1, error))?;
        let (first, second) = match (first, second) {
            (None, None) => break,
            (Some(first), Some(second)) => (first, second),
            (first, _) => {
                let name = report.names[usize::from(first.is_some())];
                let message = if number == 0 {
                    format!("EOF on '{name}' which is empty")
                } else if report.verbose {
                    format!("EOF on '{name}' after byte {number}")
                } else if ended_line {
                    format!("EOF on '{name}' after byte {number}, line {}", line - 1)
                } else {
                    // 줄 가운데서 끝났다.
                    format!("EOF on '{name}' after byte {number}, in line {line}")
                };
                return Ok(Outcome::Ended(message));
            }
        };
        number += 1;
        if first != second {
            different = true;
            if report.silent {
                return Ok(Outcome::Different);
            }
            let written = if report.verbose {
                if report.print_bytes {
                    writeln!(
                        out,
                        "{number:>width$} {first:>3o} {:<4} {second:>3o} {}",
                        visible(first),
                        visible(second),
                        width = report.width
                    )
                } else {
                    writeln!(
                        out,
                        "{number:>width$} {first:>3o} {second:>3o}",
                        width = report.width
                    )
                }
            } else {
                let [one, two] = report.names;
                if report.print_bytes {
                    writeln!(
                        out,
                        "{one} {two} differ: byte {number}, line {line} is {first:>3o} {} {second:>3o} {}",
                        visible(first),
                        visible(second)
                    )
                } else {
                    writeln!(out, "{one} {two} differ: byte {number}, line {line}")
                }
            };
            written.map_err(|error| (2, error))?;
            if !report.verbose {
                return Ok(Outcome::Different);
            }
        }
        ended_line = first == b'\n';
        if ended_line {
            line += 1;
        }
    }
    Ok(if different {
        Outcome::Different
    } else {
        Outcome::Same
    })
}
