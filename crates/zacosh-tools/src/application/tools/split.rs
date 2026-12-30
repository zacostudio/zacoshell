//! `split`: 입력을 여러 파일로 나눈다.

use std::io::{self, Read, Write};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use super::text::{self, Lines};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::port::Create;

pub(crate) const TOOL: Tool = Tool {
    name: "split",
    run,
    help: "\
Usage: split [OPTION]... [FILE [PREFIX]]
Output pieces of FILE to PREFIXaa, PREFIXab, ...;
default size is 1000 lines, and default PREFIX is 'x'.
With no FILE, or when FILE is -, read standard input.

  -a, --suffix-length=N   generate suffixes of length N (default 2)
      --additional-suffix=SUFFIX  append an additional SUFFIX to file names
  -b, --bytes=SIZE        put SIZE bytes per output file
  -C, --line-bytes=SIZE   put at most SIZE bytes of records per output file
  -d                      use numeric suffixes starting at 0, not alphabetic
      --numeric-suffixes[=FROM]  same as -d, but allow setting the start value
  -x                      use hex suffixes starting at 0, not alphabetic
      --hex-suffixes[=FROM]  same as -x, but allow setting the start value
  -e, --elide-empty-files  do not generate empty output files with '-n'
  -l, --lines=NUMBER      put NUMBER lines/records per output file
  -n, --number=CHUNKS     generate CHUNKS output files; see below
      --verbose           print a diagnostic just before each
                            output file is opened
      --help              display this help and exit
      --version           output version information and exit

The SIZE argument is an integer and optional unit (example: 10K is 10*1024).

CHUNKS may be:
  N       split into N files based on size of input
  l/N     split into N files without splitting lines/records
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("a", "suffix-length").value(),
    Spec::long("additional-suffix").value(),
    Spec::new("b", "bytes").value(),
    Spec::new("C", "line-bytes").value(),
    Spec::short("d"),
    Spec::long("numeric-suffixes").optional(),
    Spec::short("x"),
    Spec::long("hex-suffixes").optional(),
    Spec::new("e", "elide-empty-files"),
    Spec::new("l", "lines").value(),
    Spec::new("n", "number").value(),
    Spec::long("verbose"),
];

enum Method {
    Lines(u64),
    Bytes(u64),
    LineBytes(u64),
    Chunks(u64),
    LineChunks(u64),
}

/// 출력 파일의 이름을 차례로 만든다.
struct Names {
    prefix: String,
    additional: String,
    symbols: &'static [u8],
    /// `-a`로 정한 길이. 없으면 모자랄 때 저절로 늘어난다.
    fixed_length: Option<usize>,
    next: u64,
}

impl Names {
    fn suffix(&self, mut index: u64) -> Option<String> {
        let base = self.symbols.len() as u64;
        let encode = |mut value: u64, length: usize| -> String {
            let mut digits = vec![self.symbols[0]; length];
            for slot in digits.iter_mut().rev() {
                *slot = self.symbols[(value % base) as usize];
                value /= base;
            }
            String::from_utf8_lossy(&digits).into_owned()
        };
        if let Some(length) = self.fixed_length {
            let capacity = base.checked_pow(length as u32).unwrap_or(u64::MAX);
            return (index < capacity).then(|| encode(index, length));
        }
        // 마지막 기호로 시작하는 이름은 쓰지 않고, 그 자리에서 길이를 늘려 이어 간다:
        // `aa` … `yz`, `zaaa` … `zyzz`, `zzaaaa` …
        let mut lead = String::new();
        let mut length = 2usize;
        loop {
            let capacity = (base - 1) * base.pow(length as u32 - 1);
            if index < capacity {
                return Some(lead + &encode(index, length));
            }
            index -= capacity;
            lead.push(self.symbols[self.symbols.len() - 1] as char);
            length += 1;
            if length > 12 {
                return None;
            }
        }
    }

    fn next(&mut self) -> Option<String> {
        let suffix = self.suffix(self.next)?;
        self.next += 1;
        Some(format!("{}{suffix}{}", self.prefix, self.additional))
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    // `split -100 파일`은 `-l 100`이다.
    let mut arguments = arguments.to_vec();
    if let Some(first) = arguments.first()
        && let Some(digits) = first.strip_prefix('-')
        && !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_digit())
    {
        let digits = digits.to_string();
        arguments.splice(0..1, ["-l".to_string(), digits]);
    }
    let parsed = match context.parse(SPECS, &arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let mut method = Method::Lines(1000);
    let mut names = Names {
        prefix: parsed
            .operands
            .get(1)
            .cloned()
            .unwrap_or_else(|| "x".to_string()),
        additional: String::new(),
        symbols: b"abcdefghijklmnopqrstuvwxyz",
        fixed_length: None,
        next: 0,
    };
    for (key, value) in &parsed.options {
        let given = value.as_deref().unwrap_or_default();
        let mut invalid = |what: &str| {
            context.error(format_args!("invalid {what}: '{given}'"));
            FAILURE
        };
        match *key {
            "lines" => match given.parse::<u64>() {
                Ok(count) if count > 0 => method = Method::Lines(count),
                Ok(_) => {
                    context.error(format_args!(
                        "invalid number of lines: '{given}': Numerical result out of range"
                    ));
                    return Ok(FAILURE);
                }
                Err(_) => return Ok(invalid("number of lines")),
            },
            "bytes" | "line-bytes" => match text::size(given) {
                Some(size) if size > 0 && *key == "bytes" => method = Method::Bytes(size),
                Some(size) if size > 0 => method = Method::LineBytes(size),
                _ => return Ok(invalid("number of bytes")),
            },
            "number" => {
                let (lines, digits) = match given.strip_prefix("l/") {
                    Some(digits) => (true, digits),
                    None => (false, given),
                };
                match digits.parse::<u64>() {
                    Ok(count) if count > 0 && lines => method = Method::LineChunks(count),
                    Ok(count) if count > 0 => method = Method::Chunks(count),
                    _ => return Ok(invalid("number of chunks")),
                }
            }
            "suffix-length" => match given.parse::<usize>() {
                Ok(length) if length > 0 => names.fixed_length = Some(length),
                _ => return Ok(invalid("suffix length")),
            },
            "additional-suffix" => names.additional = given.to_string(),
            "d" | "numeric-suffixes" | "x" | "hex-suffixes" => {
                let hex = key.contains('x');
                names.symbols = if hex {
                    b"0123456789abcdef"
                } else {
                    b"0123456789"
                };
                if let Some(from) = value {
                    match u64::from_str_radix(from, if hex { 16 } else { 10 }) {
                        Ok(from) => names.next = from,
                        Err(_) => return Ok(invalid("start value")),
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(extra) = parsed.operands.get(2) {
        return Ok(context.usage_error(format_args!("extra operand '{extra}'")));
    }
    let input_name = parsed.operands.first().map_or("-", String::as_str);
    let mut input = if crate::domain::path::is_standard_input(input_name) {
        None
    } else {
        match text::open(context, input_name) {
            Ok(file) => Some(file),
            Err(error) => {
                context.error(format_args!(
                    "cannot open '{input_name}' for reading: {}",
                    describe(&error)
                ));
                return Ok(FAILURE);
            }
        }
    };
    // 크기로 나누는 방식은 전체 크기를 알아야 해서 통째로 읽는다.
    let whole: Option<Vec<u8>> = match method {
        Method::Chunks(_) | Method::LineChunks(_) => {
            let mut bytes = Vec::new();
            let read = match &mut input {
                Some(file) => file.read_to_end(&mut bytes),
                None => context.stdin.read_to_end(&mut bytes),
            };
            if let Err(error) = read {
                context.error(format_args!("{input_name}: {}", describe(&error)));
                return Ok(FAILURE);
            }
            Some(bytes)
        }
        _ => None,
    };
    let verbose = parsed.has("verbose");
    let elide = parsed.has("elide-empty-files");
    let mut created: Vec<String> = Vec::new();
    let mut failure: Option<String> = None;
    let result = {
        let stdin: &mut dyn Read = &mut *context.stdin;
        let files = context.files;
        let directory = context.directory.to_string();
        let mut current: Option<Box<dyn Write>> = None;
        let mut open = |current: &mut Option<Box<dyn Write>>| -> io::Result<()> {
            if let Some(mut file) = current.take() {
                file.flush()?;
            }
            let Some(name) = names.next() else {
                failure = Some("output file suffixes exhausted".to_string());
                return Err(io::Error::other("suffixes exhausted"));
            };
            let path = crate::domain::path::resolve(&directory, &name);
            match files.create(&path, Create::Truncate) {
                Ok(file) => {
                    // 줄마다 파일에 바로 쓰면 느리다. 모아서 쓴다.
                    *current = Some(Box::new(io::BufWriter::with_capacity(64 * 1024, file)));
                    created.push(name);
                    Ok(())
                }
                Err(error) => {
                    failure = Some(format!("{name}: {}", describe(&error)));
                    Err(error)
                }
            }
        };
        let reader: &mut dyn Read = match &mut input {
            Some(file) => file,
            None => stdin,
        };
        (|| -> io::Result<()> {
            match method {
                Method::Lines(count) => {
                    let mut lines = Lines::new();
                    let mut line = Vec::new();
                    let mut written = 0u64;
                    while lines.next(reader, b'\n', &mut line)? {
                        if written.is_multiple_of(count) {
                            open(&mut current)?;
                        }
                        written += 1;
                        if let Some(file) = &mut current {
                            file.write_all(&line)?;
                        }
                    }
                }
                Method::Bytes(size) => {
                    let mut buffer = vec![0u8; 64 * 1024];
                    let mut room = 0u64;
                    loop {
                        let count = reader.read(&mut buffer)?;
                        if count == 0 {
                            break;
                        }
                        let mut rest = &buffer[..count];
                        while !rest.is_empty() {
                            if room == 0 {
                                open(&mut current)?;
                                room = size;
                            }
                            let take = rest.len().min(usize::try_from(room).unwrap_or(usize::MAX));
                            if let Some(file) = &mut current {
                                file.write_all(&rest[..take])?;
                            }
                            room -= take as u64;
                            rest = &rest[take..];
                        }
                    }
                }
                Method::LineBytes(size) => {
                    let size = usize::try_from(size).unwrap_or(usize::MAX);
                    let mut lines = Lines::new();
                    let mut line = Vec::new();
                    let mut used = 0usize;
                    let mut opened = false;
                    while lines.next(reader, b'\n', &mut line)? {
                        let mut rest = &line[..];
                        // 한 파일에 들어가지 않는 긴 줄은 잘라 넣는다.
                        while !rest.is_empty() {
                            if !opened || used == size || (used > 0 && rest.len() > size - used) {
                                open(&mut current)?;
                                opened = true;
                                used = 0;
                            }
                            let take = rest.len().min(size - used);
                            if let Some(file) = &mut current {
                                file.write_all(&rest[..take])?;
                            }
                            used += take;
                            rest = &rest[take..];
                        }
                    }
                }
                Method::Chunks(count) | Method::LineChunks(count) => {
                    let bytes = whole.as_deref().unwrap_or_default();
                    let by_lines = matches!(method, Method::LineChunks(_));
                    let total = bytes.len() as u64;
                    let mut start = 0usize;
                    for index in 1..=count {
                        // 마지막 조각이 나머지를 모두 가진다.
                        let mut end = if index == count {
                            bytes.len()
                        } else {
                            (total / count * index) as usize
                        };
                        end = end.max(start);
                        if by_lines && index != count && end > start {
                            // 줄 가운데면 그 줄 끝까지 이 조각에 넣는다.
                            if bytes[end - 1] != b'\n' {
                                end = bytes[end..]
                                    .iter()
                                    .position(|byte| *byte == b'\n')
                                    .map_or(bytes.len(), |at| end + at + 1);
                            }
                        }
                        if end == start && elide {
                            continue;
                        }
                        open(&mut current)?;
                        if let Some(file) = &mut current {
                            file.write_all(&bytes[start..end])?;
                        }
                        start = end;
                    }
                }
            }
            match current.take() {
                Some(mut file) => file.flush(),
                None => Ok(()),
            }
        })()
    };
    if verbose {
        for name in &created {
            writeln!(context.stdout, "creating file '{name}'")?;
        }
    }
    match result {
        Ok(()) => Ok(ExitStatus::SUCCESS),
        Err(error) => {
            match failure {
                Some(message) => context.error(format_args!("{message}")),
                None => context.error(format_args!("{input_name}: {}", describe(&error))),
            }
            Ok(FAILURE)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(symbols: &'static [u8], fixed_length: Option<usize>) -> Names {
        Names {
            prefix: "x".to_string(),
            additional: String::new(),
            symbols,
            fixed_length,
            next: 0,
        }
    }

    #[test]
    fn suffixes_grow_when_no_length_is_fixed() {
        let names = names(b"abcdefghijklmnopqrstuvwxyz", None);
        assert_eq!(names.suffix(0).unwrap(), "aa");
        assert_eq!(names.suffix(25).unwrap(), "az");
        assert_eq!(names.suffix(26).unwrap(), "ba");
        assert_eq!(names.suffix(649).unwrap(), "yz");
        assert_eq!(names.suffix(650).unwrap(), "zaaa");
        assert_eq!(names.suffix(651).unwrap(), "zaab");
    }

    #[test]
    fn fixed_lengths_run_out() {
        let names = names(b"0123456789", Some(1));
        assert_eq!(names.suffix(9).unwrap(), "9");
        assert!(names.suffix(10).is_none());
    }
}
