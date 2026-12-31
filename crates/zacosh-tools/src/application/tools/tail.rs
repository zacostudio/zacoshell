//! `tail`: 입력의 뒷부분을 쓴다. `-f`면 파일이 자라는 대로 이어서 쓴다.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::time::Duration;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use super::head::{header, modern};
use super::text::{self, Lines, Opening};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::port::Kind;

pub(crate) const TOOL: Tool = Tool {
    name: "tail",
    run,
    help: "\
Usage: tail [OPTION]... [FILE]...
Print the last 10 lines of each FILE to standard output.
With more than one FILE, precede each with a header giving the file name.
With no FILE, or when FILE is -, read standard input.

  -c, --bytes=[+]NUM       output the last NUM bytes; or use -c +NUM to
                             output starting with byte NUM of each file
  -f, --follow[={name|descriptor}]
                           output appended data as the file grows
  -F                       same as --follow=name --retry
  -n, --lines=[+]NUM       output the last NUM lines, instead of the last 10;
                             or use -n +NUM to output starting with line NUM
      --pid=PID            (ignored)
  -q, --quiet, --silent    never output headers giving file names
      --retry              keep trying to open a file if it is inaccessible
  -s, --sleep-interval=N   with -f, sleep for approximately N seconds
                             (default 1.0) between iterations
  -v, --verbose            always output headers giving file names
  -z, --zero-terminated    line delimiter is NUL, not newline
      --help               display this help and exit
      --version            output version information and exit

NUM may have a multiplier suffix:
b 512, kB 1000, K 1024, MB 1000*1000, M 1024*1024,
GB 1000*1000*1000, G 1024*1024*1024, and so on for T, P, E.

Files are followed by name: a file that is replaced or truncated is read again
from its start.
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("c", "bytes").value(),
    Spec::short("f"),
    Spec::long("follow").optional(),
    Spec::short("F"),
    Spec::new("n", "lines").value(),
    Spec::long("pid").value(),
    Spec::new("q", "quiet"),
    Spec::long("silent"),
    Spec::long("retry"),
    Spec::new("s", "sleep-interval").value(),
    Spec::new("v", "verbose"),
    Spec::new("z", "zero-terminated"),
];

/// 읽은 바이트 수를 세는 입력. 따라 읽을 때 어디까지 읽었는지 알려고 쓴다.
struct Counted<'r> {
    inner: &'r mut dyn Read,
    total: u64,
}

impl Read for Counted<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buffer)?;
        self.total += count as u64;
        Ok(count)
    }
}

#[derive(Clone, Copy)]
struct Part {
    bytes: bool,
    count: u64,
    /// `+N`: 끝에서가 아니라 N번째부터.
    from_start: bool,
    delimiter: u8,
}

fn write_part(reader: &mut dyn Read, writer: &mut dyn Write, part: Part) -> io::Result<()> {
    match (part.bytes, part.from_start) {
        (true, true) => {
            io::copy(
                &mut reader.take(part.count.saturating_sub(1)),
                &mut io::sink(),
            )?;
            io::copy(reader, writer).map(|_| ())
        }
        (true, false) => {
            let keep = usize::try_from(part.count).unwrap_or(usize::MAX);
            let mut held: Vec<u8> = Vec::new();
            let mut buffer = vec![0u8; 64 * 1024];
            loop {
                let read = reader.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                held.extend_from_slice(&buffer[..read]);
                // 너무 자주 옮기지 않게 넉넉히 쌓였을 때만 앞을 버린다.
                if held.len() > keep.saturating_mul(2).max(keep.saturating_add(1 << 20)) {
                    held.drain(..held.len() - keep);
                }
            }
            let start = held.len().saturating_sub(keep);
            writer.write_all(&held[start..])
        }
        (false, true) => {
            let mut lines = Lines::new();
            let mut line = Vec::new();
            let mut skip = part.count.saturating_sub(1);
            while lines.next(reader, part.delimiter, &mut line)? {
                if skip > 0 {
                    skip -= 1;
                } else {
                    writer.write_all(&line)?;
                }
            }
            Ok(())
        }
        (false, false) => {
            let mut held: VecDeque<Vec<u8>> = VecDeque::new();
            let mut lines = Lines::new();
            let mut line = Vec::new();
            while lines.next(reader, part.delimiter, &mut line)? {
                if part.count == 0 {
                    continue;
                }
                if held.len() as u64 == part.count {
                    held.pop_front();
                }
                held.push_back(std::mem::take(&mut line));
            }
            for line in &held {
                writer.write_all(line)?;
            }
            Ok(())
        }
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let arguments = modern(arguments, true);
    let parsed = match context.parse(SPECS, &arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let mut part = Part {
        bytes: false,
        count: 10,
        from_start: false,
        delimiter: b'\n',
    };
    let (mut quiet, mut verbose, mut follow) = (false, false, false);
    let mut interval = Duration::from_secs(1);
    for (key, value) in &parsed.options {
        let given = value.as_deref().unwrap_or_default();
        match *key {
            "bytes" | "lines" => {
                part.bytes = *key == "bytes";
                part.from_start = given.starts_with('+');
                let digits = given.strip_prefix(['-', '+']).unwrap_or(given);
                match text::size(digits) {
                    Some(number) => part.count = number,
                    None => {
                        let what = if part.bytes { "bytes" } else { "lines" };
                        context.error(format_args!("invalid number of {what}: '{given}'"));
                        return Ok(FAILURE);
                    }
                }
            }
            "f" | "follow" | "F" => follow = true,
            "sleep-interval" => match given.parse::<f64>() {
                Ok(seconds) if seconds >= 0.0 && seconds.is_finite() => {
                    interval = Duration::from_secs_f64(seconds);
                }
                _ => {
                    context.error(format_args!("invalid number of seconds: '{given}'"));
                    return Ok(FAILURE);
                }
            },
            "quiet" | "silent" => (quiet, verbose) = (true, false),
            "verbose" => (quiet, verbose) = (false, true),
            "zero-terminated" => part.delimiter = 0,
            _ => {}
        }
    }
    let names = text::inputs(&parsed.operands);
    let headers = verbose || (names.len() > 1 && !quiet);
    let mut first = true;
    // 따라 읽을 파일과 거기서 읽은 데까지의 위치.
    let mut positions: Vec<(String, u64)> = Vec::new();
    let mut last_shown: Option<String> = None;
    // 지나가는 것(표준 입력, 파이프)은 따라 읽지 않는다.
    let passing: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|name| {
            context.is_standard_input(name)
                || context
                    .files
                    .metadata(&context.resolve(name))
                    .is_ok_and(|metadata| metadata.kind == Kind::Pipe)
        })
        .collect();
    let status = text::for_each_input(
        context,
        &names,
        Opening::ForReading,
        &mut |name, reader, writer| {
            if headers {
                header(writer, name, &mut first)?;
            }
            let mut counted = Counted {
                inner: reader,
                total: 0,
            };
            write_part(&mut counted, writer, part)?;
            if !passing.contains(&name) {
                positions.push((name.to_string(), counted.total));
            }
            last_shown = Some(name.to_string());
            Ok(())
        },
    )?;
    if !follow || positions.is_empty() {
        return Ok(status);
    }

    // 이름으로 따라간다: 파일이 자랐으면 늘어난 부분을, 줄었으면 처음부터 다시 쓴다.
    context.stdout.flush()?;
    loop {
        let mut waited = Duration::ZERO;
        loop {
            context.check()?;
            if waited >= interval {
                break;
            }
            let slice = (interval - waited).min(Duration::from_millis(100));
            context.clock.sleep(slice);
            waited += slice;
        }
        for entry in &mut positions {
            let (name, position) = entry.clone();
            let Ok(metadata) = context.files.metadata(&context.resolve(&name)) else {
                continue;
            };
            if metadata.size == position {
                continue;
            }
            let from = if metadata.size < position {
                context.error(format_args!("{name}: file truncated"));
                0
            } else {
                position
            };
            let mut file = match text::open_from(context, &name, from) {
                Ok(file) => file,
                Err(error) => {
                    context.error(format_args!(
                        "cannot open '{name}' for reading: {}",
                        describe(&error)
                    ));
                    continue;
                }
            };
            if headers && last_shown.as_deref() != Some(name.as_str()) {
                header(&mut *context.stdout, &name, &mut first)?;
                last_shown = Some(name.clone());
            }
            let copied = io::copy(&mut file, &mut *context.stdout);
            context.stdout.flush()?;
            match copied {
                Ok(copied) => entry.1 = from + copied,
                Err(error) => {
                    context.settle(&format!("error reading '{name}'"), Err(error))?;
                }
            }
        }
    }
}
