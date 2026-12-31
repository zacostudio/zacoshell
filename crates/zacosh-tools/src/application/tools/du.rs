//! `du`: 파일과 디렉터리가 디스크에서 차지하는 크기를 센다.

use std::collections::HashSet;
use std::io;
use std::time::SystemTime;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::calendar::DateTime;
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::pattern::{Pattern, PatternPiece};

use super::units::{self, Problem, Unit};
use super::{text, unix};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Parsed, Spec};
use crate::domain::path::join;
use crate::domain::port::{BLOCK, Clock, FileIdentity, Metadata};

pub(crate) const TOOL: Tool = Tool {
    name: "du",
    run,
    help: "\
Usage: du [OPTION]... [FILE]...
  or:  du [OPTION]... --files0-from=F
Summarize disk usage of the set of FILEs, recursively for directories.

Mandatory arguments to long options are mandatory for short options too.
  -0, --null            end each output line with NUL, not newline
  -a, --all             write counts for all files, not just directories
      --apparent-size   print apparent sizes, rather than disk usage; although
                          the apparent size is usually smaller, it may be
                          larger due to holes in ('sparse') files, internal
                          fragmentation, indirect blocks, and the like
  -B, --block-size=SIZE  scale sizes by SIZE before printing them; e.g.,
                           '-BM' prints sizes in units of 1,048,576 bytes;
                           see SIZE format below
  -b, --bytes           equivalent to '--apparent-size --block-size=1'
  -c, --total           produce a grand total
  -D, --dereference-args  dereference only symlinks that are listed on the
                          command line
  -d, --max-depth=N     print the total for a directory (or file, with --all)
                          only if it is N or fewer levels below the command
                          line argument;  --max-depth=0 is the same as
                          --summarize
      --files0-from=F   summarize disk usage of the
                          NUL-terminated file names specified in file F;
                          if F is -, then read names from standard input
  -H                    equivalent to --dereference-args (-D)
  -h, --human-readable  print sizes in human readable format (e.g., 1K 234M 2G)
      --inodes          list inode usage information instead of block usage
  -k                    like --block-size=1K
  -L, --dereference     dereference all symbolic links
  -l, --count-links     count sizes many times if hard linked
  -m                    like --block-size=1M
  -P, --no-dereference  don't follow any symbolic links (this is the default)
  -S, --separate-dirs   for directories do not include size of subdirectories
      --si              like -h, but use powers of 1000 not 1024
  -s, --summarize       display only a total for each argument
  -t, --threshold=SIZE  exclude entries smaller than SIZE if positive,
                          or entries greater than SIZE if negative
      --time            show time of the last modification of any file in the
                          directory, or any of its subdirectories
      --time=WORD       show time as WORD instead of modification time:
                          atime, access, use, ctime or status
      --time-style=STYLE  show times using STYLE, which can be:
                            full-iso, long-iso, iso, or +FORMAT;
                            FORMAT is interpreted like in 'date'
  -X, --exclude-from=FILE  exclude files that match any pattern in FILE
      --exclude=PATTERN    exclude files that match PATTERN
  -x, --one-file-system    skip directories on different file systems
      --help     display this help and exit
      --version  output version information and exit

Display values are in units of the first available SIZE from --block-size,
and the DU_BLOCK_SIZE, BLOCK_SIZE and BLOCKSIZE environment variables.
Otherwise, units default to 1024 bytes (or 512 if POSIXLY_CORRECT is set).

The SIZE argument is an integer and optional unit (example: 10K is 10*1024).
Units are K,M,G,T,P,E,Z,Y (powers of 1024) or KB,MB,... (powers of 1000).
Binary prefixes can be used, too: KiB=K, MiB=M, and so on.
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("0", "null"),
    Spec::new("a", "all"),
    Spec::long("apparent-size"),
    Spec::new("B", "block-size").value(),
    Spec::new("b", "bytes"),
    Spec::new("c", "total"),
    Spec::new("D", "dereference-args"),
    Spec::new("d", "max-depth").value(),
    Spec::short("H"),
    Spec::new("h", "human-readable"),
    Spec::short("k"),
    Spec::new("L", "dereference"),
    Spec::new("l", "count-links"),
    Spec::short("m"),
    Spec::new("P", "no-dereference"),
    Spec::new("S", "separate-dirs"),
    Spec::long("si"),
    Spec::new("s", "summarize"),
    Spec::new("t", "threshold").value(),
    Spec::new("x", "one-file-system"),
    Spec::long("exclude").value(),
    Spec::new("X", "exclude-from").value(),
    Spec::long("files0-from").value(),
    Spec::long("inodes"),
    Spec::long("time").optional(),
    Spec::long("time-style").value(),
];

/// 크기와 함께 적을 시각 (`--time`).
struct Times {
    /// 수정 시각 대신 접근 시각을 적는다.
    accessed: bool,
    /// `date`의 형식.
    format: String,
}

impl Times {
    fn of(&self, metadata: &Metadata) -> SystemTime {
        if self.accessed {
            metadata.accessed
        } else {
            // Windows에는 상태가 바뀐 시각이 따로 없다. `ctime`도 수정 시각이다.
            metadata.modified
        }
    }

    fn text(&self, clock: &dyn Clock, time: SystemTime) -> String {
        let (seconds, nanos) = unix::epoch(time);
        DateTime::new(seconds, clock.zone_at(seconds)).format_gnulib(&self.format, nanos)
    }
}

/// 센 것: 바이트 수와 파일 수, 그 안에서 가장 늦은 시각.
#[derive(Clone, Copy, Default)]
struct Usage {
    bytes: u64,
    files: u64,
    latest: Option<SystemTime>,
}

impl Usage {
    fn add(&mut self, other: Self) {
        self.bytes = self.bytes.saturating_add(other.bytes);
        self.files += other.files;
        self.latest = self.latest.max(other.latest);
    }
}

/// `--time-style`(없으면 `TIME_STYLE`)이 말하는 형식.
fn time_format(context: &mut ToolContext<'_>, given: Option<&str>) -> Result<String, ExitStatus> {
    let style = match given {
        Some(style) => style.to_string(),
        None => {
            let mut style = context.variable("TIME_STYLE").unwrap_or("long-iso");
            while let Some(rest) = style.strip_prefix("posix-") {
                style = rest;
            }
            match style {
                "locale" => "long-iso".to_string(),
                // `ls`는 줄을 나누어 형식 둘을 받는다. 여기서는 첫 줄만 쓴다.
                style if style.starts_with('+') => style.lines().next().unwrap_or("+").to_string(),
                style => style.to_string(),
            }
        }
    };
    if let Some(format) = style.strip_prefix('+') {
        return Ok(format.to_string());
    }
    match text::choose(&style, &[("full-iso", 0), ("long-iso", 1), ("iso", 2)]) {
        Ok(0) => Ok("%Y-%m-%d %H:%M:%S.%N %z".to_string()),
        Ok(1) => Ok("%Y-%m-%d %H:%M".to_string()),
        Ok(_) => Ok("%Y-%m-%d".to_string()),
        Err(problem) => Err(context.usage_error(format_args!(
            "{problem} argument '{style}' for 'time style'\nValid arguments are:\n  - 'full-iso'\n  - 'long-iso'\n  - 'iso'"
        ))),
    }
}

/// 어느 링크를 따라가는가.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Follow {
    Never,
    /// 명령줄에 적은 것만 (`-D`).
    Operands,
    Always,
}

struct Job {
    unit: Unit,
    /// 차지한 자리 대신 파일의 크기를 센다.
    apparent: bool,
    /// 크기 대신 파일의 수를 적는다.
    inodes: bool,
    all: bool,
    /// 이보다 깊은 것은 적지 않는다.
    depth: usize,
    separate: bool,
    follow: Follow,
    one_file_system: bool,
    /// 이보다 작은 것은 적지 않는다. 음수면 이보다 큰 것을 적지 않는다.
    threshold: i64,
    excluded: Vec<Pattern>,
    /// 하드 링크로 이어진 파일을 이름마다 센다.
    count_links: bool,
    /// 디렉터리도 이미 센 것이면 건너뛴다. 피연산자가 여럿이거나 링크를 따라가면 같은 곳에 또 올 수 있다.
    remember_directories: bool,
    counted: HashSet<FileIdentity>,
    /// 지금 들어와 있는 디렉터리들. 링크를 따라가다 제자리로 돌아온 것을 알아본다.
    inside: Vec<FileIdentity>,
    /// 지금 보는 피연산자가 있는 파일 시스템.
    device: Option<u64>,
    end: u8,
    times: Option<Times>,
    /// 지금까지 센 모든 것 (`-c`).
    total: Usage,
    failed: bool,
}

impl Job {
    fn line(&self, context: &mut ToolContext<'_>, usage: Usage, name: &str) -> io::Result<()> {
        let size = if self.inodes {
            self.unit.count_text(usage.files)
        } else {
            self.unit.text(usage.bytes)
        };
        let time = match (&self.times, usage.latest) {
            (Some(times), Some(latest)) => format!("{}\t", times.text(context.clock, latest)),
            // 하나도 재지 못한 합계는 GNU에서 가장 이른 시각이다. 여기서는 비워 둔다.
            (Some(_), None) => "\t".to_string(),
            (None, _) => String::new(),
        };
        context
            .stdout
            .write_all(format!("{size}\t{time}{name}").as_bytes())?;
        context.stdout.write_all(&[self.end])
    }

    /// `--threshold`가 이것을 적게 하는가.
    fn wanted(&self, usage: Usage) -> bool {
        let amount = if self.inodes {
            usage.files
        } else {
            usage.bytes
        };
        if self.threshold < 0 {
            amount <= self.threshold.unsigned_abs()
        } else {
            amount >= self.threshold.unsigned_abs()
        }
    }

    /// 뺄 이름인가. 경로 전체와, `/` 뒤에서 시작하는 모든 뒷부분에 맞춰 본다.
    fn excludes(&self, name: &str) -> bool {
        !self.excluded.is_empty()
            && std::iter::once(name)
                .chain(
                    name.match_indices('/')
                        .map(|(at, _)| &name[at + 1..])
                        .filter(|rest| !rest.is_empty() && !rest.starts_with('/')),
                )
                .any(|part| self.excluded.iter().any(|pattern| pattern.matches(part)))
    }

    fn complain(&mut self, context: &mut ToolContext<'_>, message: std::fmt::Arguments<'_>) {
        context.error(message);
        self.failed = true;
    }

    /// `name`과 그 아래를 세면서 적을 것을 적는다. 담고 있는 디렉터리에 더할 것을 돌려준다.
    fn measure(
        &mut self,
        context: &mut ToolContext<'_>,
        name: &str,
        depth: usize,
    ) -> io::Result<Usage> {
        context.check()?;
        let nothing = Usage::default();
        if self.excludes(name) {
            return Ok(nothing);
        }
        let path = context.resolve(name);
        let follow = match self.follow {
            Follow::Never => false,
            Follow::Operands => depth == 0,
            Follow::Always => true,
        };
        let metadata = match unix::look(context, name, follow) {
            Ok(metadata) => metadata,
            // GNU는 디렉터리 안에서 만난 끊긴 링크의 까닭은 적지 않는다.
            Err(error)
                if follow
                    && depth > 0
                    && error.kind() == io::ErrorKind::NotFound
                    && context.files.link_metadata(&path).is_ok() =>
            {
                self.complain(context, format_args!("cannot access '{name}'"));
                return Ok(nothing);
            }
            Err(error) => {
                self.complain(
                    context,
                    format_args!("cannot access '{name}': {}", describe(&error)),
                );
                return Ok(nothing);
            }
        };
        let directory = metadata.is_directory();
        // 누구인지 묻는 데는 파일을 열어야 한다. 꼭 필요할 때만 묻는다.
        let remember = !self.count_links && (!directory || self.remember_directories);
        let watch = directory && self.follow == Follow::Always;
        let identity = if remember || watch || self.one_file_system {
            context
                .files
                .identity(&path, follow || name.ends_with('/'))
                .ok()
        } else {
            None
        };
        if depth == 0 {
            self.device = identity.map(|identity| identity.device);
        } else if self.one_file_system
            && identity.is_some_and(|identity| Some(identity.device) != self.device)
        {
            return Ok(nothing);
        }
        if let Some(identity) = identity {
            if remember && !self.counted.insert(identity) {
                return Ok(nothing);
            }
            // 링크가 자기를 담은 디렉터리로 돌아왔다. GNU도 말없이 넘어간다.
            if watch && self.inside.contains(&identity) {
                return Ok(nothing);
            }
        }
        let own = Usage {
            bytes: if self.apparent {
                metadata.size
            } else {
                metadata.blocks() * BLOCK
            },
            files: 1,
            latest: self.times.as_ref().map(|times| times.of(&metadata)),
        };
        self.total.add(own);
        let mut usage = own;
        if directory {
            if let Some(identity) = identity.filter(|_| watch) {
                self.inside.push(identity);
            }
            match context.files.read_directory(&path) {
                // GNU처럼 파일 시스템이 주는 차례대로 본다.
                Ok(entries) => {
                    for entry in entries {
                        usage.add(self.measure(context, &join(name, &entry.name), depth + 1)?);
                    }
                }
                Err(error) => self.complain(
                    context,
                    format_args!("cannot read directory '{name}': {}", describe(&error)),
                ),
            }
            if watch && identity.is_some() {
                self.inside.pop();
            }
        }
        if (depth == 0 || (directory || self.all) && depth <= self.depth) && self.wanted(usage) {
            self.line(context, usage, name)?;
        }
        Ok(if self.separate && directory {
            nothing
        } else {
            usage
        })
    }
}

/// `-X`가 가리키는 파일의 형식들: 한 줄에 하나씩이고, 줄 끝의 빈칸과 빈 줄은 보지 않는다.
fn patterns_in(context: &mut ToolContext<'_>, name: &str) -> io::Result<Vec<Pattern>> {
    let bytes = text::read_all(context, name)?;
    Ok(String::from_utf8_lossy(&bytes)
        .split('\n')
        .map(|line| line.trim_end_matches([' ', '\t', '\r', '\x0b', '\x0c']))
        .filter(|line| !line.is_empty())
        .map(|line| Pattern::new(&[PatternPiece::pattern(line)]))
        .collect())
}

/// 옵션을 읽는다. 사용법이 틀렸으면 알리고 종료 상태를 `Err`로 준다.
fn job(
    context: &mut ToolContext<'_>,
    parsed: &Parsed,
    arguments: &[String],
) -> io::Result<Result<Job, ExitStatus>> {
    let mut job = Job {
        unit: Unit::from_environment(context, "DU_BLOCK_SIZE"),
        apparent: false,
        inodes: parsed.has("inodes"),
        all: parsed.has("all"),
        depth: usize::MAX,
        separate: parsed.has("separate-dirs"),
        follow: Follow::Never,
        one_file_system: parsed.has("one-file-system"),
        threshold: 0,
        excluded: Vec::new(),
        count_links: parsed.has("count-links"),
        remember_directories: false,
        counted: HashSet::new(),
        inside: Vec::new(),
        device: None,
        end: if parsed.has("null") { 0 } else { b'\n' },
        times: None,
        total: Usage::default(),
        failed: false,
    };
    // 크기의 오류에는 짧은 옵션으로 적었으면 짧은 이름이 나온다.
    let shown = |long: &'static str, short: &'static str| {
        let start = &long[..4];
        if arguments.iter().any(|argument| argument.starts_with(start)) {
            long
        } else {
            short
        }
    };
    let mut depth: Option<usize> = None;
    let mut accessed = false;
    let mut usable = true;
    for (name, given) in &parsed.options {
        let value = given.as_deref().unwrap_or("");
        match *name {
            "apparent-size" => job.apparent = true,
            "bytes" => (job.apparent, job.unit) = (true, Unit::blocks(1)),
            "k" => job.unit = Unit::blocks(1024),
            "m" => job.unit = Unit::blocks(1 << 20),
            "human-readable" => job.unit = Unit::Human(1024),
            "si" => job.unit = Unit::Human(1000),
            "dereference" => job.follow = Follow::Always,
            "dereference-args" | "H" => job.follow = Follow::Operands,
            "no-dereference" => job.follow = Follow::Never,
            "block-size" => match Unit::parse(value) {
                Ok(unit) => job.unit = unit,
                Err(problem) => {
                    let message = problem.text(shown("--block-size", "-B"), value);
                    context.error(format_args!("{message}"));
                    return Ok(Err(FAILURE));
                }
            },
            "max-depth" => match units::number(value, "") {
                (levels, None) if i64::try_from(levels).is_ok() => {
                    depth = Some(usize::try_from(levels).unwrap_or(usize::MAX));
                }
                _ => {
                    context.error(format_args!("invalid maximum depth '{value}'"));
                    usable = false;
                }
            },
            "threshold" => {
                let (negative, size) = match value.strip_prefix('-') {
                    Some(size) if !size.starts_with(['+', '-']) => (true, size),
                    _ => (false, value),
                };
                let option = shown("--threshold", "-t");
                let message = match units::number(size, "kKmMGTPEZY0") {
                    (0, None) if negative => Some("invalid --threshold argument '-0'".to_string()),
                    (_, Some(problem)) => Some(problem.text(option, value)),
                    (size, None) => match i64::try_from(size) {
                        Ok(size) => {
                            job.threshold = if negative { -size } else { size };
                            None
                        }
                        Err(_) => Some(Problem::TooLarge.text(option, value)),
                    },
                };
                if let Some(message) = message {
                    context.error(format_args!("{message}"));
                    return Ok(Err(FAILURE));
                }
            }
            "time" => {
                let words = [
                    ("atime", 0),
                    ("access", 0),
                    ("use", 0),
                    ("ctime", 1),
                    ("status", 1),
                ];
                accessed = match given.as_deref() {
                    None => false,
                    Some(word) => match text::choose(word, &words) {
                        Ok(kind) => kind == 0,
                        Err(problem) => {
                            return Ok(Err(context.usage_error(format_args!(
                                "{problem} argument '{word}' for '--time'\nValid arguments are:\n  - 'atime', 'access', 'use'\n  - 'ctime', 'status'"
                            ))));
                        }
                    },
                };
            }
            "exclude" => job
                .excluded
                .push(Pattern::new(&[PatternPiece::pattern(value)])),
            "exclude-from" => match patterns_in(context, value) {
                Ok(patterns) => job.excluded.extend(patterns),
                Err(error) => {
                    context.error(format_args!("{value}: {}", describe(&error)));
                    usable = false;
                }
            },
            _ => {}
        }
    }
    if !usable {
        return Ok(Err(context.try_help()));
    }
    if parsed.has("summarize") {
        if job.all {
            return Ok(Err(context.usage_error(format_args!(
                "cannot both summarize and show all entries"
            ))));
        }
        match depth {
            None => {}
            Some(0) => context.error(format_args!(
                "warning: summarizing is the same as using --max-depth=0"
            )),
            Some(depth) => {
                return Ok(Err(context.usage_error(format_args!(
                    "warning: summarizing conflicts with --max-depth={depth}"
                ))));
            }
        }
        depth = Some(0);
    }
    job.depth = depth.unwrap_or(usize::MAX);
    if job.inodes && job.apparent {
        context.error(format_args!(
            "warning: options --apparent-size and -b are ineffective with --inodes"
        ));
    }
    if parsed.has("time") {
        match time_format(context, parsed.value("time-style")) {
            Ok(format) => job.times = Some(Times { accessed, format }),
            Err(status) => return Ok(Err(status)),
        }
    }
    Ok(Ok(job))
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let mut job = match job(context, &parsed, arguments)? {
        Ok(job) => job,
        Err(status) => return Ok(status),
    };
    let list = parsed.value("files0-from");
    let mut names = parsed.operands.clone();
    if let Some(list) = list {
        if let Some(extra) = names.first() {
            return Ok(context.usage_error(format_args!(
                "extra operand '{extra}'\nfile operands cannot be combined with --files0-from"
            )));
        }
        let bytes = match text::read_all(context, list) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::IsADirectory => {
                context.error(format_args!("{list}: read error: {}", describe(&error)));
                return Ok(FAILURE);
            }
            Err(error) => {
                context.error(format_args!(
                    "cannot open '{list}' for reading: {}",
                    describe(&error)
                ));
                return Ok(FAILURE);
            }
        };
        names = String::from_utf8_lossy(&bytes)
            .split_terminator('\0')
            .map(str::to_string)
            .collect();
    } else if names.is_empty() {
        names.push(".".to_string());
    }
    // 목록에서 읽을 때는 GNU처럼 여럿이라고 본다.
    job.remember_directories = list.is_some() || names.len() > 1 || job.follow == Follow::Always;
    for (index, name) in names.iter().enumerate() {
        if name.is_empty() {
            match list {
                Some(list) => job.complain(
                    context,
                    format_args!("{list}:{}: invalid zero-length file name", index + 1),
                ),
                None => job.complain(context, format_args!("invalid zero-length file name")),
            }
            continue;
        }
        if list == Some("-") && name == "-" {
            job.complain(
                context,
                format_args!("when reading file names from stdin, no file name of '-' allowed"),
            );
            continue;
        }
        // 끝에 겹쳐 적은 `/`는 하나로 줄인다.
        let trimmed = name.trim_end_matches('/');
        let name = match name.len() - trimmed.len() {
            0 | 1 => name.as_str(),
            _ => &name[..trimmed.len() + 1],
        };
        job.measure(context, name, 0)?;
    }
    if parsed.has("total") {
        let total = job.total;
        job.line(context, total, "total")?;
    }
    Ok(if job.failed {
        FAILURE
    } else {
        ExitStatus::SUCCESS
    })
}
