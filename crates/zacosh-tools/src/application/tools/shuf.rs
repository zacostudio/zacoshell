//! `shuf`: 줄의 차례를 무작위로 섞는다.

use std::io::{self, Read, Write};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use super::ls::quoted;
use super::text::{self, Lines};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::port::{Create, Machine};
use crate::domain::random::{Choice, permutation};

pub(crate) const TOOL: Tool = Tool {
    name: "shuf",
    run,
    help: "\
Usage: shuf [OPTION]... [FILE]
  or:  shuf -e [OPTION]... [ARG]...
  or:  shuf -i LO-HI [OPTION]...
Write a random permutation of the input lines to standard output.

With no FILE, or when FILE is -, read standard input.

Mandatory arguments to long options are mandatory for short options too.
  -e, --echo                treat each ARG as an input line
  -i, --input-range=LO-HI   treat each number LO through HI as an input line
  -n, --head-count=COUNT    output at most COUNT lines
  -o, --output=FILE         write result to FILE instead of standard output
      --random-source=FILE  get random bytes from FILE
  -r, --repeat              output lines can be repeated
  -z, --zero-terminated     line delimiter is NUL, not newline
      --help     display this help and exit
      --version  output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("e", "echo"),
    Spec::new("i", "input-range").value(),
    Spec::new("n", "head-count").value(),
    Spec::new("o", "output").value(),
    Spec::long("random-source").value(),
    Spec::new("r", "repeat"),
    Spec::new("z", "zero-terminated"),
];

/// 이보다 큰 입력에서 몇 줄만 고를 때는 다 읽어 두지 않는다. GNU와 같은 크기라야 같은 `--random-source`로 같은 줄이 나온다.
const WHOLE_LIMIT: u64 = 8 << 20;

/// 섞을 것.
enum Input {
    /// 줄들을 이은 것과 줄마다의 끝. 줄에는 구분자가 들어 있다.
    Lines { bytes: Vec<u8>, ends: Vec<usize> },
    /// `-i`: 첫 수와 마지막 수.
    Range { low: u64, count: u64 },
}

impl Input {
    fn count(&self) -> u64 {
        match self {
            Self::Lines { ends, .. } => ends.len() as u64,
            Self::Range { count, .. } => *count,
        }
    }

    fn write(&self, out: &mut dyn Write, index: u64, end: u8) -> io::Result<()> {
        match self {
            Self::Lines { bytes, ends } => {
                let index = index as usize;
                let start = index.checked_sub(1).map_or(0, |before| ends[before]);
                out.write_all(&bytes[start..ends[index]])
            }
            Self::Range { low, .. } => {
                write!(out, "{}", low + index)?;
                out.write_all(&[end])
            }
        }
    }

    /// 구분자로 나눈다. 마지막 줄에 구분자가 없으면 붙인다.
    fn split(mut bytes: Vec<u8>, end: u8) -> Self {
        if bytes.last().is_some_and(|last| *last != end) {
            bytes.push(end);
        }
        let ends = bytes
            .iter()
            .enumerate()
            .filter(|(_, byte)| **byte == end)
            .map(|(at, _)| at + 1)
            .collect();
        Self::Lines { bytes, ends }
    }
}

/// 한 번에 얻어 두는 무작위 바이트의 수.
const STOCK: usize = 4096;

/// 무작위 바이트가 나오는 곳.
enum Source<'a> {
    /// 한 번에 많이 얻어 두고 쓴다.
    System {
        machine: &'a dyn Machine,
        stock: Vec<u8>,
    },
    File(io::BufReader<Box<dyn Read + 'a>>, String),
}

impl Source<'_> {
    fn fill(&mut self, buffer: &mut [u8]) -> io::Result<()> {
        match self {
            Self::System { machine, stock } => {
                if stock.len() < buffer.len() {
                    stock.resize(STOCK, 0);
                    if !machine.random(stock) {
                        return Err(io::Error::other("cannot get random bytes"));
                    }
                }
                buffer.copy_from_slice(&stock[stock.len() - buffer.len()..]);
                stock.truncate(stock.len() - buffer.len());
                Ok(())
            }
            Self::File(file, name) => file.read_exact(buffer).map_err(|error| {
                io::Error::other(if error.kind() == io::ErrorKind::UnexpectedEof {
                    format!("'{name}': end of file")
                } else {
                    format!("'{name}': read error: {}", describe(&error))
                })
            }),
        }
    }
}

/// 입력에서 `wanted`줄을 고르게 뽑는다. 뽑은 줄만 들고 있는다. 차례는 아직 섞이지 않았다.
fn sample(
    reader: &mut dyn Read,
    wanted: usize,
    end: u8,
    choice: &mut Choice<'_>,
) -> io::Result<Input> {
    let mut lines = Lines::new();
    let mut kept: Vec<Vec<u8>> = Vec::new();
    let mut line = Vec::new();
    let mut seen = 0u64;
    while lines.next(reader, end, &mut line)? {
        if line.last() != Some(&end) {
            line.push(end);
        }
        if kept.len() < wanted {
            kept.push(std::mem::take(&mut line));
        } else if let Ok(place) = usize::try_from(choice.below(seen + 1)?)
            && let Some(place) = kept.get_mut(place)
        {
            std::mem::swap(place, &mut line);
        }
        seen += 1;
    }
    // GNU는 줄을 읽기 전에 그 줄의 자리를 뽑는다. 그래서 줄이 없다는 것을 알 때까지 한 번 더 뽑는다.
    if kept.len() == wanted {
        choice.below(seen + 1)?;
    }
    let ends = kept
        .iter()
        .scan(0, |total, line| {
            *total += line.len();
            Some(*total)
        })
        .collect();
    Ok(Input::Lines {
        bytes: kept.concat(),
        ends,
    })
}

/// `-i`의 값 `낮은수-높은수`.
fn range(given: &str) -> Result<Input, String> {
    let number = |text: &str| {
        let digits = text.trim_start_matches(|c: char| c.is_ascii_whitespace());
        let digits = digits.strip_prefix('+').unwrap_or(digits);
        let numeric = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
        match digits.parse::<u64>() {
            Ok(value) if numeric => Ok(value),
            _ if numeric => Err(format!("'{text}': Value too large for defined data type")),
            _ => Err(format!("'{text}'")),
        }
    };
    let both = given.split_once('-').map(|(low, high)| {
        let (low, high) = (number(low)?, number(high)?);
        // 낮은 수가 바로 위의 수면 빈 범위다.
        match (high.checked_sub(low), low.checked_sub(high)) {
            (Some(distance), _) => distance.checked_add(1),
            (_, Some(1)) => Some(0),
            _ => None,
        }
        .map(|count| Input::Range { low, count })
        .ok_or_else(|| format!("'{given}'"))
    });
    both.unwrap_or_else(|| number(given).and_then(|_| Err(format!("'{given}'"))))
        .map_err(|problem| format!("invalid input range: {problem}"))
}

struct Options {
    echo: bool,
    range: Option<Input>,
    /// 많아야 이만큼 적는다. 없으면 모두다.
    limit: Option<u64>,
    output: Option<String>,
    source: Option<String>,
}

fn options(given: &[(&'static str, Option<String>)]) -> Result<Options, String> {
    let mut options = Options {
        echo: false,
        range: None,
        limit: None,
        output: None,
        source: None,
    };
    for (key, value) in given {
        let value = value.as_deref().unwrap_or_default();
        match *key {
            "echo" => options.echo = true,
            "input-range" => {
                if options.range.is_some() {
                    return Err("multiple -i options specified".to_string());
                }
                options.range = Some(range(value)?);
            }
            "head-count" => {
                let digits = value.trim_start_matches(|c: char| c.is_ascii_whitespace());
                let digits = digits.strip_prefix('+').unwrap_or(digits);
                if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                    return Err(format!("invalid line count: '{value}'"));
                }
                // 셀 수 없이 크면 한도가 없는 것과 같다.
                if let Ok(count) = digits.parse::<u64>() {
                    options.limit = Some(options.limit.map_or(count, |limit| limit.min(count)));
                }
            }
            "output" => {
                if options.output.as_deref().is_some_and(|name| name != value) {
                    return Err("multiple output files specified".to_string());
                }
                options.output = Some(value.to_string());
            }
            "random-source" => {
                if options.source.as_deref().is_some_and(|name| name != value) {
                    return Err("multiple random sources specified".to_string());
                }
                options.source = Some(value.to_string());
            }
            _ => {}
        }
    }
    Ok(options)
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let options = match options(&parsed.options) {
        Ok(options) => options,
        Err(message) => {
            context.error(format_args!("{message}"));
            return Ok(FAILURE);
        }
    };
    let end = if parsed.has("zero-terminated") {
        b'\0'
    } else {
        b'\n'
    };
    let operands = &parsed.operands;
    if options.echo && options.range.is_some() {
        return Ok(context.usage_error(format_args!("cannot combine -e and -i options")));
    }
    let allowed = if options.range.is_some() { 0 } else { 1 };
    if !options.echo
        && let Some(extra) = operands.get(allowed)
    {
        return Ok(context.usage_error(format_args!("extra operand '{extra}'")));
    }
    let result = shuffle(context, options, operands, parsed.has("repeat"), end);
    match result {
        Ok(()) => Ok(ExitStatus::SUCCESS),
        Err(Stop::Output(error)) => Err(error),
        Err(Stop::Failed(message)) => {
            // 그만두라는 요청이 왔으면 말없이 끝낸다.
            context.check()?;
            context.error(format_args!("{message}"));
            Ok(FAILURE)
        }
    }
}

enum Stop {
    /// 표준 출력에 쓰다 난 오류.
    Output(io::Error),
    Failed(String),
}

fn shuffle(
    context: &mut ToolContext<'_>,
    options: Options,
    operands: &[String],
    repeat: bool,
    end: u8,
) -> Result<(), Stop> {
    let named = |name: &str, error: &io::Error| {
        Stop::Failed(format!("{}: {}", quoted(name), describe(error)))
    };
    let unread = |error: io::Error| Stop::Failed(format!("read error: {}", describe(&error)));
    let random = |error: io::Error| Stop::Failed(describe(&error));
    let (files, interrupted) = (context.files, context.interrupted);
    let nothing = options.limit == Some(0);

    // 읽을 것. 파일은 무작위 바이트의 파일보다 먼저 연다.
    let reads = !(nothing || options.echo || options.range.is_some());
    let name = operands.first().map_or("-", String::as_str);
    let mut file = None;
    let mut size = None;
    if reads {
        if context.is_standard_input(name) {
            size = (context.stdin_size)();
        } else {
            // 디렉터리도 열리기는 하고, 읽다가 실패한다.
            file = Some(text::open(context, name).map_err(|error| {
                if error.kind() == io::ErrorKind::IsADirectory {
                    unread(error)
                } else {
                    named(name, &error)
                }
            })?);
            let found = files.metadata(&context.resolve(name)).ok();
            size = found
                .filter(|found| found.kind == crate::domain::port::Kind::File)
                .map(|found| found.size);
        }
    }
    let source_path = options.source.as_deref().map(|name| context.resolve(name));
    let reader: &mut dyn Read = match &mut file {
        Some(file) => file,
        None => &mut *context.stdin,
    };
    let sampling =
        reads && !repeat && options.limit.is_some() && size.is_none_or(|size| size > WHOLE_LIMIT);
    let mut input = match options.range {
        _ if nothing => Input::split(Vec::new(), end),
        Some(range) => range,
        None if options.echo => {
            let mut bytes = Vec::new();
            let mut ends = Vec::with_capacity(operands.len());
            for operand in operands {
                bytes.extend_from_slice(operand.as_bytes());
                bytes.push(end);
                ends.push(bytes.len());
            }
            Input::Lines { bytes, ends }
        }
        None if sampling => Input::split(Vec::new(), end),
        None => {
            let mut bytes = Vec::with_capacity(size.unwrap_or(0) as usize + 1);
            reader.read_to_end(&mut bytes).map_err(unread)?;
            Input::split(bytes, end)
        }
    };

    // 뽑을 것이 없으면 무작위 바이트의 파일은 열지도 않는다.
    let needed = sampling || !nothing && (repeat || input.count() > 0);
    let mut source = match options.source.filter(|_| needed) {
        None => Source::System {
            machine: context.machine,
            stock: Vec::new(),
        },
        Some(name) => match files.open(source_path.as_deref().unwrap_or_default()) {
            Ok(file) => Source::File(io::BufReader::new(file), name),
            Err(error) if error.kind() == io::ErrorKind::IsADirectory => {
                return Err(Stop::Failed(format!(
                    "'{name}': read error: {}",
                    describe(&error)
                )));
            }
            Err(error) => return Err(named(&name, &error)),
        },
    };
    let fill = &mut |buffer: &mut [u8]| source.fill(buffer);
    let mut choice = Choice::new(fill);
    if sampling {
        let wanted = usize::try_from(options.limit.unwrap_or(u64::MAX)).unwrap_or(usize::MAX);
        // 읽다가 난 오류와 뽑다가 난 오류를 나눈다.
        let mut failed = None;
        let mut watched = Watched {
            inner: reader,
            failed: &mut failed,
        };
        let sampled = sample(&mut watched, wanted, end, &mut choice);
        input = match (sampled, failed) {
            (Ok(input), _) => input,
            (Err(error), Some(())) => return Err(unread(error)),
            (Err(error), None) => return Err(random(error)),
        };
    }
    let count = input.count();
    let written = options.limit.filter(|limit| repeat || *limit < count);
    let order = if repeat {
        Vec::new()
    } else {
        permutation(&mut choice, written.unwrap_or(count), count).map_err(random)?
    };

    let mut target = match &options.output {
        None => None,
        Some(name) => Some(io::BufWriter::with_capacity(
            64 * 1024,
            files
                .create(&context.resolve(name), Create::Truncate)
                .map_err(|error| named(name, &error))?,
        )),
    };
    if repeat && !nothing && count == 0 {
        return Err(Stop::Failed("no lines to repeat".to_string()));
    }
    let to_file = target.is_some();
    let out: &mut dyn Write = match &mut target {
        Some(file) => file,
        None => &mut *context.stdout,
    };
    let failed = |error: io::Error| {
        if to_file {
            Stop::Failed(format!("write error: {}", describe(&error)))
        } else {
            Stop::Output(error)
        }
    };
    if repeat {
        let mut left = written;
        while left != Some(0) {
            if interrupted() {
                return Err(failed(io::ErrorKind::BrokenPipe.into()));
            }
            let index = choice.below(count).map_err(random)?;
            input.write(out, index, end).map_err(failed)?;
            left = left.map(|left| left - 1);
        }
    } else {
        for index in order {
            input.write(out, index, end).map_err(failed)?;
        }
    }
    if to_file {
        out.flush().map_err(failed)?;
    }
    Ok(())
}

/// 읽다가 오류가 났는지를 적어 둔다.
struct Watched<'a> {
    inner: &'a mut dyn Read,
    failed: &'a mut Option<()>,
}

impl Read for Watched<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buffer).inspect_err(|error| {
            if error.kind() != io::ErrorKind::Interrupted {
                *self.failed = Some(());
            }
        })
    }
}
