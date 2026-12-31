//! `du`: 파일과 디렉터리가 디스크에서 차지하는 크기를 센다.

use std::io;
use std::time::SystemTime;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::calendar::DateTime;
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::pattern::{Pattern, PatternPiece};

use super::ls::human;
use super::{text, unix};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::path::{base_name, join};
use crate::domain::port::{Clock, Kind, Metadata};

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
    Spec::long("time").optional(),
    Spec::long("time-style").value(),
];

#[derive(Clone, Copy)]
enum Unit {
    Blocks(u64),
    Human(u64),
}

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

/// 차지하는 바이트 수와, 그 안에서 가장 늦은 시각.
#[derive(Clone, Copy, Default)]
struct Usage {
    bytes: u64,
    latest: Option<SystemTime>,
}

impl Usage {
    fn add(&mut self, other: Self) {
        self.bytes += other.bytes;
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

struct Job {
    unit: Unit,
    /// `-BK`처럼 숫자 없이 단위만 적었을 때 값 뒤에 붙일 것.
    suffix: String,
    /// 차지한 자리 대신 파일의 크기를 센다.
    apparent: bool,
    all: bool,
    /// 이보다 깊은 것은 적지 않는다.
    depth: Option<usize>,
    separate: bool,
    follow: bool,
    /// 이보다 작은 것은 적지 않는다. 음수면 이보다 큰 것을 적지 않는다.
    threshold: i128,
    excluded: Vec<Pattern>,
    end: u8,
    times: Option<Times>,
    failed: bool,
}

impl Job {
    fn line(&self, context: &mut ToolContext<'_>, usage: Usage, name: &str) -> io::Result<()> {
        let bytes = usage.bytes;
        if self.threshold > 0 && i128::from(bytes) < self.threshold
            || self.threshold < 0 && i128::from(bytes) > -self.threshold
        {
            return Ok(());
        }
        let size = match self.unit {
            Unit::Blocks(size) => format!("{}{}", bytes.div_ceil(size), self.suffix),
            Unit::Human(base) => human(bytes, base),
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

    /// `name`과 그 아래가 차지하는 것. 가면서 적을 것을 적는다.
    fn measure(
        &mut self,
        context: &mut ToolContext<'_>,
        name: &str,
        depth: usize,
    ) -> io::Result<Usage> {
        context.check()?;
        let path = context.resolve(name);
        let found = if self.follow || depth == 0 && name.ends_with('/') {
            context.files.metadata(&path)
        } else {
            context.files.link_metadata(&path)
        };
        let metadata = match found {
            Ok(metadata) => metadata,
            Err(error) => {
                context.error(format_args!("cannot access '{name}': {}", describe(&error)));
                self.failed = true;
                return Ok(Usage::default());
            }
        };
        let own = match metadata.kind {
            Kind::Link => 0,
            _ if self.apparent => {
                if metadata.kind == Kind::Directory {
                    0
                } else {
                    metadata.size
                }
            }
            // 차지한 자리는 512바이트 단위로 센다.
            _ => {
                context
                    .files
                    .allocated(&path)
                    .unwrap_or(metadata.size)
                    .div_ceil(512)
                    * 512
            }
        };
        let own = Usage {
            bytes: own,
            latest: self.times.as_ref().map(|times| times.of(&metadata)),
        };
        if metadata.kind != Kind::Directory {
            if self.all && self.depth.is_none_or(|most| depth <= most) || depth == 0 {
                self.line(context, own, name)?;
            }
            return Ok(own);
        }
        let mut total = own;
        match context.files.read_directory(&path) {
            Ok(mut entries) => {
                entries.sort_by(|left, right| left.name.cmp(&right.name));
                for entry in entries {
                    if self
                        .excluded
                        .iter()
                        .any(|pattern| pattern.matches(&entry.name))
                    {
                        continue;
                    }
                    let child = join(name, &entry.name);
                    let directory = context
                        .files
                        .link_metadata(&context.resolve(&child))
                        .is_ok_and(|metadata| metadata.kind == Kind::Directory);
                    let size = self.measure(context, &child, depth + 1)?;
                    if !(self.separate && directory) {
                        total.add(size);
                    }
                }
            }
            Err(error) => {
                context.error(format_args!(
                    "cannot read directory '{name}': {}",
                    describe(&error)
                ));
                self.failed = true;
            }
        }
        if self.depth.is_none_or(|most| depth <= most) {
            self.line(context, total, name)?;
        }
        Ok(total)
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let mut job = Job {
        unit: Unit::Blocks(1024),
        suffix: String::new(),
        apparent: false,
        all: parsed.has("all"),
        depth: None,
        separate: parsed.has("separate-dirs"),
        follow: parsed.has("dereference"),
        threshold: 0,
        excluded: Vec::new(),
        end: if parsed.has("null") { 0 } else { b'\n' },
        times: None,
        failed: false,
    };
    let summarize = parsed.has("summarize");
    let mut accessed = false;
    for (name, given) in &parsed.options {
        let value = given.as_deref().unwrap_or("");
        match *name {
            "apparent-size" => job.apparent = true,
            "bytes" => (job.apparent, job.unit) = (true, Unit::Blocks(1)),
            "k" => job.unit = Unit::Blocks(1024),
            "m" => job.unit = Unit::Blocks(1 << 20),
            "human-readable" => job.unit = Unit::Human(1024),
            "si" => job.unit = Unit::Human(1000),
            "block-size" => {
                let digits = value.bytes().take_while(u8::is_ascii_digit).count();
                let sized = if digits == 0 {
                    text::size(&format!("1{value}"))
                } else {
                    text::size(value)
                };
                match sized {
                    Some(size) if size > 0 => {
                        job.unit = Unit::Blocks(size);
                        job.suffix = if digits == 0 {
                            value.to_string()
                        } else {
                            String::new()
                        };
                    }
                    _ => {
                        context.error(format_args!("invalid -B argument '{value}'"));
                        return Ok(FAILURE);
                    }
                }
            }
            "max-depth" => match value.parse() {
                Ok(depth) => job.depth = Some(depth),
                Err(_) => {
                    return Ok(context.usage_error(format_args!("invalid maximum depth '{value}'")));
                }
            },
            "threshold" => {
                let (negative, size) = match value.strip_prefix('-') {
                    Some(size) => (true, size),
                    None => (false, value),
                };
                match text::size(size) {
                    Some(size) if negative => job.threshold = -i128::from(size),
                    Some(size) => job.threshold = i128::from(size),
                    None => {
                        context.error(format_args!("invalid --threshold argument '{value}'"));
                        return Ok(FAILURE);
                    }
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
                            return Ok(context.usage_error(format_args!(
                                "{problem} argument '{word}' for '--time'\nValid arguments are:\n  - 'atime', 'access', 'use'\n  - 'ctime', 'status'"
                            )));
                        }
                    },
                };
            }
            "exclude" => job
                .excluded
                .push(Pattern::new(&[PatternPiece::pattern(value)])),
            _ => {}
        }
    }
    if summarize && job.all {
        return Ok(context.usage_error(format_args!("cannot both summarize and show all entries")));
    }
    if summarize {
        match job.depth {
            Some(0) | None => {}
            Some(depth) => {
                return Ok(context.usage_error(format_args!(
                    "summarizing conflicts with --max-depth={depth}"
                )));
            }
        }
        job.depth = Some(0);
    }
    if parsed.has("time") {
        match time_format(context, parsed.value("time-style")) {
            Ok(format) => job.times = Some(Times { accessed, format }),
            Err(status) => return Ok(status),
        }
    }
    let here = [".".to_string()];
    let operands = if parsed.operands.is_empty() {
        &here[..]
    } else {
        &parsed.operands[..]
    };
    let mut grand = Usage::default();
    for name in operands {
        if job
            .excluded
            .iter()
            .any(|pattern| pattern.matches(&base_name(name)))
        {
            continue;
        }
        grand.add(job.measure(context, name, 0)?);
    }
    if parsed.has("total") {
        job.threshold = 0;
        job.line(context, grand, "total")?;
    }
    Ok(if job.failed {
        FAILURE
    } else {
        ExitStatus::SUCCESS
    })
}
