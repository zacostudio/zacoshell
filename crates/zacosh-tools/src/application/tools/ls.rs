//! `ls`: 디렉터리에 든 것을 보여 준다.
//!
//! Windows에는 유닉스의 권한과 소유자가 없다. 긴 형식(`-l`)의 그 열들은 가까운 값으로 채운다:
//! 읽기 전용 속성이 있으면 쓰기 권한이 없고, 실행할 수 있는 확장자면 실행 권한이 있다.
//! 소유자와 그룹은 지금 사용자 이름이고 링크 수는 1이다.

use std::cmp::Ordering;
use std::io::{self, Read};
use std::time::SystemTime;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::calendar::DateTime;
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::pattern::Pattern;
use zacosh_kernel::domain::width::text_width;
use zacosh_kernel::domain::{account, vpath};

use super::text;
use super::units::Unit;
use super::unix::epoch;
use crate::application::{Tool, ToolContext};
use crate::domain::options::{Mode, Parsed, Spec};
use crate::domain::path::join;
use crate::domain::port::{BLOCK, FileIdentity, Kind, Metadata};

pub(crate) const TOOL: Tool = Tool {
    name: "ls",
    run,
    help: "\
Usage: ls [OPTION]... [FILE]...
List information about the FILEs (the current directory by default).
Sort entries alphabetically if none of -cftuvSUX nor --sort is specified.

  -a, --all                  do not ignore entries starting with .
  -A, --almost-all           do not list implied . and ..
      --author               with -l, print the author of each file
  -b, --escape               print C-style escapes for nongraphic characters
      --block-size=SIZE      with -l, scale sizes by SIZE when printing them;
                               e.g., '--block-size=M'; see SIZE format below
  -B, --ignore-backups       do not list implied entries ending with ~
  -C                         list entries by columns
      --color[=WHEN]         colorize the output; WHEN can be 'always'
                               (default if omitted), 'auto', or 'never'
  -d, --directory            list directories themselves, not their contents
  -f                         do not sort, enable -aU, disable -ls --color
  -F, --classify             append indicator (one of */@) to entries
      --indicator-style=WORD append indicator with style WORD to entry names:
                               none (default), slash (-p),
                               file-type (--file-type), classify (-F)
      --file-type            likewise, except do not append '*'
      --format=WORD          across -x, commas -m, horizontal -x, long -l,
                               single-column -1, verbose -l, vertical -C
      --full-time            like -l --time-style=full-iso
  -g                         like -l, but do not list owner
      --group-directories-first
                             group directories before files
  -G, --no-group             in a long listing, don't print group names
  -h, --human-readable       with -l and -s, print sizes like 1K 234M 2G etc.
      --si                   likewise, but use powers of 1000 not 1024
      --hide=PATTERN         do not list implied entries matching shell PATTERN
                               (overridden by -a or -A)
  -I, --ignore=PATTERN       do not list implied entries matching shell PATTERN
  -H, --dereference-command-line
                             follow symbolic links listed on the command line
      --dereference-command-line-symlink-to-dir
                             follow each command line symbolic link
                               that points to a directory
  -k, --kibibytes            default to 1024-byte blocks for disk usage;
                               used only with -s and per directory totals
  -l                         use a long listing format
  -L, --dereference          show information for the file a link references
  -m                         fill width with a comma separated list of entries
  -n, --numeric-uid-gid      like -l, but list numeric user and group IDs
  -N, --literal              print entry names without quoting
  -o                         like -l, but do not list group information
  -p                         append / indicator to directories
  -q, --hide-control-chars   print ? instead of nongraphic characters
      --show-control-chars   show nongraphic characters as-is (the default,
                               unless output is a terminal)
  -Q, --quote-name           enclose entry names in double quotes
      --quoting-style=WORD   use quoting style WORD for entry names:
                               literal, shell, shell-always, shell-escape,
                               shell-escape-always, c, escape
  -r, --reverse              reverse order while sorting
  -R, --recursive            list subdirectories recursively
  -i, --inode                print the index number of each file
  -s, --size                 print the allocated size of each file, in blocks
  -S                         sort by file size, largest first
      --sort=WORD            sort by WORD instead of name: none (-U), size (-S),
                               time (-t), version (-v), extension (-X)
      --time=WORD            change the default of using modification times;
                               access time (-u): atime, access, use;
                               change time (-c): ctime, status;
                               birth time: birth, creation
      --time-style=STYLE     full-iso, long-iso, iso, or +FORMAT
  -t                         sort by time, newest first
  -T, --tabsize=COLS         assume tab stops at each COLS instead of 8
  -u                         use time of last access
  -c                         use time of last status change
  -U                         do not sort; list entries in directory order
  -v                         natural sort of (version) numbers within text
  -w, --width=COLS           set output width to COLS.  0 means no limit
  -x                         list entries by lines instead of by columns
  -X                         sort alphabetically by entry extension
  -1                         list one file per line
      --help                 display this help and exit
      --version              output version information and exit

The SIZE argument is an integer and optional unit (example: 10K is 10*1024).
Units are K,M,G,T,P,E,Z,Y (powers of 1024) or KB,MB,... (powers of 1000).
Binary prefixes can be used, too: KiB=K, MiB=M, and so on.

Exit status is 0 if OK, 1 if minor problems (e.g., cannot access
subdirectory), 2 if serious trouble (e.g., cannot access command-line argument).
",
    usage_status: 2,
};

const SPECS: &[Spec] = &[
    Spec::new("a", "all"),
    Spec::new("A", "almost-all"),
    Spec::new("B", "ignore-backups"),
    Spec::short("C"),
    Spec::long("color").optional(),
    Spec::new("d", "directory"),
    Spec::short("f"),
    Spec::short("F"),
    Spec::long("classify").optional(),
    Spec::long("file-type"),
    Spec::long("format").value(),
    Spec::long("full-time"),
    Spec::short("g"),
    Spec::long("group-directories-first"),
    Spec::new("G", "no-group"),
    Spec::new("h", "human-readable"),
    Spec::long("si"),
    Spec::long("hide").value(),
    Spec::new("I", "ignore").value(),
    Spec::new("k", "kibibytes"),
    Spec::short("l"),
    Spec::new("L", "dereference"),
    Spec::new("H", "dereference-command-line"),
    Spec::long("dereference-command-line-symlink-to-dir"),
    Spec::long("author"),
    Spec::long("block-size").value(),
    Spec::long("show-control-chars"),
    Spec::short("m"),
    Spec::new("n", "numeric-uid-gid"),
    Spec::new("N", "literal"),
    Spec::short("o"),
    Spec::short("p"),
    Spec::new("q", "hide-control-chars"),
    Spec::new("Q", "quote-name"),
    Spec::new("b", "escape"),
    Spec::long("quoting-style").value(),
    Spec::new("r", "reverse"),
    Spec::new("R", "recursive"),
    Spec::new("s", "size"),
    Spec::new("i", "inode"),
    Spec::short("S"),
    Spec::long("sort").value(),
    Spec::long("time").value(),
    Spec::long("time-style").value(),
    Spec::short("t"),
    Spec::new("T", "tabsize").value(),
    Spec::short("u"),
    Spec::short("c"),
    Spec::short("U"),
    Spec::short("v"),
    Spec::new("w", "width").value(),
    Spec::short("x"),
    Spec::short("X"),
    Spec::short("1"),
    Spec::long("indicator-style").value(),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Long,
    Single,
    Columns,
    Across,
    Commas,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sort {
    Name,
    Time,
    Size,
    Extension,
    Version,
    None,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hidden {
    /// 점으로 시작하는 것은 보이지 않는다.
    Skip,
    /// `.`과 `..`만 빼고 보인다 (`-A`).
    Almost,
    All,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Indicator {
    None,
    /// 디렉터리에만 `/` (`-p`).
    Slash,
    /// `/`와 `@` (`--file-type`).
    FileType,
    /// `/`, `@`, `*` (`-F`).
    Classify,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stamp {
    Modified,
    Accessed,
    Created,
}

/// 어느 링크를 따라가는가.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Follow {
    Never,
    /// 명령줄에 적은 것 가운데 디렉터리를 가리키는 것만.
    DirectoryOperands,
    /// 명령줄에 적은 것만 (`-H`).
    Operands,
    Always,
}

struct Options {
    layout: Layout,
    sort: Sort,
    reverse: bool,
    hidden: Hidden,
    indicator: Indicator,
    stamp: Stamp,
    recursive: bool,
    directory: bool,
    follow: Follow,
    /// 차지한 자리(`-s`, `total`)를 적는 단위.
    block_unit: Unit,
    /// 긴 형식에서 파일의 크기를 적는 단위.
    size_unit: Unit,
    blocks: bool,
    /// 이름 앞에 아이노드 번호를 적는다 (`-i`).
    inode: bool,
    owner: bool,
    group: bool,
    /// 긴 형식에 만든 이를 적는다. GNU처럼 소유자와 같다.
    author: bool,
    numeric: bool,
    color: bool,
    directories_first: bool,
    ignore_backups: bool,
    ignore: Vec<Pattern>,
    hide: Vec<Pattern>,
    /// 시각의 형식: 여섯 달 안의 것과 그 밖의 것.
    recent_time: String,
    old_time: String,
    quoting: Quoting,
    /// 따옴표 친 이름과 치지 않은 이름의 줄을 맞추는가.
    align_quotes: bool,
    tab_size: usize,
    hide_control: bool,
    width: usize,
}

/// 목록의 한 줄.
struct Item {
    /// 보여 줄 이름.
    name: String,
    /// 디렉터리를 따로 나열할 때 붙이는 이름 (명령줄에 적힌 대로, 또는 상위 이름에 이어 붙인 것).
    shown_path: String,
    path: String,
    metadata: Option<Metadata>,
    /// 링크가 가리키는 곳. 긴 형식에서만 읽는다.
    target: Option<String>,
    /// 디스크에서 차지하는 512바이트 블록 수.
    allocated: u64,
    /// 아이노드 번호. `-i`에서만 셈한다.
    inode: u64,
    /// `#!`로 시작하는 스크립트다. 쉘이 실행 파일로 다루므로 실행 권한이 있는 것으로 보여 준다.
    script: bool,
}

/// 고를 수 있는 값이 정해진 옵션에 다른 값을 주었다. GNU처럼 쓸 수 있는 값들을 보여 준다.
fn choice(context: &mut ToolContext<'_>, option: &str, word: &str) -> ExitStatus {
    let valid: &[&[&str]] = match option {
        "color" => &[
            &["always", "yes", "force"],
            &["never", "no", "none"],
            &["auto", "tty", "if-tty"],
        ],
        "format" => &[
            &["verbose", "long"],
            &["commas"],
            &["horizontal", "across"],
            &["vertical"],
            &["single-column"],
        ],
        "sort" => &[
            &["none"],
            &["time"],
            &["size"],
            &["extension"],
            &["version"],
        ],
        "time" => &[
            &["atime", "access", "use"],
            &["ctime", "status"],
            &["birth", "creation"],
        ],
        "indicator-style" => &[&["none"], &["slash"], &["file-type"], &["classify"]],
        _ => &[
            &["literal"],
            &["shell"],
            &["shell-always"],
            &["shell-escape"],
            &["shell-escape-always"],
            &["c"],
            &["c-maybe"],
            &["escape"],
            &["locale"],
            &["clocale"],
        ],
    };
    let mut message = format!("invalid argument '{word}' for '--{option}'\nValid arguments are:");
    for group in valid {
        let words: Vec<String> = group.iter().map(|word| format!("'{word}'")).collect();
        message.push_str(&format!("\n  - {}", words.join(", ")));
    }
    context.usage_error(format_args!("{message}"));
    ExitStatus::new(1)
}

fn options(context: &mut ToolContext<'_>, parsed: &Parsed) -> Result<Options, ExitStatus> {
    let mut options = Options {
        layout: if context.stdout_terminal {
            Layout::Columns
        } else {
            Layout::Single
        },
        sort: Sort::Name,
        reverse: false,
        hidden: Hidden::Skip,
        indicator: Indicator::None,
        stamp: Stamp::Modified,
        recursive: false,
        directory: false,
        follow: Follow::Never,
        block_unit: Unit::blocks(1024),
        size_unit: Unit::blocks(1),
        blocks: false,
        inode: false,
        owner: true,
        group: true,
        author: false,
        numeric: false,
        color: false,
        directories_first: false,
        ignore_backups: false,
        ignore: Vec::new(),
        hide: Vec::new(),
        recent_time: String::new(),
        old_time: String::new(),
        quoting: Quoting::Literal,
        align_quotes: false,
        tab_size: 8,
        hide_control: context.stdout_terminal,
        width: 0,
    };
    let mut width: Option<usize> = None;
    let mut quoting: Option<Quoting> = None;
    let mut tab_size: Option<usize> = None;
    let mut time_style: Option<&str> = None;
    let mut unit: Option<Unit> = None;
    let mut follow: Option<Follow> = None;
    for (key, value) in &parsed.options {
        let value = value.as_deref();
        match *key {
            "all" => options.hidden = Hidden::All,
            "almost-all" => options.hidden = Hidden::Almost,
            "ignore-backups" => options.ignore_backups = true,
            "C" => options.layout = Layout::Columns,
            "color" => {
                options.color = match value.unwrap_or("always") {
                    "always" | "yes" | "force" => true,
                    "auto" | "tty" | "if-tty" => context.stdout_terminal,
                    "never" | "no" | "none" => false,
                    word => return Err(choice(context, "color", word)),
                }
            }
            "directory" => options.directory = true,
            "f" => {
                options.hidden = Hidden::All;
                options.sort = Sort::None;
                options.color = false;
                options.blocks = false;
                if options.layout == Layout::Long {
                    options.layout = if context.stdout_terminal {
                        Layout::Columns
                    } else {
                        Layout::Single
                    };
                }
            }
            "F" | "classify" => options.indicator = Indicator::Classify,
            "file-type" => options.indicator = Indicator::FileType,
            "indicator-style" => {
                options.indicator = match value.unwrap_or_default() {
                    "none" => Indicator::None,
                    "slash" => Indicator::Slash,
                    "file-type" => Indicator::FileType,
                    "classify" => Indicator::Classify,
                    word => return Err(choice(context, "indicator-style", word)),
                }
            }
            "format" => {
                options.layout = match value.unwrap_or_default() {
                    "across" | "horizontal" => Layout::Across,
                    "commas" => Layout::Commas,
                    "long" | "verbose" => Layout::Long,
                    "single-column" => Layout::Single,
                    "vertical" => Layout::Columns,
                    word => return Err(choice(context, "format", word)),
                }
            }
            "full-time" => {
                options.layout = Layout::Long;
                time_style = Some("full-iso");
            }
            "g" => (options.layout, options.owner) = (Layout::Long, false),
            "o" => (options.layout, options.group) = (Layout::Long, false),
            "no-group" => options.group = false,
            "group-directories-first" => options.directories_first = true,
            "human-readable" => unit = Some(Unit::Human(1024)),
            "si" => unit = Some(Unit::Human(1000)),
            "block-size" => match Unit::parse(value.unwrap_or_default()) {
                Ok(given) => unit = Some(given),
                Err(problem) => {
                    let message = problem.text("--block-size", value.unwrap_or_default());
                    context.error(format_args!("{message}"));
                    return Err(ExitStatus::new(2));
                }
            },
            "author" => options.author = true,
            "dereference-command-line" => follow = Some(Follow::Operands),
            "dereference-command-line-symlink-to-dir" => follow = Some(Follow::DirectoryOperands),
            "show-control-chars" => options.hide_control = false,
            "hide" => options
                .hide
                .push(Pattern::from_text(value.unwrap_or_default())),
            "ignore" => options
                .ignore
                .push(Pattern::from_text(value.unwrap_or_default())),
            "l" => options.layout = Layout::Long,
            "dereference" => follow = Some(Follow::Always),
            "m" => options.layout = Layout::Commas,
            "numeric-uid-gid" => (options.layout, options.numeric) = (Layout::Long, true),
            "literal" => quoting = Some(Quoting::Literal),
            "p" => options.indicator = Indicator::Slash,
            "hide-control-chars" => options.hide_control = true,
            "quote-name" => quoting = Some(Quoting::C),
            "reverse" => options.reverse = true,
            "recursive" => options.recursive = true,
            "size" => options.blocks = true,
            "inode" => options.inode = true,
            "S" => options.sort = Sort::Size,
            "t" => options.sort = Sort::Time,
            "U" => options.sort = Sort::None,
            "v" => options.sort = Sort::Version,
            "X" => options.sort = Sort::Extension,
            "sort" => {
                options.sort = match value.unwrap_or_default() {
                    "none" => Sort::None,
                    "size" => Sort::Size,
                    "time" => Sort::Time,
                    "version" => Sort::Version,
                    "extension" => Sort::Extension,
                    "name" => Sort::Name,
                    word => return Err(choice(context, "sort", word)),
                }
            }
            "u" => options.stamp = Stamp::Accessed,
            // Windows에는 상태가 바뀐 시각이 따로 없다. `stat`, `find`처럼 수정 시각을 쓴다.
            "c" => options.stamp = Stamp::Modified,
            "time" => {
                options.stamp = match value.unwrap_or_default() {
                    "atime" | "access" | "use" => Stamp::Accessed,
                    "birth" | "creation" => Stamp::Created,
                    "ctime" | "status" => Stamp::Modified,
                    word => return Err(choice(context, "time", word)),
                }
            }
            "time-style" => time_style = value,
            "escape" => quoting = Some(Quoting::Escape),
            "quoting-style" => match Quoting::from_word(value.unwrap_or_default()) {
                Some(style) => quoting = Some(style),
                None => return Err(choice(context, "quoting-style", value.unwrap_or_default())),
            },
            "tabsize" => match value.unwrap_or_default().parse() {
                Ok(size) => tab_size = Some(size),
                Err(_) => {
                    let given = value.unwrap_or_default();
                    context.error(format_args!("invalid tab size: '{given}'"));
                    return Err(ExitStatus::new(2));
                }
            },
            "width" => match value.unwrap_or_default().parse() {
                Ok(columns) => width = Some(columns),
                Err(_) => {
                    let given = value.unwrap_or_default();
                    context.error(format_args!("invalid line width: '{given}'"));
                    return Err(ExitStatus::new(2));
                }
            },
            "x" => options.layout = Layout::Across,
            "1" if options.layout != Layout::Long => options.layout = Layout::Single,
            _ => {}
        }
    }
    match unit {
        Some(unit) => (options.block_unit, options.size_unit) = (unit.clone(), unit),
        None => {
            options.block_unit = Unit::from_environment(context, "LS_BLOCK_SIZE");
            // `BLOCKSIZE`는 파일의 크기를 적는 단위까지 바꾸지는 않는다.
            if ["LS_BLOCK_SIZE", "BLOCK_SIZE"]
                .iter()
                .any(|name| context.variable(name).is_some())
            {
                options.size_unit = options.block_unit.clone();
            }
            if parsed.has("kibibytes") {
                options.block_unit = Unit::blocks(1024);
            }
        }
    }
    options.follow = follow.unwrap_or(
        if options.layout == Layout::Long
            || options.directory
            || options.indicator == Indicator::Classify
        {
            Follow::Never
        } else {
            Follow::DirectoryOperands
        },
    );
    if options.layout == Layout::Long {
        (options.recent_time, options.old_time) = time_formats(context, time_style)?;
    }
    // 이름에 따옴표를 치는 방식: 옵션, `QUOTING_STYLE`, 그리고 터미널이면 쉘 방식이다.
    options.quoting = quoting
        .or_else(|| {
            context
                .variable("QUOTING_STYLE")
                .and_then(Quoting::from_word)
        })
        .unwrap_or(if context.stdout_terminal {
            Quoting::ShellEscape
        } else {
            Quoting::Literal
        });
    options.align_quotes = context.stdout_terminal
        && !matches!(options.layout, Layout::Commas | Layout::Single)
        && matches!(options.quoting, Quoting::Shell | Quoting::ShellEscape);
    options.tab_size = tab_size
        .or_else(|| {
            context
                .variable("TABSIZE")
                .and_then(|size| size.parse().ok())
        })
        .unwrap_or(8);
    options.width = match width {
        Some(0) => usize::MAX,
        Some(columns) => columns,
        None => context
            .variable("COLUMNS")
            .and_then(|columns| columns.parse().ok())
            .filter(|columns| *columns > 0)
            .or_else(|| context.terminal.width())
            .unwrap_or(80),
    };
    Ok(options)
}

/// `--time-style`(없으면 `TIME_STYLE`)이 말하는 형식 둘: 여섯 달 안의 것과 그 밖의 것.
fn time_formats(
    context: &mut ToolContext<'_>,
    given: Option<&str>,
) -> Result<(String, String), ExitStatus> {
    let style = given
        .or_else(|| context.variable("TIME_STYLE"))
        .unwrap_or("locale")
        .to_string();
    if let Some(formats) = style.strip_prefix('+') {
        // 줄을 나누어 적으면 첫 줄이 오래된 것, 둘째 줄이 최근 것의 형식이다.
        let (old, recent) = formats.split_once('\n').unwrap_or((formats, formats));
        if recent.contains('\n') {
            context.error(format_args!(
                "invalid time style format {}",
                quote(formats, Quoting::ShellEscapeAlways, false).0
            ));
            return Err(ExitStatus::new(2));
        }
        return Ok((recent.to_string(), old.to_string()));
    }
    let words = [("full-iso", 0), ("long-iso", 1), ("iso", 2), ("locale", 3)];
    let (recent, old) = match text::choose(&style, &words) {
        // `posix-`가 붙은 것은 C 로케일에서 늘 보통 꼴이다. 이 쉘의 로케일이 그것이다.
        _ if style.starts_with("posix-") => ("%b %e %H:%M", "%b %e  %Y"),
        Ok(0) => ("%Y-%m-%d %H:%M:%S.%N %z", "%Y-%m-%d %H:%M:%S.%N %z"),
        Ok(1) => ("%Y-%m-%d %H:%M", "%Y-%m-%d %H:%M"),
        Ok(2) => ("%m-%d %H:%M", "%Y-%m-%d "),
        Ok(_) => ("%b %e %H:%M", "%b %e  %Y"),
        Err(problem) => {
            context.usage_error(format_args!(
                "{problem} argument '{style}' for 'time style'\nValid arguments are:\n  - [posix-]full-iso\n  - [posix-]long-iso\n  - [posix-]iso\n  - [posix-]locale\n  - +FORMAT (e.g., +%H:%M) for a 'date'-style format"
            ));
            return Err(ExitStatus::new(2));
        }
    };
    Ok((recent.to_string(), old.to_string()))
}

/// `a10`이 `a9` 뒤에 오게 견준다: 숫자 덩어리는 수로 견준다.
pub(crate) fn version_order(left: &str, right: &str) -> Ordering {
    let (mut a, mut b) = (left.as_bytes(), right.as_bytes());
    loop {
        match (a.first(), b.first()) {
            (None, None) => return left.cmp(right),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let digits = |text: &[u8]| text.iter().take_while(|b| b.is_ascii_digit()).count();
                let (run_a, run_b) = (&a[..digits(a)], &b[..digits(b)]);
                let strip = |run: &[u8]| {
                    run.iter()
                        .skip_while(|b| **b == b'0')
                        .copied()
                        .collect::<Vec<u8>>()
                };
                let (number_a, number_b) = (strip(run_a), strip(run_b));
                let order = number_a
                    .len()
                    .cmp(&number_b.len())
                    .then_with(|| number_a.cmp(&number_b));
                if order != Ordering::Equal {
                    return order;
                }
                (a, b) = (&a[run_a.len()..], &b[run_b.len()..]);
            }
            (Some(x), Some(y)) if x != y => return x.cmp(y),
            _ => (a, b) = (&a[1..], &b[1..]),
        }
    }
}

fn extension(name: &str) -> &str {
    match name.rfind('.') {
        Some(at) if at > 0 => &name[at..],
        _ => "",
    }
}

impl Options {
    fn needs_metadata(&self) -> bool {
        self.layout == Layout::Long
            || matches!(self.sort, Sort::Time | Sort::Size)
            || self.indicator != Indicator::None
            || self.color
            || self.blocks
            || self.recursive
            || self.directories_first
    }

    fn time(&self, metadata: &Metadata) -> SystemTime {
        match self.stamp {
            Stamp::Modified => metadata.modified,
            Stamp::Accessed => metadata.accessed,
            Stamp::Created => metadata.created,
        }
    }

    fn sort(&self, items: &mut [Item]) {
        let size = |item: &Item| item.metadata.as_ref().map_or(0, |metadata| metadata.size);
        let time = |item: &Item| {
            item.metadata
                .as_ref()
                .map_or(SystemTime::UNIX_EPOCH, |metadata| self.time(metadata))
        };
        match self.sort {
            Sort::None => {}
            Sort::Name => items.sort_by(|a, b| a.name.cmp(&b.name)),
            Sort::Version => items.sort_by(|a, b| version_order(&a.name, &b.name)),
            Sort::Extension => items.sort_by(|a, b| {
                extension(&a.name)
                    .cmp(extension(&b.name))
                    .then_with(|| a.name.cmp(&b.name))
            }),
            Sort::Size => {
                items.sort_by(|a, b| size(b).cmp(&size(a)).then_with(|| a.name.cmp(&b.name)));
            }
            Sort::Time => {
                items.sort_by(|a, b| time(b).cmp(&time(a)).then_with(|| a.name.cmp(&b.name)));
            }
        }
        if self.reverse && self.sort != Sort::None {
            items.reverse();
        }
        if self.directories_first {
            // 안정 정렬이라 그룹 안의 순서는 그대로다.
            items.sort_by_key(|item| !item.metadata.as_ref().is_some_and(Metadata::is_directory));
        }
    }
}

/// 실행할 수 있는 확장자인가. `PATHEXT`에 든 것을 실행 파일로 본다.
fn is_executable(name: &str, extensions: &[String]) -> bool {
    let lower = name.to_lowercase();
    extensions
        .iter()
        .any(|extension| lower.ends_with(extension))
}

/// 이름에 따옴표를 치는 방식 (`--quoting-style`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Quoting {
    Literal,
    Shell,
    ShellAlways,
    ShellEscape,
    ShellEscapeAlways,
    /// `"이름"`. C 문자열처럼 적는다 (`-Q`).
    C,
    /// 따옴표 없이 백슬래시로 적는다 (`-b`).
    Escape,
}

impl Quoting {
    fn from_word(word: &str) -> Option<Self> {
        Some(match word {
            "literal" => Self::Literal,
            "shell" => Self::Shell,
            "shell-always" => Self::ShellAlways,
            "shell-escape" => Self::ShellEscape,
            "shell-escape-always" => Self::ShellEscapeAlways,
            "c" | "c-maybe" | "locale" | "clocale" => Self::C,
            "escape" => Self::Escape,
            _ => return None,
        })
    }
}

/// 제어 문자를 C의 백슬래시 표기로 적는다.
fn escape_control(character: char, out: &mut String) {
    match character {
        '\x07' => out.push_str("\\a"),
        '\x08' => out.push_str("\\b"),
        '\x0c' => out.push_str("\\f"),
        '\n' => out.push_str("\\n"),
        '\r' => out.push_str("\\r"),
        '\t' => out.push_str("\\t"),
        '\x0b' => out.push_str("\\v"),
        other => {
            let mut bytes = [0u8; 4];
            for byte in other.encode_utf8(&mut bytes).bytes() {
                out.push_str(&format!("\\{byte:03o}"));
            }
        }
    }
}

/// 이름을 정한 방식으로 적는다. 둘째 값은 따옴표로 감쌌는가.
///
/// GNU의 `quotearg`와 같은 규칙이다. 쉘 방식에서는 쉘이 특별하게 읽는 글자가 있을 때만 감싸고,
/// 작은따옴표만 문제라면 큰따옴표로 감싼다.
fn quote(name: &str, style: Quoting, hide_control: bool) -> (String, bool) {
    match style {
        Quoting::Literal => {
            let text = if hide_control {
                name.chars()
                    .map(|c| if c.is_control() { '?' } else { c })
                    .collect()
            } else {
                name.to_string()
            };
            (text, false)
        }
        Quoting::C | Quoting::Escape => {
            let quoted = style == Quoting::C;
            let mut out = String::new();
            if quoted {
                out.push('"');
            }
            for character in name.chars() {
                match character {
                    '\\' => out.push_str("\\\\"),
                    '"' if quoted => out.push_str("\\\""),
                    ' ' if !quoted => out.push_str("\\ "),
                    c if c.is_control() => escape_control(c, &mut out),
                    c => out.push(c),
                }
            }
            if quoted {
                out.push('"');
            }
            (out, quoted)
        }
        Quoting::Shell
        | Quoting::ShellAlways
        | Quoting::ShellEscape
        | Quoting::ShellEscapeAlways => {
            let escapes = matches!(style, Quoting::ShellEscape | Quoting::ShellEscapeAlways);
            let always = matches!(style, Quoting::ShellAlways | Quoting::ShellEscapeAlways);
            let single = name.chars().count() == 1;
            let mut needs = always || name.is_empty();
            let mut has_single_quote = false;
            let mut has_control = false;
            // 큰따옴표 안에 그대로 둘 수 있는 글자뿐인가.
            let mut plain_in_double = true;
            for (index, character) in name.chars().enumerate() {
                match character {
                    '\'' => {
                        has_single_quote = true;
                        needs = true;
                    }
                    ' ' => needs = true,
                    '!' | '"' | '$' | '&' | '(' | ')' | '*' | ';' | '<' | '=' | '>' | '['
                    | '\\' | '^' | '`' | '|' | '?' => {
                        needs = true;
                        plain_in_double = false;
                    }
                    '#' | '~' => {
                        if index == 0 {
                            needs = true;
                        } else {
                            plain_in_double = false;
                        }
                    }
                    '{' | '}' if single => needs = true,
                    c if c.is_control() => {
                        needs = true;
                        has_control = true;
                        plain_in_double = false;
                    }
                    _ => {}
                }
            }
            if !needs {
                return (name.to_string(), false);
            }
            if has_single_quote && plain_in_double && !always {
                return (format!("\"{name}\""), true);
            }
            let mut out = String::from("'");
            // `$'...'` 안에 있는가.
            let mut escaping = false;
            for character in name.chars() {
                if character.is_control() && escapes {
                    if !escaping {
                        out.push_str("'$'");
                        escaping = true;
                    }
                    escape_control(character, &mut out);
                    continue;
                }
                if escaping {
                    out.push_str("''");
                    escaping = false;
                }
                match character {
                    '\'' => out.push_str("'\\''"),
                    c if c.is_control() && hide_control => out.push('?'),
                    c => out.push(c),
                }
            }
            let _ = has_control;
            out.push('\'');
            (out, true)
        }
    }
}

/// 이름에 입히는 색 (`LS_COLORS`). 값은 `01;34` 같은 SGR 인자다.
struct Colors {
    directory: Option<String>,
    link: Option<String>,
    /// `ln=target`: 링크를 가리키는 대상의 색으로 칠한다.
    link_as_target: bool,
    executable: Option<String>,
    file: Option<String>,
    orphan: Option<String>,
    /// `*.tar=01;31` 같은 것. 뒤에 적은 것이 먼저다.
    suffixes: Vec<(String, String)>,
}

impl Colors {
    fn new(definition: Option<&str>) -> Self {
        let mut colors = Self {
            directory: Some("01;34".to_string()),
            link: Some("01;36".to_string()),
            link_as_target: false,
            executable: Some("01;32".to_string()),
            file: None,
            orphan: None,
            suffixes: Vec::new(),
        };
        for entry in definition.unwrap_or_default().split(':') {
            let Some((key, value)) = entry.split_once('=') else {
                continue;
            };
            let code = (!value.is_empty()).then(|| value.to_string());
            match key {
                "di" => colors.directory = code,
                "ln" if value == "target" => colors.link_as_target = true,
                "ln" => colors.link = code,
                "ex" => colors.executable = code,
                "fi" => colors.file = code,
                "or" => colors.orphan = code,
                _ => {
                    if let (Some(suffix), Some(code)) = (key.strip_prefix('*'), code) {
                        colors.suffixes.insert(0, (suffix.to_string(), code));
                    }
                }
            }
        }
        colors
    }

    fn of(&self, name: &str, directory: bool, link: bool, executable: bool) -> Option<&str> {
        if link {
            return self.link.as_deref();
        }
        if directory {
            return self.directory.as_deref();
        }
        if executable && self.executable.is_some() {
            return self.executable.as_deref();
        }
        self.suffixes
            .iter()
            .find(|(suffix, _)| name.ends_with(suffix.as_str()))
            .map(|(_, code)| code.as_str())
            .or(self.file.as_deref())
    }
}

struct Printer<'a> {
    options: &'a Options,
    extensions: Vec<String>,
    user: String,
    now: SystemTime,
    colors: Colors,
    /// 색을 한 번이라도 썼는가. 처음 쓸 때 GNU처럼 색을 한 번 되돌려 놓는다.
    used_color: std::cell::Cell<bool>,
}

/// 크기를 `1.5K`, `23M`처럼 적는다. GNU처럼 올림한다.
pub(crate) fn human(size: u64, base: u64) -> String {
    if size < base {
        return size.to_string();
    }
    let units = if base == 1000 { "kMGTPE" } else { "KMGTPE" };
    let mut value = size as f64;
    let mut unit = ' ';
    for candidate in units.chars() {
        value /= base as f64;
        unit = candidate;
        if value < base as f64 {
            break;
        }
    }
    if value < 9.95 {
        format!("{:.1}{unit}", (value * 10.0).ceil() / 10.0)
    } else {
        format!("{}{unit}", value.ceil())
    }
}

/// 이름 하나를 화면에 적을 꼴.
struct Label {
    /// 블록 수와 맞춤 공백. 색을 입히지 않는다.
    lead: String,
    name: String,
    color: Option<String>,
    indicator: &'static str,
    /// 화면에서 차지하는 칸 수.
    width: usize,
}

/// `from` 칸에서 `to` 칸까지 띄운다. GNU처럼 탭을 쓸 수 있으면 쓴다.
fn indent(line: &mut String, mut from: usize, to: usize, tab: usize) {
    while from < to {
        if tab != 0 && to / tab > (from + 1) / tab {
            line.push('\t');
            from += tab - from % tab;
        } else {
            line.push(' ');
            from += 1;
        }
    }
}

impl Printer<'_> {
    fn kind_marks(&self, item: &Item) -> (bool, bool, bool) {
        let metadata = item.metadata.as_ref();
        let directory = metadata.is_some_and(Metadata::is_directory);
        let link = metadata.is_some_and(Metadata::is_link);
        let executable = metadata.is_some_and(|m| m.kind == Kind::File)
            && (item.script || is_executable(&item.name, &self.extensions));
        (directory, link, executable)
    }

    fn indicator(&self, item: &Item) -> &'static str {
        let (directory, link, executable) = self.kind_marks(item);
        match self.options.indicator {
            Indicator::None => "",
            _ if directory => "/",
            Indicator::Slash => "",
            _ if link => "@",
            Indicator::Classify if executable => "*",
            _ => "",
        }
    }

    fn quoted(&self, name: &str) -> (String, bool) {
        quote(name, self.options.quoting, self.options.hide_control)
    }

    fn blocks_text(&self, blocks: u64) -> String {
        self.options.block_unit.text(blocks.saturating_mul(BLOCK))
    }

    /// 목록의 이름들을 적을 꼴로 바꾼다. 따옴표 친 이름이 섞여 있으면 치지 않은 이름 앞을 한 칸 띄워 줄을 맞춘다.
    fn labels(&self, items: &[Item], with_blocks: bool) -> Vec<Label> {
        let names: Vec<(String, bool)> = items.iter().map(|item| self.quoted(&item.name)).collect();
        let pad = self.options.align_quotes && names.iter().any(|(_, quoted)| *quoted);
        let block_width = if self.options.blocks && with_blocks {
            items
                .iter()
                .map(|item| self.blocks_text(item.allocated).len())
                .max()
                .unwrap_or(0)
        } else {
            0
        };
        let inode_width = if self.options.inode && with_blocks {
            items
                .iter()
                .map(|item| item.inode.to_string().len())
                .max()
                .unwrap_or(0)
        } else {
            0
        };
        items
            .iter()
            .zip(names)
            .map(|(item, (name, quoted))| {
                let mut lead = String::new();
                if self.options.inode && with_blocks {
                    lead.push_str(&format!("{:>inode_width$} ", item.inode));
                }
                if self.options.blocks && with_blocks {
                    lead.push_str(&format!(
                        "{:>block_width$} ",
                        self.blocks_text(item.allocated)
                    ));
                }
                if pad && !quoted {
                    lead.push(' ');
                }
                let (directory, link, executable) = self.kind_marks(item);
                let color = if self.options.color {
                    self.colors
                        .of(&item.name, directory, link, executable)
                        .map(str::to_string)
                } else {
                    None
                };
                let indicator = self.indicator(item);
                let width = lead.len() + text_width(&name) + indicator.len();
                Label {
                    lead,
                    name,
                    color,
                    indicator,
                    width,
                }
            })
            .collect()
    }

    fn paint(&self, line: &mut String, color: Option<&str>, name: &str) {
        match color {
            Some(code) => {
                if !self.used_color.replace(true) {
                    line.push_str("\x1b[0m");
                }
                line.push_str("\x1b[");
                line.push_str(code);
                line.push('m');
                line.push_str(name);
                line.push_str("\x1b[0m");
            }
            None => line.push_str(name),
        }
    }

    fn put(&self, line: &mut String, label: &Label) {
        line.push_str(&label.lead);
        self.paint(line, label.color.as_deref(), &label.name);
        line.push_str(label.indicator);
    }

    fn mode(&self, item: &Item, metadata: &Metadata) -> String {
        let (directory, link, executable) = self.kind_marks(item);
        if link {
            return "lrwxrwxrwx".to_string();
        }
        if metadata.kind == Kind::Character {
            return "crw-rw-rw-".to_string();
        }
        let kind = if directory { 0o040_000 } else { 0o100_000 };
        // 파일에 적힌 권한이 있으면 그것이다.
        if let Some(facts) = zacosh_kernel::domain::permission::world().facts(&item.path)
            && facts.exact
        {
            return super::unix::mode_text_marked(kind | facts.mode);
        }
        if let Some(fixed) = account::fixed_mode(vpath::mounts(), &item.path) {
            return super::unix::mode_text_marked(kind | fixed);
        }
        let write = !metadata.readonly;
        let execute = directory || executable;
        let mut mode = String::from(if directory { "d" } else { "-" });
        for (index, _) in ["user", "group", "other"].iter().enumerate() {
            mode.push('r');
            mode.push(if write && index == 0 { 'w' } else { '-' });
            mode.push(if execute { 'x' } else { '-' });
        }
        mode
    }

    fn date(&self, context: &ToolContext<'_>, time: SystemTime) -> String {
        let (seconds, nanos) = epoch(time);
        let moment = DateTime::new(seconds, context.clock.zone_at(seconds));
        let (now, _) = epoch(self.now);
        // 여섯 달 안의 것은 시각을, 그보다 오래됐거나 앞날의 것은 해를 적는다.
        let recent = seconds > now - 15_778_476 && seconds <= now;
        let format = if recent {
            &self.options.recent_time
        } else {
            &self.options.old_time
        };
        moment.format_gnulib(format, nanos)
    }

    fn long(&self, context: &mut ToolContext<'_>, items: &[Item]) -> io::Result<()> {
        // 장치는 크기 대신 장치 번호(큰 번호, 작은 번호)를 적는다.
        let size_text = |item: &Item, metadata: &Metadata| {
            if metadata.kind == Kind::Character {
                let (major, minor) = super::unix::device_numbers(&item.path);
                format!("{major}, {minor}")
            } else {
                self.options.size_unit.text(metadata.size)
            }
        };
        let size_width = items
            .iter()
            .filter_map(|item| Some((item, item.metadata.as_ref()?)))
            .map(|(item, metadata)| size_text(item, metadata).len())
            .max()
            .unwrap_or(1);
        let block_width = items
            .iter()
            .map(|item| self.blocks_text(item.allocated).len())
            .max()
            .unwrap_or(1);
        // 소유자와 그룹: 파일에 적힌 것, 없으면 경로로 정한 것(시스템 폴더는 `root`, 홈과 드라이브는 사용자).
        let mounts = vpath::mounts();
        let world = zacosh_kernel::domain::permission::world();
        let who: Vec<(String, String)> = items
            .iter()
            .map(|item| {
                let device = item
                    .metadata
                    .as_ref()
                    .is_some_and(|metadata| metadata.kind == Kind::Character);
                let (user, group) = match world.link_facts(&item.path) {
                    _ if device => (account::ROOT, account::ROOT),
                    Some(facts) => (facts.user, facts.group),
                    None => {
                        let user = account::owner(mounts, &item.path);
                        (user, user)
                    }
                };
                if self.options.numeric {
                    return (user.to_string(), group.to_string());
                }
                let own = |name: String, id: u32| {
                    if id == account::USER && name == mounts.user_name() {
                        self.user.clone()
                    } else {
                        name
                    }
                };
                (
                    own(account::user_name(mounts, user), user),
                    own(account::group_name(mounts, group), group),
                )
            })
            .collect();
        let who_width = who.iter().map(|names| names.0.len()).max().unwrap_or(0);
        let group_width = who.iter().map(|names| names.1.len()).max().unwrap_or(0);
        let inode_width = items
            .iter()
            .map(|item| item.inode.to_string().len())
            .max()
            .unwrap_or(1);
        let labels = self.labels(items, false);
        for ((item, label), who) in items.iter().zip(&labels).zip(&who) {
            context.check()?;
            let mut line = String::new();
            let Some(metadata) = &item.metadata else {
                // 정보를 읽지 못한 것은 GNU처럼 물음표로 채운다.
                line.push_str(&format!(
                    "?????????? ? ? ? {:>size_width$}            ? ",
                    "?"
                ));
                self.put(&mut line, label);
                line.push('\n');
                context.stdout.write_all(line.as_bytes())?;
                continue;
            };
            if self.options.inode {
                line.push_str(&format!("{:>inode_width$} ", item.inode));
            }
            if self.options.blocks {
                line.push_str(&format!(
                    "{:>block_width$} ",
                    self.blocks_text(item.allocated)
                ));
            }
            line.push_str(&self.mode(item, metadata));
            line.push_str(" 1 ");
            if self.options.owner {
                line.push_str(&format!("{:<who_width$} ", who.0));
            }
            if self.options.group {
                line.push_str(&format!("{:<group_width$} ", who.1));
            }
            if self.options.author {
                line.push_str(&format!("{:<who_width$} ", who.0));
            }
            line.push_str(&format!("{:>size_width$} ", size_text(item, metadata)));
            line.push_str(&self.date(context, self.options.time(metadata)));
            line.push(' ');
            self.put(&mut line, label);
            if let Some(target) = &item.target {
                line.push_str(" -> ");
                let (name, _) = self.quoted(target);
                // 대상은 그것이 무엇인지에 따라 칠한다.
                let color = if self.options.color {
                    match context.files.metadata(&item.path) {
                        Ok(found) => self.colors.of(
                            target,
                            found.is_directory(),
                            false,
                            found.kind == Kind::File && is_executable(target, &self.extensions),
                        ),
                        Err(_) => self.colors.orphan.as_deref(),
                    }
                } else {
                    None
                };
                self.paint(&mut line, color, &name);
            }
            line.push('\n');
            context.stdout.write_all(line.as_bytes())?;
        }
        Ok(())
    }

    /// 여러 단으로 적는다. `across`면 가로로, 아니면 세로로 채운다. 단의 수는 GNU와 같은 방법으로 정한다.
    fn columns(
        &self,
        context: &mut ToolContext<'_>,
        items: &[Item],
        across: bool,
    ) -> io::Result<()> {
        let labels = self.labels(items, true);
        let count = labels.len();
        if count == 0 {
            return Ok(());
        }
        let limit = self.options.width;
        let most = if limit == usize::MAX {
            count
        } else {
            count.min(limit / 3).max(1)
        };
        // 단을 많이 쓰는 쪽부터 시도해서 너비에 들어가는 첫 배치를 쓴다.
        let mut chosen = (1, count, vec![0usize]);
        for columns in (1..=most).rev() {
            let rows = count.div_ceil(columns);
            let mut widths = vec![0usize; columns];
            for (index, label) in labels.iter().enumerate() {
                let column = if across {
                    index % columns
                } else {
                    index / rows
                };
                // 마지막 단이 아니면 두 칸을 띄운다.
                let needed = label.width + if column == columns - 1 { 0 } else { 2 };
                widths[column] = widths[column].max(needed);
            }
            let total = widths
                .iter()
                .fold(0usize, |sum, width| sum.saturating_add(*width));
            if total < limit || columns == 1 {
                chosen = (columns, rows, widths);
                break;
            }
        }
        let (columns, rows, widths) = chosen;
        // 색을 쓸 때는 탭을 쓰지 않는다. 탭과 색을 함께 다루지 못하는 터미널이 있다.
        let tab = if self.options.color {
            0
        } else {
            self.options.tab_size
        };
        for row in 0..rows {
            context.check()?;
            let mut line = String::new();
            let mut position = 0usize;
            for (column, column_width) in widths.iter().enumerate().take(columns) {
                let index = if across {
                    row * columns + column
                } else {
                    column * rows + row
                };
                let Some(label) = labels.get(index) else {
                    break;
                };
                self.put(&mut line, label);
                let next = if across {
                    index + 1 < count && column + 1 < columns
                } else {
                    index + rows < count
                };
                if !next {
                    break;
                }
                indent(
                    &mut line,
                    position + label.width,
                    position + column_width,
                    tab,
                );
                position += column_width;
            }
            line.push('\n');
            context.stdout.write_all(line.as_bytes())?;
        }
        Ok(())
    }

    fn commas(&self, context: &mut ToolContext<'_>, items: &[Item]) -> io::Result<()> {
        let labels = self.labels(items, true);
        let limit = self.options.width;
        let mut line = String::new();
        let mut position = 0usize;
        for (index, label) in labels.iter().enumerate() {
            if index > 0 {
                line.push(',');
                if limit == usize::MAX || position + label.width + 2 < limit {
                    line.push(' ');
                    position += 2;
                } else {
                    line.push('\n');
                    position = 0;
                }
            }
            self.put(&mut line, label);
            position += label.width;
        }
        if !labels.is_empty() {
            line.push('\n');
        }
        context.stdout.write_all(line.as_bytes())
    }

    fn print(&self, context: &mut ToolContext<'_>, items: &[Item]) -> io::Result<()> {
        match self.options.layout {
            Layout::Long => self.long(context, items),
            Layout::Single => {
                for label in self.labels(items, true) {
                    let mut line = String::new();
                    self.put(&mut line, &label);
                    line.push('\n');
                    context.stdout.write_all(line.as_bytes())?;
                }
                Ok(())
            }
            Layout::Columns => self.columns(context, items, false),
            Layout::Across => self.columns(context, items, true),
            Layout::Commas => self.commas(context, items),
        }
    }
}

/// 목록의 한 줄에 쓸 것을 모은다. `follow`면 링크가 가리키는 것을 본다.
fn item(
    context: &ToolContext<'_>,
    options: &Options,
    name: &str,
    shown_path: String,
    follow: bool,
) -> Item {
    let path = context.resolve(&shown_path);
    let metadata = if options.needs_metadata() {
        if follow {
            context
                .files
                .metadata(&path)
                .or_else(|_| context.files.link_metadata(&path))
                .ok()
        } else {
            context.files.link_metadata(&path).ok()
        }
    } else {
        None
    };
    let target = match &metadata {
        Some(metadata) if metadata.is_link() && options.layout == Layout::Long => {
            context.files.read_link(&path).ok()
        }
        _ => None,
    };
    // 실행 파일 표시가 쓰일 때만 파일의 첫머리를 읽는다.
    let marks_executables =
        options.layout == Layout::Long || options.color || options.indicator == Indicator::Classify;
    let script = marks_executables
        && metadata
            .as_ref()
            .is_some_and(|metadata| metadata.kind == Kind::File && metadata.size >= 2)
        && context.files.open(&path).is_ok_and(|mut file| {
            let mut start = [0u8; 2];
            file.read_exact(&mut start).is_ok() && start == *b"#!"
        });
    let allocated = metadata.as_ref().map_or(0, Metadata::blocks);
    // Windows에는 아이노드가 없다. `stat`과 같은 규칙으로 경로에서 지어낸다. 같은 곳을 다르게 적어도
    // (`.`과 절대 경로) 같은 번호가 나오게 경로를 먼저 정리한다.
    let inode = if options.inode {
        let whole = context
            .files
            .canonical(&path)
            .unwrap_or_else(|_| path.clone());
        super::unix::inode(&whole)
    } else {
        0
    };
    Item {
        name: name.to_string(),
        shown_path,
        path,
        metadata,
        target,
        allocated,
        inode,
        script,
    }
}

/// 디렉터리 하나를 나열한다. 읽지 못했으면 `false`다.
fn list_directory(
    context: &mut ToolContext<'_>,
    printer: &Printer<'_>,
    shown: &str,
    path: &str,
    header: bool,
    first: &mut bool,
    inside: &mut Vec<FileIdentity>,
) -> io::Result<bool> {
    context.check()?;
    let options = printer.options;
    // 링크를 따라가다 자기를 담은 디렉터리로 돌아올 수 있다. GNU처럼 알리고 다시 나열하지 않는다.
    let identity = if options.recursive {
        context.files.identity(path, true).ok()
    } else {
        None
    };
    if identity.is_some_and(|identity| inside.contains(&identity)) {
        context.error(format_args!(
            "{shown}: not listing already-listed directory"
        ));
        return Ok(false);
    }
    let entries = match context.files.read_directory(path) {
        Ok(entries) => entries,
        Err(error) => {
            context.error(format_args!(
                "cannot open directory '{shown}': {}",
                describe(&error)
            ));
            return Ok(false);
        }
    };
    let mut names: Vec<String> = entries.into_iter().map(|entry| entry.name).collect();
    if options.hidden == Hidden::All {
        names.push(".".to_string());
        names.push("..".to_string());
    }
    names.retain(|name| {
        if options.hidden == Hidden::Skip
            && (name.starts_with('.') || options.hide.iter().any(|pattern| pattern.matches(name)))
        {
            return false;
        }
        if options.ignore_backups && name.ends_with('~') {
            return false;
        }
        !options.ignore.iter().any(|pattern| pattern.matches(name))
    });
    let mut items: Vec<Item> = names
        .iter()
        .map(|name| {
            let follow = options.follow == Follow::Always;
            item(context, options, name, join(shown, name), follow)
        })
        .collect();
    options.sort(&mut items);

    if !*first {
        context.stdout.write_all(b"\n")?;
    }
    *first = false;
    if header {
        writeln!(context.stdout, "{}:", printer.quoted(shown).0)?;
    }
    if options.layout == Layout::Long || options.blocks {
        let total: u64 = items.iter().map(|item| item.allocated).sum();
        writeln!(context.stdout, "total {}", printer.blocks_text(total))?;
    }
    printer.print(context, &items)?;

    let mut complete = true;
    if options.recursive {
        inside.extend(identity);
        for child in &items {
            let is_directory = child.metadata.as_ref().is_some_and(Metadata::is_directory);
            if !is_directory || child.name == "." || child.name == ".." {
                continue;
            }
            complete &= list_directory(
                context,
                printer,
                &child.shown_path,
                &child.path,
                true,
                first,
                inside,
            )?;
        }
        if identity.is_some() {
            inside.pop();
        }
    }
    Ok(complete)
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let options = match options(context, &parsed) {
        Ok(options) => options,
        Err(status) => return Ok(status),
    };
    let extensions: Vec<String> = context
        .variable("PATHEXT")
        .unwrap_or(".COM;.EXE;.BAT;.CMD")
        .split(';')
        .filter(|extension| !extension.is_empty())
        .map(str::to_lowercase)
        .collect();
    let printer = Printer {
        options: &options,
        extensions,
        colors: Colors::new(context.variable("LS_COLORS")),
        used_color: std::cell::Cell::new(false),
        user: super::unix::login(context),
        now: context.clock.now(),
    };
    let here = [".".to_string()];
    let operands = if parsed.operands.is_empty() {
        &here[..]
    } else {
        &parsed.operands[..]
    };

    let mut status = 0u8;
    let (mut files, mut directories) = (Vec::new(), Vec::new());
    for name in operands {
        let path = context.resolve(name);
        let mut follow = matches!(options.follow, Follow::Always | Follow::Operands);
        let mut found = super::unix::look(context, name, follow);
        match options.follow {
            Follow::DirectoryOperands
                if found.as_ref().is_ok_and(Metadata::is_link)
                    && let Ok(target) = context.files.metadata(&path)
                    && target.is_directory() =>
            {
                (follow, found) = (true, Ok(target));
            }
            // 끊어진 링크는 링크 자체를 보여 준다.
            Follow::Always if found.is_err() => {
                found = super::unix::look(context, name, false).or(found);
            }
            _ => {}
        }
        match found {
            Ok(metadata) if metadata.is_directory() && !options.directory => {
                directories.push((name.clone(), path));
            }
            Ok(_) => files.push(item(context, &options, name, name.clone(), follow)),
            Err(error) => {
                context.error(format_args!("cannot access '{name}': {}", describe(&error)));
                status = 2;
            }
        }
    }
    options.sort(&mut files);
    let mut first = true;
    if !files.is_empty() {
        printer.print(context, &files)?;
        first = false;
    }
    // 디렉터리도 이름순으로 나열한다.
    if options.sort != Sort::None {
        directories.sort_by(|a, b| a.0.cmp(&b.0));
        if options.reverse {
            directories.reverse();
        }
    }
    let header = operands.len() > 1 || options.recursive;
    for (shown, path) in &directories {
        if !list_directory(
            context,
            &printer,
            shown,
            path,
            header,
            &mut first,
            &mut Vec::new(),
        )? {
            // 명령줄에 적은 디렉터리를 읽지 못한 것은 큰 문제, 그 아래의 것은 작은 문제다.
            status = status.max(if context.files.read_directory(path).is_err() {
                2
            } else {
                1
            });
        }
    }
    Ok(ExitStatus::new(status))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_rounded_up_like_gnu() {
        assert_eq!(human(0, 1024), "0");
        assert_eq!(human(1023, 1024), "1023");
        assert_eq!(human(1024, 1024), "1.0K");
        assert_eq!(human(1025, 1024), "1.1K");
        assert_eq!(human(10 * 1024, 1024), "10K");
        assert_eq!(human(10 * 1024 + 1, 1024), "11K");
        assert_eq!(human(5 * 1024 * 1024, 1024), "5.0M");
        assert_eq!(human(1500, 1000), "1.5k");
    }

    #[test]
    fn version_order_compares_numbers_by_value() {
        let mut names = vec!["a10", "a9", "a1", "b2", "a", "a01"];
        names.sort_by(|a, b| version_order(a, b));
        assert_eq!(names, ["a", "a01", "a1", "a9", "a10", "b2"]);
    }

    #[test]
    fn extensions_start_at_the_last_dot() {
        assert_eq!(extension("a.tar.gz"), ".gz");
        assert_eq!(extension(".hidden"), "");
        assert_eq!(extension("plain"), "");
    }
}

#[cfg(test)]
mod quoting_tests {
    use super::*;

    fn shell(name: &str) -> String {
        quote(name, Quoting::ShellEscape, true).0
    }

    #[test]
    fn plain_names_are_left_alone() {
        assert_eq!(shell("a.tar"), "a.tar");
        assert_eq!(shell("한글"), "한글");
        assert_eq!(shell("a#b~c"), "a#b~c");
        assert_eq!(shell("{x}"), "{x}");
    }

    #[test]
    fn names_the_shell_would_misread_are_quoted() {
        assert_eq!(shell("sp ace"), "'sp ace'");
        assert_eq!(shell("a&b"), "'a&b'");
        assert_eq!(shell("#hash"), "'#hash'");
        assert_eq!(shell("~home"), "'~home'");
        assert_eq!(shell("{"), "'{'");
        assert_eq!(shell(""), "''");
    }

    #[test]
    fn single_quotes_prefer_double_quotes() {
        assert_eq!(shell("it's"), "\"it's\"");
        assert_eq!(shell("it's a"), "\"it's a\"");
        assert_eq!(shell("it's $x"), "'it'\\''s $x'");
    }

    #[test]
    fn control_characters_are_escaped() {
        assert_eq!(shell("tab\tname"), "'tab'$'\\t''name'");
        assert_eq!(quote("a\tb", Quoting::C, false).0, "\"a\\tb\"");
        assert_eq!(quote("a b", Quoting::Escape, false).0, "a\\ b");
        assert_eq!(quote("a\tb", Quoting::Literal, true).0, "a?b");
    }

    #[test]
    fn columns_are_padded_with_tabs_like_gnu() {
        let mut line = String::new();
        indent(&mut line, 5, 16, 8);
        assert_eq!(line, "\t\t");
        let mut line = String::new();
        indent(&mut line, 5, 7, 8);
        assert_eq!(line, "  ");
        let mut line = String::new();
        indent(&mut line, 5, 9, 0);
        assert_eq!(line, "    ");
    }

    #[test]
    fn ls_colors_override_the_defaults() {
        let colors = Colors::new(Some("di=31:*.tar=01;33:ex=35"));
        assert_eq!(colors.of("d", true, false, false), Some("31"));
        assert_eq!(colors.of("a.tar", false, false, false), Some("01;33"));
        assert_eq!(colors.of("run", false, false, true), Some("35"));
        assert_eq!(colors.of("l", false, true, false), Some("01;36"));
        assert_eq!(Colors::new(None).of("plain", false, false, false), None);
    }
}
