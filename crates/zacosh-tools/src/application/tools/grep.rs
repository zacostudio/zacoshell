//! `grep`: 정규식과 일치하는 줄을 찾는다.

use std::collections::VecDeque;
use std::io::{self, Read, Write};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::pattern::Pattern;
use zacosh_kernel::domain::regex::{Regex, Syntax};

use super::text;
use crate::application::{Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::path::{base_name, join};
use crate::domain::port::SAME_FILE;

pub(crate) const TOOL: Tool = Tool {
    name: "grep",
    run,
    help: "\
Usage: grep [OPTION]... PATTERNS [FILE]...
Search for PATTERNS in each FILE.
Example: grep -i 'hello world' menu.h main.c
PATTERNS can contain multiple patterns separated by newlines.

Pattern selection and interpretation:
  -E, --extended-regexp     PATTERNS are extended regular expressions
  -F, --fixed-strings       PATTERNS are strings
  -G, --basic-regexp        PATTERNS are basic regular expressions
  -e, --regexp=PATTERNS     use PATTERNS for matching
  -f, --file=FILE           take PATTERNS from FILE
  -i, --ignore-case         ignore case distinctions in patterns and data
      --no-ignore-case      do not ignore case distinctions (default)
  -w, --word-regexp         match only whole words
  -x, --line-regexp         match only whole lines
  -z, --null-data           a data line ends in 0 byte, not newline

Miscellaneous:
  -s, --no-messages         suppress error messages
  -v, --invert-match        select non-matching lines
      --help                display this help text and exit
      --version             display version information and exit

Output control:
  -m, --max-count=NUM       stop after NUM selected lines
  -b, --byte-offset         print the byte offset with output lines
  -n, --line-number         print line number with output lines
      --line-buffered       flush output on every line
  -H, --with-filename       print file name with output lines
  -h, --no-filename         suppress the file name prefix on output
      --label=LABEL         use LABEL as the standard input file name prefix
  -o, --only-matching       show only nonempty parts of lines that match
  -q, --quiet, --silent     suppress all normal output
      --binary-files=TYPE   assume that binary files are TYPE;
                            TYPE is 'binary', 'text', or 'without-match'
  -a, --text                equivalent to --binary-files=text
  -I                        equivalent to --binary-files=without-match
  -d, --directories=ACTION  how to handle directories;
                            ACTION is 'read', 'recurse', or 'skip'
  -r, --recursive           like --directories=recurse
  -R, --dereference-recursive  likewise, but follow all symlinks
      --include=GLOB        search only files that match GLOB (a file pattern)
      --exclude=GLOB        skip files that match GLOB
      --exclude-dir=GLOB    skip directories that match GLOB
  -L, --files-without-match  print only names of FILEs with no selected lines
  -l, --files-with-matches  print only names of FILEs with selected lines
  -c, --count               print only a count of selected lines per FILE
  -Z, --null                print 0 byte after FILE name

Context control:
  -B, --before-context=NUM  print NUM lines of leading context
  -A, --after-context=NUM   print NUM lines of trailing context
  -C, --context=NUM         print NUM lines of output context
  -NUM                      same as --context=NUM
      --color[=WHEN],
      --colour[=WHEN]       use markers to highlight the matching strings;
                            WHEN is 'always', 'never', or 'auto'
  -U, --binary              do not strip CR characters at EOL (MSDOS/Windows)

When FILE is '-', read standard input.  With no FILE, read '.' if
recursive, '-' otherwise.  With fewer than two FILEs, assume -h.
Exit status is 0 if any line is selected, 1 otherwise;
if any error occurs and -q is not given, the exit status is 2.
",
    usage_status: 2,
};

const SPECS: &[Spec] = &[
    Spec::new("E", "extended-regexp"),
    Spec::new("F", "fixed-strings"),
    Spec::new("G", "basic-regexp"),
    Spec::new("P", "perl-regexp"),
    Spec::new("e", "regexp").value(),
    Spec::new("f", "file").value(),
    Spec::new("i", "ignore-case"),
    Spec::short("y"),
    Spec::long("no-ignore-case"),
    Spec::new("w", "word-regexp"),
    Spec::new("x", "line-regexp"),
    Spec::new("z", "null-data"),
    Spec::new("s", "no-messages"),
    Spec::new("v", "invert-match"),
    Spec::new("m", "max-count").value(),
    Spec::new("b", "byte-offset"),
    Spec::new("n", "line-number"),
    Spec::long("line-buffered"),
    Spec::new("H", "with-filename"),
    Spec::new("h", "no-filename"),
    Spec::long("label").value(),
    Spec::new("o", "only-matching"),
    Spec::new("q", "quiet"),
    Spec::long("silent"),
    Spec::long("binary-files").value(),
    Spec::new("a", "text"),
    Spec::short("I"),
    Spec::new("d", "directories").value(),
    Spec::new("D", "devices").value(),
    Spec::new("r", "recursive"),
    Spec::new("R", "dereference-recursive"),
    Spec::long("include").value(),
    Spec::long("exclude").value(),
    Spec::long("exclude-dir").value(),
    Spec::new("L", "files-without-match"),
    Spec::new("l", "files-with-matches"),
    Spec::new("c", "count"),
    Spec::new("Z", "null"),
    Spec::new("B", "before-context").value(),
    Spec::new("A", "after-context").value(),
    Spec::new("C", "context").value(),
    Spec::long("color").optional(),
    Spec::long("colour").optional(),
    Spec::new("U", "binary"),
];

const TROUBLE: ExitStatus = ExitStatus::new(2);
const NO_MATCH: ExitStatus = ExitStatus::new(1);

/// 처음에 이만큼 읽어 NUL이 있으면 이진 파일로 본다.
const FIRST_READ: usize = 32 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Binary {
    /// 일치하면 그렇다고만 알린다.
    Message,
    Text,
    WithoutMatch,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Listing {
    Lines,
    Count,
    /// 일치한 줄이 있는 파일의 이름만.
    FilesWith,
    /// 일치한 줄이 없는 파일의 이름만.
    FilesWithout,
}

/// 색을 넣는 SGR 값들 (`GREP_COLORS`).
struct Colors {
    selected_match: String,
    context_match: String,
    file_name: String,
    line_number: String,
    byte_offset: String,
    separator: String,
    /// 색 뒤에 줄 끝까지 지우는 코드를 붙인다.
    erase: bool,
}

impl Colors {
    fn new(setting: Option<&str>) -> Self {
        let mut colors = Self {
            selected_match: "01;31".to_string(),
            context_match: "01;31".to_string(),
            file_name: "35".to_string(),
            line_number: "32".to_string(),
            byte_offset: "32".to_string(),
            separator: "36".to_string(),
            erase: true,
        };
        for item in setting.unwrap_or_default().split(':') {
            match item.split_once('=') {
                Some(("mt", value)) => {
                    colors.selected_match = value.to_string();
                    colors.context_match = value.to_string();
                }
                Some(("ms", value)) => colors.selected_match = value.to_string(),
                Some(("mc", value)) => colors.context_match = value.to_string(),
                Some(("fn", value)) => colors.file_name = value.to_string(),
                Some(("ln", value)) => colors.line_number = value.to_string(),
                Some(("bn", value)) => colors.byte_offset = value.to_string(),
                Some(("se", value)) => colors.separator = value.to_string(),
                None if item == "ne" => colors.erase = false,
                _ => {}
            }
        }
        colors
    }

    fn paint(&self, out: &mut Vec<u8>, color: &str, text: &[u8]) {
        if color.is_empty() {
            out.extend_from_slice(text);
            return;
        }
        let erase = if self.erase { "\x1b[K" } else { "" };
        out.extend_from_slice(format!("\x1b[{color}m{erase}").as_bytes());
        out.extend_from_slice(text);
        out.extend_from_slice(format!("\x1b[m{erase}").as_bytes());
    }
}

struct Settings {
    regex: Regex,
    invert: bool,
    listing: Listing,
    quiet: bool,
    only_matching: bool,
    line_numbers: bool,
    byte_offsets: bool,
    with_names: bool,
    null_after_name: bool,
    max: Option<u64>,
    before: usize,
    after: usize,
    binary: Binary,
    terminator: u8,
    colors: Option<Colors>,
    quiet_errors: bool,
}

/// 줄 단위로 읽는 입력.
struct Source<'r> {
    reader: &'r mut dyn Read,
    buffer: Vec<u8>,
    /// 아직 돌려주지 않은 부분의 시작.
    start: usize,
    ended: bool,
}

impl Source<'_> {
    /// 한 번 더 읽어 버퍼 뒤에 붙인다. 읽은 바이트 수를 돌려준다.
    fn fill(&mut self, at_least: usize) -> io::Result<usize> {
        if self.start > 0 {
            self.buffer.drain(..self.start);
            self.start = 0;
        }
        let old = self.buffer.len();
        self.buffer.resize(old + at_least, 0);
        let read = loop {
            match self.reader.read(&mut self.buffer[old..]) {
                Ok(read) => break read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => {
                    self.buffer.truncate(old);
                    return Err(error);
                }
            }
        };
        self.buffer.truncate(old + read);
        self.ended = read == 0;
        Ok(read)
    }

    /// 다음 줄의 구간(끝 표시 포함)을 돌려준다. 다음에 부를 때까지 `buffer`에서 볼 수 있다.
    fn next(&mut self, terminator: u8) -> io::Result<Option<(usize, usize)>> {
        let mut searched = self.start;
        loop {
            if let Some(found) = self.buffer[searched..]
                .iter()
                .position(|byte| *byte == terminator)
            {
                let line = (self.start, searched + found + 1);
                self.start = line.1;
                return Ok(Some(line));
            }
            if self.ended {
                if self.start == self.buffer.len() {
                    return Ok(None);
                }
                // 끝 표시 없이 끝난 마지막 줄.
                let line = (self.start, self.buffer.len());
                self.start = line.1;
                return Ok(Some(line));
            }
            searched = self.buffer.len() - self.start;
            self.fill(FIRST_READ.max(self.buffer.len() - self.start))?;
        }
    }
}

/// 앞쪽 문맥으로 쓰일 수 있어 들고 있는 줄.
struct Held {
    number: u64,
    offset: u64,
    body: Vec<u8>,
}

/// 여러 파일에 걸쳐 이어지는 출력 상태.
#[derive(Default)]
struct Progress {
    /// 줄을 하나라도 골랐다.
    selected: bool,
    /// 문맥 묶음 사이에 `--`를 넣어야 하는지 알기 위해, 무언가 출력한 적이 있는지 기억한다.
    printed: bool,
    trouble: bool,
    /// `-q`에서 일치를 찾아 더 볼 것이 없다.
    done: bool,
}

struct Printer<'s> {
    settings: &'s Settings,
    name: &'s str,
    /// 이 파일에서 마지막으로 출력한 줄의 번호.
    last: Option<u64>,
    out: Vec<u8>,
}

impl Printer<'_> {
    fn separator(&mut self, selected: bool) {
        let mark: &[u8] = if selected { b":" } else { b"-" };
        match &self.settings.colors {
            Some(colors) => colors.paint(&mut self.out, &colors.separator, mark),
            None => self.out.extend_from_slice(mark),
        }
    }

    fn prefix(&mut self, number: u64, offset: u64, selected: bool) {
        let settings = self.settings;
        if settings.with_names {
            match &settings.colors {
                Some(colors) => {
                    colors.paint(&mut self.out, &colors.file_name, self.name.as_bytes())
                }
                None => self.out.extend_from_slice(self.name.as_bytes()),
            }
            if settings.null_after_name {
                self.out.push(0);
            } else {
                self.separator(selected);
            }
        }
        if settings.line_numbers {
            let text = number.to_string();
            match &settings.colors {
                Some(colors) => colors.paint(&mut self.out, &colors.line_number, text.as_bytes()),
                None => self.out.extend_from_slice(text.as_bytes()),
            }
            self.separator(selected);
        }
        if settings.byte_offsets {
            let text = offset.to_string();
            match &settings.colors {
                Some(colors) => colors.paint(&mut self.out, &colors.byte_offset, text.as_bytes()),
                None => self.out.extend_from_slice(text.as_bytes()),
            }
            self.separator(selected);
        }
    }

    /// 문맥 묶음이 앞의 출력과 이어지지 않으면 `--`를 넣는다.
    fn group(&mut self, number: u64, progress: &Progress) {
        let settings = self.settings;
        let context = settings.before > 0 || settings.after > 0;
        let adjacent = self.last.is_some_and(|last| last + 1 >= number);
        if context && progress.printed && !adjacent {
            match &settings.colors {
                Some(colors) => colors.paint(&mut self.out, &colors.separator, b"--"),
                None => self.out.extend_from_slice(b"--"),
            }
            self.out.push(b'\n');
        }
    }

    /// 줄 하나를 쓴다. `selected`가 거짓이면 문맥 줄이다.
    fn line(
        &mut self,
        number: u64,
        offset: u64,
        body: &[u8],
        selected: bool,
        progress: &mut Progress,
    ) {
        let settings = self.settings;
        self.group(number, progress);
        if settings.only_matching {
            let mut from = 0;
            while let Some((start, end)) = settings.regex.find(body, from) {
                if end > start {
                    self.prefix(number, offset + start as u64, true);
                    match &settings.colors {
                        Some(colors) => {
                            colors.paint(&mut self.out, &colors.selected_match, &body[start..end]);
                        }
                        None => self.out.extend_from_slice(&body[start..end]),
                    }
                    self.out.push(settings.terminator);
                    from = end;
                } else {
                    // 빈 일치는 쓰지 않고 한 글자 건너뛴다.
                    from = end + 1;
                }
                if from > body.len() {
                    break;
                }
            }
        } else {
            self.prefix(number, offset, selected);
            match &settings.colors {
                // 고른 줄에서는 일치한 부분을, `-v`에서는 문맥 줄의 일치한 부분을 칠한다.
                Some(colors) if selected != settings.invert => {
                    let color = if selected {
                        &colors.selected_match
                    } else {
                        &colors.context_match
                    };
                    let mut from = 0;
                    let mut written = 0;
                    while from <= body.len()
                        && let Some((start, end)) = settings.regex.find(body, from)
                    {
                        if end > start {
                            self.out.extend_from_slice(&body[written..start]);
                            colors.paint(&mut self.out, color, &body[start..end]);
                            written = end;
                            from = end;
                        } else {
                            from = end + 1;
                        }
                    }
                    self.out.extend_from_slice(&body[written..]);
                }
                _ => self.out.extend_from_slice(body),
            }
            self.out.push(settings.terminator);
        }
        self.last = Some(number);
        progress.printed = true;
    }
}

/// 입력 하나를 찾아본 결과.
struct Found {
    /// 고른 줄의 수.
    count: u64,
    /// 이진 파일이라 줄을 보여 주지 않았다.
    binary: bool,
}

/// 입력 하나를 찾아본다.
fn search(
    settings: &Settings,
    name: &str,
    reader: &mut dyn Read,
    stdout: &mut dyn Write,
    interrupted: &dyn Fn() -> bool,
    progress: &mut Progress,
) -> io::Result<Found> {
    let mut source = Source {
        reader,
        buffer: Vec::new(),
        start: 0,
        ended: false,
    };
    source.fill(FIRST_READ)?;
    let mut binary = settings.binary != Binary::Text
        && settings.terminator == b'\n'
        && source.buffer.contains(&0);
    if binary && settings.binary == Binary::WithoutMatch {
        return Ok(Found {
            count: 0,
            binary: false,
        });
    }
    let lines = settings.listing == Listing::Lines && !settings.quiet;
    let mut printer = Printer {
        settings,
        name,
        last: None,
        out: Vec::new(),
    };
    let mut held: VecDeque<Held> = VecDeque::new();
    let (mut number, mut offset, mut count) = (0u64, 0u64, 0u64);
    let mut trailing = 0usize;
    // `-m`의 한도를 채웠다. 뒤쪽 문맥만 더 쓴다.
    let mut full = false;
    while let Some((start, end)) = source.next(settings.terminator)? {
        let line = &source.buffer[start..end];
        let body = text::chop(line, settings.terminator);
        number += 1;
        let line_offset = offset;
        offset += line.len() as u64;
        let matched = settings.regex.is_match_bytes(body) != settings.invert;
        if matched && full {
            break;
        }
        if matched {
            count += 1;
            progress.selected = true;
            if settings.quiet {
                progress.done = true;
                break;
            }
            if settings.listing == Listing::FilesWith || settings.listing == Listing::FilesWithout {
                break;
            }
            if lines {
                // 이진 파일은 줄을 보여 주지 않는다. 처음 읽은 부분 뒤에서 NUL을 만나도 그렇다.
                binary |= settings.binary == Binary::Message
                    && settings.terminator == b'\n'
                    && body.contains(&0);
                if binary {
                    stdout.write_all(&printer.out)?;
                    return Ok(Found {
                        count,
                        binary: true,
                    });
                }
                for before in held.drain(..) {
                    printer.line(before.number, before.offset, &before.body, false, progress);
                }
                printer.line(number, line_offset, body, true, progress);
                trailing = settings.after;
            }
            if settings.max.is_some_and(|max| count >= max) {
                if trailing == 0 || !lines {
                    break;
                }
                full = true;
            }
        } else if lines && !settings.only_matching {
            if trailing > 0 {
                trailing -= 1;
                printer.line(number, line_offset, body, false, progress);
                if full && trailing == 0 {
                    break;
                }
            } else if settings.before > 0 {
                if held.len() == settings.before {
                    held.pop_front();
                }
                held.push_back(Held {
                    number,
                    offset: line_offset,
                    body: body.to_vec(),
                });
            }
        }
        if printer.out.len() >= FIRST_READ {
            stdout.write_all(&printer.out)?;
            printer.out.clear();
        }
        if interrupted() {
            return Err(io::Error::other("Interrupted"));
        }
    }
    stdout.write_all(&printer.out)?;
    Ok(Found {
        count,
        binary: false,
    })
}

/// 찾을 파일들을 고르는 조건.
struct Walk {
    recursive: bool,
    follow: bool,
    skip_directories: bool,
    include: Vec<Pattern>,
    exclude: Vec<Pattern>,
    exclude_directories: Vec<Pattern>,
}

impl Walk {
    /// 이름 전체나, `/` 바로 뒤에서 시작하는 뒷부분이 패턴에 맞는가.
    fn matches(patterns: &[Pattern], name: &str) -> bool {
        patterns.iter().any(|pattern| {
            pattern.matches(name)
                || name
                    .match_indices(['/', '\\'])
                    .any(|(at, _)| pattern.matches(&name[at + 1..]))
        })
    }

    fn skips_file(&self, name: &str) -> bool {
        Self::matches(&self.exclude, name)
            || (!self.include.is_empty() && !Self::matches(&self.include, name))
    }
}

struct Session<'s> {
    settings: &'s Settings,
    walk: &'s Walk,
    label: &'s str,
    /// 표준 출력이 디스크의 파일이면 그 번호.
    output: Option<(u64, u64)>,
    progress: Progress,
}

impl Session<'_> {
    fn complain(&mut self, context: &mut ToolContext<'_>, name: &str, error: &io::Error) {
        self.progress.trouble = true;
        if !self.settings.quiet_errors {
            context.error(format_args!("{name}: {}", describe(error)));
        }
    }

    /// 입력 하나를 찾아보고 `-c`, `-l`, `-L`의 결과를 쓴다.
    fn one(&mut self, context: &mut ToolContext<'_>, name: &str) -> io::Result<()> {
        let settings = self.settings;
        let shown = if name == "-" { self.label } else { name };
        // 찾은 줄을 찾고 있는 파일에 쓰면 끝나지 않는다.
        let output = self.output.filter(|_| {
            !settings.quiet
                && matches!(settings.listing, Listing::Lines)
                && settings.max.is_none_or(|max| max > 1)
        });
        let result = if name == "-" && context.input_is(output) {
            Err(io::Error::from_raw_os_error(SAME_FILE))
        } else if context.is_standard_input(name) {
            search(
                settings,
                shown,
                &mut *context.stdin,
                &mut *context.stdout,
                context.interrupted,
                &mut self.progress,
            )
        } else {
            match text::open_apart(context, name, output) {
                Ok(mut file) => search(
                    settings,
                    shown,
                    &mut file,
                    &mut *context.stdout,
                    context.interrupted,
                    &mut self.progress,
                ),
                Err(error) => Err(error),
            }
        };
        let count = match result {
            Ok(found) => {
                if found.binary {
                    // 앞서 쓴 줄들이 먼저 보이게 내보낸 뒤 알린다.
                    context.stdout.flush()?;
                    context.error(format_args!("{shown}: binary file matches"));
                    return Ok(());
                }
                found.count
            }
            Err(error) if context.output_failed.get() || (context.interrupted)() => {
                return Err(error);
            }
            Err(error) if error.raw_os_error() == Some(SAME_FILE) => {
                self.progress.trouble = true;
                if !settings.quiet_errors {
                    context.error(format_args!("{shown}: input file is also the output"));
                }
                return Ok(());
            }
            Err(error) => {
                self.complain(context, shown, &error);
                return Ok(());
            }
        };
        if settings.quiet {
            return Ok(());
        }
        let mut out = Vec::new();
        let name_end: &[u8] = if settings.null_after_name {
            b"\0"
        } else {
            b"\n"
        };
        let paint_name = |out: &mut Vec<u8>| match &settings.colors {
            Some(colors) => colors.paint(out, &colors.file_name, shown.as_bytes()),
            None => out.extend_from_slice(shown.as_bytes()),
        };
        match settings.listing {
            Listing::Count => {
                if settings.with_names {
                    paint_name(&mut out);
                    if settings.null_after_name {
                        out.push(0);
                    } else {
                        match &settings.colors {
                            Some(colors) => colors.paint(&mut out, &colors.separator, b":"),
                            None => out.push(b':'),
                        }
                    }
                }
                out.extend_from_slice(format!("{count}\n").as_bytes());
            }
            Listing::FilesWith if count > 0 => {
                paint_name(&mut out);
                out.extend_from_slice(name_end);
            }
            Listing::FilesWithout if count == 0 => {
                paint_name(&mut out);
                out.extend_from_slice(name_end);
            }
            _ => {}
        }
        context.stdout.write_all(&out)
    }

    /// 이름이 가리키는 파일을 찾아보거나, 디렉터리면 그 안으로 들어간다.
    fn visit(
        &mut self,
        context: &mut ToolContext<'_>,
        name: &str,
        operand: bool,
    ) -> io::Result<()> {
        if self.progress.done {
            return Ok(());
        }
        if name == "-" && operand {
            return self.one(context, name);
        }
        let path = context.resolve(name);
        // 명령줄에 적은 링크는 따라가고, 디렉터리 안에서 만난 링크는 `-R`일 때만 따라간다.
        let metadata = if operand || self.walk.follow {
            context.files.metadata(&path)
        } else {
            context.files.link_metadata(&path)
        };
        let metadata = match metadata {
            Ok(metadata) => metadata,
            Err(error) => {
                self.complain(context, name, &error);
                return Ok(());
            }
        };
        if metadata.is_link() {
            return Ok(());
        }
        if !metadata.is_directory() {
            if self.walk.skips_file(name) {
                return Ok(());
            }
            return self.one(context, name);
        }
        if self.walk.skip_directories {
            return Ok(());
        }
        if !self.walk.recursive {
            self.progress.trouble = true;
            if !self.settings.quiet_errors {
                context.error(format_args!("{name}: Is a directory"));
            }
            return Ok(());
        }
        if !(operand && name == ".")
            && Walk::matches(&self.walk.exclude_directories, &base_name(name))
        {
            return Ok(());
        }
        let entries = match context.files.read_directory(&path) {
            Ok(entries) => entries,
            Err(error) => {
                self.complain(context, name, &error);
                return Ok(());
            }
        };
        for entry in entries {
            context.check()?;
            self.visit(context, &join(name, &entry.name), false)?;
        }
        Ok(())
    }
}

/// `-5`를 `-C 5`로 바꿔 적는다.
fn expand_context_shorthand(arguments: &[String]) -> Vec<String> {
    let mut expanded = Vec::with_capacity(arguments.len());
    let mut options = true;
    for argument in arguments {
        if argument == "--" {
            options = false;
        }
        let digits = argument.strip_prefix('-').unwrap_or_default();
        if options && !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()) {
            expanded.push("-C".to_string());
            expanded.push(digits.to_string());
        } else {
            expanded.push(argument.clone());
        }
    }
    expanded
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let arguments = expand_context_shorthand(arguments);
    let parsed = match context.parse(SPECS, &arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let mut syntax = Some(Syntax::Basic);
    let mut patterns: Option<Vec<String>> = None;
    let (mut ignore_case, mut words, mut whole, mut invert) = (false, false, false, false);
    let mut listing = Listing::Lines;
    let (mut quiet, mut only_matching, mut line_numbers, mut byte_offsets) =
        (false, false, false, false);
    let mut names: Option<bool> = None;
    let (mut null_after_name, mut null_data, mut quiet_errors) = (false, false, false);
    let mut max = None;
    let (mut before, mut after) = (0usize, 0usize);
    let mut binary = Binary::Message;
    let mut color = "never".to_string();
    let mut label = "(standard input)".to_string();
    let mut walk = Walk {
        recursive: false,
        follow: false,
        skip_directories: false,
        include: Vec::new(),
        exclude: Vec::new(),
        exclude_directories: Vec::new(),
    };
    for (key, value) in &parsed.options {
        let text = value.as_deref().unwrap_or_default();
        match *key {
            "extended-regexp" => syntax = Some(Syntax::Extended),
            "basic-regexp" => syntax = Some(Syntax::Basic),
            "fixed-strings" => syntax = None,
            "perl-regexp" => {
                context.error(format_args!(
                    "Perl matching not supported in a --disable-perl-regexp build"
                ));
                return Ok(TROUBLE);
            }
            "regexp" => patterns
                .get_or_insert_default()
                .extend(text.split('\n').map(str::to_string)),
            "file" => {
                let bytes = match text::read_all(context, text) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        context.error(format_args!("{text}: {}", describe(&error)));
                        return Ok(TROUBLE);
                    }
                };
                let content = String::from_utf8_lossy(&bytes);
                let content = content.strip_suffix('\n').unwrap_or(&content);
                let list = patterns.get_or_insert_default();
                if !bytes.is_empty() {
                    list.extend(content.split('\n').map(str::to_string));
                }
            }
            "ignore-case" | "y" => ignore_case = true,
            "no-ignore-case" => ignore_case = false,
            "word-regexp" => words = true,
            "line-regexp" => whole = true,
            "null-data" => null_data = true,
            "no-messages" => quiet_errors = true,
            "invert-match" => invert = true,
            "max-count" => match text.parse::<i64>() {
                Ok(count) => max = u64::try_from(count).ok(),
                Err(_) => {
                    context.error(format_args!("invalid max count"));
                    return Ok(TROUBLE);
                }
            },
            "byte-offset" => byte_offsets = true,
            "line-number" => line_numbers = true,
            "with-filename" => names = Some(true),
            "no-filename" => names = Some(false),
            "label" => label = text.to_string(),
            "only-matching" => only_matching = true,
            "quiet" | "silent" => quiet = true,
            "binary-files" => {
                binary = match text {
                    "binary" => Binary::Message,
                    "text" => Binary::Text,
                    "without-match" => Binary::WithoutMatch,
                    _ => {
                        context.error(format_args!("unknown binary-files type"));
                        return Ok(TROUBLE);
                    }
                }
            }
            "text" => binary = Binary::Text,
            "I" => binary = Binary::WithoutMatch,
            "directories" => match text {
                "read" => (walk.recursive, walk.skip_directories) = (false, false),
                "skip" => (walk.recursive, walk.skip_directories) = (false, true),
                "recurse" => (walk.recursive, walk.skip_directories) = (true, false),
                _ => {
                    context.error(format_args!(
                        "invalid argument '{text}' for '--directories'"
                    ));
                    return Ok(TROUBLE);
                }
            },
            "recursive" => walk.recursive = true,
            "dereference-recursive" => (walk.recursive, walk.follow) = (true, true),
            "include" => walk.include.push(Pattern::from_text(text)),
            "exclude" => walk.exclude.push(Pattern::from_text(text)),
            "exclude-dir" => walk.exclude_directories.push(Pattern::from_text(text)),
            "files-without-match" => listing = Listing::FilesWithout,
            "files-with-matches" => listing = Listing::FilesWith,
            "count" => listing = Listing::Count,
            "null" => null_after_name = true,
            "before-context" | "after-context" | "context" => {
                let Ok(length) = text.parse::<usize>() else {
                    context.error(format_args!("{text}: invalid context length argument"));
                    return Ok(TROUBLE);
                };
                if *key != "after-context" {
                    before = length;
                }
                if *key != "before-context" {
                    after = length;
                }
            }
            "color" | "colour" => color = value.clone().unwrap_or_else(|| "auto".to_string()),
            _ => {}
        }
    }
    let mut operands = parsed.operands.as_slice();
    let patterns = match patterns {
        Some(patterns) => patterns,
        None => match operands.split_first() {
            Some((pattern, rest)) => {
                operands = rest;
                pattern.split('\n').map(str::to_string).collect()
            }
            None => {
                context.notice(format_args!("Usage: grep [OPTION]... PATTERNS [FILE]...\nTry 'grep --help' for more information."));
                return Ok(TROUBLE);
            }
        },
    };
    // 패턴이 하나도 없으면(`-f 빈파일`) 어떤 줄과도 일치하지 않는다. 모든 줄과 일치하는 것을 뒤집어 쓴다.
    let nothing = patterns.is_empty();
    let list: Vec<&str> = if nothing {
        vec![""]
    } else {
        patterns.iter().map(String::as_str).collect()
    };
    let regex = match syntax {
        Some(syntax) => Regex::any_of(&list, syntax),
        None => Ok(Regex::fixed(&list)),
    };
    let mut regex = match regex {
        Ok(regex) => regex,
        Err(error) => {
            context.error(format_args!("{error}"));
            return Ok(TROUBLE);
        }
    };
    if ignore_case {
        regex = regex.ignoring_case();
    }
    if whole {
        regex = regex.whole_line();
    } else if words {
        regex = regex.whole_word();
    }
    let colored = match color.as_str() {
        "always" | "yes" | "force" => true,
        "never" | "no" | "none" => false,
        "auto" | "tty" | "if-tty" => {
            context.stdout_terminal && context.variable("TERM") != Some("dumb")
        }
        other => {
            context.error(format_args!("invalid argument '{other}' for '--color'"));
            return Ok(TROUBLE);
        }
    };
    let files: Vec<String> = match operands {
        [] if walk.recursive => vec![".".to_string()],
        [] => vec!["-".to_string()],
        operands => operands.to_vec(),
    };
    // 파일이 하나뿐이면 이름을 붙이지 않는다. `-r`로 디렉터리를 찾을 때는 붙인다.
    let with_names = names.unwrap_or_else(|| {
        files.len() > 1
            || (walk.recursive
                && files[0] != "-"
                && context
                    .files
                    .metadata(&context.resolve(&files[0]))
                    .is_ok_and(|metadata| metadata.is_directory()))
    });
    let settings = Settings {
        regex,
        invert: invert != nothing,
        listing,
        quiet,
        only_matching: only_matching && !nothing,
        line_numbers,
        byte_offsets,
        with_names,
        null_after_name,
        max,
        before: if only_matching { 0 } else { before },
        after: if only_matching { 0 } else { after },
        binary,
        terminator: if null_data { 0 } else { b'\n' },
        colors: colored.then(|| Colors::new(context.variable("GREP_COLORS"))),
        quiet_errors,
    };
    let output = context.output_number();
    let mut session = Session {
        settings: &settings,
        walk: &walk,
        label: &label,
        output,
        progress: Progress::default(),
    };
    if settings.max != Some(0) {
        let implicit = operands.is_empty() && walk.recursive;
        for file in &files {
            if implicit {
                // 이름 없이 `-r`만 준 경우 `./`를 붙이지 않고 보여 준다.
                let path = context.resolve(".");
                let entries = match context.files.read_directory(&path) {
                    Ok(entries) => entries,
                    Err(error) => {
                        session.complain(context, ".", &error);
                        continue;
                    }
                };
                for entry in entries {
                    session.visit(context, &entry.name, false)?;
                }
            } else {
                session.visit(context, file, true)?;
            }
        }
    }
    let progress = session.progress;
    Ok(
        if progress.selected && (settings.quiet || !progress.trouble) {
            ExitStatus::SUCCESS
        } else if progress.trouble {
            TROUBLE
        } else if progress.selected {
            ExitStatus::SUCCESS
        } else {
            NO_MATCH
        },
    )
}
