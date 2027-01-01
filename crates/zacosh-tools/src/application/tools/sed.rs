//! `sed`: 스트림 편집기.

use std::collections::HashMap;
use std::io::{self, Read, Write};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::permission::{self, Facts};
use zacosh_kernel::domain::regex::Spans;

use super::text::{self, Guarded, Lines};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::path::{base_name, directory_name, join};
use crate::domain::port::{Create, Kind};
use crate::domain::sed_script::{
    self, Action, Address, Case, Piece, RangeEnd, Script, Selector, Substitute,
};

pub(crate) const TOOL: Tool = Tool {
    name: "sed",
    run,
    help: "\
Usage: sed [OPTION]... {script-only-if-no-other-script} [input-file]...

  -n, --quiet, --silent
                 suppress automatic printing of pattern space
      --debug
                 (ignored)
  -e script, --expression=script
                 add the script to the commands to be executed
  -f script-file, --file=script-file
                 add the contents of script-file to the commands to be executed
      --follow-symlinks
                 (ignored)
  -i[SUFFIX], --in-place[=SUFFIX]
                 edit files in place (makes backup if SUFFIX supplied)
  -b, --binary
                 (ignored)
  -l N, --line-length=N
                 specify the desired line-wrap length for the `l' command
      --posix
                 (ignored)
  -E, -r, --regexp-extended
                 use extended regular expressions in the script
                 (for portability use POSIX -E).
  -s, --separate
                 consider files as separate rather than as a single
                 continuous long stream.
      --sandbox
                 operate in sandbox mode (disable e/r/w commands).
  -u, --unbuffered
                 load minimal amounts of data from the input files and flush
                 the output buffers more often
  -z, --null-data
                 separate lines by NUL characters
      --help     display this help and exit
      --version  output version information and exit

If no -e, --expression, -f, or --file option is given, then the first
non-option argument is taken as the sed script to interpret.  All
remaining arguments are names of input files; if no input files are
specified, then the standard input is read.
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("n", "quiet"),
    Spec::long("silent"),
    Spec::long("debug"),
    Spec::new("e", "expression").value(),
    Spec::new("f", "file").value(),
    Spec::long("follow-symlinks"),
    Spec::new("i", "in-place").optional(),
    Spec::new("b", "binary"),
    Spec::new("l", "line-length").value(),
    Spec::long("posix"),
    Spec::new("E", "regexp-extended"),
    Spec::short("r"),
    Spec::new("s", "separate"),
    Spec::long("sandbox"),
    Spec::new("u", "unbuffered"),
    Spec::new("z", "null-data"),
];

/// 스크립트 조각이 온 곳. 오류를 알릴 때 쓴다.
enum Origin {
    Expression(usize),
    File(String),
}

/// 줄 끝에 붙여 낼 것들 (`a`, `r`, `R`).
enum Appended {
    Text(Vec<u8>),
    File(String),
    Line(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Range {
    Inactive,
    /// 끝나는 줄 번호를 알면 그것.
    Active(Option<u64>),
    Closed,
}

/// 쓰는 곳.
#[derive(Clone, Copy)]
enum Target {
    /// 표준 출력이거나, `-i`면 고쳐 쓰는 파일.
    Main,
    File(usize),
}

enum Sink<'a> {
    Stdout,
    Stderr,
    File(Box<dyn Write + 'a>),
}

enum Flow {
    Continue,
    Jump(usize),
    /// 이번 줄을 끝낸다. 패턴 공간을 쓸지 여부.
    EndCycle(bool),
    /// 새 줄을 읽지 않고 처음부터 다시 한다 (`D`).
    Restart,
    Quit(u8),
}

/// 고쳐 쓰고 있는 파일 (`-i`).
struct Editing<'a> {
    writer: Box<dyn Write + 'a>,
    target: String,
    temporary: String,
    /// 원본의 주인과 권한. 알 수 없으면 `None`이다.
    facts: Option<Facts>,
}

/// 원본의 주인과 권한을 임시 파일에 옮긴다. GNU sed처럼 `root`는 주인과 그룹을 모두, 다른 사용자는 자기가 든 그룹만 옮긴다.
/// 주인을 바꾸면 setuid와 setgid 비트가 지워지므로 권한은 그 뒤에 적는다.
pub(crate) fn carry(context: &ToolContext<'_>, from: &Facts, temporary: &str) -> io::Result<()> {
    let world = permission::world();
    let who = super::unix::identity(context);
    // GNU sed처럼 주인을 옮기지 못한 것은 넘어간다.
    if who.is_root() {
        let _ = world.set_owner(temporary, Some(from.user), Some(from.group), false);
    } else if who.groups.contains(&from.group) {
        let _ = world.set_owner(temporary, None, Some(from.group), false);
    }
    let result = world.set_mode(temporary, from.mode);
    // 권한이 적혀 있지 않은 파일이면 적을 수 없는 파일 시스템(FAT 등)일 수 있다.
    if from.exact { result } else { Ok(()) }
}

struct Sed<'s, 'a> {
    script: &'s Script,
    quiet: bool,
    separate: bool,
    in_place: Option<String>,
    delimiter: u8,
    unbuffered: bool,
    line_length: usize,
    // 입력.
    names: Vec<String>,
    next_name: usize,
    current_name: String,
    reader: Option<Guarded<'a>>,
    from_stdin: bool,
    opened: bool,
    lines: Lines,
    ahead: Vec<u8>,
    has_ahead: bool,
    // 상태.
    pattern: Vec<u8>,
    /// 패턴 공간의 마지막 줄이 줄바꿈으로 끝났는가.
    newline: bool,
    hold: Vec<u8>,
    /// 보관 공간에 든 것이 줄바꿈으로 끝났는가.
    hold_newline: bool,
    line: u64,
    replaced: bool,
    last_regex: Option<usize>,
    ranges: Vec<Range>,
    appended: Vec<Appended>,
    readers: HashMap<String, Option<(Guarded<'a>, Lines)>>,
    // 출력.
    editing: Option<Editing<'a>>,
    main_missing: bool,
    sinks: Vec<(Sink<'a>, bool)>,
    status: ExitStatus,
}

/// 실행을 그만두게 하는 일.
enum Stop {
    Io(io::Error),
    Failed(String),
}

impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

type Run<T> = Result<T, Stop>;

impl<'a> Sed<'_, 'a> {
    fn write_main(&mut self, context: &mut ToolContext<'_>, bytes: &[u8]) -> io::Result<()> {
        match &mut self.editing {
            Some(editing) => editing.writer.write_all(bytes),
            None => context.stdout.write_all(bytes),
        }
    }

    fn write(
        &mut self,
        context: &mut ToolContext<'_>,
        target: Target,
        bytes: &[u8],
    ) -> io::Result<()> {
        match target {
            Target::Main => self.write_main(context, bytes),
            Target::File(index) => match &mut self.sinks[index].0 {
                Sink::Stdout => context.stdout.write_all(bytes),
                Sink::Stderr => context.stderr.write_all(bytes),
                Sink::File(file) => file.write_all(bytes),
            },
        }
    }

    fn missing(&mut self, target: Target) -> &mut bool {
        match target {
            Target::Main => &mut self.main_missing,
            Target::File(index) => &mut self.sinks[index].1,
        }
    }

    /// 앞서 쓴 줄에 줄바꿈이 빠졌으면 채운다.
    fn settle_newline(&mut self, context: &mut ToolContext<'_>, target: Target) -> io::Result<()> {
        if std::mem::take(self.missing(target)) {
            let delimiter = [self.delimiter];
            self.write(context, target, &delimiter)?;
        }
        Ok(())
    }

    /// 줄 하나를 쓴다. `newline`이 아니면 줄바꿈을 미뤄 둔다 (입력의 마지막 줄에 줄바꿈이 없었다).
    fn emit(
        &mut self,
        context: &mut ToolContext<'_>,
        target: Target,
        bytes: &[u8],
        newline: bool,
    ) -> io::Result<()> {
        self.settle_newline(context, target)?;
        self.write(context, target, bytes)?;
        if newline {
            let delimiter = [self.delimiter];
            self.write(context, target, &delimiter)?;
        } else {
            *self.missing(target) = true;
        }
        Ok(())
    }

    /// 글을 그대로 쓴다 (`a`, `i`, `c`의 글, `r`의 파일 내용).
    fn emit_raw(&mut self, context: &mut ToolContext<'_>, bytes: &[u8]) -> io::Result<()> {
        self.settle_newline(context, Target::Main)?;
        self.write_main(context, bytes)
    }

    /// 지금 입력에서 줄 하나를 `ahead`에 읽어 둔다.
    fn read_ahead(&mut self, context: &mut ToolContext<'_>) -> io::Result<bool> {
        if !self.opened {
            return Ok(false);
        }
        let mut line = std::mem::take(&mut self.ahead);
        let reader: &mut dyn Read = match &mut self.reader {
            Some(reader) => reader,
            None if self.from_stdin => &mut *context.stdin,
            None => return Ok(false),
        };
        let found = self.lines.next(reader, self.delimiter, &mut line);
        self.ahead = line;
        match found {
            Ok(found) => {
                self.has_ahead = found;
                Ok(found)
            }
            Err(error) if error.to_string() == "Interrupted" => Err(error),
            Err(error) => {
                context.error(format_args!(
                    "read error on {}: {}",
                    self.current_name,
                    describe(&error)
                ));
                self.status = ExitStatus::new(2);
                self.has_ahead = false;
                Ok(false)
            }
        }
    }

    /// 고쳐 쓰던 파일을 마무리한다: 원래 이름으로 바꾼다.
    fn finish_editing(&mut self, context: &mut ToolContext<'_>) -> io::Result<()> {
        let Some(mut editing) = self.editing.take() else {
            return Ok(());
        };
        self.main_missing = false;
        editing.writer.flush()?;
        drop(editing.writer);
        // 이름을 바꾸기 전에 옮긴다: 바뀐 파일이 잠깐이라도 다른 권한으로 보이지 않는다.
        if let Some(facts) = &editing.facts
            && let Err(error) = carry(context, facts, &editing.temporary)
        {
            let _ = context.files.remove_file(&editing.temporary);
            return Err(error);
        }
        let suffix = self.in_place.clone().unwrap_or_default();
        if !suffix.is_empty() {
            let base = base_name(&editing.target);
            let backup = if suffix.contains('*') {
                suffix.replace('*', &base)
            } else {
                format!("{base}{suffix}")
            };
            let backup = if backup.contains('/') {
                context.resolve(&backup)
            } else {
                join(&directory_name(&editing.target), &backup)
            };
            if let Err(error) = context.files.rename(&editing.target, &backup) {
                let _ = context.files.remove_file(&editing.temporary);
                return Err(error);
            }
        }
        if let Err(error) = context.files.rename(&editing.temporary, &editing.target) {
            // 바꿔 넣지 못했으면 (읽기 전용 등) 임시 파일을 남기지 않는다. 원본은 그대로다.
            let _ = context.files.remove_file(&editing.temporary);
            context.error(format_args!(
                "cannot rename {}: {}",
                editing.temporary,
                describe(&error)
            ));
            self.status = ExitStatus::new(4);
        }
        Ok(())
    }

    /// 다음 입력을 연다. 더 없으면 `false`다.
    fn open_next(&mut self, context: &mut ToolContext<'a>) -> io::Result<bool> {
        self.finish_editing(context)?;
        self.opened = false;
        self.reader = None;
        self.from_stdin = false;
        while self.next_name < self.names.len() {
            let name = self.names[self.next_name].clone();
            self.next_name += 1;
            if context.is_standard_input(&name) && self.in_place.is_none() {
                self.from_stdin = true;
            } else {
                let path = context.resolve(&name);
                if self.in_place.is_some() {
                    match context.files.metadata(&path) {
                        Ok(metadata) if metadata.kind != Kind::File => {
                            context.error(format_args!("couldn't edit {name}: not a regular file"));
                            self.status = ExitStatus::new(4);
                            continue;
                        }
                        _ => {}
                    }
                }
                match text::open(context, &name) {
                    Ok(reader) => self.reader = Some(reader),
                    Err(error) => {
                        context.error(format_args!("can't read {name}: {}", describe(&error)));
                        self.status = ExitStatus::new(2);
                        continue;
                    }
                }
                if self.in_place.is_some() {
                    let (seconds, nanos) = match context
                        .clock
                        .now()
                        .duration_since(std::time::SystemTime::UNIX_EPOCH)
                    {
                        Ok(since) => (since.as_secs(), since.subsec_nanos()),
                        Err(_) => (0, 0),
                    };
                    let temporary = join(
                        &directory_name(&path),
                        &format!("sed{:06x}{:05x}", seconds & 0xff_ffff, nanos & 0xf_ffff),
                    );
                    match context.files.create(&temporary, Create::New) {
                        Ok(writer) => {
                            // 내용을 쓰기 전에 남이 읽지 못하게 한다.
                            let facts = permission::world().facts(&path);
                            if facts.is_some() {
                                let _ = permission::world().set_mode(&temporary, 0o600);
                            }
                            self.editing = Some(Editing {
                                writer,
                                target: path,
                                temporary,
                                facts,
                            });
                        }
                        Err(error) => {
                            context.error(format_args!(
                                "couldn't open temporary file {temporary}: {}",
                                describe(&error)
                            ));
                            self.status = ExitStatus::new(4);
                            self.reader = None;
                            continue;
                        }
                    }
                }
            }
            self.current_name = name;
            self.opened = true;
            self.lines = Lines::new();
            return Ok(true);
        }
        Ok(false)
    }

    /// 읽어 둔 줄이 없으면 채운다. 파일을 따로 다루지 않으면 다음 파일로 넘어가서라도 채운다.
    fn fill(&mut self, context: &mut ToolContext<'a>) -> io::Result<()> {
        while !self.has_ahead {
            if self.read_ahead(context)? {
                break;
            }
            if self.separate || !self.open_next(context)? {
                break;
            }
        }
        Ok(())
    }

    /// 다음 줄을 패턴 공간으로 읽는다. `append`면 뒤에 잇는다 (`N`). 더 없으면 `false`다.
    fn next_line(&mut self, context: &mut ToolContext<'a>, append: bool) -> io::Result<bool> {
        self.flush_appended(context)?;
        self.replaced = false;
        if !self.has_ahead {
            // 파일을 따로 다룰 때만 여기서 다음 파일로 넘어간다.
            loop {
                if !self.open_next(context)? {
                    return Ok(false);
                }
                self.line = 0;
                for (range, command) in self.ranges.iter_mut().zip(&self.script.commands) {
                    *range = initial(&command.selector);
                }
                if self.read_ahead(context)? {
                    break;
                }
            }
        }
        let line = text::chop(&self.ahead, self.delimiter);
        self.newline = line.len() < self.ahead.len();
        if append {
            self.pattern.push(self.delimiter_in_space());
        } else {
            self.pattern.clear();
        }
        self.pattern.extend_from_slice(line);
        self.has_ahead = false;
        self.line += 1;
        self.fill(context)?;
        Ok(true)
    }

    /// 패턴 공간 안에서 줄을 나누는 바이트.
    fn delimiter_in_space(&self) -> u8 {
        self.delimiter
    }

    fn flush_appended(&mut self, context: &mut ToolContext<'a>) -> io::Result<()> {
        for item in std::mem::take(&mut self.appended) {
            match item {
                Appended::Text(text) => self.emit_raw(context, &text)?,
                Appended::File(name) => {
                    if let Ok(bytes) = text::read_all(context, &name) {
                        self.emit_raw(context, &bytes)?;
                    }
                }
                Appended::Line(name) => {
                    if !self.readers.contains_key(&name) {
                        let opened = text::open(context, &name)
                            .ok()
                            .map(|reader| (reader, Lines::new()));
                        self.readers.insert(name.clone(), opened);
                    }
                    let mut line = Vec::new();
                    let found = match self.readers.get_mut(&name) {
                        Some(Some((reader, lines))) => lines
                            .next(reader, self.delimiter, &mut line)
                            .unwrap_or(false),
                        _ => false,
                    };
                    if found {
                        let chopped = text::chop(&line, self.delimiter);
                        let newline = chopped.len() < line.len();
                        let chopped = chopped.to_vec();
                        self.emit(context, Target::Main, &chopped, newline)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn matches(&mut self, address: &Address) -> Run<bool> {
        Ok(match address {
            Address::Line(line) => self.line == *line,
            Address::Step(first, step) => {
                if *step == 0 {
                    self.line == *first
                } else {
                    self.line >= *first && (self.line - first).is_multiple_of(*step)
                }
            }
            Address::Last => !self.has_ahead,
            Address::Pattern(index) => {
                let index = self.regex(*index)?;
                self.script.regexes[index].is_match_bytes(&self.pattern)
            }
        })
    }

    /// 쓸 정규식의 번호. 빈 정규식이면 마지막에 쓴 것이다.
    fn regex(&mut self, index: Option<usize>) -> Run<usize> {
        match index.or(self.last_regex) {
            Some(index) => {
                self.last_regex = Some(index);
                Ok(index)
            }
            None => Err(Stop::Failed(
                "-e expression #1, char 0: no previous regular expression".to_string(),
            )),
        }
    }

    fn selected(&mut self, index: usize) -> Run<bool> {
        let script = self.script;
        let selector = &script.commands[index].selector;
        let hit = match (&selector.first, &selector.last) {
            (None, _) => true,
            (Some(first), None) => self.matches(first)?,
            (Some(first), Some(last)) => self.in_range(index, first, last)?,
        };
        Ok(hit != selector.negate)
    }

    fn in_range(&mut self, index: usize, first: &Address, last: &RangeEnd) -> Run<bool> {
        match self.ranges[index] {
            Range::Closed if matches!(first, Address::Line(_)) => Ok(false),
            Range::Inactive | Range::Closed => {
                if !self.matches(first)? {
                    return Ok(false);
                }
                let line = self.line;
                let end = match last {
                    RangeEnd::Address(Address::Line(end)) => {
                        if *end <= line {
                            return Ok(true);
                        }
                        Some(*end)
                    }
                    RangeEnd::Plus(count) => {
                        if *count == 0 {
                            return Ok(true);
                        }
                        Some(line + count)
                    }
                    RangeEnd::Multiple(count) => {
                        if *count == 0 || line.is_multiple_of(*count) {
                            return Ok(true);
                        }
                        Some(line.div_ceil(*count) * count)
                    }
                    RangeEnd::Address(_) => None,
                };
                self.ranges[index] = Range::Active(end);
                Ok(true)
            }
            Range::Active(Some(end)) => {
                if self.line >= end {
                    self.ranges[index] = Range::Closed;
                }
                Ok(self.line <= end)
            }
            Range::Active(None) => {
                if let RangeEnd::Address(address) = last
                    && self.matches(address)?
                {
                    self.ranges[index] = Range::Closed;
                }
                Ok(true)
            }
        }
    }

    /// 바꿀 말을 만들어 붙인다.
    fn expand(pieces: &[Piece], hay: &[u8], spans: &Spans, out: &mut Vec<u8>) {
        // 이어지는 글자들에 걸리는 것과, 다음 한 글자에만 걸리는 것.
        let mut lasting = Case::End;
        let mut once = Case::End;
        let push = |bytes: &[u8], lasting: Case, once: &mut Case, out: &mut Vec<u8>| {
            if lasting == Case::End && *once == Case::End {
                out.extend_from_slice(bytes);
                return;
            }
            for c in String::from_utf8_lossy(bytes).chars() {
                let case = if *once == Case::End { lasting } else { *once };
                *once = Case::End;
                let mut buffer = [0u8; 4];
                match case {
                    Case::Upper | Case::UpperNext => {
                        for upper in c.to_uppercase() {
                            out.extend_from_slice(upper.encode_utf8(&mut buffer).as_bytes());
                        }
                    }
                    Case::Lower | Case::LowerNext => {
                        for lower in c.to_lowercase() {
                            out.extend_from_slice(lower.encode_utf8(&mut buffer).as_bytes());
                        }
                    }
                    Case::End => out.extend_from_slice(c.encode_utf8(&mut buffer).as_bytes()),
                }
            }
        };
        for piece in pieces {
            match piece {
                Piece::Text(text) => push(text, lasting, &mut once, out),
                Piece::Group(group) => {
                    if let Some(Some((start, end))) = spans.get(*group) {
                        push(&hay[*start..*end], lasting, &mut once, out);
                    }
                }
                Piece::Case(Case::UpperNext) => once = Case::UpperNext,
                Piece::Case(Case::LowerNext) => once = Case::LowerNext,
                Piece::Case(case) => {
                    lasting = *case;
                    once = Case::End;
                }
            }
        }
    }

    fn substitute(&mut self, substitute: &Substitute) -> Run<bool> {
        let index = self.regex(substitute.regex)?;
        let regex = &self.script.regexes[index];
        let hay = &self.pattern;
        let mut out = Vec::new();
        let (mut copied, mut from, mut count) = (0, 0, 0);
        let mut previous_end = None;
        let mut replaced = false;
        while from <= hay.len() {
            let Some(spans) = regex.captures_at(hay, from) else {
                break;
            };
            let Some((start, end)) = spans[0] else {
                break;
            };
            if start == end && previous_end == Some(start) {
                // 바로 앞의 일치에 붙은 빈 일치는 세지 않는다. 한 글자 나아간다.
                if start >= hay.len() {
                    break;
                }
                from = start
                    + text::characters(&hay[start..])
                        .next()
                        .map_or(1, <[u8]>::len);
                continue;
            }
            count += 1;
            previous_end = Some(end);
            if count >= substitute.occurrence {
                out.extend_from_slice(&hay[copied..start]);
                Self::expand(&substitute.pieces, hay, &spans, &mut out);
                copied = end;
                replaced = true;
                if !substitute.global {
                    break;
                }
            }
            from = end;
        }
        if replaced {
            out.extend_from_slice(&hay[copied..]);
            self.pattern = out;
        }
        Ok(replaced)
    }

    /// `l`: 패턴 공간을 눈에 보이게 적는다.
    fn list(&mut self, context: &mut ToolContext<'_>, width: Option<usize>) -> io::Result<()> {
        let width = width.unwrap_or(self.line_length);
        let limit = if width == 0 { usize::MAX } else { width - 1 };
        let mut out = Vec::new();
        let mut column = 0;
        for byte in &self.pattern {
            let piece = match byte {
                b'\\' => "\\\\".to_string(),
                7 => "\\a".to_string(),
                8 => "\\b".to_string(),
                12 => "\\f".to_string(),
                b'\n' => "\\n".to_string(),
                b'\r' => "\\r".to_string(),
                b'\t' => "\\t".to_string(),
                11 => "\\v".to_string(),
                0x20..=0x7e => (*byte as char).to_string(),
                other => format!("\\{other:03o}"),
            };
            if column + piece.len() > limit {
                out.extend_from_slice(b"\\\n");
                column = 0;
            }
            column += piece.len();
            out.extend_from_slice(piece.as_bytes());
        }
        out.extend_from_slice(b"$\n");
        self.emit_raw(context, &out)
    }

    fn first_line(&self) -> &[u8] {
        let delimiter = self.delimiter_in_space();
        match self.pattern.iter().position(|byte| *byte == delimiter) {
            Some(at) => &self.pattern[..at],
            None => &self.pattern,
        }
    }

    fn execute(&mut self, context: &mut ToolContext<'a>, index: usize) -> Run<Flow> {
        let script = self.script;
        match &script.commands[index].action {
            Action::Block(_) | Action::BlockEnd => {}
            Action::LineNumber => {
                let text = format!("{}\n", self.line);
                self.emit_raw(context, text.as_bytes())?;
            }
            Action::Append(text) => self.appended.push(Appended::Text(text.clone())),
            Action::Insert(text) => self.emit_raw(context, text)?,
            Action::Change(text) => {
                if !matches!(self.ranges[index], Range::Active(_)) {
                    self.emit_raw(context, text)?;
                }
                return Ok(Flow::EndCycle(false));
            }
            Action::Delete => return Ok(Flow::EndCycle(false)),
            Action::DeleteFirst => {
                let delimiter = self.delimiter_in_space();
                match self.pattern.iter().position(|byte| *byte == delimiter) {
                    Some(at) => {
                        self.pattern.drain(..=at);
                        return Ok(Flow::Restart);
                    }
                    None => return Ok(Flow::EndCycle(false)),
                }
            }
            Action::Print => {
                let pattern = std::mem::take(&mut self.pattern);
                let result = self.emit(context, Target::Main, &pattern, self.newline);
                self.pattern = pattern;
                result?;
            }
            Action::PrintFirst => {
                let line = self.first_line().to_vec();
                self.emit(context, Target::Main, &line, true)?;
            }
            Action::List(width) => self.list(context, *width)?,
            Action::Next => {
                if !self.has_ahead && self.separate_done() {
                    return Ok(Flow::EndCycle(true));
                }
                if !self.quiet {
                    let pattern = std::mem::take(&mut self.pattern);
                    let result = self.emit(context, Target::Main, &pattern, self.newline);
                    self.pattern = pattern;
                    result?;
                }
                if !self.next_line(context, false)? {
                    return Ok(Flow::Quit(0));
                }
            }
            Action::NextAppend => {
                if !self.has_ahead && self.separate_done() {
                    return Ok(Flow::EndCycle(true));
                }
                if !self.next_line(context, true)? {
                    return Ok(Flow::EndCycle(true));
                }
            }
            Action::Get => {
                self.pattern.clone_from(&self.hold);
                self.newline = self.hold_newline;
            }
            Action::GetAppend => {
                self.pattern.push(self.delimiter_in_space());
                self.pattern.extend_from_slice(&self.hold);
                self.newline |= self.hold_newline;
            }
            Action::Hold => {
                self.hold.clone_from(&self.pattern);
                self.hold_newline = self.newline;
            }
            Action::HoldAppend => {
                self.hold.push(self.delimiter_in_space());
                self.hold.extend_from_slice(&self.pattern);
                self.hold_newline |= self.newline;
            }
            Action::Exchange => {
                std::mem::swap(&mut self.pattern, &mut self.hold);
                std::mem::swap(&mut self.newline, &mut self.hold_newline);
            }
            Action::Quit(code) => {
                if !self.quiet {
                    let pattern = std::mem::take(&mut self.pattern);
                    self.emit(context, Target::Main, &pattern, self.newline)?;
                }
                self.flush_appended(context)?;
                return Ok(Flow::Quit(*code));
            }
            Action::QuitSilent(code) => return Ok(Flow::Quit(*code)),
            Action::ReadFile(name) => self.appended.push(Appended::File(name.clone())),
            Action::ReadLine(name) => self.appended.push(Appended::Line(name.clone())),
            Action::Write(file) => {
                let pattern = std::mem::take(&mut self.pattern);
                let result = self.emit(context, Target::File(*file), &pattern, self.newline);
                self.pattern = pattern;
                result?;
            }
            Action::WriteFirst(file) => {
                let line = self.first_line().to_vec();
                self.emit(context, Target::File(*file), &line, true)?;
            }
            Action::Substitute(substitute) => {
                if self.substitute(substitute)? {
                    self.replaced = true;
                    if substitute.print {
                        let pattern = std::mem::take(&mut self.pattern);
                        let result = self.emit(context, Target::Main, &pattern, self.newline);
                        self.pattern = pattern;
                        result?;
                    }
                    if let Some(file) = substitute.write {
                        let pattern = std::mem::take(&mut self.pattern);
                        let result = self.emit(context, Target::File(file), &pattern, self.newline);
                        self.pattern = pattern;
                        result?;
                    }
                }
            }
            Action::Translate(pairs) => {
                if pairs
                    .iter()
                    .all(|(from, to)| from.is_ascii() && to.is_ascii())
                {
                    // ASCII끼리 바꾸는 것은 바이트 표로 끝낸다. UTF-8의 다른 바이트는 건드리지 않는다.
                    let mut table: [u8; 256] = std::array::from_fn(|byte| byte as u8);
                    for (from, to) in pairs.iter().rev() {
                        table[*from as usize] = *to as u8;
                    }
                    for byte in &mut self.pattern {
                        *byte = table[*byte as usize];
                    }
                } else {
                    let map: HashMap<char, char> = pairs.iter().rev().copied().collect();
                    let text = String::from_utf8_lossy(&self.pattern);
                    self.pattern = text
                        .chars()
                        .map(|c| map.get(&c).copied().unwrap_or(c))
                        .collect::<String>()
                        .into_bytes();
                }
            }
            Action::Branch(target) => return Ok(Flow::Jump(*target)),
            Action::BranchIfReplaced(target) => {
                if std::mem::take(&mut self.replaced) {
                    return Ok(Flow::Jump(*target));
                }
            }
            Action::BranchUnlessReplaced(target) => {
                if !std::mem::take(&mut self.replaced) {
                    return Ok(Flow::Jump(*target));
                }
            }
            Action::FileName => {
                let text = format!("{}\n", self.current_name);
                self.emit_raw(context, text.as_bytes())?;
            }
            Action::Clear => self.pattern.clear(),
        }
        Ok(Flow::Continue)
    }

    /// 파일을 따로 다룰 때, 이 파일이 끝났고 다음 파일도 없는가.
    fn separate_done(&self) -> bool {
        !self.separate || self.next_name >= self.names.len()
    }

    fn run(&mut self, context: &mut ToolContext<'a>) -> Run<u8> {
        let script = self.script;
        let count = script.commands.len();
        let mut restart = false;
        loop {
            context.check()?;
            if !std::mem::take(&mut restart) && !self.next_line(context, false)? {
                return Ok(0);
            }
            let mut index = 0;
            let mut print = true;
            while index < count {
                if !self.selected(index)? {
                    index = match script.commands[index].action {
                        Action::Block(end) => end + 1,
                        _ => index + 1,
                    };
                    continue;
                }
                match self.execute(context, index)? {
                    Flow::Continue => index += 1,
                    Flow::Jump(target) => index = target,
                    Flow::EndCycle(shown) => {
                        print = shown;
                        break;
                    }
                    Flow::Restart => {
                        restart = true;
                        print = false;
                        break;
                    }
                    Flow::Quit(code) => return Ok(code),
                }
            }
            if print && !self.quiet {
                let pattern = std::mem::take(&mut self.pattern);
                let result = self.emit(context, Target::Main, &pattern, self.newline);
                self.pattern = pattern;
                result?;
            }
            if restart {
                self.flush_appended(context)?;
            }
            if self.unbuffered {
                context.stdout.flush()?;
            }
        }
    }
}

/// 범위의 처음 상태. `0,/정규식/`은 첫 줄 앞에서 이미 시작해 있다.
fn initial(selector: &Selector) -> Range {
    if selector.from_zero {
        Range::Active(None)
    } else {
        Range::Inactive
    }
}

/// 스크립트 오류가 난 자리를 GNU처럼 적는다.
fn locate(chunks: &[(Origin, String)], at: usize) -> String {
    let mut start = 0;
    let mut found = None;
    for (index, (_, text)) in chunks.iter().enumerate() {
        let length = text.chars().count();
        // 조각 사이에는 줄바꿈이 하나 있다.
        if at <= start + length || index + 1 == chunks.len() {
            found = Some((index, at.saturating_sub(start).min(length)));
            break;
        }
        start += length + 1;
    }
    let Some((index, offset)) = found else {
        return String::new();
    };
    let (origin, text) = &chunks[index];
    match origin {
        Origin::Expression(number) => format!("-e expression #{number}, char {offset}: "),
        Origin::File(name) => {
            let line = 1 + text.chars().take(offset).filter(|c| *c == '\n').count();
            format!("file {name} line {line}: ")
        }
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let mut chunks: Vec<(Origin, String)> = Vec::new();
    let mut expressions = 0;
    let (mut quiet, mut extended, mut separate, mut unbuffered) = (false, false, false, false);
    let mut sandbox = false;
    let mut in_place = None;
    let mut delimiter = b'\n';
    let mut line_length = 70usize;
    for (key, value) in &parsed.options {
        let given = value.as_deref().unwrap_or_default();
        match *key {
            "quiet" | "silent" => quiet = true,
            "expression" => {
                expressions += 1;
                // 역슬래시로 끝난 조각은 다음 조각과 줄바꿈으로 이어진다.
                chunks.push((Origin::Expression(expressions), given.to_string()));
            }
            "file" => {
                let bytes = match text::read_all(context, given) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        context.error(format_args!(
                            "couldn't open file {given}: {}",
                            describe(&error)
                        ));
                        return Ok(ExitStatus::new(4));
                    }
                };
                let mut script = String::from_utf8_lossy(&bytes).into_owned();
                if script.ends_with('\n') {
                    script.pop();
                }
                chunks.push((Origin::File(given.to_string()), script));
            }
            "in-place" => {
                in_place = Some(given.to_string());
                separate = true;
            }
            "line-length" => match given.parse::<usize>() {
                Ok(length) => line_length = length,
                Err(_) => {
                    context.error(format_args!("invalid line length: {given}"));
                    return Ok(FAILURE);
                }
            },
            "regexp-extended" | "r" => extended = true,
            "separate" => separate = true,
            "sandbox" => sandbox = true,
            "unbuffered" => unbuffered = true,
            "null-data" => delimiter = 0,
            _ => {}
        }
    }
    let mut names = parsed.operands.clone();
    if chunks.is_empty() {
        if names.is_empty() {
            context.stderr.write_all(TOOL.help.as_bytes())?;
            return Ok(FAILURE);
        }
        chunks.push((Origin::Expression(1), names.remove(0)));
    }
    let source: Vec<&str> = chunks.iter().map(|(_, text)| text.as_str()).collect();
    let script = match sed_script::parse_with(&source.join("\n"), extended, sandbox) {
        Ok(script) => script,
        Err(error) => {
            // 이름표를 찾지 못한 것은 자리 없이 알리고, GNU처럼 4로 끝난다.
            if error.at == usize::MAX {
                context.error(format_args!("{}", error.message));
                return Ok(ExitStatus::new(4));
            }
            let place = locate(&chunks, error.at);
            context.error(format_args!("{place}{}", error.message));
            return Ok(FAILURE);
        }
    };
    if in_place.is_some() && names.is_empty() {
        context.error(format_args!("no input files"));
        return Ok(ExitStatus::new(4));
    }
    if names.is_empty() {
        names.push("-".to_string());
    }
    let mut sinks = Vec::new();
    for name in &script.outputs {
        let sink = match name.as_str() {
            "/dev/stdout" => Sink::Stdout,
            "/dev/stderr" => Sink::Stderr,
            _ => match context
                .files
                .create(&context.resolve(name), Create::Truncate)
            {
                Ok(file) => Sink::File(file),
                Err(error) => {
                    context.error(format_args!(
                        "couldn't open file {name}: {}",
                        describe(&error)
                    ));
                    return Ok(ExitStatus::new(4));
                }
            },
        };
        sinks.push((sink, false));
    }
    let mut sed = Sed {
        script: &script,
        quiet: quiet || script.quiet,
        separate,
        in_place,
        delimiter,
        unbuffered,
        line_length,
        names,
        next_name: 0,
        current_name: String::new(),
        reader: None,
        from_stdin: false,
        opened: false,
        lines: Lines::new(),
        ahead: Vec::new(),
        has_ahead: false,
        pattern: Vec::new(),
        newline: true,
        hold: Vec::new(),
        hold_newline: true,
        line: 0,
        replaced: false,
        last_regex: None,
        ranges: script
            .commands
            .iter()
            .map(|command| initial(&command.selector))
            .collect(),
        appended: Vec::new(),
        readers: HashMap::new(),
        editing: None,
        main_missing: false,
        sinks,
        status: ExitStatus::SUCCESS,
    };
    // 파일을 따로 다루지 않을 때는 첫 줄을 미리 읽어 둔다.
    if !sed.separate && sed.open_next(context)? {
        sed.fill(context)?;
    }
    let outcome = sed.run(context);
    let code = match outcome {
        Ok(code) => code,
        Err(Stop::Io(error)) => {
            // 고쳐 쓰던 임시 파일은 남기지 않는다.
            if let Some(editing) = sed.editing.take() {
                drop(editing.writer);
                let _ = context.files.remove_file(&editing.temporary);
            }
            return Err(error);
        }
        Err(Stop::Failed(message)) => {
            context.error(format_args!("{message}"));
            // 하다 만 결과로 원본을 덮지 않는다.
            if let Some(editing) = sed.editing.take() {
                drop(editing.writer);
                let _ = context.files.remove_file(&editing.temporary);
            }
            1
        }
    };
    sed.flush_appended(context)?;
    sed.finish_editing(context)?;
    for (sink, _) in &mut sed.sinks {
        if let Sink::File(file) = sink {
            file.flush()?;
        }
    }
    Ok(if code != 0 {
        ExitStatus::new(code)
    } else {
        sed.status
    })
}
