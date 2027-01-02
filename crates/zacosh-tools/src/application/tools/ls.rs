//! `ls`: 디렉터리에 든 것을 보여 준다.
//!
//! Windows에는 유닉스의 권한과 소유자가 없다. 긴 형식(`-l`)의 그 열들은 가까운 값으로 채운다:
//! 읽기 전용 속성이 있으면 쓰기 권한이 없고, 실행할 수 있는 확장자면 실행 권한이 있다.
//! 적힌 소유자와 권한이 있으면 그것이다.

use std::cmp::Ordering;
use std::io;
use std::time::SystemTime;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::calendar::DateTime;
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::pattern::Pattern;
use zacosh_kernel::domain::width::text_width;
use zacosh_kernel::domain::{account, vpath};

use super::ls_colors::{self, Colors, Subject};
use super::realpath::{Existence, Links, canonicalize};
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
  -D, --dired                generate output designed for Emacs' dired mode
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
      --hyperlink[=WHEN]     hyperlink file names; WHEN can be 'always'
                               (default if omitted), 'auto', or 'never'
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
  -Z, --context              print any security context of each file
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
    Spec::new("D", "dired"),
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
    Spec::long("hyperlink").optional(),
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
    Spec::new("Z", "context"),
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
    Changed,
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
    /// 이름마다 `file://` 주소를 단다 (`--hyperlink`).
    hyperlink: bool,
    /// Emacs의 dired가 읽을 이름의 자리를 끝에 적는다 (`-D`). 긴 형식에서만 쓴다.
    dired: bool,
    /// 보안 문맥 칸을 적는다 (`-Z`). SELinux가 없으므로 늘 `?`다.
    context: bool,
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
    /// 링크가 가리키는 것의 `st_mode`. 색이나 종류 표시에 쓸 때만 읽고, 끊어진 링크면 `None`이다.
    pointed: Option<u32>,
    /// `st_mode`. 긴 형식이거나 색이나 종류 표시에 쓸 때만 읽는다.
    mode: u32,
    /// 디스크에서 차지하는 512바이트 블록 수.
    allocated: u64,
    /// 아이노드 번호. `-i`에서만 셈한다.
    inode: u64,
    /// 가리키는 것을 보지 못한 까닭 (`-L`).
    failed: Option<io::Error>,
    /// 이름의 수. 긴 형식이나 `mh` 색에서만 읽는다.
    links: u64,
    /// 링크를 모두 따라간 절대 경로. `--hyperlink`에서만 찾는다.
    absolute: Option<String>,
}

/// 옵션 `option`에 쓸 수 있는 값들. 뜻이 같은 것끼리 묶었다.
fn choices(option: &str) -> &'static [&'static [&'static str]] {
    match option {
        "color" | "hyperlink" => &[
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
    }
}

/// 고를 수 있는 값이 정해진 옵션의 값을 읽는다. GNU처럼 줄여 적어도 되고, 같은 뜻의 값들은 첫째 것이 된다.
/// 고를 수 없는 값이면 쓸 수 있는 값들을 보여 준다.
fn choose(
    context: &mut ToolContext<'_>,
    option: &str,
    word: &str,
) -> Result<&'static str, ExitStatus> {
    let valid = choices(option);
    let words: Vec<(&str, usize)> = valid
        .iter()
        .enumerate()
        .flat_map(|(index, group)| group.iter().map(move |word| (*word, index)))
        .collect();
    let problem = match text::choose(word, &words) {
        Ok(index) => return Ok(valid[index][0]),
        Err(problem) => problem,
    };
    let mut message = format!("{problem} argument '{word}' for '--{option}'\nValid arguments are:");
    for group in valid {
        let words: Vec<String> = group.iter().map(|word| format!("'{word}'")).collect();
        message.push_str(&format!("\n  - {}", words.join(", ")));
    }
    context.usage_error(format_args!("{message}"));
    Err(ExitStatus::new(1))
}

/// `--color`, `--hyperlink`의 값(`always`, `auto`, `never`)이 켜라는 뜻인가.
fn enabled(
    context: &mut ToolContext<'_>,
    option: &str,
    word: Option<&str>,
) -> Result<bool, ExitStatus> {
    Ok(match choose(context, option, word.unwrap_or("always"))? {
        "always" => true,
        "never" => false,
        _ => context.stdout_terminal,
    })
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
        hyperlink: false,
        dired: false,
        context: false,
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
                options.color = enabled(context, "color", value)?;
            }
            "hyperlink" => options.hyperlink = enabled(context, "hyperlink", value)?,
            "dired" => options.dired = true,
            "context" => options.context = true,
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
                options.indicator =
                    match choose(context, "indicator-style", value.unwrap_or_default())? {
                        "none" => Indicator::None,
                        "slash" => Indicator::Slash,
                        "file-type" => Indicator::FileType,
                        _ => Indicator::Classify,
                    }
            }
            "format" => {
                options.layout = match choose(context, "format", value.unwrap_or_default())? {
                    "horizontal" => Layout::Across,
                    "commas" => Layout::Commas,
                    "verbose" => Layout::Long,
                    "single-column" => Layout::Single,
                    _ => Layout::Columns,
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
                options.sort = match choose(context, "sort", value.unwrap_or_default())? {
                    "none" => Sort::None,
                    "size" => Sort::Size,
                    "time" => Sort::Time,
                    "version" => Sort::Version,
                    _ => Sort::Extension,
                }
            }
            "u" => options.stamp = Stamp::Accessed,
            // Windows에는 상태가 바뀐 시각이 따로 없다. `stat`, `find`처럼 수정 시각을 쓴다.
            "c" => options.stamp = Stamp::Changed,
            "time" => {
                options.stamp = match choose(context, "time", value.unwrap_or_default())? {
                    "atime" => Stamp::Accessed,
                    "birth" => Stamp::Created,
                    "ctime" => Stamp::Changed,
                    _ => Stamp::Modified,
                }
            }
            "time-style" => time_style = value,
            "escape" => quoting = Some(Quoting::Escape),
            "quoting-style" => {
                quoting = Quoting::from_word(choose(
                    context,
                    "quoting-style",
                    value.unwrap_or_default(),
                )?);
            }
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
    // 시각을 골랐는데 그 시각이 보이지 않으면 (`-c`, `-u`) 차례로 보여 달라는 뜻이다.
    if options.layout != Layout::Long
        && options.stamp != Stamp::Modified
        && options.sort == Sort::Name
    {
        options.sort = Sort::Time;
    }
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
    let aligned = match options.layout {
        Layout::Long => true,
        Layout::Columns | Layout::Across => width != Some(0),
        Layout::Commas | Layout::Single => false,
    };
    options.align_quotes = aligned
        && matches!(
            options.quoting,
            Quoting::Shell | Quoting::ShellEscape | Quoting::CMaybe
        );
    // 주소를 다는 이름의 자리는 셀 수 없다.
    options.dired &= options.layout == Layout::Long && !options.hyperlink;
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
            .or_else(|| {
                // 표준 출력이 터미널일 때만 그 너비를 안다.
                context.stdout_terminal.then(|| context.terminal.width())?
            })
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
            || self.inode
            || self.recursive
            || self.directories_first
    }

    fn time(&self, metadata: &Metadata) -> SystemTime {
        match self.stamp {
            // 상태가 바뀐 시각은 `item`이 수정 시각 자리에 넣어 둔다.
            Stamp::Modified | Stamp::Changed => metadata.modified,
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
    /// 풀어 적을 글자가 있을 때만 `C`처럼 적는다.
    CMaybe,
    /// 로케일의 따옴표를 쓴다. 이 쉘의 로케일에서는 작은따옴표다.
    Locale,
    CLocale,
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
            "c" => Self::C,
            "c-maybe" => Self::CMaybe,
            "locale" => Self::Locale,
            "clocale" => Self::CLocale,
            "escape" => Self::Escape,
            _ => return None,
        })
    }

    fn word(self) -> &'static str {
        match self {
            Self::Literal => "literal",
            Self::Shell => "shell",
            Self::ShellAlways => "shell-always",
            Self::ShellEscape => "shell-escape",
            Self::ShellEscapeAlways => "shell-escape-always",
            Self::C => "c",
            Self::CMaybe => "c-maybe",
            Self::Locale => "locale",
            Self::CLocale => "clocale",
            Self::Escape => "escape",
        }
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
        Quoting::CMaybe => {
            if name.contains(|c: char| c == '"' || c.is_control()) {
                quote(name, Quoting::C, hide_control)
            } else {
                (name.to_string(), false)
            }
        }
        Quoting::C | Quoting::Locale | Quoting::CLocale | Quoting::Escape => {
            let mark = match style {
                Quoting::Escape => None,
                Quoting::Locale => Some('\''),
                _ => Some('"'),
            };
            let quoted = mark.is_some();
            let mut out = String::from_iter(mark);
            for character in name.chars() {
                match character {
                    '\\' => out.push_str("\\\\"),
                    c if mark == Some(c) => out.extend(['\\', c]),
                    ' ' if !quoted => out.push_str("\\ "),
                    c if c.is_control() => escape_control(c, &mut out),
                    c => out.push(c),
                }
            }
            out.extend(mark);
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
            if has_single_quote && plain_in_double {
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

struct Printer<'a> {
    options: &'a Options,
    extensions: Vec<String>,
    user: String,
    now: SystemTime,
    colors: Colors,
    /// 색을 한 번이라도 썼는가. 처음 쓸 때 GNU처럼 색을 한 번 되돌려 놓는다.
    used_color: std::cell::Cell<bool>,
    /// 주소에 적는 이 컴퓨터의 이름. `--hyperlink`에서만 쓴다.
    host: String,
    places: Places,
}

/// 지금까지 적은 바이트 수와 이름들의 자리 (`-D`). GNU처럼 색을 입히는 글자는 세지 않는다.
#[derive(Default)]
struct Places {
    written: std::cell::Cell<usize>,
    /// 쓰고 있는 줄에서 색을 입히느라 적은 바이트 수.
    painted: std::cell::Cell<usize>,
    names: std::cell::RefCell<Vec<usize>>,
    /// 디렉터리마다 앞에 적는 제목의 자리.
    headers: std::cell::RefCell<Vec<usize>>,
}

impl Places {
    /// 쓰고 있는 줄의 이 자리는 처음부터 몇째 바이트인가.
    fn at(&self, line: &str) -> usize {
        self.written.get() + line.len() - self.painted.get()
    }
}

/// 이름에 다는 주소에 쓸 수 있게 적는다. `/`는 `path`일 때만 그대로 둔다.
fn address(text: &str, path: bool) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) || (path && byte == b'/') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02x}"));
        }
    }
    out
}

/// 링크를 모두 따라간 절대 경로. 끊어진 링크는 가리키는 곳이다.
fn absolute(context: &ToolContext<'_>, path: &str) -> String {
    canonicalize(context, path, Existence::None, Links::Resolve)
        .unwrap_or_else(|_| path.to_string())
}

/// 오류에 적는 이름: 쉘이 잘못 읽을 이름만 따옴표로 묶는다 (GNU의 `quotef`).
pub(super) fn quoted(name: &str) -> String {
    quote(name, Quoting::ShellEscape, false).0
}

/// 오류와 안내에 적는 이름: 늘 따옴표로 묶는다 (GNU의 `quoteaf`).
pub(super) fn always_quoted(name: &str) -> String {
    quote(name, Quoting::ShellEscapeAlways, false).0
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
    /// 이름에 다는 주소의 경로.
    absolute: Option<String>,
    /// 바깥 따옴표는 주소를 달지 않는다: 줄을 맞추려고 친 따옴표다.
    bare_quotes: bool,
    /// 블록 수와 맞춤 공백. 색을 입히지 않는다.
    lead: String,
    name: String,
    /// 이름 앞에 적을, 색을 켜는 글.
    color: Option<String>,
    indicator: &'static str,
    /// 화면에서 차지하는 칸 수.
    width: usize,
}

/// 적을 이름과 그것을 꾸미는 법.
struct PaintedName<'a> {
    text: &'a str,
    color: Option<&'a str>,
    absolute: Option<&'a str>,
    bare_quotes: bool,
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
    /// 이름 뒤에 붙이는 종류 표시. `mode`는 `st_mode`다.
    fn mark(&self, mode: u32) -> &'static str {
        match (self.options.indicator, mode & 0o170_000) {
            (Indicator::None, _) => "",
            (_, 0o040_000) => "/",
            (Indicator::Slash, _) => "",
            (_, 0o120_000) => "@",
            (_, 0o010_000) => "|",
            (Indicator::Classify, 0o100_000) if mode & 0o111 != 0 => "*",
            _ => "",
        }
    }

    fn indicator(&self, item: &Item) -> &'static str {
        // 긴 형식에서는 링크가 아니라 가리키는 것의 종류를 그 이름 뒤에 적는다.
        if item.target.is_some() {
            ""
        } else {
            self.mark(item.mode)
        }
    }

    /// 링크가 가리키는 것을 보아야 하는가: 그것의 색이나 종류를 적을 때다.
    fn checks_links(&self) -> bool {
        let long = self.options.layout == Layout::Long;
        let marks = matches!(
            self.options.indicator,
            Indicator::FileType | Indicator::Classify
        );
        (self.options.color && self.colors.needs_target(long)) || (long && marks)
    }

    /// 이름 앞에 적을, 색을 켜는 글.
    fn color(&self, item: &Item) -> Option<String> {
        if !self.options.color {
            return None;
        }
        let pointed = item.pointed.filter(|_| self.colors.link_as_target);
        self.colors.start(Subject {
            name: &item.name,
            mode: pointed.unwrap_or(item.mode),
            shared: item.links > 1,
            missing: false,
            resolved: item.pointed.is_some(),
        })
    }

    /// 링크가 가리키는 이름(`target`) 앞에 적을 글.
    fn target_color(&self, item: &Item, target: &str) -> Option<String> {
        if !self.options.color {
            return None;
        }
        self.colors.start(Subject {
            name: target,
            mode: item.pointed.unwrap_or(0),
            shared: item.links > 1,
            missing: item.pointed.is_none(),
            resolved: item.pointed.is_some(),
        })
    }

    fn quoted(&self, name: &str) -> (String, bool) {
        quote(name, self.options.quoting, self.options.hide_control)
    }

    fn blocks_text(&self, blocks: u64) -> String {
        self.options.block_unit.text(blocks.saturating_mul(BLOCK))
    }

    /// 목록의 이름들을 적을 꼴로 바꾼다. 따옴표 친 이름이 섞여 있으면 치지 않은 이름 앞을 한 칸 띄워 줄을 맞춘다.
    fn labels(&self, items: &[Item], beside: &[Item], with_blocks: bool) -> Vec<Label> {
        let names: Vec<(String, bool)> = items.iter().map(|item| self.quoted(&item.name)).collect();
        let pad = self.options.align_quotes
            && (names.iter().any(|(_, quoted)| *quoted)
                || beside.iter().any(|item| self.quoted(&item.name).1));
        let block_width = if self.options.blocks && with_blocks {
            items
                .iter()
                .chain(beside)
                .map(|item| self.blocks_text(item.allocated).len())
                .max()
                .unwrap_or(0)
        } else {
            0
        };
        let inode_width = if self.options.inode && with_blocks {
            items
                .iter()
                .chain(beside)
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
                if self.options.context && with_blocks {
                    lead.push_str("? ");
                }
                if pad && !quoted {
                    lead.push(' ');
                }
                let color = self.color(item);
                let indicator = self.indicator(item);
                let width = lead.len() + text_width(&name) + indicator.len();
                Label {
                    absolute: item.absolute.clone(),
                    bare_quotes: pad && quoted,
                    lead,
                    name,
                    color,
                    indicator,
                    width,
                }
            })
            .collect()
    }

    /// 이름을 적는다. `absolute`가 있으면 주소를 단다.
    fn write_name(&self, line: &mut String, name: &str, absolute: Option<&str>, bare_quotes: bool) {
        let Some(absolute) = absolute else {
            line.push_str(name);
            return;
        };
        // 따옴표는 ASCII 한 글자다.
        let (before, inner, after) = if bare_quotes && name.len() >= 2 {
            (
                &name[..1],
                &name[1..name.len() - 1],
                &name[name.len() - 1..],
            )
        } else {
            ("", name, "")
        };
        let slash = if absolute.starts_with('/') { "" } else { "/" };
        line.push_str(&format!(
            "{before}\x1b]8;;file://{}{slash}{}\x07{inner}\x1b]8;;\x07{after}",
            address(&self.host, false),
            address(absolute, true)
        ));
    }

    /// 색을 바꾸는 글을 적는다. 처음 쓸 때 GNU처럼 색을 한 번 되돌려 놓는다.
    fn paint(&self, line: &mut String, code: &str) {
        let before = line.len();
        if !self.used_color.replace(true) {
            line.push_str(&self.colors.reset());
        }
        line.push_str(code);
        // 줄을 다 쓰면 되돌리는데 (`finish`), 이름을 여러 단으로 적을 때는 거기를 거치지 않는다.
        if self.options.dired {
            let painted = &self.places.painted;
            painted.set(painted.get() + line.len() - before);
        }
    }

    /// 이름이 아닌 글의 색을 켠다 (`no`).
    fn set_normal(&self, line: &mut String) {
        if self.options.color
            && let Some(normal) = self.colors.normal()
        {
            self.paint(line, &normal);
        }
    }

    /// 이름을 색을 입혀 적는다. `column`은 이름이 시작하는 칸이고, `width`는 이름의 칸 수다.
    fn put_name(
        &self,
        line: &mut String,
        name: &PaintedName<'_>,
        column: usize,
        width: usize,
    ) -> (usize, usize) {
        if let Some(color) = name.color {
            self.paint(line, color);
        }
        let start = self.places.at(line);
        self.write_name(line, name.text, name.absolute, name.bare_quotes);
        let end = self.places.at(line);
        if name.color.is_some() || (self.options.color && self.colors.has("no")) {
            self.paint(line, &self.colors.reset());
            let limit = self.options.width;
            if limit != usize::MAX && width > 0 && column / limit != (column + width - 1) / limit {
                self.paint(line, self.colors.clear());
            }
        }
        (start, end)
    }

    /// `column`은 이 항목이 시작하는 칸이다.
    fn put(&self, line: &mut String, label: &Label, column: usize) {
        line.push_str(&label.lead);
        let name = PaintedName {
            text: &label.name,
            color: label.color.as_deref(),
            absolute: label.absolute.as_deref(),
            bare_quotes: label.bare_quotes,
        };
        let width = text_width(&label.name) + usize::from(label.lead.ends_with("  "));
        let (start, end) = self.put_name(line, &name, column, width);
        if self.options.dired {
            self.places.names.borrow_mut().extend([start, end]);
        }
        line.push_str(label.indicator);
    }

    /// 긴 형식의 줄 하나를 시작한다. `-D`는 줄마다 두 칸을 띄운다.
    fn start(&self) -> String {
        String::from(if self.options.dired { "  " } else { "" })
    }

    /// 다 만든 줄을 내보낸다.
    fn finish(&self, context: &mut ToolContext<'_>, line: &str) -> io::Result<()> {
        self.places.written.set(self.places.at(line));
        self.places.painted.set(0);
        context.stdout.write_all(line.as_bytes())
    }

    /// `-D`의 끝: 이름들과 제목들의 자리.
    fn tell_places(&self, context: &mut ToolContext<'_>) -> io::Result<()> {
        if !self.options.dired {
            return Ok(());
        }
        for (title, places) in [
            ("//DIRED//", &self.places.names),
            ("//SUBDIRED//", &self.places.headers),
        ] {
            let places = places.borrow();
            if !places.is_empty() {
                let places: Vec<String> = places.iter().map(|place| format!(" {place}")).collect();
                writeln!(context.stdout, "{title}{}", places.concat())?;
            }
        }
        writeln!(
            context.stdout,
            "//DIRED-OPTIONS// --quoting-style={}",
            self.options.quoting.word()
        )
    }

    /// `st_mode`. `path`가 링크가 아닌 것이면 이름이나 첫머리로 실행 파일인지도 본다.
    fn mode(&self, context: &ToolContext<'_>, path: &str, name: &str, metadata: &Metadata) -> u32 {
        // `-L`로 `/dev/fd/3`을 볼 때의 권한은 열려 있는 파일의 것이다.
        let path = &*context.files.opened_name(path, metadata.kind != Kind::Link);
        let kind = match metadata.kind {
            Kind::Link => return 0o120_777,
            Kind::Character => {
                let device = zacosh_kernel::domain::devices::reached(path);
                return 0o020_000 | device.map_or(0o666, |device| device.mode);
            }
            Kind::Directory => 0o040_000,
            Kind::File => 0o100_000,
            Kind::Pipe => 0o010_000,
            Kind::Socket => 0o140_000,
        };
        // 파일에 적힌 권한이 있으면 그것이다.
        if let Some(facts) = zacosh_kernel::domain::permission::world().facts(path)
            && facts.exact
        {
            return kind | facts.mode;
        }
        if let Some(fixed) = account::fixed_mode(vpath::mounts(), path) {
            return kind | fixed;
        }
        // `#!`로 시작하는 스크립트는 쉘이 실행 파일로 다루므로 실행 권한이 있는 것으로 보여 준다.
        let execute = metadata.is_directory()
            || is_executable(name, &self.extensions)
            || (metadata.kind == Kind::File && metadata.size >= 2 && {
                let mut start = [0u8; 2];
                context.files.head(path, &mut start).is_ok() && start == *b"#!"
            });
        let write = if metadata.readonly { 0 } else { 0o200 };
        kind | 0o444 | write | if execute { 0o111 } else { 0 }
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

    fn long(
        &self,
        context: &mut ToolContext<'_>,
        items: &[Item],
        beside: &[Item],
    ) -> io::Result<()> {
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
            .chain(beside)
            .filter_map(|item| Some((item, item.metadata.as_ref()?)))
            .map(|(item, metadata)| size_text(item, metadata).len())
            .max()
            .unwrap_or(1);
        let block_width = items
            .iter()
            .chain(beside)
            .map(|item| self.blocks_text(item.allocated).len())
            .max()
            .unwrap_or(1);
        // 소유자와 그룹: 파일에 적힌 것, 없으면 경로로 정한 것(시스템 폴더는 `root`, 홈과 드라이브는 사용자).
        let mounts = vpath::mounts();
        let world = zacosh_kernel::domain::permission::world();
        let who: Vec<(String, String)> = items
            .iter()
            .chain(beside)
            .map(|item| {
                let device = item
                    .metadata
                    .as_ref()
                    .filter(|metadata| metadata.kind == Kind::Character)
                    .and_then(|_| zacosh_kernel::domain::devices::reached(&item.path));
                let link = item
                    .metadata
                    .as_ref()
                    .is_none_or(|metadata| metadata.kind == Kind::Link);
                let path = &*context.files.opened_name(&item.path, !link);
                let facts = if link {
                    world.link_facts(path)
                } else {
                    world.facts(path)
                };
                let (user, group) = match (device, facts) {
                    (Some(device), _) => (device.user, device.group),
                    (None, Some(facts)) => (facts.user, facts.group),
                    (None, None) => {
                        let user = account::owner(mounts, path);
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
            .chain(beside)
            .map(|item| item.inode.to_string().len())
            .max()
            .unwrap_or(1);
        let links_width = items
            .iter()
            .chain(beside)
            .map(|item| item.links.to_string().len())
            .max()
            .unwrap_or(1);
        let labels = self.labels(items, beside, false);
        let any_quoted = labels
            .iter()
            .any(|label| label.bare_quotes || label.lead.ends_with(' '));
        for ((item, label), who) in items.iter().zip(&labels).zip(&who) {
            context.check()?;
            let mut line = String::new();
            self.set_normal(&mut line);
            line.push_str(&self.start());
            let lead = line.len();
            let Some(metadata) = &item.metadata else {
                // 정보를 읽지 못한 것은 GNU처럼 물음표로 채운다.
                let kind = if item.failed.is_some() { 'l' } else { '?' };
                if self.options.inode {
                    line.push_str(&format!("{:>inode_width$} ", "?"));
                }
                if self.options.blocks {
                    line.push_str(&format!("{:>block_width$} ", "?"));
                }
                line.push_str(&format!("{kind}????????? {:>links_width$} ", "?"));
                if self.options.owner {
                    line.push_str(&format!("{:<who_width$} ", "?"));
                }
                if self.options.group {
                    line.push_str(&format!("{:<group_width$} ", "?"));
                }
                if self.options.author {
                    line.push_str(&format!("{:<who_width$} ", "?"));
                }
                if self.options.context {
                    line.push_str("? ");
                }
                line.push_str(&format!("{:>size_width$} {:>12} ", "?", "?"));
                self.put(&mut line, label, 0);
                line.push('\n');
                self.finish(context, &line)?;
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
            // 번호는 오른쪽에, 이름은 왼쪽에 맞춘다.
            let aligned = |text: &str, width: usize| {
                if self.options.numeric {
                    format!("{text:>width$} ")
                } else {
                    format!("{text:<width$} ")
                }
            };
            line.push_str(&super::unix::mode_text_marked(item.mode));
            line.push_str(&format!(" {:>links_width$} ", item.links));
            if self.options.owner {
                line.push_str(&aligned(&who.0, who_width));
            }
            if self.options.group {
                line.push_str(&aligned(&who.1, group_width));
            }
            if self.options.author {
                line.push_str(&aligned(&who.0, who_width));
            }
            if self.options.context {
                line.push_str("? ");
            }
            // GNU는 주인을 적으면서 모아 둔 글을 내보내고, 그 뒤부터 칸을 센다.
            let flushed = self.options.owner
                || self.options.group
                || self.options.author
                || self.options.context;
            let from = if flushed { line.len() } else { lead };
            line.push_str(&format!("{:>size_width$} ", size_text(item, metadata)));
            line.push_str(&self.date(context, self.options.time(metadata)));
            line.push(' ');
            let column = line.len() - from;
            self.put(&mut line, label, column);
            if let Some(target) = &item.target {
                line.push_str(" -> ");
                let (name, quoted) = self.quoted(target);
                // 대상은 그것이 무엇인지에 따라 칠한다.
                let color = self.target_color(item, target);
                let painted = PaintedName {
                    text: &name,
                    color: color.as_deref(),
                    absolute: label.absolute.as_deref(),
                    bare_quotes: quoted && self.options.align_quotes && any_quoted,
                };
                let column = column + text_width(&label.name) + 4;
                self.put_name(&mut line, &painted, column, text_width(&name));
                line.push_str(self.mark(item.pointed.unwrap_or(0)));
            }
            line.push('\n');
            self.finish(context, &line)?;
        }
        Ok(())
    }

    /// 여러 단으로 적는다. `across`면 가로로, 아니면 세로로 채운다. 단의 수는 GNU와 같은 방법으로 정한다.
    fn columns(
        &self,
        context: &mut ToolContext<'_>,
        items: &[Item],
        beside: &[Item],
        across: bool,
    ) -> io::Result<()> {
        let labels = self.labels(items, beside, true);
        let count = labels.len();
        if count == 0 {
            return Ok(());
        }
        let limit = self.options.width;
        // `-w0`: 너비에 끝이 없으면 단을 맞추지 않고 두 칸씩 띄워 한 줄에 적는다.
        if limit == usize::MAX {
            let mut line = String::new();
            for (index, label) in labels.iter().enumerate() {
                self.set_normal(&mut line);
                self.put(&mut line, label, 0);
                line.push_str(if index + 1 < count { "  " } else { "\n" });
            }
            return self.finish(context, &line);
        }
        let most = count.min(limit / 3).max(1);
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
                self.set_normal(&mut line);
                self.put(&mut line, label, position);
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

    fn commas(
        &self,
        context: &mut ToolContext<'_>,
        items: &[Item],
        beside: &[Item],
    ) -> io::Result<()> {
        let labels = self.labels(items, beside, true);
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
            self.set_normal(&mut line);
            self.put(&mut line, label, position);
            position += label.width;
        }
        if !labels.is_empty() {
            line.push('\n');
        }
        context.stdout.write_all(line.as_bytes())
    }

    /// `beside`는 적지 않지만 칸을 맞출 때 함께 세는 것들이다.
    fn print(
        &self,
        context: &mut ToolContext<'_>,
        items: &[Item],
        beside: &[Item],
    ) -> io::Result<()> {
        match self.options.layout {
            Layout::Long => self.long(context, items, beside),
            Layout::Single => {
                for label in self.labels(items, beside, true) {
                    let mut line = String::new();
                    self.set_normal(&mut line);
                    self.put(&mut line, &label, 0);
                    line.push('\n');
                    context.stdout.write_all(line.as_bytes())?;
                }
                Ok(())
            }
            Layout::Columns => self.columns(context, items, beside, false),
            Layout::Across => self.columns(context, items, beside, true),
            Layout::Commas => self.commas(context, items, beside),
        }
    }
}

/// 목록의 한 줄에 쓸 것을 모은다. `follow`면 링크가 가리키는 것을 본다.
fn item(
    context: &ToolContext<'_>,
    printer: &Printer<'_>,
    name: &str,
    shown_path: String,
    follow: bool,
    checks_links: bool,
) -> Item {
    let options = printer.options;
    let path = context.resolve(&shown_path);
    let mut failed = None;
    let mut metadata = if options.needs_metadata() {
        if follow {
            match context.files.metadata(&path) {
                Ok(metadata) => Some(metadata),
                Err(error) => {
                    failed = Some(error);
                    None
                }
            }
        } else {
            context.files.link_metadata(&path).ok()
        }
    } else {
        None
    };
    if options.stamp == Stamp::Changed
        && let Some(metadata) = &mut metadata
    {
        metadata.modified = super::unix::changed_of(context, &path, metadata);
    }
    let target = match &metadata {
        Some(metadata) if metadata.is_link() && options.layout == Layout::Long => {
            context.files.read_link(&path).ok()
        }
        _ => None,
    };
    let pointed = match &metadata {
        Some(metadata) if metadata.is_link() && checks_links => {
            context.files.metadata(&path).ok().map(|found| {
                let whole = context
                    .files
                    .canonical(&path)
                    .unwrap_or_else(|_| path.clone());
                let name = whole.rsplit('/').next().unwrap_or(&whole);
                printer.mode(context, &whole, name, &found)
            })
        }
        _ => None,
    };
    // 쓰일 때만 권한을 읽는다. 디렉터리의 표시는 권한과 상관없이 `/`다.
    let is_directory = metadata.as_ref().is_some_and(Metadata::is_directory);
    let wants_mode = options.layout == Layout::Long
        || options.color
        || options.indicator != Indicator::None && !is_directory;
    let mode = match &metadata {
        Some(metadata) if wants_mode => printer.mode(context, &path, name, metadata),
        // 가리키는 것을 보지 못한 링크.
        None if failed.is_some() => 0o120_777,
        _ if is_directory => 0o040_000,
        _ => 0,
    };
    let links = match &metadata {
        Some(metadata)
            if options.layout == Layout::Long || (options.color && printer.colors.has("mh")) =>
        {
            super::unix::links_of(context, &path, metadata)
        }
        _ => 1,
    };
    let allocated = metadata.as_ref().map_or(0, Metadata::blocks);
    let absolute = options.hyperlink.then(|| absolute(context, &path));
    let inode = match &metadata {
        Some(metadata) if options.inode => super::unix::inode_of(context, &path, metadata),
        _ => 0,
    };
    Item {
        name: name.to_string(),
        shown_path,
        path,
        metadata,
        target,
        pointed,
        allocated,
        inode,
        absolute,
        mode,
        links,
        failed,
    }
}

/// 디렉터리 하나를 나열한다. 경로와 함께 이미 아는 번호를 받는다. 읽지 못했으면 `false`다.
fn list_directory(
    context: &mut ToolContext<'_>,
    printer: &Printer<'_>,
    shown: &str,
    (path, known): (&str, Option<FileIdentity>),
    header: bool,
    first: &mut bool,
    inside: &mut Vec<FileIdentity>,
) -> io::Result<bool> {
    context.check()?;
    let options = printer.options;
    // 링크를 따라가다 자기를 담은 디렉터리로 돌아올 수 있다. GNU처럼 알리고 다시 나열하지 않는다.
    // 위에서 나열하며 이미 안 것이면 다시 열어 묻지 않는다.
    let identity = if options.recursive {
        known.or_else(|| context.files.identity(path, true).ok())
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
    let checks_links = printer.checks_links();
    let mut items: Vec<Item> = names
        .iter()
        .map(|name| {
            let follow = options.follow == Follow::Always;
            item(
                context,
                printer,
                name,
                join(shown, name),
                follow,
                checks_links,
            )
        })
        .collect();
    let mut complete = true;
    for item in &items {
        if let Some(error) = &item.failed {
            context.error(format_args!(
                "cannot access '{}': {}",
                // `.`은 이름 앞에 적지 않는다.
                if shown == "." {
                    &item.name
                } else {
                    &item.shown_path
                },
                describe(error)
            ));
            complete = false;
        }
    }
    options.sort(&mut items);

    if !*first {
        printer.finish(context, "\n")?;
    }
    *first = false;
    if header {
        let absolute = options.hyperlink.then(|| absolute(context, path));
        let mut line = printer.start();
        let start = printer.places.at(&line);
        let mut title = printer.quoted(shown).0;
        if options.quoting == Quoting::Escape {
            // GNU는 파일 이름의 빈칸만 `\ `로 적고 머리글의 빈칸은 그대로 둔다. 이름에 있던 `\`는 `\\`가 되어 있어
            // 헷갈리지 않는다.
            title = title.replace("\\ ", " ");
        }
        printer.write_name(&mut line, &title, absolute.as_deref(), false);
        if options.dired {
            let end = printer.places.at(&line);
            printer.places.headers.borrow_mut().extend([start, end]);
        }
        line.push_str(":\n");
        printer.finish(context, &line)?;
    }
    if options.layout == Layout::Long || options.blocks {
        let total: u64 = items.iter().map(|item| item.allocated).sum();
        let mut line = printer.start();
        line.push_str(&format!("total {}\n", printer.blocks_text(total)));
        printer.finish(context, &line)?;
    }
    printer.print(context, &items, &[])?;

    if options.recursive {
        inside.extend(identity);
        for child in &items {
            let Some(metadata) = child.metadata.as_ref().filter(|found| found.is_directory())
            else {
                continue;
            };
            if child.name == "." || child.name == ".." {
                continue;
            }
            complete &= list_directory(
                context,
                printer,
                &child.shown_path,
                (&child.path, metadata.marks.map(|marks| marks.identity)),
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
    let mut options = options;
    let mut colors = Colors::default();
    if options.color
        && let Some(definition) = context.variable("LS_COLORS")
    {
        match ls_colors::parse(definition) {
            Ok(parsed) => colors = parsed,
            Err(problems) => {
                for problem in problems {
                    context.error(format_args!("{problem}"));
                }
                options.color = false;
            }
        }
    }
    let options = options;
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
        colors,
        used_color: std::cell::Cell::new(false),
        host: if options.hyperlink {
            context.machine.host_name()
        } else {
            String::new()
        },
        places: Places::default(),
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
    // 디렉터리도 파일들과 칸을 맞출 때 함께 센다.
    let mut beside = Vec::new();
    let checks_links = printer.checks_links();
    for name in operands {
        let path = context.resolve(name);
        // `이름/`은 링크가 가리키는 디렉터리다.
        let mut follow = matches!(options.follow, Follow::Always | Follow::Operands)
            || name.len() > 1 && name.ends_with('/');
        let mut found = super::unix::look(context, name, follow);
        match options.follow {
            Follow::DirectoryOperands
                if found.as_ref().is_ok_and(Metadata::is_link)
                    && let Ok(target) = context.files.metadata(&path)
                    && target.is_directory() =>
            {
                (follow, found) = (true, Ok(target));
            }
            _ => {}
        }
        match found {
            Ok(metadata) if metadata.is_directory() && !options.directory => {
                directories.push((name.clone(), path));
                beside.push(item(context, &printer, name, name.clone(), follow, false));
            }
            Ok(_) => {
                let shown = name.clone();
                files.push(item(context, &printer, name, shown, follow, checks_links));
            }
            Err(error) => {
                context.error(format_args!("cannot access '{name}': {}", describe(&error)));
                status = 2;
            }
        }
    }
    options.sort(&mut files);
    let mut first = true;
    if !files.is_empty() {
        printer.print(context, &files, &beside)?;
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
            (path, None),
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
    if printer.used_color.get() {
        context.stdout.write_all(printer.colors.end().as_bytes())?;
    }
    printer.tell_places(context)?;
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
}
