//! `find`: 디렉터리를 내려가며 조건에 맞는 파일을 찾는다.

use std::io;
use std::time::SystemTime;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::calendar::DateTime;
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::pattern::{Pattern, PatternPiece};
use zacosh_kernel::domain::regex::{Regex, Syntax};

use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::path::{base_name, directory_name, join};
use crate::domain::port::{BLOCK, Create, FileIdentity, Kind, Metadata};

pub(crate) const TOOL: Tool = Tool {
    name: "find",
    run,
    help: "\
Usage: find [-H] [-L] [-P] [-Olevel] [-D debugopts] [path...] [expression]

Default path is the current directory; default expression is -print.
Expression may consist of: operators, options, tests, and actions.

Operators (decreasing precedence; -and is implicit where no others are given):
      ( EXPR )   ! EXPR   -not EXPR   EXPR1 -a EXPR2   EXPR1 -and EXPR2
      EXPR1 -o EXPR2   EXPR1 -or EXPR2   EXPR1 , EXPR2

Positional options (always true): -daystart -follow -regextype TYPE

Normal options (always true, specified before other expressions):
      -depth --help -maxdepth LEVELS -mindepth LEVELS -mount -noleaf
      --version -xautofs -xdev -ignore_readdir_race -noignore_readdir_race

Tests (N can be +N or -N or N):
      -amin N -anewer FILE -atime N -cmin N -cnewer FILE -ctime N -mmin N
      -mtime N -newer FILE -newerXY FILE -used N -uid N -gid N -inum N
      -empty -false -true -name PATTERN -iname PATTERN -path PATTERN
      -ipath PATTERN -wholename PATTERN -iwholename PATTERN -regex PATTERN
      -iregex PATTERN -lname PATTERN -ilname PATTERN -links N -perm [-/]MODE
      -readable -writable -executable -samefile FILE -size N[bcwkMG]
      -type [dfl] -xtype [dfl] -user NAME -group NAME -nouser -nogroup
      -fstype TYPE

Actions: -delete -print0 -printf FORMAT -fprintf FILE FORMAT -print
      -fprint0 FILE -fprint FILE -ls -fls FILE -prune -quit
      -exec COMMAND ; -exec COMMAND {} + -ok COMMAND ;
      -execdir COMMAND ; -execdir COMMAND {} + -okdir COMMAND ;

      --help     display this help and exit
      --version  output version information and exit
",
    usage_status: 1,
};

/// `-D help`가 보여 주는 것. 이 구현은 이름만 받고 진단은 적지 않는다.
const DEBUG_HELP: &str = "\
Valid arguments for -D:
exec       Show diagnostic information relating to -exec, -execdir, -ok and -okdir
opt        Show diagnostic information relating to optimisation
rates      Indicate how often each predicate succeeded
search     Navigate the directory tree verbosely
stat       Trace calls to stat(2) and lstat(2)
time       Show diagnostic information relating to time-of-day and timestamp comparisons
tree       Display the expression tree
all        Set all of the debug flags (but help)
help       Explain the various -D options
";

/// 하루와 1초를 나노초로 센 것. 시각의 비교는 모두 나노초로 한다.
const DAY: i128 = 86_400 * SECOND;
const SECOND: i128 = 1_000_000_000;

/// 1970년부터의 나노초.
fn nanoseconds(time: SystemTime) -> i128 {
    let (seconds, nanos) = super::unix::epoch(time);
    i128::from(seconds) * SECOND + i128::from(nanos)
}

/// 한 번에 실행하는 명령줄의 길이 한도. Windows의 명령줄은 32767자를 넘지 못한다.
const COMMAND_LIMIT: usize = 30_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Compare {
    Less,
    Equal,
    Greater,
}

impl Compare {
    /// `+N`, `-N`, `N`을 읽는다.
    fn parse(text: &str) -> Option<(Self, u64)> {
        let (compare, digits) = match text.as_bytes().first()? {
            b'+' => (Self::Greater, &text[1..]),
            b'-' => (Self::Less, &text[1..]),
            _ => (Self::Equal, text),
        };
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        Some((compare, digits.parse().ok()?))
    }

    fn holds(self, value: u64, wanted: u64) -> bool {
        match self {
            Self::Less => value < wanted,
            Self::Equal => value == wanted,
            Self::Greater => value > wanted,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stamp {
    Accessed,
    /// 만들어진 시각 (`-newerBY`, `-newerXB`).
    Created,
    Changed,
    Modified,
}

/// 시각이 들어야 하는 범위: `reference`보다 앞(`Less`)이거나 뒤(`Greater`)이거나, 그 뒤 `length` 안이다.
#[derive(Debug, Clone, Copy)]
struct Window {
    compare: Compare,
    reference: i128,
    length: i128,
}

impl Window {
    /// `origin`에서 `text`(`+N`, `-N`, `N`. 소수도 된다)에 `unit`을 곱한 만큼 앞을 기준으로 삼는다.
    fn parse(text: &str, origin: i128, unit: i128) -> Option<Self> {
        // `+N`은 N보다 오래된 것이므로 시각으로는 더 앞이다.
        let (compare, digits) = match text.as_bytes().first()? {
            b'+' => (Compare::Less, &text[1..]),
            b'-' => (Compare::Greater, &text[1..]),
            _ => (Compare::Equal, text),
        };
        let number = digits.as_bytes();
        if !number.iter().any(u8::is_ascii_digit)
            || !number
                .iter()
                .all(|byte| byte.is_ascii_digit() || *byte == b'.')
        {
            return None;
        }
        let back = digits.parse::<f64>().ok()? * unit as f64;
        Some(Self {
            compare,
            reference: origin.saturating_sub(back as i128),
            length: unit,
        })
    }

    /// 시각이 아니라 흐른 시간을 재는 것 (`-used`): `+N`은 N보다 길고, `-N`은 짧고, `N`은 N-1 이상이고 N보다 짧다.
    fn elapsed(text: &str, unit: i128) -> Option<Self> {
        let window = Self::parse(text, 0, unit)?;
        let length = -window.reference;
        let (compare, reference) = match window.compare {
            Compare::Less => (Compare::Greater, length),
            Compare::Greater => (Compare::Less, length),
            // 꼭 N인 것은 다음 칸에 든다.
            Compare::Equal => (Compare::Equal, length - unit - 1),
        };
        Some(Self {
            compare,
            reference,
            length: unit,
        })
    }

    fn holds(self, time: i128) -> bool {
        let after = time.saturating_sub(self.reference);
        match self.compare {
            Compare::Less => after < 0,
            Compare::Greater => after > 0,
            Compare::Equal => after > 0 && after <= self.length,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PermissionTest {
    Exact,
    All,
    Any,
}

enum Expr {
    Constant(bool),
    /// 주인(`-user`, `-uid`)이나 그룹(`-group`, `-gid`)의 번호가 맞는가.
    Owner {
        group: bool,
        compare: Compare,
        id: u64,
    },
    /// 장부에 없는 주인(`-nouser`)이나 그룹(`-nogroup`)인가.
    Unknown {
        group: bool,
    },
    Not(Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Comma(Box<Expr>, Box<Expr>),
    Name(Pattern),
    Path(Pattern),
    LinkName(Pattern),
    Regex(Box<Regex>),
    Type(Vec<char>),
    XType(Vec<char>),
    Empty,
    Size(Compare, u64, u64),
    Age(Stamp, Window),
    /// 접근 시각이 상태가 바뀐 시각보다 얼마나 뒤인가 (`-used`).
    Used(Window),
    /// 이 시각이 기준보다 뒤인가.
    Newer(Stamp, i128),
    Inode(Compare, u64),
    Permission(PermissionTest, u32),
    Readable,
    Writable,
    Executable,
    Links(Compare, u64),
    SameFile(String),
    Prune,
    Quit,
    Print(Out, u8),
    Printf(Out, String),
    /// `ls -dils`의 꼴로 적는다 (`-ls`, `-fls`).
    List(Out),
    Delete,
    Exec {
        words: Vec<String>,
        /// `+`로 끝난 꼴이면 모아 두는 자리의 번호.
        batch: Option<usize>,
        in_directory: bool,
        ask: bool,
    },
}

/// 동작이 적는 곳.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Out {
    Stdout,
    Stderr,
    /// `-fprint` 따위가 연 파일의 번호.
    File(usize),
}

/// `-fprint` 따위가 적는 파일. 같은 이름은 한 번만 연다.
struct Target {
    name: String,
    file: io::BufWriter<Box<dyn io::Write>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Follow {
    Never,
    CommandLine,
    Always,
}

struct Settings {
    follow: Follow,
    max_depth: usize,
    min_depth: usize,
    /// 디렉터리의 내용을 디렉터리보다 먼저 본다 (`-depth`, `-delete`).
    contents_first: bool,
    /// 시작점과 다른 장치의 디렉터리로는 들어가지 않는다 (`-xdev`, `-mount`).
    one_device: bool,
}

/// `-exec … {} +`가 모아 둔 인자들.
struct Batch {
    words: Vec<String>,
    names: Vec<String>,
    length: usize,
}

struct Parser<'a, 'c> {
    words: &'a [String],
    at: usize,
    context: &'a ToolContext<'c>,
    settings: Settings,
    batches: Vec<Batch>,
    targets: Vec<Target>,
    has_action: bool,
    syntax: Regextype,
    now: SystemTime,
    /// `-mtime` 따위가 세기 시작하는 시각: 하루 전이고, `-daystart` 뒤에는 오늘 0시다.
    day_start: i128,
    /// `-daystart`를 보았다.
    full_days: bool,
    /// 자리를 잘못 잡은 옵션을 알린다 (`-warn`).
    warn: bool,
    warnings: Vec<String>,
    /// 옵션이 아닌 첫 술어.
    first_test: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Regextype {
    Emacs,
    Basic,
    Extended,
}

type Parsed<T> = Result<T, String>;

/// Emacs식 정규식을 기본 정규식으로 옮겨 적는다: `+`와 `?`가 역슬래시 없이 반복 기호다.
pub(super) fn emacs_to_basic(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 4);
    let mut chars = text.chars().peekable();
    let mut in_class = false;
    while let Some(c) = chars.next() {
        if in_class {
            out.push(c);
            if c == ']' {
                in_class = false;
            }
            continue;
        }
        match c {
            '\\' => match chars.next() {
                // 역슬래시를 붙인 `+`와 `?`는 글자 그대로다.
                Some(next @ ('+' | '?')) => out.push(next),
                Some(next) => {
                    out.push('\\');
                    out.push(next);
                }
                None => out.push('\\'),
            },
            '[' => {
                in_class = true;
                out.push('[');
                // 맨 앞의 `^`와 `]`는 대괄호 식을 닫지 않는다.
                if chars.peek() == Some(&'^') {
                    out.push(chars.next().unwrap_or('^'));
                }
                if chars.peek() == Some(&']') {
                    out.push(chars.next().unwrap_or(']'));
                }
            }
            '+' | '?' => {
                out.push('\\');
                out.push(c);
            }
            other => out.push(other),
        }
    }
    out
}

impl Parser<'_, '_> {
    fn peek(&self) -> Option<&str> {
        self.words.get(self.at).map(String::as_str)
    }

    fn argument(&mut self, name: &str) -> Parsed<String> {
        let value = self
            .words
            .get(self.at)
            .ok_or_else(|| format!("missing argument to `{name}'"))?;
        self.at += 1;
        Ok(value.clone())
    }

    fn number(&mut self, name: &str) -> Parsed<(Compare, u64)> {
        let text = self.argument(name)?;
        Compare::parse(&text).ok_or_else(|| format!("invalid argument `{text}' to `{name}'"))
    }

    fn comma(&mut self) -> Parsed<Expr> {
        let mut left = self.or()?;
        while self.peek() == Some(",") {
            self.at += 1;
            let right = self.or()?;
            left = Expr::Comma(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn or(&mut self) -> Parsed<Expr> {
        let mut left = self.and()?;
        while matches!(self.peek(), Some("-o" | "-or")) {
            let operator = self.peek().unwrap_or_default().to_string();
            self.at += 1;
            if matches!(self.peek(), None | Some(")" | "," | "-o" | "-or")) {
                return Err(format!("expected an expression after '{operator}'"));
            }
            let right = self.and()?;
            left = Expr::Or(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn and(&mut self) -> Parsed<Expr> {
        if let Some(operator @ ("-o" | "-or" | "-a" | "-and" | ",")) = self.peek() {
            return Err(format!(
                "invalid expression; you have used a binary operator '{operator}' with nothing before it."
            ));
        }
        let mut left = self.not()?;
        loop {
            match self.peek() {
                None | Some(")" | "," | "-o" | "-or") => return Ok(left),
                Some("-a" | "-and") => {
                    let operator = self.peek().unwrap_or_default().to_string();
                    self.at += 1;
                    if matches!(self.peek(), None | Some(")" | "," | "-o" | "-or")) {
                        return Err(format!("expected an expression after '{operator}'"));
                    }
                }
                Some(_) => {}
            }
            let right = self.not()?;
            left = Expr::And(Box::new(left), Box::new(right));
        }
    }

    fn not(&mut self) -> Parsed<Expr> {
        match self.peek() {
            Some("!" | "-not") => {
                self.at += 1;
                if matches!(self.peek(), None | Some(")")) {
                    return Err("expected an expression after '!'".to_string());
                }
                Ok(Expr::Not(Box::new(self.not()?)))
            }
            Some("(") => {
                self.at += 1;
                if self.peek() == Some(")") {
                    return Err(
                        "invalid expression; empty parentheses are not allowed.".to_string()
                    );
                }
                let inner = self.comma()?;
                if self.peek() != Some(")") {
                    return Err("invalid expression; I was expecting to find a ')' somewhere but did not see one.".to_string());
                }
                self.at += 1;
                Ok(inner)
            }
            _ => self.primary(),
        }
    }

    fn glob(&mut self, name: &str, ignore_case: bool) -> Parsed<Pattern> {
        let text = self.argument(name)?;
        let pieces = [PatternPiece::pattern(text)];
        Ok(if ignore_case {
            Pattern::ignoring_case(&pieces)
        } else {
            Pattern::new(&pieces)
        })
    }

    /// `-fprint` 따위의 첫 인자가 가리키는 파일을 비우고 연다. 맞는 것이 없어도 파일은 생긴다.
    fn target(&mut self, name: &str) -> Parsed<Out> {
        let file = self.argument(name)?;
        match file.as_str() {
            "/dev/stdout" => return Ok(Out::Stdout),
            "/dev/stderr" => return Ok(Out::Stderr),
            _ => {}
        }
        if let Some(at) = self.targets.iter().position(|target| target.name == file) {
            return Ok(Out::File(at));
        }
        let opened = self
            .context
            .files
            .create(&self.context.resolve(&file), Create::Truncate)
            .map_err(|error| format!("'{file}': {}", describe(&error)))?;
        self.targets.push(Target {
            name: file,
            file: io::BufWriter::new(opened),
        });
        Ok(Out::File(self.targets.len() - 1))
    }

    fn age(&mut self, name: &str, stamp: Stamp, unit: i128) -> Parsed<Expr> {
        let text = self.argument(name)?;
        let origin = if unit != DAY {
            self.day_start + DAY
        } else if text.starts_with('-') {
            self.day_start + DAY - SECOND
        } else {
            self.day_start
        };
        let window = Window::parse(&text, origin, unit)
            .ok_or_else(|| format!("invalid argument `{text}' to `{name}'"))?;
        Ok(Expr::Age(stamp, window))
    }

    /// 파일의 정보. `-L`이나 `-H`가 아니면 링크 자체를 본다.
    fn reference(&self, file: &str) -> Parsed<Metadata> {
        let follow = self.settings.follow != Follow::Never;
        super::unix::look(self.context, file, follow)
            .map_err(|error| format!("'{file}': {}", describe(&error)))
    }

    /// `-newerXY`: 파일의 X 시각이 기준의 Y 시각보다 뒤인가. X와 Y는 접근(`a`), 생성(`B`), 상태(`c`),
    /// 수정(`m`)이고, Y가 `t`면 인자를 시각으로 읽는다.
    fn newer_of(&mut self, name: &str) -> Parsed<Expr> {
        let stamp = |letter: u8| match letter {
            b'a' => Some(Stamp::Accessed),
            b'B' => Some(Stamp::Created),
            b'c' => Some(Stamp::Changed),
            b'm' => Some(Stamp::Modified),
            _ => None,
        };
        let letters = &name.as_bytes()["-newer".len()..];
        let (Some(tested), of) = (stamp(letters[0]), stamp(letters[1])) else {
            return Err(format!("invalid predicate `{name}'"));
        };
        if of.is_none() && letters[1] != b't' {
            return Err(format!("invalid predicate `{name}'"));
        }
        let Some(given) = self.words.get(self.at).cloned() else {
            return Err(format!("The '{name}' test needs an argument"));
        };
        self.at += 1;
        let reference = match of {
            Some(of) => nanoseconds(stamp_of(self.context, &given, &self.reference(&given)?, of)),
            None => {
                let now = super::unix::epoch(self.now);
                let (seconds, nanos) =
                    self.context.read_date_from(&given, now).ok_or_else(|| {
                        format!("I cannot figure out how to interpret '{given}' as a date or time")
                    })?;
                i128::from(seconds) * SECOND + i128::from(nanos)
            }
        };
        Ok(Expr::Newer(tested, reference))
    }

    /// 전역 옵션이 술어 뒤에 왔으면 알린다. 그래도 옵션은 앞에 적은 것처럼 듣는다.
    fn note_position(&mut self, name: &str) {
        match name {
            "-depth"
            | "-d"
            | "-maxdepth"
            | "-mindepth"
            | "-mount"
            | "-xdev"
            | "-xautofs"
            | "-noleaf"
            | "-ignore_readdir_race"
            | "-noignore_readdir_race" => {
                if self.warn
                    && let Some(first) = &self.first_test
                {
                    self.warnings.push(format!(
                        "warning: you have specified the global option {name} after the argument {first}, but global options are not positional, i.e., {name} affects tests specified before it as well as those specified after it.  Please specify global options before other arguments."
                    ));
                }
            }
            "-daystart" | "-follow" | "-regextype" | "-warn" | "-nowarn" => {}
            _ => {
                self.first_test.get_or_insert_with(|| name.to_string());
            }
        }
    }

    fn primary(&mut self) -> Parsed<Expr> {
        let name = self.argument("")?;
        let name = name.as_str();
        self.note_position(name);
        Ok(match name {
            "-true" => Expr::Constant(true),
            "-false" => Expr::Constant(false),
            "-name" => Expr::Name(self.glob(name, false)?),
            "-iname" => Expr::Name(self.glob(name, true)?),
            "-path" | "-wholename" => Expr::Path(self.glob(name, false)?),
            "-ipath" | "-iwholename" => Expr::Path(self.glob(name, true)?),
            "-lname" => Expr::LinkName(self.glob(name, false)?),
            "-ilname" => Expr::LinkName(self.glob(name, true)?),
            "-regex" | "-iregex" => {
                let text = self.argument(name)?;
                let regex = match self.syntax {
                    Regextype::Emacs => Regex::compile(&emacs_to_basic(&text), Syntax::Basic),
                    Regextype::Basic => Regex::compile(&text, Syntax::Basic),
                    Regextype::Extended => Regex::compile(&text, Syntax::Extended),
                }
                .map_err(|error| {
                    format!("failed to compile regular expression '{text}': {error}")
                })?;
                let regex = if name == "-iregex" {
                    regex.ignoring_case()
                } else {
                    regex
                };
                // 경로 전체와 일치해야 한다.
                Expr::Regex(Box::new(regex.whole_line()))
            }
            "-regextype" => {
                let kind = self.argument(name)?;
                self.syntax = match kind.as_str() {
                    "emacs" | "findutils-default" => Regextype::Emacs,
                    "posix-basic" | "grep" | "sed" | "ed" => Regextype::Basic,
                    "posix-extended"
                    | "egrep"
                    | "posix-egrep"
                    | "awk"
                    | "posix-awk"
                    | "gnu-awk"
                    | "posix-minimal-basic" => Regextype::Extended,
                    _ => {
                        return Err(format!(
                            "Unknown regular expression type '{kind}'; valid types are 'findutils-default', 'ed', 'emacs', 'gnu-awk', 'grep', 'posix-awk', 'awk', 'posix-basic', 'posix-egrep', 'egrep', 'posix-extended', 'posix-minimal-basic', 'sed'."
                        ));
                    }
                };
                Expr::Constant(true)
            }
            "-type" | "-xtype" => {
                let text = self.argument(name)?;
                let mut kinds = Vec::new();
                for part in text.split(',') {
                    let mut letters = part.chars();
                    match (letters.next(), letters.next()) {
                        (Some(letter @ ('f' | 'd' | 'l' | 'b' | 'c' | 'p' | 's')), None) => {
                            kinds.push(letter);
                        }
                        (Some(_), Some(_)) => {
                            return Err(format!(
                                "Must separate multiple arguments to {name} using: ','"
                            ));
                        }
                        (Some(letter), None) => {
                            return Err(format!("Unknown argument to {name}: {letter}"));
                        }
                        (None, _) => {
                            return Err(format!(
                                "Arguments to {name} should contain at least one letter"
                            ));
                        }
                    }
                }
                if name == "-type" {
                    Expr::Type(kinds)
                } else {
                    Expr::XType(kinds)
                }
            }
            "-empty" => Expr::Empty,
            "-size" => {
                let text = self.argument(name)?;
                let invalid = || format!("invalid argument `{text}' to `-size'");
                let (number, unit) = match text.chars().last() {
                    Some('c') => (&text[..text.len() - 1], 1),
                    Some('w') => (&text[..text.len() - 1], 2),
                    Some('b') => (&text[..text.len() - 1], 512),
                    Some('k') => (&text[..text.len() - 1], 1024),
                    Some('M') => (&text[..text.len() - 1], 1024 * 1024),
                    Some('G') => (&text[..text.len() - 1], 1024 * 1024 * 1024),
                    Some(digit) if digit.is_ascii_digit() => (text.as_str(), 512),
                    Some(other) => return Err(format!("invalid -size type `{other}'")),
                    None => return Err("invalid null argument to -size".to_string()),
                };
                let (compare, count) = Compare::parse(number).ok_or_else(invalid)?;
                Expr::Size(compare, count, unit)
            }
            "-mtime" => self.age(name, Stamp::Modified, DAY)?,
            "-atime" => self.age(name, Stamp::Accessed, DAY)?,
            "-ctime" => self.age(name, Stamp::Changed, DAY)?,
            "-mmin" => self.age(name, Stamp::Modified, 60 * SECOND)?,
            "-amin" => self.age(name, Stamp::Accessed, 60 * SECOND)?,
            "-cmin" => self.age(name, Stamp::Changed, 60 * SECOND)?,
            "-used" => {
                let text = self.argument(name)?;
                let window = Window::elapsed(&text, DAY)
                    .ok_or_else(|| format!("invalid argument `{text}' to `{name}'"))?;
                Expr::Used(window)
            }
            "-newer" | "-anewer" | "-cnewer" => {
                let file = self.argument(name)?;
                let stamp = match name {
                    "-anewer" => Stamp::Accessed,
                    "-cnewer" => Stamp::Changed,
                    _ => Stamp::Modified,
                };
                // 어느 것이든 기준은 그 파일의 수정 시각이다.
                Expr::Newer(stamp, nanoseconds(self.reference(&file)?.modified))
            }
            other if other.len() == "-newerXY".len() && other.starts_with("-newer") => {
                self.newer_of(other)?
            }
            "-samefile" => {
                let file = self.argument(name)?;
                self.reference(&file)?;
                Expr::SameFile(self.context.resolve(&file))
            }
            "-perm" => {
                let text = self.argument(name)?;
                let (test, digits) = match text.as_bytes().first() {
                    Some(b'-') => (PermissionTest::All, &text[1..]),
                    Some(b'/') => (PermissionTest::Any, &text[1..]),
                    _ => (PermissionTest::Exact, text.as_str()),
                };
                let mode = u32::from_str_radix(digits, 8)
                    .ok()
                    .filter(|mode| *mode <= 0o7777)
                    .ok_or_else(|| format!("invalid mode '{text}'"))?;
                Expr::Permission(test, mode)
            }
            "-readable" => Expr::Readable,
            "-writable" => Expr::Writable,
            "-executable" => Expr::Executable,
            "-links" => {
                let (compare, count) = self.number(name)?;
                Expr::Links(compare, count)
            }
            "-user" | "-group" => {
                let wanted = self.argument(name)?;
                let group = name == "-group";
                let book = zacosh_kernel::domain::account::accounts();
                // 쉘을 쓰는 사람의 이름은 환경이 정한 대로도 받는다.
                let me = super::unix::login(self.context);
                let id = if group {
                    book.find_group(&wanted).map(|found| found.id)
                } else {
                    book.find_user(&wanted).map(|found| found.id)
                }
                .or_else(|| (wanted == me).then_some(zacosh_kernel::domain::account::USER));
                let Some(id) = id else {
                    let what = if group { "group" } else { "user" };
                    return Err(format!("‘{wanted}’ is not the name of a known {what}"));
                };
                Expr::Owner {
                    group,
                    compare: Compare::Equal,
                    id: u64::from(id),
                }
            }
            "-nouser" | "-nogroup" => Expr::Unknown {
                group: name == "-nogroup",
            },
            "-uid" | "-gid" => {
                let (compare, id) = self.number(name)?;
                Expr::Owner {
                    group: name == "-gid",
                    compare,
                    id,
                }
            }
            "-inum" => {
                let (compare, number) = self.number(name)?;
                Expr::Inode(compare, number)
            }
            "-prune" => Expr::Prune,
            "-quit" => {
                self.has_action = true;
                Expr::Quit
            }
            "-print" | "-print0" | "-fprint" | "-fprint0" => {
                self.has_action = true;
                let out = if name.starts_with("-f") {
                    self.target(name)?
                } else {
                    Out::Stdout
                };
                Expr::Print(out, if name.ends_with('0') { 0 } else { b'\n' })
            }
            "-printf" => {
                self.has_action = true;
                Expr::Printf(Out::Stdout, self.argument(name)?)
            }
            "-fprintf" => {
                self.has_action = true;
                // GNU는 형식이 빠졌으면 파일을 만들지 않고 이렇게 알린다.
                if let (Some(file), None) = (self.words.get(self.at), self.words.get(self.at + 1)) {
                    return Err(format!("invalid argument `{file}' to `{name}'"));
                }
                let out = self.target(name)?;
                Expr::Printf(out, self.argument(name)?)
            }
            "-ls" => {
                self.has_action = true;
                Expr::List(Out::Stdout)
            }
            "-fls" => {
                self.has_action = true;
                Expr::List(self.target(name)?)
            }
            // 파일 시스템은 모두 NTFS다.
            "-fstype" => Expr::Constant(self.argument(name)? == "ntfs"),
            "-context" => {
                return Err("invalid predicate -context: SELinux is not enabled.".to_string());
            }
            "-delete" => {
                self.has_action = true;
                self.settings.contents_first = true;
                Expr::Delete
            }
            "-exec" | "-execdir" | "-ok" | "-okdir" => {
                self.has_action = true;
                let mut words = Vec::new();
                let mut batch = None;
                loop {
                    let Some(word) = self.words.get(self.at) else {
                        return Err(format!("missing argument to `{name}'"));
                    };
                    self.at += 1;
                    if word == ";" {
                        break;
                    }
                    if word == "+" && words.last().is_some_and(|last| last == "{}") {
                        words.pop();
                        self.batches.push(Batch {
                            words: words.clone(),
                            names: Vec::new(),
                            length: 0,
                        });
                        batch = Some(self.batches.len() - 1);
                        break;
                    }
                    words.push(word.clone());
                }
                if words.is_empty() {
                    return Err(format!("missing argument to `{name}'"));
                }
                Expr::Exec {
                    words,
                    batch,
                    in_directory: name.ends_with("dir"),
                    ask: name.starts_with("-ok"),
                }
            }
            "-depth" | "-d" => {
                self.settings.contents_first = true;
                Expr::Constant(true)
            }
            "-maxdepth" | "-mindepth" => {
                let text = self.argument(name)?;
                let level = text.parse::<usize>().map_err(|_| {
                    format!(
                        "Expected a positive decimal integer argument to {name}, but got '{text}'"
                    )
                })?;
                if name == "-maxdepth" {
                    self.settings.max_depth = level;
                } else {
                    self.settings.min_depth = level;
                }
                Expr::Constant(true)
            }
            "-follow" => {
                self.settings.follow = Follow::Always;
                Expr::Constant(true)
            }
            "-mount" | "-xdev" => {
                self.settings.one_device = true;
                Expr::Constant(true)
            }
            "-daystart" => {
                if !self.full_days {
                    let (seconds, _) = super::unix::epoch(self.now);
                    let today = DateTime::new(seconds, self.context.clock.zone_at(seconds));
                    let clock = [("%H", 3600), ("%M", 60), ("%S", 1)];
                    let passed: i64 = clock
                        .iter()
                        .map(|(part, unit)| today.format(part).parse().unwrap_or(0) * unit)
                        .sum();
                    self.day_start = i128::from(seconds - passed) * SECOND;
                    self.full_days = true;
                }
                Expr::Constant(true)
            }
            "-warn" | "-nowarn" => {
                self.warn = name == "-warn";
                Expr::Constant(true)
            }
            "-noleaf" | "-xautofs" | "-ignore_readdir_race" | "-noignore_readdir_race" => {
                Expr::Constant(true)
            }
            ")" => return Err("you have too many ')'".to_string()),
            other if other.starts_with('-') => {
                return Err(format!("unknown predicate `{other}'"));
            }
            other => return Err(format!("paths must precede expression: `{other}'")),
        })
    }
}

/// C의 `%g`: 유효 숫자 여섯 자리로 적고 끝의 0을 뗀다.
fn shortest(value: f64) -> String {
    let scientific = format!("{value:.5e}");
    let (digits, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let trim = |text: &str| {
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            text.to_string()
        }
    };
    if (-4..6).contains(&exponent) {
        return trim(&format!("{value:.*}", (5 - exponent) as usize));
    }
    let sign = if exponent < 0 { '-' } else { '+' };
    format!("{}e{sign}{:02}", trim(digits), exponent.abs())
}

/// `-ls`가 이름을 적는 꼴: 빈칸과 따옴표, 제어 문자 앞에 역슬래시를 붙인다.
fn escaped(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\x08' => out.push_str("\\b"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x0c' => out.push_str("\\f"),
            ' ' => out.push_str("\\ "),
            '"' => out.push_str("\\\""),
            c if c.is_ascii_control() => out.push_str(&format!("\\{:03o}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// 살펴보는 파일 하나.
struct Entry<'e> {
    /// 보여 주는 경로: 시작점에 이름들을 이어 붙인 것.
    path: &'e str,
    start: &'e str,
    depth: usize,
    metadata: &'e Metadata,
}

impl Entry<'_> {
    fn inode(&self, context: &ToolContext<'_>) -> u64 {
        super::unix::inode_of(context, &context.resolve(self.path), self.metadata)
    }

    fn links(&self, context: &ToolContext<'_>) -> u64 {
        super::unix::links_of(context, &context.resolve(self.path), self.metadata)
    }
}

fn stamp_of(
    context: &ToolContext<'_>,
    path: &str,
    metadata: &Metadata,
    stamp: Stamp,
) -> SystemTime {
    match stamp {
        Stamp::Accessed => metadata.accessed,
        Stamp::Created => metadata.created,
        Stamp::Changed => super::unix::changed_of(context, &context.resolve(path), metadata),
        Stamp::Modified => metadata.modified,
    }
}

fn kind_letter(metadata: &Metadata) -> char {
    match metadata.kind {
        Kind::Directory => 'd',
        Kind::Link => 'l',
        Kind::Character => 'c',
        Kind::File => 'f',
    }
}

struct Finder<'a> {
    settings: Settings,
    batches: Vec<Batch>,
    targets: Vec<Target>,
    now: SystemTime,
    /// `-ls`의 아이노드와 블록 칸의 폭.
    list_widths: (usize, usize),
    /// 시작점의 장치. `-xdev`에서만 쓴다.
    device: Option<u64>,
    /// 링크를 따라 내려온 디렉터리들. `-L`에서 자기를 담은 곳으로 돌아왔는지 본다.
    above: Vec<(FileIdentity, String)>,
    /// `PATHEXT`의 확장자들 (소문자). 실행 파일인지 볼 때 쓴다.
    extensions: Vec<String>,
    status: ExitStatus,
    quit: bool,
    /// 지금 보는 디렉터리 안으로 들어가지 않는다 (`-prune`).
    prune: bool,
    expression: &'a Expr,
}

impl Finder<'_> {
    fn complain(&mut self, context: &mut ToolContext<'_>, message: std::fmt::Arguments<'_>) {
        let _ = context.stdout.flush();
        context.error(message);
        self.status = FAILURE;
    }

    fn executable(&self, entry: &Entry<'_>) -> bool {
        let lower = entry.path.to_lowercase();
        entry.metadata.is_directory()
            || self
                .extensions
                .iter()
                .any(|extension| lower.ends_with(extension))
    }

    /// 파일의 주인, 그룹, 권한: `ls -l`이 보여 주는 것과 같다.
    fn seen(&self, context: &ToolContext<'_>, entry: &Entry<'_>) -> super::unix::Seen {
        super::unix::seen(
            &context.resolve(entry.path),
            entry.metadata,
            entry.path,
            &self.extensions,
        )
    }

    fn mode(&self, context: &ToolContext<'_>, entry: &Entry<'_>) -> u32 {
        self.seen(context, entry).mode & 0o7777
    }

    fn test(
        &mut self,
        context: &mut ToolContext<'_>,
        expr: &Expr,
        entry: &Entry<'_>,
    ) -> io::Result<bool> {
        Ok(match expr {
            Expr::Constant(value) => *value,
            Expr::Not(inner) => !self.test(context, inner, entry)?,
            Expr::And(left, right) => {
                self.test(context, left, entry)? && self.test(context, right, entry)?
            }
            Expr::Or(left, right) => {
                self.test(context, left, entry)? || self.test(context, right, entry)?
            }
            Expr::Comma(left, right) => {
                self.test(context, left, entry)?;
                self.test(context, right, entry)?
            }
            Expr::Name(pattern) => pattern.matches(&base_name(entry.path)),
            Expr::Path(pattern) => pattern.matches(entry.path),
            Expr::LinkName(pattern) => {
                entry.metadata.is_link()
                    && context
                        .files
                        .read_link(&context.resolve(entry.path))
                        .is_ok_and(|target| pattern.matches(&target))
            }
            Expr::Regex(regex) => regex.is_match(entry.path),
            Expr::Type(kinds) => kinds.contains(&kind_letter(entry.metadata)),
            Expr::XType(kinds) => {
                let letter = if entry.metadata.is_link() {
                    match context.files.metadata(&context.resolve(entry.path)) {
                        Ok(target) => kind_letter(&target),
                        // 끊어진 링크는 링크다. 도는 링크 같은 다른 오류는 알린다.
                        Err(error) if error.kind() == io::ErrorKind::NotFound => 'l',
                        Err(error) => {
                            self.complain(
                                context,
                                format_args!("'{}': {}", entry.path, describe(&error)),
                            );
                            return Ok(false);
                        }
                    }
                } else {
                    kind_letter(entry.metadata)
                };
                kinds.contains(&letter)
            }
            Expr::Empty => match entry.metadata.kind {
                Kind::File => entry.metadata.size == 0,
                Kind::Directory => context
                    .files
                    .read_directory(&context.resolve(entry.path))
                    .is_ok_and(|entries| entries.is_empty()),
                Kind::Link | Kind::Character => false,
            },
            Expr::Size(compare, count, unit) => {
                compare.holds(entry.metadata.size.div_ceil(*unit), *count)
            }
            Expr::Age(stamp, window) => window.holds(nanoseconds(stamp_of(
                context,
                entry.path,
                entry.metadata,
                *stamp,
            ))),
            Expr::Used(window) => {
                let after = nanoseconds(entry.metadata.accessed)
                    - nanoseconds(stamp_of(
                        context,
                        entry.path,
                        entry.metadata,
                        Stamp::Changed,
                    ));
                after >= 0 && window.holds(after)
            }
            Expr::Newer(stamp, reference) => {
                nanoseconds(stamp_of(context, entry.path, entry.metadata, *stamp)) > *reference
            }
            Expr::Inode(compare, number) => compare.holds(entry.inode(context), *number),
            Expr::Permission(test, wanted) => {
                let mode = self.mode(context, entry);
                match test {
                    PermissionTest::Exact => mode == *wanted,
                    PermissionTest::All => mode & wanted == *wanted,
                    PermissionTest::Any => *wanted == 0 || mode & wanted != 0,
                }
            }
            Expr::Readable => true,
            Expr::Writable => !entry.metadata.readonly,
            Expr::Executable => self.executable(entry),
            Expr::Links(compare, count) => compare.holds(entry.links(context), *count),
            Expr::Owner { group, compare, id } => {
                let seen = self.seen(context, entry);
                compare.holds(u64::from(if *group { seen.group } else { seen.user }), *id)
            }
            Expr::Unknown { group } => {
                let seen = self.seen(context, entry);
                let book = zacosh_kernel::domain::account::accounts();
                if *group {
                    book.group_by_id(seen.group).is_none()
                } else {
                    book.user_by_id(seen.user).is_none()
                }
            }
            Expr::SameFile(other) => context.files.same_file(&context.resolve(entry.path), other),
            Expr::Prune => {
                self.prune = true;
                true
            }
            Expr::Quit => {
                self.quit = true;
                true
            }
            Expr::Print(out, end) => {
                let mut line = entry.path.as_bytes().to_vec();
                line.push(*end);
                self.put(context, *out, &line)?;
                true
            }
            Expr::Printf(out, format) => {
                let text = self.format(context, format, entry);
                self.put(context, *out, &text)?;
                true
            }
            Expr::List(out) => {
                let line = self.listing(context, entry);
                self.put(context, *out, line.as_bytes())?;
                true
            }
            Expr::Delete => {
                let path = context.resolve(entry.path);
                let result = if entry.metadata.is_directory()
                    || (entry.metadata.is_link() && entry.metadata.directory_link)
                {
                    // 시작점 `.`은 지우지 않는다.
                    if entry.path == "." {
                        return Ok(true);
                    }
                    context.files.remove_directory(&path)
                } else {
                    context.files.remove_file(&path)
                };
                match result {
                    Ok(()) => true,
                    Err(error) => {
                        self.complain(
                            context,
                            format_args!("cannot delete '{}': {}", entry.path, describe(&error)),
                        );
                        false
                    }
                }
            }
            Expr::Exec {
                words,
                batch,
                in_directory,
                ask,
            } => {
                let (name, directory) = if *in_directory {
                    (
                        format!("./{}", base_name(entry.path)),
                        context.resolve(&directory_name(entry.path)),
                    )
                } else {
                    (entry.path.to_string(), context.directory.to_string())
                };
                if let Some(index) = batch {
                    let batch = &mut self.batches[*index];
                    let fixed: usize = batch.words.iter().map(|word| word.len() + 3).sum();
                    if !batch.names.is_empty()
                        && fixed + batch.length + name.len() + 3 > COMMAND_LIMIT
                    {
                        self.flush_batch(context, *index, &directory)?;
                    }
                    let batch = &mut self.batches[*index];
                    batch.length += name.len() + 3;
                    batch.names.push(name);
                    if *in_directory {
                        // 디렉터리마다 따로 실행해야 하므로 모으지 않는다.
                        self.flush_batch(context, *index, &directory)?;
                    }
                    return Ok(true);
                }
                let arguments: Vec<String> =
                    words.iter().map(|word| word.replace("{}", &name)).collect();
                if *ask {
                    context.stdout.flush()?;
                    // GNU는 명령의 이름과 지금 보는 파일만 적는다.
                    let program = arguments.first().map_or("", String::as_str);
                    write!(context.stderr, "< {program} ... {} > ? ", entry.path)?;
                    context.stderr.flush()?;
                    let mut answer = Vec::new();
                    let mut byte = [0u8; 1];
                    while context.stdin.read(&mut byte)? == 1 && byte[0] != b'\n' {
                        answer.push(byte[0]);
                    }
                    if !matches!(answer.first(), Some(b'y' | b'Y')) {
                        return Ok(false);
                    }
                }
                self.execute(context, &arguments, &directory)? == Some(true)
            }
        })
    }

    fn put(&mut self, context: &mut ToolContext<'_>, out: Out, bytes: &[u8]) -> io::Result<()> {
        match out {
            Out::Stdout => context.stdout.write_all(bytes),
            Out::Stderr => context.stderr.write_all(bytes),
            Out::File(at) => {
                let result = io::Write::write_all(&mut self.targets[at].file, bytes);
                let name = self.targets[at].name.clone();
                if !context.settle(&format!("'{name}'"), result)? {
                    self.status = FAILURE;
                }
                Ok(())
            }
        }
    }

    /// `-ls`의 한 줄. 아이노드와 블록의 칸은 더 긴 값이 나오면 그때부터 넓어진다.
    fn listing(&mut self, context: &ToolContext<'_>, entry: &Entry<'_>) -> String {
        let inode = entry.inode(context).to_string();
        let blocks = entry.metadata.blocks().div_ceil(2).to_string();
        self.list_widths.0 = self.list_widths.0.max(inode.len());
        self.list_widths.1 = self.list_widths.1.max(blocks.len());
        let (seconds, _) = super::unix::epoch(entry.metadata.modified);
        let moment = DateTime::new(seconds, context.clock.zone_at(seconds));
        let (now, _) = super::unix::epoch(self.now);
        let recent = now - 6 * 30 * 86400 < seconds && seconds <= now + 3600;
        let date = moment.format(if recent { "%b %e %H:%M" } else { "%b %e  %Y" });
        let columns = self.format(context, "%M   %n %-8u %-8g ", entry);
        let mut line = format!(
            "{inode:>inode_width$} {blocks:>block_width$} {}{:>8} {date} {}",
            String::from_utf8_lossy(&columns),
            entry.metadata.size,
            escaped(entry.path),
            inode_width = self.list_widths.0,
            block_width = self.list_widths.1,
        );
        if entry.metadata.is_link()
            && let Ok(target) = context.files.read_link(&context.resolve(entry.path))
        {
            line.push_str(" -> ");
            line.push_str(&escaped(&target));
        }
        line.push('\n');
        line
    }

    /// 명령을 실행한다. 성공했으면 `Some(true)`, 명령이 없으면 `None`이다.
    fn execute(
        &mut self,
        context: &mut ToolContext<'_>,
        arguments: &[String],
        directory: &str,
    ) -> io::Result<Option<bool>> {
        let environment = context.environment;
        match context.run_command(arguments, environment, directory, false)? {
            Some(status) => Ok(Some(status == ExitStatus::SUCCESS)),
            None => {
                let _ = context.stdout.flush();
                context.error(format_args!(
                    "'{}': No such file or directory",
                    arguments[0]
                ));
                Ok(None)
            }
        }
    }

    fn flush_batch(
        &mut self,
        context: &mut ToolContext<'_>,
        index: usize,
        directory: &str,
    ) -> io::Result<()> {
        let batch = &mut self.batches[index];
        if batch.names.is_empty() {
            return Ok(());
        }
        let mut arguments = batch.words.clone();
        arguments.append(&mut batch.names);
        batch.length = 0;
        if self.execute(context, &arguments, directory)? == Some(false) {
            self.status = FAILURE;
        }
        Ok(())
    }

    /// `-printf`의 형식을 채운다.
    fn format(&self, context: &ToolContext<'_>, format: &str, entry: &Entry<'_>) -> Vec<u8> {
        let mut out = Vec::new();
        let chars: Vec<char> = format.chars().collect();
        let mut at = 0;
        let push = |out: &mut Vec<u8>, c: char| {
            let mut buffer = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buffer).as_bytes());
        };
        while at < chars.len() {
            let c = chars[at];
            at += 1;
            if c == '\\' {
                let Some(escape) = chars.get(at).copied() else {
                    out.push(b'\\');
                    break;
                };
                at += 1;
                match escape {
                    'a' => out.push(7),
                    'b' => out.push(8),
                    'c' => return out,
                    'f' => out.push(12),
                    'n' => out.push(b'\n'),
                    'r' => out.push(b'\r'),
                    't' => out.push(b'\t'),
                    'v' => out.push(11),
                    '\\' => out.push(b'\\'),
                    '0'..='7' => {
                        let mut value = escape as u32 - '0' as u32;
                        let mut digits = 1;
                        while digits < 3
                            && let Some(digit) = chars.get(at).and_then(|c| c.to_digit(8))
                        {
                            value = value * 8 + digit;
                            at += 1;
                            digits += 1;
                        }
                        out.push(value as u8);
                    }
                    other => {
                        out.push(b'\\');
                        push(&mut out, other);
                    }
                }
                continue;
            }
            if c != '%' {
                push(&mut out, c);
                continue;
            }
            // 깃발과 폭.
            let mut left = false;
            let mut spec = String::new();
            while let Some(flag @ ('-' | '+' | ' ' | '#' | '0')) = chars.get(at).copied() {
                left |= flag == '-';
                spec.push(flag);
                at += 1;
            }
            let mut width = 0usize;
            while let Some(digit) = chars.get(at).and_then(|c| c.to_digit(10)) {
                width = width * 10 + digit as usize;
                at += 1;
            }
            let mut precision = None;
            if chars.get(at) == Some(&'.') {
                at += 1;
                let mut value = 0usize;
                while let Some(digit) = chars.get(at).and_then(|c| c.to_digit(10)) {
                    value = value * 10 + digit as usize;
                    at += 1;
                }
                precision = Some(value);
            }
            let Some(directive) = chars.get(at).copied() else {
                out.push(b'%');
                break;
            };
            at += 1;
            let time = |stamp: Stamp, out: &mut String, at: &mut usize, whole: bool| {
                let (seconds, nanos) =
                    super::unix::epoch(stamp_of(context, entry.path, entry.metadata, stamp));
                let moment = DateTime::new(seconds, context.clock.zone_at(seconds));
                let fraction = format!("{nanos:09}0");
                if whole {
                    out.push_str(&moment.format("%a %b %e %H:%M:%S."));
                    out.push_str(&fraction);
                    out.push_str(&moment.format(" %Y"));
                    return;
                }
                let Some(kind) = chars.get(*at).copied() else {
                    return;
                };
                *at += 1;
                match kind {
                    '@' => out.push_str(&format!("{seconds}.{fraction}")),
                    '+' => {
                        out.push_str(&moment.format("%Y-%m-%d+%H:%M:%S."));
                        out.push_str(&fraction);
                    }
                    'S' => {
                        out.push_str(&moment.format("%S."));
                        out.push_str(&fraction);
                    }
                    'T' => {
                        out.push_str(&moment.format("%H:%M:%S."));
                        out.push_str(&fraction);
                    }
                    'X' => {
                        out.push_str(&moment.format("%X."));
                        out.push_str(&fraction);
                    }
                    other => out.push_str(&moment.format(&format!("%{other}"))),
                }
            };
            let mut text = String::new();
            match directive {
                '%' => text.push('%'),
                'p' => text.push_str(entry.path),
                'f' => text.push_str(&base_name(entry.path)),
                'h' => {
                    let parent = directory_name(entry.path);
                    // 시작점 자신은 `.`이 아니라 빈 문자열이다.
                    if entry.path.contains(['/', '\\']) {
                        text.push_str(&parent);
                    } else {
                        text.push('.');
                    }
                }
                'P' => {
                    let rest = entry.path.strip_prefix(entry.start).unwrap_or(entry.path);
                    text.push_str(rest.trim_start_matches('/'));
                }
                'H' => text.push_str(entry.start),
                's' => text.push_str(&entry.metadata.size.to_string()),
                'd' => text.push_str(&entry.depth.to_string()),
                'y' => text.push(kind_letter(entry.metadata)),
                'Y' => {
                    let letter = if entry.metadata.is_link() {
                        context
                            .files
                            .metadata(&context.resolve(entry.path))
                            .map_or_else(
                                |error| match error.raw_os_error() {
                                    // ERROR_CANT_RESOLVE_FILENAME: 링크가 돌고 돈다.
                                    Some(1921) => 'L',
                                    _ => 'N',
                                },
                                |target| kind_letter(&target),
                            )
                    } else {
                        kind_letter(entry.metadata)
                    };
                    text.push(letter);
                }
                'm' => text.push_str(&format!("{:o}", self.mode(context, entry))),
                'M' => {
                    let mode = self.mode(context, entry);
                    text.push(match entry.metadata.kind {
                        Kind::Directory => 'd',
                        Kind::Link => 'l',
                        Kind::Character => 'c',
                        Kind::File => '-',
                    });
                    for shift in [6, 3, 0] {
                        let bits = mode >> shift;
                        text.push(if bits & 4 != 0 { 'r' } else { '-' });
                        text.push(if bits & 2 != 0 { 'w' } else { '-' });
                        text.push(if bits & 1 != 0 { 'x' } else { '-' });
                    }
                }
                'u' => text.push_str(&super::unix::user_name(
                    context,
                    self.seen(context, entry).user,
                )),
                'g' => {
                    text.push_str(&super::unix::group_name(
                        context,
                        self.seen(context, entry).group,
                    ));
                }
                'U' => text.push_str(&self.seen(context, entry).user.to_string()),
                'G' => text.push_str(&self.seen(context, entry).group.to_string()),
                'l' => {
                    if entry.metadata.is_link()
                        && let Ok(target) = context.files.read_link(&context.resolve(entry.path))
                    {
                        text.push_str(&target);
                    }
                }
                'n' => text.push_str(&entry.links(context).to_string()),
                'F' => text.push_str("ntfs"),
                'D' => {
                    text.push_str(&super::unix::device(&context.resolve(entry.path)).to_string())
                }
                // 차지한 자리를 크기로 나눈 값. 빈 파일은 1이다.
                'S' => {
                    let size = entry.metadata.size as f64;
                    let taken = (entry.metadata.blocks() * BLOCK) as f64;
                    let ratio = if size == 0.0 { 1.0 } else { taken / size };
                    text.push_str(&shortest(ratio));
                }
                'i' => text.push_str(&entry.inode(context).to_string()),
                'k' => text.push_str(&entry.metadata.blocks().div_ceil(2).to_string()),
                'b' => text.push_str(&entry.metadata.blocks().to_string()),
                't' => time(Stamp::Modified, &mut text, &mut at, true),
                'a' => time(Stamp::Accessed, &mut text, &mut at, true),
                'c' => time(Stamp::Changed, &mut text, &mut at, true),
                'T' => time(Stamp::Modified, &mut text, &mut at, false),
                'A' => time(Stamp::Accessed, &mut text, &mut at, false),
                'C' => time(Stamp::Changed, &mut text, &mut at, false),
                'B' => time(Stamp::Created, &mut text, &mut at, false),
                other => {
                    text.push('%');
                    text.push_str(&spec);
                    text.push(other);
                }
            }
            if let Some(precision) = precision {
                text = text.chars().take(precision).collect();
            }
            let length = text.chars().count();
            let padding = " ".repeat(width.saturating_sub(length));
            if !left {
                out.extend_from_slice(padding.as_bytes());
            }
            out.extend_from_slice(text.as_bytes());
            if left {
                out.extend_from_slice(padding.as_bytes());
            }
        }
        out
    }

    fn visit(
        &mut self,
        context: &mut ToolContext<'_>,
        path: &str,
        start: &str,
        depth: usize,
    ) -> io::Result<()> {
        if self.quit {
            return Ok(());
        }
        context.check()?;
        let resolved = context.resolve(path);
        let follow = match self.settings.follow {
            Follow::Always => true,
            Follow::CommandLine => depth == 0,
            Follow::Never => false,
        };
        let look = |follow| {
            if depth == 0 {
                // 시작점은 사용자가 적은 이름이라 끝에 `/`가 붙을 수 있다.
                super::unix::look(context, path, follow)
            } else if follow {
                context.files.metadata(&resolved)
            } else {
                context.files.link_metadata(&resolved)
            }
        };
        let metadata = if follow {
            // 끊어진 링크는 링크 자체를 본다. 도는 링크 같은 다른 오류는 알린다.
            look(true).or_else(|error| match error.kind() {
                io::ErrorKind::NotFound => look(false).map_err(|_| error),
                _ => Err(error),
            })
        } else {
            look(false)
        };
        let metadata = match metadata {
            Ok(metadata) => metadata,
            Err(error) => {
                self.complain(context, format_args!("'{path}': {}", describe(&error)));
                return Ok(());
            }
        };
        let entry = Entry {
            path,
            start,
            depth,
            metadata: &metadata,
        };
        // `-L`로 링크를 따라가다 자기를 담은 디렉터리로 돌아왔으면 알리고 지나간다. `-xdev`는 장치를 본다.
        let looping = self.settings.follow == Follow::Always;
        let identity = if metadata.is_directory() && (looping || self.settings.one_device) {
            context.files.identity(&resolved, true).ok()
        } else {
            None
        };
        if depth == 0 {
            self.device = identity.map(|identity| identity.device);
        }
        if looping
            && let Some(identity) = identity
            && let Some((_, above)) = self.above.iter().find(|(above, _)| *above == identity)
        {
            let above = above.clone();
            self.complain(
                context,
                format_args!(
                    "File system loop detected; '{path}' is part of the same file system loop as '{above}'."
                ),
            );
            return Ok(());
        }
        let elsewhere = self.settings.one_device
            && identity.is_some_and(|identity| Some(identity.device) != self.device);
        let expression = self.expression;
        let evaluate = depth >= self.settings.min_depth;
        self.prune = false;
        if evaluate && !self.settings.contents_first {
            self.test(context, expression, &entry)?;
        }
        let descend = metadata.is_directory()
            && depth < self.settings.max_depth
            && !elsewhere
            && !(self.prune && !self.settings.contents_first)
            && !self.quit;
        if descend {
            let entered = identity.filter(|_| looping);
            self.above
                .extend(entered.map(|identity| (identity, path.to_string())));
            match context.files.read_directory(&resolved) {
                Ok(entries) => {
                    for child in entries {
                        self.visit(context, &join(path, &child.name), start, depth + 1)?;
                        if self.quit {
                            break;
                        }
                    }
                }
                Err(error) => {
                    self.complain(context, format_args!("'{path}': {}", describe(&error)));
                }
            }
        }
        if descend && looping && identity.is_some() {
            self.above.pop();
        }
        if evaluate && self.settings.contents_first && !self.quit {
            self.test(context, expression, &entry)?;
        }
        Ok(())
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let mut follow = Follow::Never;
    let mut at = 0;
    while let Some(argument) = arguments.get(at) {
        match argument.as_str() {
            "-P" => follow = Follow::Never,
            "-H" => follow = Follow::CommandLine,
            "-L" => follow = Follow::Always,
            "-D" => {
                let Some(flags) = arguments.get(at + 1) else {
                    context.error(format_args!("Missing argument after the -D option."));
                    return Ok(context.try_help());
                };
                for flag in flags.split(',') {
                    match flag {
                        "help" => {
                            context.stdout.write_all(DEBUG_HELP.as_bytes())?;
                            return Ok(ExitStatus::SUCCESS);
                        }
                        "exec" | "opt" | "rates" | "search" | "stat" | "time" | "tree" | "all" => {}
                        _ => {
                            context.error(format_args!("Ignoring unrecognised debug flag '{flag}'"))
                        }
                    }
                }
                at += 1;
            }
            "--help" => {
                context.stdout.write_all(TOOL.help.as_bytes())?;
                return Ok(ExitStatus::SUCCESS);
            }
            "--version" => {
                writeln!(
                    context.stdout,
                    "find (zacosh) {}",
                    env!("CARGO_PKG_VERSION")
                )?;
                return Ok(ExitStatus::SUCCESS);
            }
            "-O" => {
                context.error(format_args!(
                    "The -O option must be immediately followed by a decimal integer"
                ));
                return Ok(FAILURE);
            }
            option if option.starts_with("-O") => {
                if !option.as_bytes()[2].is_ascii_digit() {
                    context.error(format_args!(
                        "Please specify a decimal number immediately after -O"
                    ));
                    return Ok(FAILURE);
                }
            }
            "--" => {
                at += 1;
                break;
            }
            _ => break,
        }
        at += 1;
    }
    let rest = &arguments[at.min(arguments.len())..];
    let expression_start = rest
        .iter()
        .position(|word| {
            (word.starts_with('-') && word.len() > 1)
                || matches!(word.as_str(), "(" | ")" | "!" | ",")
        })
        .unwrap_or(rest.len());
    let (starts, words) = rest.split_at(expression_start);
    let now = context.clock.now();
    let mut parser = Parser {
        words,
        at: 0,
        context,
        settings: Settings {
            follow,
            max_depth: usize::MAX,
            min_depth: 0,
            contents_first: false,
            one_device: false,
        },
        batches: Vec::new(),
        targets: Vec::new(),
        has_action: false,
        syntax: Regextype::Emacs,
        now,
        day_start: nanoseconds(now) - DAY,
        full_days: false,
        // GNU는 표준 입력이 터미널일 때 알린다.
        warn: context.stdin_terminal,
        warnings: Vec::new(),
        first_test: None,
    };
    let parsed = if words.is_empty() {
        Ok(Expr::Constant(true))
    } else {
        parser.comma().and_then(|expression| match parser.peek() {
            None => Ok(expression),
            Some(")") => Err("you have too many ')'".to_string()),
            Some(other) => Err(format!("paths must precede expression: `{other}'")),
        })
    };
    let warnings = parser.warnings;
    let targets = parser.targets;
    let (settings, batches, has_action) = (parser.settings, parser.batches, parser.has_action);
    for warning in warnings {
        context.error(format_args!("{warning}"));
    }
    let expression = match parsed {
        Ok(expression) => expression,
        Err(message) => {
            context.error(format_args!("{message}"));
            return Ok(FAILURE);
        }
    };
    // 동작이 없으면 `-print`를 붙인다.
    let expression = if has_action {
        expression
    } else {
        Expr::And(
            Box::new(expression),
            Box::new(Expr::Print(Out::Stdout, b'\n')),
        )
    };
    let extensions = context
        .variable("PATHEXT")
        .unwrap_or(".COM;.EXE;.BAT;.CMD")
        .split(';')
        .filter(|extension| !extension.is_empty())
        .map(str::to_lowercase)
        .collect();
    let mut finder = Finder {
        settings,
        batches,
        targets,
        now,
        list_widths: (9, 6),
        device: None,
        above: Vec::new(),
        extensions,
        status: ExitStatus::SUCCESS,
        quit: false,
        prune: false,
        expression: &expression,
    };
    let default = [".".to_string()];
    let starts = if starts.is_empty() {
        &default[..]
    } else {
        starts
    };
    for start in starts {
        finder.visit(context, start, start, 0)?;
        if finder.quit {
            break;
        }
    }
    let directory = context.directory.to_string();
    for index in 0..finder.batches.len() {
        finder.flush_batch(context, index, &directory)?;
    }
    for mut target in finder.targets {
        let result = io::Write::flush(&mut target.file);
        if !context.settle(&format!("'{}'", target.name), result)? {
            finder.status = FAILURE;
        }
    }
    Ok(finder.status)
}
