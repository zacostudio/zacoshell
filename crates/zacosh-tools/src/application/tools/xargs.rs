//! `xargs`: 표준 입력에서 읽은 것을 인자로 붙여 명령을 실행한다.

use std::io::{self, Read};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use crate::application::{FAILURE, Tool, ToolContext};

pub(crate) const TOOL: Tool = Tool {
    name: "xargs",
    run,
    help: "\
Usage: xargs [OPTION]... COMMAND [INITIAL-ARGS]...
Run COMMAND with arguments INITIAL-ARGS and more arguments read from input.

Mandatory and optional arguments to long options are also
mandatory or optional for the corresponding short option.
  -0, --null                   items are separated by a null, not whitespace;
                                 disables quote and backslash processing and
                                 logical EOF processing
  -a, --arg-file=FILE          read arguments from FILE, not standard input
  -d, --delimiter=CHARACTER    items in input stream are separated by CHARACTER,
                                 not by whitespace; disables quote and backslash
                                 processing and logical EOF processing
  -E END                       set logical EOF string; if END occurs as a line
                                 of input, the rest of the input is ignored
                                 (ignored if -0 or -d was specified)
  -e, --eof[=END]              equivalent to -E END if END is specified;
                                 otherwise, there is no end-of-file string
  -I R                         same as --replace=R
  -i, --replace[=R]            replace R in INITIAL-ARGS with names read
                                 from standard input, split at newlines;
                                 if R is unspecified, assume {}
  -L, --max-lines=MAX-LINES    use at most MAX-LINES non-blank input lines per
                                 command line
  -l[MAX-LINES]                similar to -L but defaults to at most one non-
                                 blank input line if MAX-LINES is not specified
  -n, --max-args=MAX-ARGS      use at most MAX-ARGS arguments per command line
  -o, --open-tty               (ignored)
  -P, --max-procs=MAX-PROCS    (commands run one at a time)
  -p, --interactive            prompt before running commands
  -r, --no-run-if-empty        if there are no arguments, then do not run COMMAND;
                                 if this option is not given, COMMAND will be
                                 run at least once
  -s, --max-chars=MAX-CHARS    limit length of command line to MAX-CHARS
  -t, --verbose                print commands before executing them
  -x, --exit                   exit if the size (see -s) is exceeded
      --help                   display this help and exit
      --version                output version information and exit
",
    usage_status: 1,
};

/// 한 번에 실행하는 명령줄의 길이 한도. Windows의 명령줄은 32767자를 넘지 못한다.
const COMMAND_LIMIT: usize = 30_000;

#[derive(Default)]
struct Options {
    delimiter: Option<u8>,
    file: Option<String>,
    eof: Option<String>,
    replace: Option<String>,
    max_lines: Option<usize>,
    max_args: Option<usize>,
    max_chars: Option<usize>,
    interactive: bool,
    no_run_if_empty: bool,
    verbose: bool,
    exit_on_size: bool,
}

/// 옵션 하나가 받는 값.
enum Takes {
    Nothing,
    Required,
    /// 짧은 꼴에서는 붙여 쓴 것만, 긴 꼴에서는 `=값`만 값으로 본다.
    Optional,
}

const OPTIONS: &[(char, &str, Takes)] = &[
    ('0', "null", Takes::Nothing),
    ('a', "arg-file", Takes::Required),
    ('d', "delimiter", Takes::Required),
    ('E', "", Takes::Required),
    ('e', "eof", Takes::Optional),
    ('I', "", Takes::Required),
    ('i', "replace", Takes::Optional),
    ('L', "max-lines", Takes::Required),
    ('l', "", Takes::Optional),
    ('n', "max-args", Takes::Required),
    ('o', "open-tty", Takes::Nothing),
    ('P', "max-procs", Takes::Required),
    ('p', "interactive", Takes::Nothing),
    ('r', "no-run-if-empty", Takes::Nothing),
    ('s', "max-chars", Takes::Required),
    ('t', "verbose", Takes::Nothing),
    ('x', "exit", Takes::Nothing),
    ('\0', "show-limits", Takes::Nothing),
    ('\0', "process-slot-var", Takes::Required),
    ('\0', "help", Takes::Nothing),
    ('\0', "version", Takes::Nothing),
];

/// `-d`의 값을 구분 바이트로 읽는다.
fn delimiter(text: &str) -> Option<u8> {
    let bytes = text.as_bytes();
    match bytes {
        [byte] => Some(*byte),
        [b'\\', rest @ ..] => match rest {
            [b'a'] => Some(7),
            [b'b'] => Some(8),
            [b'f'] => Some(12),
            [b'n'] => Some(b'\n'),
            [b'r'] => Some(b'\r'),
            [b't'] => Some(b'\t'),
            [b'v'] => Some(11),
            [b'\\'] => Some(b'\\'),
            [b'x', digits @ ..] if !digits.is_empty() && digits.len() <= 2 => {
                u8::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
            }
            digits if !digits.is_empty() && digits.len() <= 3 => {
                u8::from_str_radix(std::str::from_utf8(digits).ok()?, 8).ok()
            }
            _ => None,
        },
        _ => None,
    }
}

/// 입력을 한 바이트씩 내주는 버퍼.
struct Input<'a> {
    file: Option<Box<dyn Read + 'a>>,
    buffer: Vec<u8>,
    at: usize,
    filled: usize,
    ended: bool,
    /// 항목 바로 뒤에서 끝난 줄의 수 (`-L`).
    lines: usize,
}

impl Input<'_> {
    fn byte(&mut self, stdin: &mut dyn Read) -> io::Result<Option<u8>> {
        if self.at == self.filled {
            if self.ended {
                return Ok(None);
            }
            let source: &mut dyn Read = match &mut self.file {
                Some(file) => file.as_mut(),
                None => stdin,
            };
            self.filled = loop {
                match source.read(&mut self.buffer) {
                    Ok(count) => break count,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) => return Err(error),
                }
            };
            self.at = 0;
            if self.filled == 0 {
                self.ended = true;
                return Ok(None);
            }
        }
        self.at += 1;
        Ok(Some(self.buffer[self.at - 1]))
    }

    /// 구분 바이트로 나뉜 다음 항목.
    fn delimited(&mut self, stdin: &mut dyn Read, delimiter: u8) -> io::Result<Option<Vec<u8>>> {
        let mut item = Vec::new();
        loop {
            match self.byte(stdin)? {
                Some(byte) if byte == delimiter => return Ok(Some(item)),
                Some(byte) => item.push(byte),
                None if item.is_empty() => return Ok(None),
                None => return Ok(Some(item)),
            }
        }
    }

    /// 공백으로 나뉜 다음 항목. 따옴표와 역슬래시를 푼다. `whole_lines`면 줄 하나가 항목 하나다.
    fn quoted(
        &mut self,
        stdin: &mut dyn Read,
        whole_lines: bool,
    ) -> io::Result<Result<Option<Vec<u8>>, &'static str>> {
        let mut item = Vec::new();
        let mut started = false;
        loop {
            let Some(byte) = self.byte(stdin)? else {
                if started {
                    self.lines += 1;
                    return Ok(Ok(Some(item)));
                }
                return Ok(Ok(None));
            };
            match byte {
                b'\n' => {
                    if started {
                        self.lines += 1;
                        return Ok(Ok(Some(item)));
                    }
                }
                b' ' | b'\t' if !whole_lines => {
                    if started {
                        return Ok(Ok(Some(item)));
                    }
                }
                b' ' | b'\t' if !started => {}
                b'\'' | b'"' => {
                    started = true;
                    loop {
                        match self.byte(stdin)? {
                            Some(inner) if inner == byte => break,
                            Some(b'\n') | None => {
                                return Ok(Err(if byte == b'\'' { "single" } else { "double" }));
                            }
                            Some(inner) => item.push(inner),
                        }
                    }
                }
                b'\\' => {
                    started = true;
                    if let Some(next) = self.byte(stdin)? {
                        item.push(next);
                    }
                }
                other => {
                    started = true;
                    item.push(other);
                }
            }
        }
    }
}

struct Runner {
    command: Vec<String>,
    options: Options,
    status: ExitStatus,
}

impl Runner {
    /// 명령을 한 번 실행한다. 더 실행하면 안 될 때는 `Err(종료 상태)`다.
    fn run(
        &mut self,
        context: &mut ToolContext<'_>,
        arguments: &[String],
    ) -> io::Result<Result<(), ExitStatus>> {
        context.check()?;
        if self.options.verbose || self.options.interactive {
            context.stdout.flush()?;
            let line = arguments.join(" ");
            if self.options.interactive {
                write!(context.stderr, "{line}?...")?;
                context.stderr.flush()?;
                // 답은 터미널에서 읽는다. 터미널이 없으면 실행하지 않는다.
                let mut answer = [0u8; 1];
                let yes = context
                    .files
                    .open("/dev/tty")
                    .and_then(|mut tty| tty.read(&mut answer))
                    .is_ok_and(|count| count == 1 && matches!(answer[0], b'y' | b'Y'));
                if !yes {
                    return Ok(Ok(()));
                }
            } else {
                writeln!(context.stderr, "{line}")?;
            }
        }
        let environment = context.environment;
        let directory = context.directory;
        let name = &arguments[0];
        match context.run_command(arguments, environment, directory, true)? {
            None => {
                context.error(format_args!(
                    "failed to run command '{name}': No such file or directory"
                ));
                Ok(Err(ExitStatus::new(127)))
            }
            Some(status) if status.code() == 255 => {
                context.error(format_args!("{name}: exited with status 255; aborting"));
                Ok(Err(ExitStatus::new(124)))
            }
            // 출력이 닫혀 명령이 끝났으면 (SIGPIPE) 더 돌리지 않는다. 아니면 `yes | xargs echo | head`가 끝나지 않는다.
            Some(status) if status.code() == 141 => {
                context.error(format_args!("{name}: terminated by signal 13"));
                Ok(Err(ExitStatus::new(125)))
            }
            Some(status) => {
                if status != ExitStatus::SUCCESS {
                    self.status = ExitStatus::new(123);
                }
                Ok(Ok(()))
            }
        }
    }
}

/// 함께 쓸 수 없는 옵션을 썼다고 알린다. 나중 것이 이긴다.
fn exclusive(context: &mut ToolContext<'_>, earlier: &str, later: &str) {
    context.error(format_args!(
        "warning: options {earlier} and {later} are mutually exclusive, ignoring previous {earlier} value"
    ));
}

fn size_of(words: &[String]) -> usize {
    words.iter().map(|word| word.len() + 1).sum()
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let mut options = Options::default();
    let mut at = 0;
    macro_rules! fail {
        ($($message:tt)*) => {{
            context.error(format_args!($($message)*));
            return Ok(FAILURE);
        }};
    }
    while let Some(argument) = arguments.get(at) {
        if argument == "--" {
            at += 1;
            break;
        }
        if !argument.starts_with('-') || argument == "-" {
            break;
        }
        at += 1;
        // (옵션 글자, 긴 이름, 값)들로 푼다.
        let mut found: Vec<(char, &str, Option<String>)> = Vec::new();
        if let Some(long) = argument.strip_prefix("--") {
            let (name, value) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value.to_string())),
                None => (long, None),
            };
            let matches: Vec<_> = OPTIONS
                .iter()
                .filter(|(_, long, _)| !long.is_empty() && long.starts_with(name))
                .collect();
            let option = match matches.as_slice() {
                [one] => *one,
                many => match many.iter().find(|(_, long, _)| *long == name) {
                    Some(exact) => *exact,
                    None if many.is_empty() => {
                        return Ok(
                            context.usage_error(format_args!("unrecognized option '--{name}'"))
                        );
                    }
                    None => {
                        return Ok(
                            context.usage_error(format_args!("option '--{name}' is ambiguous"))
                        );
                    }
                },
            };
            let value = match option.2 {
                Takes::Nothing if value.is_some() => {
                    return Ok(context.usage_error(format_args!(
                        "option '--{}' doesn't allow an argument",
                        option.1
                    )));
                }
                Takes::Required if value.is_none() => {
                    let Some(next) = arguments.get(at) else {
                        return Ok(context.usage_error(format_args!(
                            "option '--{}' requires an argument",
                            option.1
                        )));
                    };
                    at += 1;
                    Some(next.clone())
                }
                _ => value,
            };
            found.push((option.0, option.1, value));
        } else {
            let letters: Vec<char> = argument[1..].chars().collect();
            let mut index = 0;
            while index < letters.len() {
                let letter = letters[index];
                index += 1;
                let Some(option) = OPTIONS
                    .iter()
                    .find(|(short, _, _)| *short == letter && letter != '\0')
                else {
                    return Ok(context.usage_error(format_args!("invalid option -- '{letter}'")));
                };
                let rest: String = letters[index..].iter().collect();
                let value = match option.2 {
                    Takes::Nothing => None,
                    Takes::Optional => {
                        index = letters.len();
                        (!rest.is_empty()).then_some(rest)
                    }
                    Takes::Required => {
                        index = letters.len();
                        if rest.is_empty() {
                            let Some(next) = arguments.get(at) else {
                                return Ok(context.usage_error(format_args!(
                                    "option requires an argument -- '{letter}'"
                                )));
                            };
                            at += 1;
                            Some(next.clone())
                        } else {
                            Some(rest)
                        }
                    }
                };
                found.push((letter, option.1, value));
            }
        }
        for (letter, long, value) in found {
            let mut number = |least: usize| -> Result<usize, ExitStatus> {
                let text = value.clone().unwrap_or_default();
                let shown = if letter == '\0' {
                    long.to_string()
                } else {
                    letter.to_string()
                };
                match text.parse::<i64>() {
                    Ok(number) if number >= least as i64 => Ok(number as usize),
                    Ok(_) => Err(context.usage_error(format_args!(
                        "value {text} for -{shown} option should be >= {least}"
                    ))),
                    Err(_) => Err(context.usage_error(format_args!(
                        "invalid number \"{text}\" for -{shown} option"
                    ))),
                }
            };
            let key = if letter == '\0' { long } else { "" };
            match (letter, key) {
                ('0', _) => options.delimiter = Some(0),
                ('a', _) => options.file = value,
                ('d', _) => {
                    let text = value.unwrap_or_default();
                    match delimiter(&text) {
                        Some(byte) => options.delimiter = Some(byte),
                        None => fail!(
                            "Invalid input delimiter specification {text}: the delimiter must be either a single character or an escape sequence starting with \\."
                        ),
                    }
                }
                ('E', _) | ('e', _) => options.eof = value.filter(|text| !text.is_empty()),
                ('I', _) | ('i', _) => {
                    let replace = value.unwrap_or_else(|| "{}".to_string());
                    if options.max_args.take().is_some() {
                        exclusive(context, "--max-args", "--replace/-I/-i");
                    }
                    if options.max_lines.take().is_some() {
                        exclusive(context, "--max-lines", "--replace/-I/-i");
                    }
                    options.replace = Some(replace);
                }
                ('L', _) | ('l', _) => {
                    let lines = if value.is_some() {
                        match number(1) {
                            Ok(lines) => lines,
                            Err(status) => return Ok(status),
                        }
                    } else {
                        1
                    };
                    let name = if letter == 'L' {
                        "-L"
                    } else {
                        "--max-lines/-l"
                    };
                    if options.max_args.take().is_some() {
                        exclusive(context, "--max-args", name);
                    }
                    if options.replace.take().is_some() {
                        exclusive(context, "--replace", name);
                    }
                    options.max_lines = Some(lines);
                }
                ('n', _) => {
                    let count = match number(1) {
                        Ok(count) => count,
                        Err(status) => return Ok(status),
                    };
                    if options.max_lines.take().is_some() {
                        exclusive(context, "--max-lines", "--max-args/-n");
                    }
                    // `-I`와 함께 쓴 `-n 1`은 `-I`를 끄지 않는다.
                    if options.replace.is_some() && count == 1 {
                        continue;
                    }
                    if options.replace.take().is_some() {
                        exclusive(context, "--replace", "--max-args/-n");
                    }
                    options.max_args = Some(count);
                }
                ('s', _) => match number(1) {
                    Ok(size) => options.max_chars = Some(size.min(COMMAND_LIMIT)),
                    Err(status) => return Ok(status),
                },
                ('P', _) => {
                    if let Err(status) = number(0) {
                        return Ok(status);
                    }
                }
                ('p', _) => options.interactive = true,
                ('r', _) => options.no_run_if_empty = true,
                ('t', _) => options.verbose = true,
                ('x', _) => options.exit_on_size = true,
                (_, "help") => {
                    context.stdout.write_all(TOOL.help.as_bytes())?;
                    return Ok(ExitStatus::SUCCESS);
                }
                (_, "version") => {
                    writeln!(
                        context.stdout,
                        "xargs (zacosh) {}",
                        env!("CARGO_PKG_VERSION")
                    )?;
                    return Ok(ExitStatus::SUCCESS);
                }
                _ => {}
            }
        }
    }
    let mut command: Vec<String> = arguments[at.min(arguments.len())..].to_vec();
    if command.is_empty() {
        command.push("echo".to_string());
    }
    let file = match &options.file {
        Some(name) => match context.files.open(&context.resolve(name)) {
            Ok(file) => Some(file),
            Err(error) => fail!("Cannot open input file '{name}': {}", describe(&error)),
        },
        None => None,
    };
    let mut input = Input {
        file,
        buffer: vec![0u8; 16 * 1024],
        at: 0,
        filled: 0,
        ended: false,
        lines: 0,
    };
    let limit = options.max_chars.unwrap_or(COMMAND_LIMIT);
    let base = size_of(&command);
    let whole_lines = options.replace.is_some();
    let mut runner = Runner {
        command,
        options,
        status: ExitStatus::SUCCESS,
    };
    let mut batch: Vec<String> = Vec::new();
    let mut batch_size = 0;
    let mut batch_lines = 0;
    let mut ran = false;
    let mut broken = false;
    loop {
        let item = match runner.options.delimiter {
            Some(byte) => input.delimited(context.stdin, byte)?,
            None => match input.quoted(context.stdin, whole_lines)? {
                Ok(item) => item,
                Err(kind) => {
                    // 여기까지 읽은 것으로는 명령을 실행하고, 실패로 끝낸다.
                    context.stdout.flush()?;
                    context.error(format_args!(
                        "unmatched {kind} quote; by default quotes are special to xargs unless you use the -0 option"
                    ));
                    broken = true;
                    None
                }
            },
        };
        let Some(item) = item else {
            break;
        };
        let item = String::from_utf8_lossy(&item).into_owned();
        if runner.options.delimiter.is_none()
            && runner.options.eof.as_deref() == Some(item.as_str())
        {
            break;
        }
        if let Some(replace) = &runner.options.replace {
            let arguments: Vec<String> = runner
                .command
                .iter()
                .map(|word| word.replace(replace.as_str(), &item))
                .collect();
            if size_of(&arguments) > limit {
                fail!("argument list too long");
            }
            ran = true;
            if let Err(status) = runner.run(context, &arguments)? {
                return Ok(status);
            }
            continue;
        }
        let size = item.len() + 1;
        if base + size > limit {
            fail!("argument line too long");
        }
        if !batch.is_empty() && base + batch_size + size > limit {
            if runner.options.exit_on_size
                && (runner.options.max_args.is_some() || runner.options.max_lines.is_some())
            {
                fail!("argument list too long");
            }
            let mut arguments = runner.command.clone();
            arguments.append(&mut batch);
            batch_size = 0;
            batch_lines = input.lines;
            ran = true;
            if let Err(status) = runner.run(context, &arguments)? {
                return Ok(status);
            }
        }
        batch.push(item);
        batch_size += size;
        let full = runner.options.max_args == Some(batch.len())
            || runner
                .options
                .max_lines
                .is_some_and(|lines| input.lines - batch_lines >= lines);
        if full {
            let mut arguments = runner.command.clone();
            arguments.append(&mut batch);
            batch_size = 0;
            batch_lines = input.lines;
            ran = true;
            if let Err(status) = runner.run(context, &arguments)? {
                return Ok(status);
            }
        }
    }
    if !batch.is_empty() || (!ran && !broken && !runner.options.no_run_if_empty && !whole_lines) {
        let mut arguments = runner.command.clone();
        arguments.append(&mut batch);
        if let Err(status) = runner.run(context, &arguments)? {
            return Ok(status);
        }
    }
    Ok(if broken { FAILURE } else { runner.status })
}
