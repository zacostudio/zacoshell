//! `diff`: 두 파일이나 두 디렉터리를 줄 단위로 견준다.

use std::collections::HashMap;
use std::io;
use std::time::SystemTime;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::calendar::DateTime;
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::pattern::{Pattern, PatternPiece};

use super::{text, unix};
use crate::application::{Tool, ToolContext};
use crate::domain::diff::{Change, compare};
use crate::domain::options::{Mode, Spec};
use crate::domain::path::{base_name, join};
use crate::domain::port::Kind;

pub(crate) const TOOL: Tool = Tool {
    name: "diff",
    run,
    help: "\
Usage: diff [OPTION]... FILES
Compare FILES line by line.

Mandatory arguments to long options are mandatory for short options too.
      --normal                  output a normal diff (the default)
  -q, --brief                   report only when files differ
  -s, --report-identical-files  report when two files are the same
  -c, -C NUM, --context[=NUM]   output NUM (default 3) lines of copied context
  -u, -U NUM, --unified[=NUM]   output NUM (default 3) lines of unified context
  -e, --ed                      output an ed script
  -n, --rcs                     output an RCS format diff
  -y, --side-by-side            output in two columns
  -W, --width=NUM               output at most NUM (default 130) print columns
      --left-column             output only the left column of common lines
      --suppress-common-lines   do not output common lines

  -p, --show-c-function         show which C function each change is in
  -F, --show-function-line=RE   show the most recent line matching RE
      --label LABEL             use LABEL instead of file name and timestamp
                                  (can be repeated)

  -t, --expand-tabs             expand tabs to spaces in output
  -T, --initial-tab             make tabs line up by prepending a tab
      --tabsize=NUM             tab stops every NUM (default 8) print columns
      --suppress-blank-empty    suppress space or tab before empty output lines
  -l, --paginate                pass output through 'pr' to paginate it

  -r, --recursive                 recursively compare any subdirectories found
      --no-dereference            don't follow symbolic links
  -N, --new-file                  treat absent files as empty
      --unidirectional-new-file   treat absent first files as empty
      --ignore-file-name-case     ignore case when comparing file names
      --no-ignore-file-name-case  consider case when comparing file names
  -x, --exclude=PAT               exclude files that match PAT
  -X, --exclude-from=FILE         exclude files that match any pattern in FILE
  -S, --starting-file=FILE        start with FILE when comparing directories
      --from-file=FILE1           compare FILE1 to all operands;
                                    FILE1 can be a directory
      --to-file=FILE2             compare all operands to FILE2;
                                    FILE2 can be a directory

  -i, --ignore-case               ignore case differences in file contents
  -E, --ignore-tab-expansion      ignore changes due to tab expansion
  -Z, --ignore-trailing-space     ignore white space at line end
  -b, --ignore-space-change       ignore changes in the amount of white space
  -w, --ignore-all-space          ignore all white space
  -B, --ignore-blank-lines        ignore changes where lines are all blank
  -I, --ignore-matching-lines=RE  ignore changes where all lines match RE

  -a, --text                      treat all files as text
      --strip-trailing-cr         strip trailing carriage return on input
      --binary                    read and write data in binary mode

  -D, --ifdef=NAME                output merged file with '#ifdef NAME' diffs
      --GTYPE-group-format=GFMT   format GTYPE input groups with GFMT
      --line-format=LFMT          format all input lines with LFMT
      --LTYPE-line-format=LFMT    format LTYPE input lines with LFMT
    These format options provide fine-grained control over the output
      of diff, generalizing -D/--ifdef.
    LTYPE is 'old', 'new', or 'unchanged'.  GTYPE is LTYPE or 'changed'.
    GFMT (only) may contain:
      %<  lines from FILE1
      %>  lines from FILE2
      %=  lines common to FILE1 and FILE2
      %[-][WIDTH][.[PREC]]{doxX}LETTER  printf-style spec for LETTER
        LETTERs are as follows for new group, lower case for old group:
          F  first line number
          L  last line number
          N  number of lines = L-F+1
          E  F-1
          M  L+1
      %(A=B?T:E)  if A equals B then T else E
    LFMT (only) may contain:
      %L  contents of line
      %l  contents of line, excluding any trailing newline
      %[-][WIDTH][.[PREC]]{doxX}n  printf-style spec for input line number
    Both GFMT and LFMT may contain:
      %%  %
      %c'C'  the single character C
      %c'\\OOO'  the character with octal code OOO
      C    the character C (other characters represent themselves)

  -d, --minimal            try hard to find a smaller set of changes
      --horizon-lines=NUM  keep NUM lines of the common prefix and suffix
      --speed-large-files  assume large files and many scattered small changes
      --color[=WHEN]       color output; WHEN is 'never', 'always', or 'auto';
                             plain --color means --color='auto'
      --palette=PALETTE    the colors to use when --color is active; PALETTE is
                             a colon-separated list of terminfo capabilities

      --help               display this help and exit
  -v, --version            output version information and exit

FILES are 'FILE1 FILE2' or 'DIR1 DIR2' or 'DIR FILE' or 'FILE DIR'.
If --from-file or --to-file is given, there are no restrictions on FILE(s).
If a FILE is '-', read standard input.
Exit status is 0 if inputs are the same, 1 if different, 2 if trouble.
",
    usage_status: 2,
};

const SPECS: &[Spec] = &[
    Spec::long("normal"),
    Spec::new("q", "brief"),
    Spec::new("s", "report-identical-files"),
    Spec::short("c"),
    Spec::long("context").optional(),
    Spec::short("C").value(),
    Spec::short("u"),
    Spec::long("unified").optional(),
    Spec::short("U").value(),
    Spec::new("e", "ed"),
    Spec::new("n", "rcs"),
    Spec::new("p", "show-c-function"),
    Spec::new("L", "label").value(),
    Spec::new("r", "recursive"),
    Spec::new("N", "new-file"),
    Spec::long("unidirectional-new-file"),
    Spec::long("no-dereference"),
    Spec::new("x", "exclude").value(),
    Spec::new("i", "ignore-case"),
    Spec::new("E", "ignore-tab-expansion"),
    Spec::new("Z", "ignore-trailing-space"),
    Spec::new("b", "ignore-space-change"),
    Spec::new("w", "ignore-all-space"),
    Spec::new("B", "ignore-blank-lines"),
    Spec::new("a", "text"),
    Spec::long("strip-trailing-cr"),
    Spec::long("binary"),
    Spec::new("d", "minimal"),
    Spec::new("H", "speed-large-files"),
    Spec::long("color").optional(),
];

const SAME: u8 = 0;
const DIFFERENT: u8 = 1;
const TROUBLE: u8 = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    Normal,
    Unified,
    Context,
    Ed,
    Rcs,
}

struct Options {
    style: Style,
    context: usize,
    brief: bool,
    report_identical: bool,
    recursive: bool,
    new_file: bool,
    new_first_file: bool,
    text: bool,
    ignore_case: bool,
    ignore_all_space: bool,
    ignore_space_change: bool,
    ignore_trailing_space: bool,
    ignore_tab_expansion: bool,
    ignore_blank_lines: bool,
    strip_cr: bool,
    show_function: bool,
    labels: Vec<String>,
    excluded: Vec<Pattern>,
    /// 디렉터리를 견줄 때 파일마다 앞에 적는 명령 (`diff -r`).
    command: String,
}

impl Options {
    fn ignores_content(&self) -> bool {
        self.ignore_case
            || self.ignore_all_space
            || self.ignore_space_change
            || self.ignore_trailing_space
            || self.ignore_tab_expansion
            || self.ignore_blank_lines
            || self.strip_cr
    }
}

/// 견줄 한쪽 파일.
struct Side {
    name: String,
    data: Vec<u8>,
    /// 줄마다 (시작, 끝). 줄바꿈은 들어 있지 않다.
    lines: Vec<(usize, usize)>,
    /// 마지막 줄이 줄바꿈 없이 끝났다.
    incomplete: bool,
    stamp: SystemTime,
}

impl Side {
    fn new(name: &str, data: Vec<u8>, stamp: SystemTime) -> Self {
        let mut lines = Vec::new();
        let mut start = 0;
        for (index, byte) in data.iter().enumerate() {
            if *byte == b'\n' {
                lines.push((start, index));
                start = index + 1;
            }
        }
        let incomplete = start < data.len();
        if incomplete {
            lines.push((start, data.len()));
        }
        Self {
            name: name.to_string(),
            data,
            lines,
            incomplete,
            stamp,
        }
    }

    fn line(&self, index: usize) -> &[u8] {
        let (start, end) = self.lines[index];
        &self.data[start..end]
    }

    fn unfinished(&self, index: usize) -> bool {
        self.incomplete && index + 1 == self.lines.len()
    }

    /// 줄 하나를 `prefix`를 붙여 적는다.
    fn print(&self, out: &mut Vec<u8>, prefix: &str, index: usize) {
        out.extend_from_slice(prefix.as_bytes());
        out.extend_from_slice(self.line(index));
        out.push(b'\n');
        if self.unfinished(index) {
            out.extend_from_slice(b"\\ No newline at end of file\n");
        }
    }
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | 0x0b | 0x0c)
}

/// 견줄 때 쓰는 줄의 모습: 무시하기로 한 차이를 지운 것.
fn canonical(line: &[u8], unfinished: bool, options: &Options) -> Vec<u8> {
    let mut line = line;
    if options.strip_cr && line.last() == Some(&b'\r') {
        line = &line[..line.len() - 1];
    }
    let mut key: Vec<u8> = if options.ignore_all_space {
        line.iter()
            .copied()
            .filter(|byte| !is_space(*byte))
            .collect()
    } else if options.ignore_space_change {
        let mut key = Vec::with_capacity(line.len());
        let mut gap = false;
        for byte in line {
            if is_space(*byte) {
                gap = true;
            } else {
                if gap {
                    key.push(b' ');
                    gap = false;
                }
                key.push(*byte);
            }
        }
        key
    } else {
        let mut key = Vec::with_capacity(line.len());
        if options.ignore_tab_expansion {
            for byte in line {
                if *byte == b'\t' {
                    let fill = 8 - key.len() % 8;
                    key.resize(key.len() + fill, b' ');
                } else {
                    key.push(*byte);
                }
            }
        } else {
            key.extend_from_slice(line);
        }
        if options.ignore_trailing_space {
            while key.last().is_some_and(|byte| is_space(*byte)) {
                key.pop();
            }
        }
        key
    };
    if options.ignore_case {
        key.make_ascii_lowercase();
    }
    // 줄바꿈 없이 끝난 줄은 같은 글이라도 다른 줄이다. 줄 끝의 공백을 무시할 때는 같게 본다.
    if unfinished
        && !(options.ignore_all_space
            || options.ignore_space_change
            || options.ignore_trailing_space)
    {
        key.push(b'\n');
    }
    key
}

fn blank(line: &[u8], options: &Options) -> bool {
    let line = match line.split_last() {
        Some((b'\r', rest)) if options.strip_cr => rest,
        _ => line,
    };
    if options.ignore_all_space {
        line.iter().all(|byte| is_space(*byte))
    } else {
        line.is_empty()
    }
}

/// `a,b` (b가 a보다 클 때) 또는 `b`. 줄 번호는 1부터다.
fn range(first: usize, last: usize) -> String {
    if last > first {
        format!("{first},{last}")
    } else {
        last.to_string()
    }
}

fn unified_range(first: usize, count: usize) -> String {
    match count {
        0 => format!("{first},0"),
        1 => (first + 1).to_string(),
        _ => format!("{},{count}", first + 1),
    }
}

struct Report<'a> {
    options: &'a Options,
    left: &'a Side,
    right: &'a Side,
    script: &'a [Change],
    /// `-B`로 무시하는 차이인가.
    ignored: &'a [bool],
}

impl Report<'_> {
    fn normal(&self, out: &mut Vec<u8>) {
        for (change, ignored) in self.script.iter().zip(self.ignored) {
            if *ignored {
                continue;
            }
            let letter = match (change.deleted, change.inserted) {
                (0, _) => 'a',
                (_, 0) => 'd',
                _ => 'c',
            };
            out.extend_from_slice(
                format!(
                    "{}{letter}{}\n",
                    range(change.line0 + 1, change.line0 + change.deleted),
                    range(change.line1 + 1, change.line1 + change.inserted)
                )
                .as_bytes(),
            );
            for index in change.line0..change.line0 + change.deleted {
                self.left.print(out, "< ", index);
            }
            if letter == 'c' {
                out.extend_from_slice(b"---\n");
            }
            for index in change.line1..change.line1 + change.inserted {
                self.right.print(out, "> ", index);
            }
        }
    }

    fn ed(&self, out: &mut Vec<u8>, complaints: &mut Vec<String>) {
        for (change, ignored) in self.script.iter().zip(self.ignored).rev() {
            if *ignored {
                continue;
            }
            let first = change.line0 + 1;
            let last = change.line0 + change.deleted;
            let command = match (change.deleted, change.inserted) {
                (0, _) => format!("{last}a\n"),
                (_, 0) => format!("{}d\n", range(first, last)),
                _ => format!("{}c\n", range(first, last)),
            };
            out.extend_from_slice(command.as_bytes());
            if change.inserted == 0 {
                continue;
            }
            let mut inserting = true;
            for index in change.line1..change.line1 + change.inserted {
                if !inserting {
                    out.extend_from_slice(b"a\n");
                }
                if self.right.line(index) == b"." {
                    // 점만 있는 줄은 ed에게 입력의 끝이다. 점 둘로 넣고 하나를 지운다.
                    out.extend_from_slice(b"..\n.\ns/.//\n");
                    inserting = false;
                } else {
                    out.extend_from_slice(self.right.line(index));
                    out.push(b'\n');
                    inserting = true;
                    if self.right.unfinished(index) {
                        complaints
                            .push(format!("{}: No newline at end of file\n", self.right.name));
                    }
                }
            }
            if inserting {
                out.extend_from_slice(b".\n");
            }
        }
    }

    fn rcs(&self, out: &mut Vec<u8>) {
        for (change, ignored) in self.script.iter().zip(self.ignored) {
            if *ignored {
                continue;
            }
            if change.deleted > 0 {
                out.extend_from_slice(
                    format!("d{} {}\n", change.line0 + 1, change.deleted).as_bytes(),
                );
            }
            if change.inserted > 0 {
                out.extend_from_slice(
                    format!("a{} {}\n", change.line0 + change.deleted, change.inserted).as_bytes(),
                );
                for index in change.line1..change.line1 + change.inserted {
                    out.extend_from_slice(self.right.line(index));
                    if !self.right.unfinished(index) {
                        out.push(b'\n');
                    }
                }
            }
        }
    }

    /// 문맥을 함께 보여 줄 때 한 묶음으로 적을 차이들: 사이가 가까우면 묶는다.
    fn groups(&self) -> Vec<(usize, usize)> {
        let context = self.options.context;
        let mut groups = Vec::new();
        let mut start = 0;
        while start < self.script.len() {
            let mut end = start;
            while end + 1 < self.script.len() {
                let top = self.script[end].line0 + self.script[end].deleted;
                let limit = if self.ignored[end] || self.ignored[end + 1] {
                    context
                } else {
                    2 * context + 1
                };
                if self.script[end + 1].line0 - top >= limit {
                    break;
                }
                end += 1;
            }
            if self.ignored[start..=end].iter().any(|ignored| !ignored) {
                groups.push((start, end));
            }
            start = end + 1;
        }
        groups
    }

    /// 묶음이 보여 줄 줄의 범위: (왼쪽 처음, 왼쪽 끝 다음, 오른쪽 처음, 오른쪽 끝 다음).
    fn window(&self, first: &Change, last: &Change) -> (usize, usize, usize, usize) {
        let context = self.options.context;
        (
            first.line0.saturating_sub(context),
            (last.line0 + last.deleted + context).min(self.left.lines.len()),
            first.line1.saturating_sub(context),
            (last.line1 + last.inserted + context).min(self.right.lines.len()),
        )
    }

    /// `before`번째 줄 앞에서 가장 가까운 함수 머리 줄 (`-p`).
    fn function(&self, before: usize) -> String {
        if !self.options.show_function {
            return String::new();
        }
        for index in (0..before).rev() {
            let line = self.left.line(index);
            if line
                .first()
                .is_some_and(|byte| byte.is_ascii_alphabetic() || matches!(byte, b'$' | b'_'))
            {
                let shown = &line[..line.len().min(40)];
                let shown = String::from_utf8_lossy(shown);
                return format!(" {}", shown.trim_end());
            }
        }
        String::new()
    }

    fn header(&self, out: &mut Vec<u8>, context: &ToolContext<'_>, marks: [&str; 2]) {
        for (index, side) in [self.left, self.right].into_iter().enumerate() {
            let line = match self.options.labels.get(index) {
                Some(label) => format!("{} {label}\n", marks[index]),
                None => {
                    let (seconds, nanos) = unix::epoch(side.stamp);
                    let moment = DateTime::new(seconds, context.clock.zone_at(seconds));
                    // 옛 문맥 형식은 날짜도 옛 모습으로 적는다.
                    let stamp = if marks[0] == "***" {
                        moment.format("%a %b %e %H:%M:%S %Y")
                    } else {
                        format!(
                            "{}.{nanos:09} {}",
                            moment.format("%Y-%m-%d %H:%M:%S"),
                            moment.format("%z")
                        )
                    };
                    format!("{} {}\t{stamp}\n", marks[index], side.name)
                }
            };
            out.extend_from_slice(line.as_bytes());
        }
    }

    fn unified(&self, out: &mut Vec<u8>, context: &ToolContext<'_>) {
        let groups = self.groups();
        if groups.is_empty() {
            return;
        }
        self.header(out, context, ["---", "+++"]);
        for (start, end) in groups {
            let changes = &self.script[start..=end];
            let (first0, last0, first1, last1) = self.window(&changes[0], &changes[end - start]);
            out.extend_from_slice(
                format!(
                    "@@ -{} +{} @@{}\n",
                    unified_range(first0, last0 - first0),
                    unified_range(first1, last1 - first1),
                    self.function(first0)
                )
                .as_bytes(),
            );
            let mut at = first0;
            for change in changes {
                for index in at..change.line0 {
                    self.left.print(out, " ", index);
                }
                for index in change.line0..change.line0 + change.deleted {
                    self.left.print(out, "-", index);
                }
                for index in change.line1..change.line1 + change.inserted {
                    self.right.print(out, "+", index);
                }
                at = change.line0 + change.deleted;
            }
            for index in at..last0 {
                self.left.print(out, " ", index);
            }
        }
    }

    fn copied(&self, out: &mut Vec<u8>, context: &ToolContext<'_>) {
        let groups = self.groups();
        if groups.is_empty() {
            return;
        }
        self.header(out, context, ["***", "---"]);
        for (start, end) in groups {
            let changes = &self.script[start..=end];
            let (first0, last0, first1, last1) = self.window(&changes[0], &changes[end - start]);
            out.extend_from_slice(
                format!(
                    "***************{}\n*** {} ****\n",
                    self.function(first0),
                    range(first0 + 1, last0)
                )
                .as_bytes(),
            );
            if changes.iter().any(|change| change.deleted > 0) {
                let mut next = changes.iter().peekable();
                for index in first0..last0 {
                    while next
                        .peek()
                        .is_some_and(|change| change.line0 + change.deleted <= index)
                    {
                        next.next();
                    }
                    let prefix = match next.peek() {
                        Some(change) if change.line0 <= index => {
                            if change.inserted > 0 {
                                "! "
                            } else {
                                "- "
                            }
                        }
                        _ => "  ",
                    };
                    self.left.print(out, prefix, index);
                }
            }
            out.extend_from_slice(format!("--- {} ----\n", range(first1 + 1, last1)).as_bytes());
            if changes.iter().any(|change| change.inserted > 0) {
                let mut next = changes.iter().peekable();
                for index in first1..last1 {
                    while next
                        .peek()
                        .is_some_and(|change| change.line1 + change.inserted <= index)
                    {
                        next.next();
                    }
                    let prefix = match next.peek() {
                        Some(change) if change.line1 <= index => {
                            if change.deleted > 0 {
                                "! "
                            } else {
                                "+ "
                            }
                        }
                        _ => "  ",
                    };
                    self.right.print(out, prefix, index);
                }
            }
        }
    }
}

/// 한쪽 파일을 읽는다. 없는 파일을 빈 파일로 치기로 했으면 (`-N`) 그렇게 한다.
fn load(
    context: &mut ToolContext<'_>,
    name: &str,
    absent: bool,
) -> io::Result<Result<Side, io::Error>> {
    if absent {
        return Ok(Ok(Side::new(name, Vec::new(), SystemTime::UNIX_EPOCH)));
    }
    let stamp = if name == "-" {
        context.clock.now()
    } else {
        match context.files.metadata(&context.resolve(name)) {
            Ok(metadata) => metadata.modified,
            Err(error) => return Ok(Err(error)),
        }
    };
    match text::read_all(context, name) {
        Ok(data) => Ok(Ok(Side::new(name, data, stamp))),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Err(error),
        Err(error) => Ok(Err(error)),
    }
}

/// 두 파일을 견주고 결과를 적는다. 종료 상태(0 같음, 1 다름, 2 문제)를 돌려준다.
fn compare_files(
    context: &mut ToolContext<'_>,
    options: &Options,
    names: [&str; 2],
    absent: [bool; 2],
    nested: bool,
) -> io::Result<u8> {
    let mut sides = Vec::new();
    let mut trouble = false;
    for index in 0..2 {
        match load(context, names[index], absent[index])? {
            Ok(side) => sides.push(side),
            Err(error) => {
                context.error(format_args!("{}: {}", names[index], describe(&error)));
                trouble = true;
            }
        }
    }
    if trouble {
        return Ok(TROUBLE);
    }
    let (left, right) = (&sides[0], &sides[1]);
    let identical = |context: &mut ToolContext<'_>| -> io::Result<u8> {
        if options.report_identical {
            let line = format!("Files {} and {} are identical\n", names[0], names[1]);
            context.stdout.write_all(line.as_bytes())?;
        }
        Ok(SAME)
    };
    if left.data == right.data {
        return identical(context);
    }
    let differ = |context: &mut ToolContext<'_>| -> io::Result<u8> {
        let line = format!("Files {} and {} differ\n", names[0], names[1]);
        context.stdout.write_all(line.as_bytes())?;
        Ok(DIFFERENT)
    };
    if options.brief && (!options.ignores_content() || !options.text) && {
        let binary = |side: &Side| side.data[..side.data.len().min(32 * 1024)].contains(&0);
        !options.ignores_content() || binary(left) || binary(right)
    } {
        return differ(context);
    }
    let binary = |side: &Side| side.data[..side.data.len().min(32 * 1024)].contains(&0);
    if !options.text && (binary(left) || binary(right)) {
        let line = format!("Binary files {} and {} differ\n", names[0], names[1]);
        context.stdout.write_all(line.as_bytes())?;
        return Ok(DIFFERENT);
    }

    // 같은 줄에 같은 번호를 붙인다.
    let mut classes: HashMap<Vec<u8>, u32> = HashMap::new();
    let mut numbered = |side: &Side| -> Vec<u32> {
        (0..side.lines.len())
            .map(|index| {
                let key = canonical(side.line(index), side.unfinished(index), options);
                let next = classes.len() as u32;
                *classes.entry(key).or_insert(next)
            })
            .collect()
    };
    let (numbers0, numbers1) = (numbered(left), numbered(right));
    // 바이트까지 똑같은 앞뒤 줄은 견주지 않는다. 문맥으로 보여 줄 만큼은 남겨 둔다 (GNU와 같다).
    let raw_same = |index0: usize, index1: usize| {
        left.line(index0) == right.line(index1)
            && left.unfinished(index0) == right.unfinished(index1)
    };
    let shorter = left.lines.len().min(right.lines.len());
    let mut prefix = 0;
    while prefix < shorter && raw_same(prefix, prefix) {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < shorter - prefix
        && raw_same(
            left.lines.len() - 1 - suffix,
            right.lines.len() - 1 - suffix,
        )
    {
        suffix += 1;
    }
    let horizon = match options.style {
        Style::Unified | Style::Context => options.context,
        _ => 0,
    };
    let script = compare(
        &numbers0,
        &numbers1,
        prefix.saturating_sub(horizon),
        suffix.saturating_sub(horizon),
    );
    let ignored: Vec<bool> = script
        .iter()
        .map(|change| {
            options.ignore_blank_lines
                && (change.line0..change.line0 + change.deleted)
                    .all(|index| blank(left.line(index), options))
                && (change.line1..change.line1 + change.inserted)
                    .all(|index| blank(right.line(index), options))
        })
        .collect();
    if ignored.iter().all(|ignored| *ignored) {
        return identical(context);
    }
    if options.brief {
        return differ(context);
    }
    let report = Report {
        options,
        left,
        right,
        script: &script,
        ignored: &ignored,
    };
    let mut out = Vec::new();
    let mut complaints = Vec::new();
    match options.style {
        Style::Normal => report.normal(&mut out),
        Style::Unified => report.unified(&mut out, context),
        Style::Context => report.copied(&mut out, context),
        Style::Ed => report.ed(&mut out, &mut complaints),
        Style::Rcs => report.rcs(&mut out),
    }
    if nested && !out.is_empty() {
        let line = format!("{} {} {}\n", options.command, names[0], names[1]);
        context.stdout.write_all(line.as_bytes())?;
    }
    context.stdout.write_all(&out)?;
    // ed 스크립트로는 줄바꿈 없는 끝을 나타낼 수 없다. 알리고 문제로 친다.
    let troubled = !complaints.is_empty();
    if troubled {
        context.stdout.flush()?;
    }
    for complaint in complaints {
        context.error(format_args!("{complaint}"));
    }
    Ok(if troubled { TROUBLE } else { DIFFERENT })
}

fn kind_name(kind: Kind, size: u64) -> &'static str {
    match kind {
        Kind::Directory => "directory",
        Kind::Link => "symbolic link",
        Kind::Character => "character special file",
        Kind::Pipe => "fifo",
        Kind::Socket => "socket",
        Kind::File if size == 0 => "regular empty file",
        Kind::File => "regular file",
    }
}

/// 두 디렉터리를 견준다. 한쪽이 없으면 (`-N`) 빈 디렉터리로 친다.
///
/// `above`는 여기까지 내려오며 지난 디렉터리들의 실제 경로다. 링크가 위쪽을 가리켜 끝없이 도는 것을 막는다.
fn compare_directories(
    context: &mut ToolContext<'_>,
    options: &Options,
    names: [&str; 2],
    absent: [bool; 2],
    above: &mut Vec<String>,
) -> io::Result<u8> {
    let mut status = SAME;
    // 두 쪽이 같은 디렉터리일 수 있으므로, 둘 다 위쪽과 견준 뒤에 적어 둔다.
    let mut reals = Vec::new();
    for index in 0..2 {
        if absent[index] {
            continue;
        }
        if let Ok(real) = context.files.canonical(&context.resolve(names[index])) {
            if above.contains(&real) {
                context.error(format_args!("{}: recursive directory loop", names[index]));
                return Ok(TROUBLE);
            }
            reals.push(real);
        }
    }
    let entered = reals.len();
    above.append(&mut reals);
    let result = compare_listed(context, options, names, absent, above);
    above.truncate(above.len() - entered);
    status = status.max(result?);
    Ok(status)
}

fn compare_listed(
    context: &mut ToolContext<'_>,
    options: &Options,
    names: [&str; 2],
    absent: [bool; 2],
    above: &mut Vec<String>,
) -> io::Result<u8> {
    let mut status = SAME;
    let mut listed: [Vec<String>; 2] = [Vec::new(), Vec::new()];
    for index in 0..2 {
        if absent[index] {
            continue;
        }
        match context.files.read_directory(&context.resolve(names[index])) {
            Ok(entries) => listed[index] = entries.into_iter().map(|entry| entry.name).collect(),
            Err(error) => {
                context.error(format_args!("{}: {}", names[index], describe(&error)));
                return Ok(TROUBLE);
            }
        }
    }
    let mut all: Vec<&String> = listed[0].iter().chain(&listed[1]).collect();
    all.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    all.dedup();
    for name in all {
        context.check()?;
        if options.excluded.iter().any(|pattern| pattern.matches(name)) {
            continue;
        }
        let paths = [join(names[0], name), join(names[1], name)];
        let mut found = [None, None];
        for index in 0..2 {
            if listed[index].contains(name) {
                found[index] = context
                    .files
                    .metadata(&context.resolve(&paths[index]))
                    .ok()
                    .map(|metadata| (metadata.kind, metadata.size));
            }
        }
        let result = match found {
            [Some((Kind::Directory, _)), Some((Kind::Directory, _))] => {
                if options.recursive {
                    compare_directories(
                        context,
                        options,
                        [&paths[0], &paths[1]],
                        [false, false],
                        above,
                    )?
                } else {
                    let line = format!("Common subdirectories: {} and {}\n", paths[0], paths[1]);
                    context.stdout.write_all(line.as_bytes())?;
                    SAME
                }
            }
            [Some((kind0, size0)), Some((kind1, size1))]
                if (kind0 == Kind::Directory) != (kind1 == Kind::Directory) =>
            {
                let line = format!(
                    "File {} is a {} while file {} is a {}\n",
                    paths[0],
                    kind_name(kind0, size0),
                    paths[1],
                    kind_name(kind1, size1)
                );
                context.stdout.write_all(line.as_bytes())?;
                DIFFERENT
            }
            [Some(_), Some(_)] => compare_files(
                context,
                options,
                [&paths[0], &paths[1]],
                [false, false],
                true,
            )?,
            [here, there] => {
                let only = usize::from(here.is_none());
                let fill = options.new_file || options.new_first_file && only == 1;
                let directory = matches!(here.or(there), Some((Kind::Directory, _)));
                let absent = [only == 1, only == 0];
                if fill && !directory {
                    compare_files(context, options, [&paths[0], &paths[1]], absent, true)?
                } else if fill && options.recursive {
                    compare_directories(context, options, [&paths[0], &paths[1]], absent, above)?
                } else {
                    let line = format!("Only in {}: {name}\n", names[only]);
                    context.stdout.write_all(line.as_bytes())?;
                    DIFFERENT
                }
            }
        };
        status = status.max(result);
    }
    Ok(status)
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let mut options = Options {
        style: Style::Normal,
        context: 3,
        brief: false,
        report_identical: false,
        recursive: false,
        new_file: false,
        new_first_file: false,
        text: false,
        ignore_case: false,
        ignore_all_space: false,
        ignore_space_change: false,
        ignore_trailing_space: false,
        ignore_tab_expansion: false,
        ignore_blank_lines: false,
        strip_cr: false,
        show_function: false,
        labels: Vec::new(),
        excluded: Vec::new(),
        command: String::new(),
    };
    let mut chosen: Option<Style> = None;
    for (name, value) in &parsed.options {
        let style = match *name {
            "normal" => Some(Style::Normal),
            "context" | "c" | "C" => Some(Style::Context),
            "unified" | "u" | "U" => Some(Style::Unified),
            "ed" => Some(Style::Ed),
            "rcs" => Some(Style::Rcs),
            _ => None,
        };
        if let Some(style) = style {
            if chosen.is_some_and(|chosen| chosen != style) {
                return Ok(context.usage_error(format_args!("conflicting output style options")));
            }
            chosen = Some(style);
            options.style = style;
            if let Some(value) = value {
                match value.parse() {
                    Ok(lines) => options.context = lines,
                    Err(_) => {
                        return Ok(
                            context.usage_error(format_args!("invalid context length '{value}'"))
                        );
                    }
                }
            }
            continue;
        }
        let value = value.as_deref().unwrap_or("");
        match *name {
            "brief" => options.brief = true,
            "report-identical-files" => options.report_identical = true,
            "recursive" => options.recursive = true,
            "new-file" => options.new_file = true,
            "unidirectional-new-file" => options.new_first_file = true,
            "text" => options.text = true,
            "ignore-case" => options.ignore_case = true,
            "ignore-all-space" => options.ignore_all_space = true,
            "ignore-space-change" => options.ignore_space_change = true,
            "ignore-trailing-space" => options.ignore_trailing_space = true,
            "ignore-tab-expansion" => options.ignore_tab_expansion = true,
            "ignore-blank-lines" => options.ignore_blank_lines = true,
            "strip-trailing-cr" => options.strip_cr = true,
            "show-c-function" => options.show_function = true,
            "label" => options.labels.push(value.to_string()),
            "exclude" => options
                .excluded
                .push(Pattern::new(&[PatternPiece::pattern(value)])),
            _ => {}
        }
    }
    if options.show_function && options.style == Style::Normal {
        options.style = Style::Context;
    }
    match parsed.operands.len() {
        0 => {
            return Ok(context.usage_error(format_args!("missing operand after 'diff'")));
        }
        1 => {
            return Ok(context.usage_error(format_args!(
                "missing operand after '{}'",
                parsed.operands[0]
            )));
        }
        2 => {}
        _ => {
            return Ok(context.usage_error(format_args!("extra operand '{}'", parsed.operands[2])));
        }
    }
    // 디렉터리 안의 파일마다 앞에 적을 명령: 받은 옵션을 그대로 옮긴다.
    let mut words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    for operand in parsed.operands.iter().rev() {
        if let Some(at) = words.iter().rposition(|word| word == operand) {
            words.remove(at);
        }
    }
    words.retain(|word| *word != "--");
    // 쉘이 달리 읽을 글자가 든 것은 따옴표로 감싼다.
    let quoted = |word: &str| {
        if !word.is_empty()
            && word
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_./+=-:,@%^".contains(&byte))
        {
            word.to_string()
        } else {
            format!("'{}'", word.replace('\'', "'\\''"))
        }
    };
    options.command = std::iter::once("diff".to_string())
        .chain(words.into_iter().map(quoted))
        .collect::<Vec<_>>()
        .join(" ");

    let names = [parsed.operands[0].as_str(), parsed.operands[1].as_str()];
    let mut kinds = [None, None];
    let mut absent = [false, false];
    let mut trouble = false;
    for index in 0..2 {
        if names[index] == "-" {
            kinds[index] = Some(Kind::File);
            continue;
        }
        match context.files.metadata(&context.resolve(names[index])) {
            Ok(metadata) => kinds[index] = Some(metadata.kind),
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    && (options.new_file || options.new_first_file && index == 0) =>
            {
                absent[index] = true;
            }
            Err(error) => {
                context.error(format_args!("{}: {}", names[index], describe(&error)));
                trouble = true;
            }
        }
    }
    if trouble {
        return Ok(ExitStatus::new(TROUBLE));
    }
    let status = match kinds {
        [Some(Kind::Directory), Some(Kind::Directory)] => {
            compare_directories(context, &options, names, absent, &mut Vec::new())?
        }
        [Some(Kind::Directory), _] | [_, Some(Kind::Directory)] => {
            // 디렉터리와 파일: 디렉터리 안의 같은 이름의 파일과 견준다.
            let directory = usize::from(kinds[1] == Some(Kind::Directory));
            let file = names[1 - directory];
            if file == "-" {
                context.error(format_args!("cannot compare '-' to a directory"));
                return Ok(ExitStatus::new(TROUBLE));
            }
            let inside = join(names[directory], &base_name(file));
            let mut pair = names;
            pair[directory] = &inside;
            if let Err(error) = context.files.metadata(&context.resolve(&inside)) {
                context.error(format_args!("{inside}: {}", describe(&error)));
                return Ok(ExitStatus::new(TROUBLE));
            }
            compare_files(context, &options, pair, absent, false)?
        }
        _ => compare_files(context, &options, names, absent, false)?,
    };
    Ok(ExitStatus::new(status))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_are_written_like_gnu() {
        assert_eq!(range(2, 2), "2");
        assert_eq!(range(2, 5), "2,5");
        assert_eq!(range(3, 2), "2");
        assert_eq!(unified_range(0, 5), "1,5");
        assert_eq!(unified_range(7, 1), "8");
        assert_eq!(unified_range(12, 0), "12,0");
    }

    #[test]
    fn files_split_into_lines() {
        let side = Side::new("x", b"a\n\nb".to_vec(), SystemTime::UNIX_EPOCH);
        assert_eq!(side.lines.len(), 3);
        assert_eq!(side.line(1), b"");
        assert!(side.unfinished(2) && !side.unfinished(1));
        let mut out = Vec::new();
        side.print(&mut out, "> ", 2);
        assert_eq!(out, b"> b\n\\ No newline at end of file\n");
        assert!(
            Side::new("x", Vec::new(), SystemTime::UNIX_EPOCH)
                .lines
                .is_empty()
        );
    }
}
