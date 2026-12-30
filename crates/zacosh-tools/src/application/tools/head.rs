//! `head`: 입력의 앞부분을 쓴다.

use std::collections::VecDeque;
use std::io::{self, Read, Write};

use zacosh_kernel::domain::ExitStatus;

use super::text::{self, Lines, Opening};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "head",
    run,
    help: "\
Usage: head [OPTION]... [FILE]...
Print the first 10 lines of each FILE to standard output.
With more than one FILE, precede each with a header giving the file name.
With no FILE, or when FILE is -, read standard input.

  -c, --bytes=[-]NUM       print the first NUM bytes of each file;
                             with the leading '-', print all but the last
                             NUM bytes of each file
  -n, --lines=[-]NUM       print the first NUM lines instead of the first 10;
                             with the leading '-', print all but the last
                             NUM lines of each file
  -q, --quiet, --silent    never print headers giving file names
  -v, --verbose            always print headers giving file names
  -z, --zero-terminated    line delimiter is NUL, not newline
      --help               display this help and exit
      --version            output version information and exit

NUM may have a multiplier suffix:
b 512, kB 1000, K 1024, MB 1000*1000, M 1024*1024,
GB 1000*1000*1000, G 1024*1024*1024, and so on for T, P, E.
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("c", "bytes").value(),
    Spec::new("n", "lines").value(),
    Spec::new("q", "quiet"),
    Spec::long("silent"),
    Spec::new("v", "verbose"),
    Spec::new("z", "zero-terminated"),
];

/// 표준 입력을 머리말에 적는 이름.
pub(crate) const STANDARD_INPUT: &str = "standard input";

/// `head -5`처럼 옛 방식으로 적은 줄 수를 `-n 5`로 바꾼다.
pub(crate) fn modern(arguments: &[String], plus: bool) -> Vec<String> {
    let mut arguments = arguments.to_vec();
    if let Some(first) = arguments.first() {
        let digits = first
            .strip_prefix('-')
            .or_else(|| first.strip_prefix('+').filter(|_| plus));
        if digits
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        {
            let number = if first.starts_with('+') {
                first.clone()
            } else {
                first[1..].to_string()
            };
            arguments.splice(0..1, ["-n".to_string(), number]);
        }
    }
    arguments
}

/// 머리말을 쓴다. 두 번째부터는 빈 줄을 앞에 둔다.
pub(crate) fn header(writer: &mut dyn Write, name: &str, first: &mut bool) -> io::Result<()> {
    let name = if name == "-" { STANDARD_INPUT } else { name };
    let gap = if *first { "" } else { "\n" };
    *first = false;
    writeln!(writer, "{gap}==> {name} <==")
}

/// 처음 `count`줄을 흘려보낸다. 줄을 모으지 않으므로 줄바꿈이 없는 입력에도 메모리가 늘지 않는다.
fn first_lines(
    reader: &mut dyn Read,
    writer: &mut dyn Write,
    count: u64,
    delimiter: u8,
) -> io::Result<()> {
    let mut left = count;
    let mut buffer = vec![0u8; 64 * 1024];
    while left > 0 {
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        let mut end = read;
        for (at, byte) in buffer[..read].iter().enumerate() {
            if *byte == delimiter {
                left -= 1;
                if left == 0 {
                    end = at + 1;
                    break;
                }
            }
        }
        writer.write_all(&buffer[..end])?;
    }
    Ok(())
}

fn all_but_last_lines(
    reader: &mut dyn Read,
    writer: &mut dyn Write,
    count: u64,
    delimiter: u8,
) -> io::Result<()> {
    let mut held: VecDeque<Vec<u8>> = VecDeque::new();
    let mut lines = Lines::new();
    let mut line = Vec::new();
    while lines.next(reader, delimiter, &mut line)? {
        held.push_back(std::mem::take(&mut line));
        if held.len() as u64 > count
            && let Some(oldest) = held.pop_front()
        {
            writer.write_all(&oldest)?;
        }
    }
    Ok(())
}

fn all_but_last_bytes(reader: &mut dyn Read, writer: &mut dyn Write, count: u64) -> io::Result<()> {
    let keep = usize::try_from(count).unwrap_or(usize::MAX);
    let mut held: Vec<u8> = Vec::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            return Ok(());
        }
        held.extend_from_slice(&buffer[..read]);
        if held.len() > keep {
            let ready = held.len() - keep;
            writer.write_all(&held[..ready])?;
            held.drain(..ready);
        }
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let arguments = modern(arguments, false);
    let parsed = match context.parse(SPECS, &arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let (mut bytes, mut count, mut from_end) = (false, 10u64, false);
    let (mut quiet, mut verbose, mut delimiter) = (false, false, b'\n');
    for (key, value) in &parsed.options {
        match *key {
            "bytes" | "lines" => {
                bytes = *key == "bytes";
                let given = value.as_deref().unwrap_or_default();
                from_end = given.starts_with('-');
                let digits = given.strip_prefix(['-', '+']).unwrap_or(given);
                match text::size(digits) {
                    Some(number) => count = number,
                    None => {
                        let what = if bytes { "bytes" } else { "lines" };
                        context.error(format_args!("invalid number of {what}: '{given}'"));
                        return Ok(FAILURE);
                    }
                }
            }
            "quiet" | "silent" => (quiet, verbose) = (true, false),
            "verbose" => (quiet, verbose) = (false, true),
            "zero-terminated" => delimiter = 0,
            _ => {}
        }
    }
    let names = text::inputs(&parsed.operands);
    let headers = verbose || (names.len() > 1 && !quiet);
    let mut first = true;
    text::for_each_input(
        context,
        &names,
        Opening::ForReading,
        &mut |name, reader, writer| {
            if headers {
                header(writer, name, &mut first)?;
            }
            match (bytes, from_end) {
                (true, false) => io::copy(&mut reader.take(count), writer).map(|_| ()),
                (true, true) => all_but_last_bytes(reader, writer, count),
                (false, true) => all_but_last_lines(reader, writer, count, delimiter),
                (false, false) => first_lines(reader, writer, count, delimiter),
            }
        },
    )
}
