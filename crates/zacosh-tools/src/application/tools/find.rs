//! `find`: 디렉터리를 내려가며 조건에 맞는 파일을 찾는다.

use std::io;
use std::time::SystemTime;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::calendar::DateTime;
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::mounts;
use zacosh_kernel::domain::pattern::{Pattern, PatternPiece};
use zacosh_kernel::domain::permission::{self, Facts, Wish};
use zacosh_kernel::domain::protected::Guard;
use zacosh_kernel::domain::regex::Regex;

use super::find_plan::{self, Cost, NameTest, Needs, Node, Report, Shape, Token, Traits};
use super::find_regex::Dialect;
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

/// `-D help`가 보여 주는 것.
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

/// `-D`로 보기로 한 것들.
#[derive(Debug, Clone, Copy, Default)]
struct Debug {
    exec: bool,
    optimiser: bool,
    rates: bool,
    search: bool,
    stat: bool,
    time: bool,
    tree: bool,
}

impl Debug {
    /// 이름 하나를 켠다. 모르는 이름이면 거짓이다.
    fn turn_on(&mut self, name: &str) -> bool {
        match name {
            "exec" => self.exec = true,
            "opt" => self.optimiser = true,
            "rates" => self.rates = true,
            "search" => self.search = true,
            "stat" => self.stat = true,
            "time" => self.time = true,
            "tree" => self.tree = true,
            "all" => {
                *self = Self {
                    exec: true,
                    optimiser: true,
                    rates: true,
                    search: true,
                    stat: true,
                    time: true,
                    tree: true,
                }
            }
            _ => return false,
        }
        true
    }
}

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
        // 부호를 떼고 남은 수에도 부호가 있을 수 있다 (`+-1`).
        let number = digits.strip_prefix(['-', '+']).unwrap_or(digits).as_bytes();
        if !number
            .first()
            .is_some_and(|byte| byte.is_ascii_digit() || *byte == b'.')
            || !number.iter().any(u8::is_ascii_digit)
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

/// 술어 하나. 술어들을 잇는 연산자는 [`Node`]에 있다.
enum Expr {
    Constant(bool),
    /// 파일 시스템의 종류 (`-fstype`).
    System(String),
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
    /// 견줄 권한. `X`가 든 것은 디렉터리에서 다르므로 디렉터리의 것을 뒤에 따로 둔다.
    Permission(PermissionTest, u32, u32),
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
struct Target<'c> {
    name: String,
    file: io::BufWriter<Box<dyn io::Write + 'c>>,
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

/// `-exec … {} +`와 `-execdir … {} +`가 모아 둔 인자들.
struct Batch {
    /// 명령을 실행할 디렉터리. 비어 있으면 현재 디렉터리다.
    directory: String,
    /// `-execdir`의 것이다. 다른 디렉터리로 가기 전에 실행한다.
    in_directory: bool,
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
    targets: Vec<Target<'c>>,
    has_action: bool,
    syntax: Dialect,
    now: SystemTime,
    /// `-mtime` 따위가 세기 시작하는 시각: 하루 전이고, `-daystart` 뒤에는 오늘 0시다.
    day_start: i128,
    /// `-daystart`를 보았다.
    full_days: bool,
    /// 자리를 잘못 잡은 옵션을 알린다 (`-warn`).
    warn: bool,
    /// 옵션이 아닌 첫 술어.
    first_test: Option<String>,
    /// 식에 적힌 것들. 맨 앞은 식 전체를 묶을 때 쓸 괄호다.
    tokens: Vec<Token>,
    tests: Vec<Expr>,
    debug: Debug,
    /// `-help`나 `-version`을 만났다. 이것만 보여 주고 끝낸다.
    answer: Option<String>,
    /// 식을 읽는 동안 `-D`로 보여 줄 것.
    trace: String,
}

type Parsed<T> = Result<T, String>;

impl Parser<'_, '_> {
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

    /// 적힌 것을 끝까지 읽는다. 괄호와 연산자가 맞는지는 다 읽은 뒤에 본다.
    fn read(&mut self) -> Parsed<()> {
        while let Some(word) = self.words.get(self.at) {
            let shape = match word.as_str() {
                "(" => Shape::Open,
                ")" => Shape::Close,
                "!" | "-not" => Shape::Not,
                "-a" | "-and" => Shape::And,
                "-o" | "-or" => Shape::Or,
                "," => Shape::Comma,
                _ => {
                    self.read_test()?;
                    continue;
                }
            };
            self.at += 1;
            self.first_test.get_or_insert_with(|| word.clone());
            find_plan::push(&mut self.tokens, Token::operator(shape, word));
        }
        Ok(())
    }

    fn read_test(&mut self) -> Parsed<()> {
        let start = self.at + 1;
        let test = self.primary()?;
        let name = self.words[start - 1].clone();
        let argument = self.words[start..self.at].first();
        if name == "-daystart" {
            // GNU는 이 옵션을 식에 넣지 않고, 바로 앞에 적은 것의 이름만 이것으로 바꾼다.
            if let Some(last) = self.tokens.last_mut() {
                last.name = name;
                last.argument = None;
            }
            return Ok(());
        }
        let traits = self.traits(&name, argument.map_or("", String::as_str), &test);
        if self.debug.tree || self.debug.optimiser {
            self.trace_comparison(&name, &test);
        }
        let argument = argument.map(|argument| match name.as_str() {
            _ if name.starts_with("-newer") && name != "-newer" => name.clone(),
            "-size" => argument
                .trim_end_matches(|c: char| c.is_ascii_alphabetic())
                .to_string(),
            "-printf" => half_unescaped(argument),
            _ => argument.clone(),
        });
        self.add(name, argument, traits, test);
        Ok(())
    }

    fn add(&mut self, name: String, argument: Option<String>, traits: Traits, test: Expr) {
        let token = Token {
            shape: Shape::Primary(self.tests.len()),
            name,
            argument,
            traits,
        };
        self.tests.push(test);
        find_plan::push(&mut self.tokens, token);
    }

    /// `-printf`의 형식에서 모르는 것을 알린다.
    fn check_format(&mut self, format: &str) -> Parsed<()> {
        let mut chars = format.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    None => self.warn("escape `\\' followed by nothing at all"),
                    Some('a' | 'b' | 'f' | 'n' | 'r' | 't' | 'v' | '\\' | '0'..='7') => {}
                    Some('c') => return Ok(()),
                    Some(other) => self.warn(&format!("unrecognized escape `\\{other}'")),
                }
            }
            if c != '%' {
                continue;
            }
            let Some(mut letter) = chars.next() else {
                return Err("error: % at end of format string".to_string());
            };
            while matches!(letter, '-' | '+' | ' ' | '#' | '.' | '0'..='9') {
                letter = chars.next().unwrap_or('\0');
            }
            match letter {
                '\0' | '{' | '[' | '(' => {
                    return Err(format!(
                        "error: the format directive `%{letter}' is reserved for future use"
                    ));
                }
                'A' | 'B' | 'C' | 'T' => {
                    if chars.next().is_none() {
                        self.warn(&format!(
                            "format directive `%{letter}' should be followed by another character"
                        ));
                    }
                }
                _ if KNOWN_DIRECTIVES.contains(letter) => {}
                _ => {
                    self.warn(&format!("unrecognized format directive `%{letter}'"));
                }
            }
        }
        Ok(())
    }

    /// 다 읽은 것을 나무로 묶는다. 동작이 없으면 전체를 묶고 `-print`를 붙인다.
    fn finish(&mut self) -> Parsed<Box<Node>> {
        let closed = !self.has_action && self.tokens.len() > 1;
        if closed {
            self.tokens.push(Token::operator(Shape::Close, ")"));
        } else {
            self.tokens.remove(0);
        }
        if !self.has_action {
            let test = Expr::Print(Out::Stdout, b'\n');
            let traits = self.traits("-print", "", &test);
            self.add("-print".to_string(), None, traits, test);
        }
        if self.debug.tree || self.debug.optimiser {
            self.trace.push_str(&find_plan::list(&self.tokens));
        }
        find_plan::tree(std::mem::take(&mut self.tokens), closed)
    }

    /// 술어의 품과 참일 비율. 비율은 GNU가 어림해 둔 값이다.
    fn traits(&self, name: &str, argument: &str, test: &Expr) -> Traits {
        let stat = Needs {
            stat: true,
            ..Needs::default()
        };
        let known = Needs { kind: true, ..stat };
        // 기준 시각이 며칠 전인지로 어림한다.
        let recent = |reference: i128| match (self.day_start + DAY - reference).div_euclid(DAY) {
            ..=1 => 0.01,
            2..=101 => 0.39,
            _ => 0.3,
        };
        // 글자 그대로가 아닌 무늬는 맞는 것이 많다고 본다.
        let pattern = |text: &str, signs: &str| {
            if text.contains(|c| signs.contains(c)) {
                0.8
            } else {
                0.1
            }
        };
        let kinds = |letters: &[char]| {
            letters
                .iter()
                .map(|letter| match letter {
                    'f' => 0.875,
                    'd' => 0.0922,
                    'l' => 0.0311,
                    'b' => 0.000_888,
                    'c' => 0.000_443,
                    's' => 1.59e-5,
                    _ => 7.554e-6,
                })
                .sum::<f32>()
                .clamp(0.0, 1.0)
        };
        let account = |id: u64| if id < 100 { 0.99 } else { 0.2 };
        let (cost, rate, needs) = match test {
            // 붙어 있는 적이 없는 종류면 볼 것도 없다.
            Expr::System(kind) if mounts::kinds().split_whitespace().any(|one| one == kind) => {
                (Cost::Stat, 0.7, known)
            }
            Expr::System(_) => (Cost::Nothing, 0.0, Needs::default()),
            Expr::Constant(value) => (Cost::Nothing, f32::from(u8::from(*value)), Needs::default()),
            Expr::Name(_) | Expr::Path(_) => {
                (Cost::Nothing, pattern(argument, "*?["), Needs::default())
            }
            Expr::Regex(_) => (Cost::Nothing, pattern(argument, "*?[."), Needs::default()),
            Expr::LinkName(_) => (Cost::LinkName, 0.1 * pattern(argument, "*?["), known),
            Expr::Type(letters) => (
                Cost::Kind,
                kinds(letters),
                Needs {
                    kind: true,
                    ..Needs::default()
                },
            ),
            Expr::XType(letters) => (Cost::Stat, kinds(letters), stat),
            Expr::Empty | Expr::Used(_) => (Cost::Stat, 0.01, known),
            Expr::SameFile(_) => (Cost::Stat, 0.01, stat),
            Expr::Size(compare, count, unit) => {
                let large = count.saturating_mul(*unit) > 20 * 1024;
                let rate = match (compare, large) {
                    (Compare::Equal, _) => 0.01,
                    (Compare::Greater, true) | (Compare::Less, false) => 0.1,
                    (Compare::Greater, false) | (Compare::Less, true) => 0.9,
                };
                (Cost::Stat, rate, stat)
            }
            Expr::Age(_, window) => (Cost::Stat, recent(window.reference), known),
            Expr::Newer(_, reference) => (Cost::Stat, recent(*reference), known),
            Expr::Inode(..) => (
                Cost::Inode,
                1e-6,
                Needs {
                    inode: true,
                    ..Needs::default()
                },
            ),
            Expr::Permission(test, file, directory) => {
                let rate = match test {
                    PermissionTest::Exact => 0.01,
                    PermissionTest::All => 0.2,
                    PermissionTest::Any if file | directory == 0 => 0.9986,
                    PermissionTest::Any => 0.3,
                };
                (Cost::Stat, rate, known)
            }
            Expr::Readable | Expr::Writable => (Cost::Access, 0.9, Needs::default()),
            Expr::Executable => (Cost::Access, 0.2, Needs::default()),
            Expr::Links(_, count) => {
                let rate = match count {
                    1 => 0.99,
                    2 => 0.01,
                    _ => 0.001,
                };
                (Cost::Stat, rate, known)
            }
            Expr::Owner { .. } if name == "-group" => (Cost::Stat, 0.99, known),
            Expr::Owner { id, .. } => (Cost::Stat, account(*id), known),
            Expr::Unknown { group } => (Cost::Stat, if *group { 1e-4 } else { 1e-3 }, known),
            // 안의 것을 먼저 보는 중이면 하는 일이 없다.
            Expr::Prune if self.settings.contents_first => (Cost::Nothing, 1.0, Needs::default()),
            Expr::Prune | Expr::List(_) => (Cost::Stat, 1.0, known),
            Expr::Quit | Expr::Print(..) => (Cost::Nothing, 1.0, Needs::default()),
            Expr::Printf(_, format) => {
                let (cost, needs) = format_cost(format);
                (cost, 1.0, needs)
            }
            Expr::Delete => (Cost::Disk, 1.0, Needs::default()),
            Expr::Exec { batch, ask, .. } => {
                let cost = match (ask, batch) {
                    (true, _) => Cost::User,
                    (false, Some(_)) => Cost::LaterCommand,
                    (false, None) => Cost::Command,
                };
                (cost, 1.0, Needs::default())
            }
        };
        Traits {
            cost,
            rate,
            needs,
            acts: matches!(
                test,
                Expr::Prune
                    | Expr::Quit
                    | Expr::Print(..)
                    | Expr::Printf(..)
                    | Expr::List(_)
                    | Expr::Delete
                    | Expr::Exec { .. }
            ),
            pattern: match test {
                Expr::Name(_) | Expr::Path(_) => NameTest::Glob,
                Expr::Regex(_) => NameTest::Regex,
                _ => NameTest::None,
            },
        }
    }

    /// 수나 시각과 견주는 술어가 무엇과 견주는지 적는다 (`-D tree`, `-D opt`).
    fn trace_comparison(&mut self, name: &str, test: &Expr) {
        let (compare, lines) = match test {
            Expr::Age(_, window) if name.ends_with("time") => {
                let moment = |time: i128| {
                    let seconds = time.div_euclid(SECOND) as i64;
                    format!("{seconds} {}", self.moment(seconds))
                };
                let mut lines = vec![moment(window.reference)];
                if window.compare == Compare::Equal {
                    lines.push(moment(window.reference + window.length));
                }
                (window.compare, lines)
            }
            Expr::Links(compare, number)
            | Expr::Inode(compare, number)
            | Expr::Owner {
                compare,
                id: number,
                ..
            } if !matches!(name, "-user" | "-group") => (*compare, vec![number.to_string()]),
            _ => return,
        };
        let (kind, sign) = match (compare, lines.len()) {
            (Compare::Less, _) => ("lt", " <"),
            (Compare::Greater, _) => ("gt", " >"),
            (Compare::Equal, 1) => ("eq", " ="),
            (Compare::Equal, _) => ("eq", ">="),
        };
        self.trace.push_str(&format!(
            "inserting {}\n    type: {kind}    {sign}  {}\n",
            &name[1..],
            lines[0]
        ));
        if let Some(end) = lines.get(1) {
            self.trace.push_str(&format!("                 <  {end}\n"));
        }
    }

    /// C의 `ctime`이 적는 꼴.
    fn moment(&self, seconds: i64) -> String {
        DateTime::new(seconds, self.context.clock.zone_at(seconds)).format("%a %b %e %H:%M:%S %Y")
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
    fn reference(&mut self, file: &str) -> Parsed<Metadata> {
        let follow = self.settings.follow != Follow::Never;
        let mut found = super::unix::look(self.context, file, follow);
        if self.debug.stat {
            self.trace
                .push_str(&stat_trace(file, follow && found.is_err()));
        }
        // 끊어진 링크면 링크 자체를 본다.
        if follow && found.is_err() {
            found = super::unix::look(self.context, file, false);
        }
        found.map_err(|error| format!("'{file}': {}", describe(&error)))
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
            Some(of) => {
                let metadata = self.reference(&given)?;
                nanoseconds(stamp_of(self.context, &given, &metadata, of))
            }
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

    fn warn(&mut self, message: &str) {
        self.trace
            .push_str(&format!("{}: warning: {message}\n", self.context.tool.name));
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
                    let first = first.clone();
                    self.warn(&format!(
                        "you have specified the global option {name} after the argument {first}, but global options are not positional, i.e., {name} affects tests specified before it as well as those specified after it.  Please specify global options before other arguments."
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
            "-name" | "-iname" => {
                let pattern = self.glob(name, name == "-iname")?;
                let text = &self.words[self.at - 1];
                if self.warn && text.contains('/') {
                    let instead = name.replace("name", "wholename");
                    self.warn(&format!(
                        "'{name}' matches against basenames only, but the given pattern contains a directory separator ('/'), thus the expression will evaluate to false all the time.  Did you mean '{instead}'?"
                    ));
                }
                Expr::Name(pattern)
            }
            "-path" | "-wholename" | "-ipath" | "-iwholename" => {
                let pattern = self.glob(name, name.starts_with("-i"))?;
                let text = &self.words[self.at - 1];
                if text.ends_with('/') {
                    let text = text.clone();
                    self.warn(&format!(
                        "{name} {text} will not match anything because it ends with /."
                    ));
                }
                Expr::Path(pattern)
            }
            "-lname" => Expr::LinkName(self.glob(name, false)?),
            "-ilname" => Expr::LinkName(self.glob(name, true)?),
            "-regex" | "-iregex" => {
                let text = self.argument(name)?;
                let regex = self.syntax.compile(&text).map_err(|error| {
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
                self.syntax = Dialect::named(&kind).ok_or_else(|| {
                    format!(
                        "Unknown regular expression type '{kind}'; valid types are 'findutils-default', 'ed', 'emacs', 'gnu-awk', 'grep', 'posix-awk', 'awk', 'posix-basic', 'posix-egrep', 'egrep', 'posix-extended', 'posix-minimal-basic', 'sed'."
                    )
                })?;
                Expr::Constant(true)
            }
            "-type" | "-xtype" => {
                let text = self.argument(name)?;
                if text.is_empty() {
                    return Err(format!(
                        "Arguments to {name} should contain at least one letter"
                    ));
                }
                let mut kinds = Vec::new();
                let mut letters = text.chars().peekable();
                while let Some(letter) = letters.next() {
                    if !matches!(letter, 'f' | 'd' | 'l' | 'b' | 'c' | 'p' | 's') {
                        return Err(format!("Unknown argument to {name}: {letter}"));
                    }
                    kinds.push(letter);
                    match letters.next() {
                        None => {}
                        Some(',') if letters.peek().is_none() => {
                            return Err(format!(
                                "Last file type in list argument to {name} is missing, i.e., list is ending on: ','"
                            ));
                        }
                        Some(',') => {}
                        Some(_) => {
                            return Err(format!(
                                "Must separate multiple arguments to {name} using: ','"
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
                let invalid = || format!("Invalid argument `{text}' to -size");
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
                    .ok_or_else(|| format!("Invalid argument {text} to -used"))?;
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
                // GNU는 있는지 볼 때와 정보를 읽을 때 두 번 본다.
                self.reference(&file)?;
                if self.debug.stat {
                    self.reference(&file)?;
                }
                Expr::SameFile(self.context.resolve(&file))
            }
            "-perm" => {
                let text = self.argument(name)?;
                let (test, digits) = match text.as_bytes().first() {
                    Some(b'-') => (PermissionTest::All, &text[1..]),
                    Some(b'/') => (PermissionTest::Any, &text[1..]),
                    _ => (PermissionTest::Exact, text.as_str()),
                };
                let wanted =
                    super::chmod::wanted(digits).ok_or_else(|| format!("invalid mode '{text}'"))?;
                let mode = |directory| super::chmod::apply(&wanted, 0, directory, 0);
                if test == PermissionTest::Any && mode(false) == 0 && mode(true) == 0 {
                    self.warn(&format!(
                        "you have specified a mode pattern {text} (which is equivalent to /000). The meaning of -perm /000 has now been changed to be consistent with -perm -000; that is, while it used to match no files, it now matches all files."
                    ));
                }
                Expr::Permission(test, mode(false), mode(true))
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
                if wanted.is_empty() {
                    return Err(if group {
                        "argument to -group is empty, but should be a group name".to_string()
                    } else {
                        "The argument to -user should not be empty".to_string()
                    });
                }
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
                    let what = if group {
                        "an existing group"
                    } else {
                        "a known user"
                    };
                    return Err(format!("'{wanted}' is not the name of {what}"));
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
            "-quit" => Expr::Quit,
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
                let format = self.argument(name)?;
                self.check_format(&format)?;
                Expr::Printf(Out::Stdout, format)
            }
            "-fprintf" => {
                self.has_action = true;
                // GNU는 형식이 빠졌으면 파일을 만들지 않고 이렇게 알린다.
                if let (Some(file), None) = (self.words.get(self.at), self.words.get(self.at + 1)) {
                    return Err(format!("invalid argument `{file}' to `{name}'"));
                }
                let out = self.target(name)?;
                let format = self.argument(name)?;
                self.check_format(&format)?;
                Expr::Printf(out, format)
            }
            "-ls" => {
                self.has_action = true;
                Expr::List(Out::Stdout)
            }
            "-fls" => {
                self.has_action = true;
                Expr::List(self.target(name)?)
            }
            "-fstype" => Expr::System(self.argument(name)?),
            "-context" => {
                self.argument(name)?;
                return Err("invalid predicate -context: SELinux is not enabled.".to_string());
            }
            "-delete" => {
                self.has_action = true;
                self.settings.contents_first = true;
                Expr::Delete
            }
            "-exec" | "-execdir" | "-ok" | "-okdir" => {
                self.has_action = true;
                let start = self.at;
                let mut words: Vec<String> = Vec::new();
                let mut batch = None;
                let once = name.starts_with("-ok");
                loop {
                    let Some(word) = self.words.get(self.at) else {
                        return Err(format!("missing argument to `{name}'"));
                    };
                    self.at += 1;
                    if word == ";" {
                        if self.at == start + 1 {
                            return Err(format!("invalid argument `;' to `{name}'"));
                        }
                        break;
                    }
                    let last = words.last().filter(|last| last.contains("{}"));
                    if word == "+"
                        && !once
                        && let Some(last) = last
                    {
                        if words.iter().filter(|word| word.contains("{}")).count() > 1 {
                            return Err(format!(
                                "Only one instance of {{}} is supported with {name} ... +"
                            ));
                        }
                        if last != "{}" {
                            return Err(format!(
                                "In '{name} ... {{}} +' the '{{}}' must appear by itself, but you specified '{last}'"
                            ));
                        }
                        words.pop();
                        self.batches.push(Batch {
                            directory: String::new(),
                            in_directory: name.ends_with("dir"),
                            words: words.clone(),
                            names: Vec::new(),
                            length: 0,
                        });
                        batch = Some(self.batches.len() - 1);
                        break;
                    }
                    words.push(word.clone());
                }
                Expr::Exec {
                    words,
                    batch,
                    in_directory: name.ends_with("dir"),
                    ask: name.starts_with("-ok"),
                }
            }
            "-depth" | "-d" => {
                if name == "-d" && self.warn {
                    self.warn("the -d option is deprecated; please use -depth instead, because the latter is a POSIX-compliant feature.");
                }
                self.settings.contents_first = true;
                Expr::Constant(true)
            }
            "-maxdepth" | "-mindepth" => {
                let text = self.argument(name)?;
                if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
                    return Err(format!(
                        "Expected a positive decimal integer argument to {name}, but got '{text}'"
                    ));
                }
                let level = text
                    .parse::<usize>()
                    .map_err(|_| format!("{text}: Numerical result out of range"))?;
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
            "-help" | "--help" => {
                self.answer = Some(TOOL.help.to_string());
                return Err(String::new());
            }
            "-version" | "--version" => {
                self.answer = Some(version());
                return Err(String::new());
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown predicate `{other}'"));
            }
            other => {
                let mut message = format!("paths must precede expression: `{other}'");
                // 앞의 무늬를 쉘이 파일 이름들로 바꾼 것 같으면 알려 준다.
                if let Some(before) = self.tokens.last()
                    && self
                        .context
                        .files
                        .metadata(&self.context.resolve(other))
                        .is_ok()
                {
                    message.push_str(&format!(
                        "\n{}: possible unquoted pattern after predicate `{}'?",
                        self.context.tool.name, before.name
                    ));
                }
                return Err(message);
            }
        })
    }
}

/// 파일의 정보를 읽을 때 `-D stat`이 적는 것. `broken`이면 끊어진 링크라 링크 자체를 본 것이다.
fn stat_trace(path: &str, broken: bool) -> String {
    let mut out = format!("debug_stat ({path})\n");
    if broken {
        out.push_str(&format!(
            "fallback_stat(): stat({path}) failed; falling back on lstat()\n"
        ));
    }
    out
}

/// 진단에 적는 이름: 따옴표로 두르고, 따옴표와 역슬래시, 제어 문자는 C처럼 적는다.
fn quoted(name: &str) -> String {
    let mut out = "'".to_string();
    for c in name.chars() {
        match c {
            '\'' => out.push_str("\\'"),
            '\\' => out.push_str("\\\\"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\x0b' => out.push_str("\\v"),
            '\x0c' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if c.is_ascii_control() => out.push_str(&format!("\\{:03o}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// GNU가 `-printf`의 형식을 읽고 난 뒤의 모습: 역슬래시 자리에 그 글자가 들어가고 뒤의 글자는 남는다.
/// `-D tree`는 이것을 그대로 보여 준다.
fn half_unescaped(format: &str) -> String {
    let mut out = String::new();
    let mut chars = format.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(next) = chars.next() else {
            out.push(c);
            break;
        };
        match next {
            'a' => out.push('\x07'),
            'b' => out.push('\x08'),
            'f' => out.push('\x0c'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'v' => out.push('\x0b'),
            '0'..='7' => {
                let mut value = next as u32 - '0' as u32;
                let mut digits = next.to_string();
                while digits.len() < 3
                    && let Some(digit) = chars.peek().and_then(|digit| digit.to_digit(8))
                {
                    value = value * 8 + digit;
                    digits.extend(chars.next());
                }
                match char::from_u32(value & 0xff) {
                    // C의 문자열은 여기서 끝난다.
                    None | Some('\0') => return out,
                    Some(letter) => out.push(letter),
                }
                out.push_str(&digits);
                continue;
            }
            _ => out.push('\\'),
        }
        out.push(next);
    }
    out
}

/// `-printf`가 아는 글자들. 시각의 `A`, `B`, `C`, `T`는 뒤에 글자가 하나 더 붙어 따로 본다.
const KNOWN_DIRECTIVES: &str = "%abcdDfFgGhHiklmMnpPsStuUyYZ";

/// `-printf`의 형식이 쓰는 정보와 그 품.
fn format_cost(format: &str) -> (Cost, Needs) {
    let (mut cost, mut needs) = (Cost::Nothing, Needs::default());
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                chars.next();
                continue;
            }
            '%' => {}
            _ => continue,
        }
        let letter = chars
            .by_ref()
            .find(|c| !matches!(c, '-' | '+' | ' ' | '#' | '.' | '0'..='9'));
        let Some(letter) = letter else {
            break;
        };
        let own = match letter {
            'i' => {
                needs.inode = true;
                Cost::Inode
            }
            'y' => {
                needs.kind = true;
                Cost::Kind
            }
            'Z' => Cost::Access,
            'l' => {
                needs.stat = true;
                Cost::LinkName
            }
            'a' | 'b' | 'c' | 'D' | 'F' | 'g' | 'G' | 'k' | 'm' | 'M' | 'n' | 's' | 'S' | 't'
            | 'u' | 'U' | 'Y' => {
                needs.stat = true;
                Cost::Stat
            }
            'A' | 'B' | 'C' | 'T' => {
                chars.next();
                needs.stat = true;
                Cost::Stat
            }
            _ => Cost::Nothing,
        };
        cost = cost.max(own);
    }
    (cost, needs)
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
    /// 파일이 있는 파일 시스템의 종류.
    fn system(&self, context: &ToolContext<'_>) -> &'static str {
        let path = context.resolve(self.path);
        mounts::kind_of(super::unix::device_of(context, &path, self.metadata))
    }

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
        Kind::Pipe => 'p',
        Kind::Socket => 's',
        Kind::File => 'f',
    }
}

struct Finder<'a> {
    settings: Settings,
    batches: Vec<Batch>,
    targets: Vec<Target<'a>>,
    now: SystemTime,
    /// `-ls`의 아이노드와 블록 칸의 폭.
    list_widths: (usize, usize),
    /// `-ls`의 주인과 그룹 칸의 너비.
    list_names: (usize, usize),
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
    expression: &'a Node,
    tests: &'a [Expr],
    debug: Debug,
    /// 지금 보는 파일의 정보를 이미 읽은 셈인가. `-D stat`과 `-D search`가 쓴다.
    known: bool,
    /// 식에 `-delete`가 있다.
    deletes: bool,
    /// 지금 시작점이 지킬 폴더와 어떤 사이인가. `-delete`가 있을 때만 본다.
    start: Guard,
    /// `-delete` 때문에 들어가지 않은, 바로 전의 폴더.
    kept: Option<String>,
    /// 바로 전에 들른 것의 깊이 (`-D search`).
    level_before: i32,
}

impl Finder<'_> {
    fn complain(&mut self, context: &mut ToolContext<'_>, message: std::fmt::Arguments<'_>) {
        let _ = context.stdout.flush();
        context.error(message);
        self.status = FAILURE;
    }

    /// 파일의 주인, 그룹, 권한: `ls -l`이 보여 주는 것과 같다.
    fn seen(&self, context: &ToolContext<'_>, entry: &Entry<'_>) -> super::unix::Seen {
        super::unix::seen(
            &context.files.opened_name(
                &context.resolve(entry.path),
                entry.metadata.kind != Kind::Link,
            ),
            entry.metadata,
            entry.path,
            &self.extensions,
        )
    }

    /// 지금 사용자가 파일을 읽거나 쓰거나 실행할 수 있는가. 링크면 가리키는 것을 본다.
    fn permits(&self, context: &ToolContext<'_>, entry: &Entry<'_>, wish: Wish) -> bool {
        let target;
        let entry = if entry.metadata.is_link() {
            match context.files.metadata(&context.resolve(entry.path)) {
                Ok(metadata) => target = metadata,
                Err(_) => return false,
            }
            &Entry {
                metadata: &target,
                ..*entry
            }
        } else {
            entry
        };
        let seen = self.seen(context, entry);
        let facts = Facts {
            user: seen.user,
            group: seen.group,
            mode: seen.mode & 0o7777,
            directory: entry.metadata.is_directory(),
            exact: true,
        };
        permission::permits(&super::unix::identity(context), &facts, wish)
    }

    fn mode(&self, context: &ToolContext<'_>, entry: &Entry<'_>) -> u32 {
        self.seen(context, entry).mode & 0o7777
    }

    /// 이 깊이에서 링크를 따라가는가.
    fn follows(&self, depth: usize) -> bool {
        match self.settings.follow {
            Follow::Always => true,
            Follow::CommandLine => depth == 0,
            Follow::Never => false,
        }
    }

    /// `-D`로 보기로 한 것을 적는다. 지금까지 찾은 것이 먼저 나가게 한다.
    fn trace(&self, context: &mut ToolContext<'_>, text: &str) -> io::Result<()> {
        // GNU는 터미널이 아니면 모아 둔 출력을 내보내지 않고 진단부터 적는다.
        if context.stdout_terminal {
            context.stdout.flush()?;
        }
        context.stderr.write_all(text.as_bytes())
    }

    /// 파일을 다루는 데 쓰는 이름. GNU는 `-L`이 아니면 디렉터리로 들어가서 이름만 쓴다.
    fn short_name(&self, path: &str, depth: usize) -> String {
        if depth == 0 || self.settings.follow == Follow::Always {
            path.to_string()
        } else {
            base_name(path).to_string()
        }
    }

    /// 파일에 들른다. `-D search`면 들렀다고 적는다.
    fn arrive(
        &mut self,
        context: &mut ToolContext<'_>,
        place: (&str, usize),
        how: &str,
    ) -> io::Result<()> {
        let (path, depth) = place;
        // 시작점은 저마다 다른 디렉터리에 있을 수 있다.
        if depth == 0 || self.level_before != depth as i32 {
            self.flush_directory(context)?;
        }
        if !self.debug.search {
            self.level_before = depth as i32;
            return Ok(());
        }
        let name = quoted(path);
        let text = format!(
            "consider_visiting (early): {name}: fts_info={how:<6}, fts_level={depth:>2}, prev_depth={} fts_path={name}, fts_accpath={}\n",
            self.level_before,
            quoted(&self.short_name(path, depth)),
        );
        self.level_before = depth as i32;
        self.trace(context, &text)
    }

    /// 들른 파일을 식으로 확인할지 정했다고 적는다 (`-D search`).
    fn consider(
        &self,
        context: &mut ToolContext<'_>,
        entry: &Entry<'_>,
        how: &str,
        ignore: bool,
    ) -> io::Result<()> {
        if !self.debug.search {
            return Ok(());
        }
        let text = format!(
            "consider_visiting (late): {}: fts_info={how:<6}, isdir={} ignore={} have_stat={} have_type=1 \n",
            quoted(entry.path),
            u8::from(entry.metadata.is_directory()),
            u8::from(ignore),
            u8::from(self.known),
        );
        self.trace(context, &text)
    }

    /// 식을 확인한다. 연산자마다 몇 번 참이었는지 센다.
    fn evaluate(
        &mut self,
        context: &mut ToolContext<'_>,
        node: &Node,
        entry: &Entry<'_>,
    ) -> io::Result<bool> {
        let holds = match node.shape {
            Shape::Primary(at) => {
                if self.debug.stat && node.traits.needs.stat && !self.known {
                    self.known = true;
                    let name = self.short_name(entry.path, entry.depth);
                    self.trace(context, &stat_trace(&name, false))?;
                }
                let tests = self.tests;
                self.test(context, &tests[at], entry)?
            }
            shape => {
                let first = match &node.left {
                    Some(left) => self.evaluate(context, left, entry)?,
                    None => shape != Shape::Or,
                };
                // `-quit`는 그 자리에서 끝낸다. 뒤에 이어진 것도 하지 않는다.
                if self.quit {
                    return Ok(false);
                }
                match (&node.right, shape) {
                    (Some(_), Shape::And) if !first => false,
                    (Some(_), Shape::Or) if first => true,
                    (Some(right), _) => {
                        self.evaluate(context, right, entry)? != (shape == Shape::Not)
                    }
                    (None, _) => first,
                }
            }
        };
        node.visits.set(node.visits.get() + 1);
        node.successes.set(node.successes.get() + u64::from(holds));
        Ok(holds)
    }

    fn test(
        &mut self,
        context: &mut ToolContext<'_>,
        expr: &Expr,
        entry: &Entry<'_>,
    ) -> io::Result<bool> {
        Ok(match expr {
            Expr::Constant(value) => *value,
            Expr::System(kind) => entry.system(context) == kind,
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
                let path = context.resolve(entry.path);
                let letter = if self.follows(entry.depth) {
                    // 링크를 따라가는 중이면 거꾸로 링크 자체를 본다.
                    context
                        .files
                        .link_metadata(&path)
                        .map_or_else(|_| kind_letter(entry.metadata), |own| kind_letter(&own))
                } else if entry.metadata.is_link() {
                    match context.files.metadata(&path) {
                        Ok(target) => kind_letter(&target),
                        // 끊어진 링크는 링크다. 도는 링크 같은 다른 오류는 알린다.
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {
                            if self.debug.stat {
                                let name = self.short_name(entry.path, entry.depth);
                                let lines = stat_trace(&name, true);
                                let line = lines.split_inclusive('\n').next_back();
                                self.trace(context, line.unwrap_or_default())?;
                            }
                            'l'
                        }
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
                _ => false,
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
            Expr::Permission(test, file, directory) => {
                let mode = self.mode(context, entry);
                let wanted = if entry.metadata.is_directory() {
                    directory
                } else {
                    file
                };
                match test {
                    PermissionTest::Exact => mode == *wanted,
                    PermissionTest::All => mode & wanted == *wanted,
                    PermissionTest::Any => *wanted == 0 || mode & wanted != 0,
                }
            }
            Expr::Readable => self.permits(context, entry, Wish::Read),
            Expr::Writable => self.permits(context, entry, Wish::Write),
            Expr::Executable => self.permits(context, entry, Wish::Execute),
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
            Expr::SameFile(other) => context.files.same_file(
                &context.resolve(entry.path),
                other,
                [
                    self.follows(entry.depth),
                    self.settings.follow != Follow::Never,
                ],
            ),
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
                if self.keeps(context, entry, &path) {
                    return Ok(false);
                }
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
                        self.flush_batch(context, *index)?;
                    }
                    let batch = &mut self.batches[*index];
                    batch.length += name.len() + 3;
                    batch.names.push(name);
                    batch.directory = directory;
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
        let seen = self.seen(context, entry);
        let user = super::unix::user_name(context, seen.user);
        let group = super::unix::group_name(context, seen.group);
        self.list_names.0 = self.list_names.0.max(user.len());
        self.list_names.1 = self.list_names.1.max(group.len());
        // 장치는 크기 대신 그 번호를 적는다.
        let size = if entry.metadata.kind == Kind::Character {
            let path = context.resolve(entry.path);
            let (major, minor) = super::unix::device_numbers(&path);
            format!("{major:>3}, {minor:>3}")
        } else {
            entry.metadata.size.to_string()
        };
        let mut line = format!(
            "{inode:>inode_width$} {blocks:>block_width$} {} {:>3} {user:<user_width$} \
             {group:<group_width$} {size:>8} {date} {}",
            super::unix::mode_text_marked(seen.mode),
            entry.links(context),
            escaped(entry.path),
            user_width = self.list_names.0,
            group_width = self.list_names.1,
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
        if self.debug.exec {
            let words: String = arguments
                .iter()
                .map(|word| format!(" {}", quoted(word)))
                .collect();
            let count = arguments.len();
            self.trace(
                context,
                &format!("DebugExec: launching process (argc={count}):{words}\n"),
            )?;
        }
        let (status, process) = context.run_numbered(arguments, environment, directory)?;
        let ended = |status: ExitStatus| {
            format!(
                "DebugExec: process (PID={process}) terminated with exit status: {}\n",
                status.code()
            )
        };
        match status {
            Some(status) => {
                if self.debug.exec {
                    self.trace(context, &ended(status))?;
                }
                Ok(Some(status == ExitStatus::SUCCESS))
            }
            None => {
                let _ = context.stdout.flush();
                context.error(format_args!(
                    "'{}': No such file or directory",
                    arguments[0]
                ));
                if self.debug.exec {
                    self.trace(context, &ended(FAILURE))?;
                }
                Ok(None)
            }
        }
    }

    fn flush_batch(&mut self, context: &mut ToolContext<'_>, index: usize) -> io::Result<()> {
        let batch = &mut self.batches[index];
        if batch.names.is_empty() {
            return Ok(());
        }
        let mut arguments = batch.words.clone();
        arguments.append(&mut batch.names);
        batch.length = 0;
        let directory = if batch.in_directory {
            batch.directory.clone()
        } else {
            context.directory.to_string()
        };
        if self.execute(context, &arguments, &directory)? != Some(true) {
            self.status = FAILURE;
        }
        Ok(())
    }

    /// `-execdir … {} +`로 모아 둔 것을 실행한다. 다른 깊이로 갈 때와 끝날 때 부른다.
    fn flush_directory(&mut self, context: &mut ToolContext<'_>) -> io::Result<()> {
        for index in 0..self.batches.len() {
            if self.batches[index].in_directory {
                self.flush_batch(context, index)?;
            }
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
            let start = at - 1;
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
                    out.extend(&chars[start..*at]);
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
                // `%5%`는 앞의 것만 그대로 적는다.
                '%' if at - start > 2 => {
                    chars[start..at - 1].iter().for_each(|c| push(&mut out, *c));
                    continue;
                }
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
                'M' => text.push_str(&super::unix::mode_text_marked(
                    self.seen(context, entry).mode,
                )),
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
                'F' => text.push_str(entry.system(context)),
                'D' => {
                    let path = context.resolve(entry.path);
                    let device = super::unix::device_of(context, &path, entry.metadata);
                    text.push_str(&device.to_string());
                }
                // 차지한 자리를 크기로 나눈 값. 빈 파일은 1이다.
                'S' => {
                    let size = entry.metadata.size as f64;
                    let taken = (entry.metadata.blocks() * BLOCK) as f64;
                    let ratio = if size == 0.0 { 1.0 } else { taken / size };
                    text.push_str(&find_plan::general(
                        ratio,
                        precision.take().unwrap_or(6),
                        false,
                    ));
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
                _ => {
                    // 모르는 것은 적힌 그대로 둔다.
                    chars[start..at].iter().for_each(|c| push(&mut out, *c));
                    continue;
                }
            }
            // `%d`, `%m`, `%S`는 C의 수를 적는 형식을, 나머지는 글을 적는 형식을 따른다.
            if matches!(directive, 'd' | 'm' | 'S') {
                let exact = precision.is_some();
                if let Some(digits) = precision {
                    text = format!("{text:0>digits$}");
                }
                if directive == 'm' && spec.contains('#') && !text.starts_with('0') {
                    text.insert(0, '0');
                }
                let sign = match directive {
                    'm' => "",
                    _ if spec.contains('+') => "+",
                    _ if spec.contains(' ') => " ",
                    _ => "",
                };
                if spec.contains('0') && !left && !exact {
                    let digits = width.saturating_sub(sign.len());
                    text = format!("{text:0>digits$}");
                }
                text.insert_str(0, sign);
            } else if let Some(precision) = precision {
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
        let follow = self.follows(depth);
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
                self.arrive(context, (path, depth), "FTS_NS")?;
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
            let known = metadata.marks.map(|marks| marks.identity);
            known.or_else(|| context.files.identity(&resolved, true).ok())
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
            self.arrive(context, (path, depth), "FTS_DC")?;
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
        let last = self.settings.contents_first;
        self.prune = false;
        if !self.debug.search && !self.debug.stat {
            self.arrive(context, (path, depth), "")?;
        } else {
            let how = self.kind_of_visit(context, &entry, &resolved, follow);
            self.known = how != "FTS_NSOK";
            self.arrive(context, (path, depth), how)?;
            if how == "FTS_SLNONE" && self.debug.stat {
                let name = self.short_name(path, depth);
                self.trace(context, &stat_trace(&name, true))?;
            }
            let ignore = !evaluate || (last && metadata.is_directory());
            self.consider(context, &entry, how, ignore)?;
        }
        if evaluate && !last {
            self.evaluate(context, expression, &entry)?;
        }
        let descend = metadata.is_directory()
            && depth < self.settings.max_depth
            && !elsewhere
            && !(self.prune && !self.settings.contents_first)
            && !self.quit
            && !self.stays_out(context, &entry, &resolved);
        let mut left = "FTS_DP";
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
                    left = "FTS_DNR";
                    self.arrive(context, (path, depth), left)?;
                    self.complain(context, format_args!("'{path}': {}", describe(&error)));
                }
            }
        }
        if descend && looping && identity.is_some() {
            self.above.pop();
        }
        if self.quit {
            return Ok(());
        }
        if metadata.is_directory() && left == "FTS_DP" {
            self.known = true;
            self.arrive(context, (path, depth), left)?;
            self.consider(context, &entry, left, !(evaluate && last))?;
        }
        if evaluate && last {
            self.evaluate(context, expression, &entry)?;
        }
        Ok(())
    }

    /// `-delete`가 있을 때 들어가면 안 되는 폴더면 알리고 참을 돌려준다: 시스템 폴더의 안과, 그 위에서 시작해
    /// 만난 지킬 폴더다. 지킬 폴더 자신에서 시작했으면 들어간다 (드라이브나 프로필에서 자기 파일을 고르는 것).
    fn stays_out(&mut self, context: &mut ToolContext<'_>, entry: &Entry<'_>, path: &str) -> bool {
        if !self.deletes {
            return false;
        }
        let guard = context.files.guard(path, true);
        if entry.depth == 0 {
            self.start = guard;
        }
        if guard == Guard::Within || guard == Guard::Itself && entry.depth > 0 {
            self.report_kept(context, entry.path);
            self.kept = Some(entry.path.to_string());
            return true;
        }
        false
    }

    /// `-delete`가 지우면 안 되는 것이면 알리고 참을 돌려준다.
    fn keeps(&mut self, context: &mut ToolContext<'_>, entry: &Entry<'_>, path: &str) -> bool {
        // 들어가지 않은 폴더는 이미 알렸다.
        if self.kept.as_deref() == Some(entry.path) {
            return true;
        }
        // 들어간 폴더 안의 파일은 지킬 것이 아니다. 드라이브의 최상위에서 시작했을 때만 바로 아래에 시동 파일이 있다.
        let deep = entry.depth > 1 || entry.depth == 1 && self.start == Guard::Free;
        if deep && !entry.metadata.is_directory() {
            return false;
        }
        // 품은 폴더는 비어 있지 않으므로 지우라고 해도 지워지지 않는다. 그 오류가 까닭을 말한다.
        if matches!(context.files.guard(path, false), Guard::Free | Guard::Above) {
            return false;
        }
        self.report_kept(context, entry.path);
        true
    }

    fn report_kept(&mut self, context: &mut ToolContext<'_>, path: &str) {
        let _ = context.stdout.flush();
        super::transfer::report_guarded(context, format_args!("cannot delete '{path}'"), path);
        self.status = FAILURE;
    }

    /// GNU가 디렉터리를 읽는 함수(`fts`)가 이 파일을 부르는 이름 (`-D search`).
    fn kind_of_visit(
        &self,
        context: &ToolContext<'_>,
        entry: &Entry<'_>,
        resolved: &str,
        follow: bool,
    ) -> &'static str {
        if entry.metadata.is_directory() {
            "FTS_D"
        } else if entry.metadata.is_link() && follow {
            "FTS_SLNONE"
        } else if entry.depth == 0 {
            match entry.metadata.kind {
                Kind::Link => "FTS_SL",
                Kind::Character | Kind::Pipe | Kind::Socket => "FTS_DEFAULT",
                _ => "FTS_F",
            }
        } else if follow
            && context
                .files
                .link_metadata(resolved)
                .is_ok_and(|metadata| metadata.is_link())
        {
            "FTS_F"
        } else {
            // 디렉터리에 적힌 종류만 알고 정보는 아직 읽지 않았다.
            "FTS_NSOK"
        }
    }
}

fn version() -> String {
    format!("find (zacosh) {}\n", env!("CARGO_PKG_VERSION"))
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let mut follow = Follow::Never;
    let mut debug = Debug::default();
    let mut level = 2;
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
                        _ if debug.turn_on(flag) => {}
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
                context.stdout.write_all(version().as_bytes())?;
                return Ok(ExitStatus::SUCCESS);
            }
            "-O" => {
                context.error(format_args!(
                    "The -O option must be immediately followed by a decimal integer"
                ));
                return Ok(FAILURE);
            }
            option if option.starts_with("-O") => {
                let digits = &option[2..];
                if !digits.as_bytes()[0].is_ascii_digit() {
                    context.error(format_args!(
                        "Please specify a decimal number immediately after -O"
                    ));
                    return Ok(FAILURE);
                }
                if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                    context.error(format_args!("Invalid optimisation level {digits}"));
                    return Ok(FAILURE);
                }
                level = match digits.parse::<u64>() {
                    Ok(number) if number <= 0xffff => number as u32,
                    Ok(number) => {
                        context.error(format_args!("Optimisation level {number} is too high.  If you want to find files very quickly, consider using GNU locate."));
                        return Ok(FAILURE);
                    }
                    Err(_) => {
                        context.error(format_args!(
                            "Invalid optimisation level {digits}: Numerical result out of range"
                        ));
                        return Ok(FAILURE);
                    }
                };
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
            // 맨 앞의 `)`와 `,`는 시작점의 이름으로 본다.
            (word.starts_with('-') && word.len() > 1) || matches!(word.as_str(), "(" | "!")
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
        syntax: Dialect::Default,
        now,
        day_start: nanoseconds(now) - DAY,
        full_days: false,
        // GNU는 표준 입력이 터미널일 때 알린다.
        warn: context.stdin_terminal,
        first_test: None,
        tokens: vec![Token::operator(Shape::Open, "(")],
        tests: Vec::new(),
        debug,
        trace: String::new(),
        answer: None,
    };
    if debug.time {
        let (seconds, _) = super::unix::epoch(now);
        let day = parser.moment(seconds - 86_400);
        parser.trace = format!("cur_day_start = {day}\n");
    }
    let parsed = parser.read().and_then(|()| parser.finish());
    let (tests, trace, answer) = (parser.tests, parser.trace, parser.answer);
    let targets = parser.targets;
    let (settings, batches) = (parser.settings, parser.batches);
    context.stderr.write_all(trace.as_bytes())?;
    if let Some(answer) = answer {
        context.stdout.write_all(answer.as_bytes())?;
        return Ok(ExitStatus::SUCCESS);
    }
    let expression = match parsed {
        Ok(expression) => expression,
        Err(message) => {
            context.error(format_args!("{message}"));
            return Ok(FAILURE);
        }
    };
    let report = Report {
        tree: debug.tree,
        optimiser: debug.optimiser,
        level,
    };
    let mut trace = String::new();
    let expression = find_plan::optimise(expression, report, &mut trace);
    if debug.tree || debug.optimiser {
        trace.push_str(&find_plan::line(&expression, debug.rates));
        context.stderr.write_all(trace.as_bytes())?;
    }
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
        list_names: (8, 8),
        device: None,
        above: Vec::new(),
        extensions,
        status: ExitStatus::SUCCESS,
        quit: false,
        prune: false,
        expression: &expression,
        tests: &tests,
        debug,
        known: false,
        deletes: tests.iter().any(|test| matches!(test, Expr::Delete)),
        start: Guard::Free,
        kept: None,
        level_before: i32::MIN,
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
    if debug.rates && !finder.quit {
        let text = format!(
            "Predicate success rates after completion:\n{}",
            find_plan::line(&expression, true)
        );
        finder.trace(context, &text)?;
    }
    for index in 0..finder.batches.len() {
        finder.flush_batch(context, index)?;
    }
    for mut target in finder.targets {
        let result = io::Write::flush(&mut target.file);
        if !context.settle(&format!("'{}'", target.name), result)? {
            finder.status = FAILURE;
        }
    }
    Ok(finder.status)
}
