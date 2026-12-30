//! `df`: 파일 시스템의 남은 자리를 보여 준다. 드라이브 하나가 파일 시스템 하나다.

use std::io;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::vpath;

use super::ls::human;
use super::text;
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::port::Space;

pub(crate) const TOOL: Tool = Tool {
    name: "df",
    run,
    help: "\
Usage: df [OPTION]... [FILE]...
Show information about the file system on which each FILE resides,
or all file systems by default.

Mandatory arguments to long options are mandatory for short options too.
  -a, --all             include pseudo, duplicate, inaccessible file systems
  -B, --block-size=SIZE  scale sizes by SIZE before printing them; e.g.,
                           '-BM' prints sizes in units of 1,048,576 bytes;
                           see SIZE format below
  -h, --human-readable  print sizes in powers of 1024 (e.g., 1023M)
  -H, --si              print sizes in powers of 1000 (e.g., 1.1G)
  -i, --inodes          list inode information instead of block usage
  -k                    like --block-size=1K
  -l, --local           limit listing to local file systems
      --no-sync         do not invoke sync before getting usage info (default)
      --output[=FIELD_LIST]  use the output format defined by FIELD_LIST,
                               or print all fields if FIELD_LIST is omitted.
  -P, --portability     use the POSIX output format
      --sync            invoke sync before getting usage info
      --total           elide all entries insignificant to available space,
                          and produce a grand total
  -t, --type=TYPE       limit listing to file systems of type TYPE
  -T, --print-type      print file system type
  -x, --exclude-type=TYPE   limit listing to file systems not of type TYPE
  -v                    (ignored)
      --help     display this help and exit
      --version  output version information and exit

Display values are in units of the first available SIZE from --block-size,
and the DF_BLOCK_SIZE, BLOCK_SIZE and BLOCKSIZE environment variables.
Otherwise, units default to 1024 bytes (or 512 if POSIXLY_CORRECT is set).

The SIZE argument is an integer and optional unit (example: 10K is 10*1024).
Units are K,M,G,T,P,E,Z,Y (powers of 1024) or KB,MB,... (powers of 1000).
Binary prefixes can be used, too: KiB=K, MiB=M, and so on.

FIELD_LIST is a comma-separated list of columns to be included.  Valid
field names are: 'source', 'fstype', 'itotal', 'iused', 'iavail', 'ipcent',
'size', 'used', 'avail', 'pcent', 'file' and 'target' (see info page).
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("a", "all"),
    Spec::new("B", "block-size").value(),
    Spec::new("h", "human-readable"),
    Spec::new("H", "si"),
    Spec::new("i", "inodes"),
    Spec::short("k"),
    Spec::short("m"),
    Spec::new("l", "local"),
    Spec::new("P", "portability"),
    Spec::new("T", "print-type"),
    Spec::long("total"),
    Spec::long("sync"),
    Spec::long("no-sync"),
    Spec::new("t", "type").value(),
    Spec::new("x", "exclude-type").value(),
];

/// 크기를 적는 방식.
#[derive(Clone, Copy)]
enum Unit {
    /// 이만큼의 바이트를 한 블록으로 센다.
    Blocks(u64),
    /// `1.5G`처럼 적는다. 밑은 1024나 1000이다.
    Human(u64),
}

impl Unit {
    fn show(self, bytes: u64) -> String {
        match self {
            Self::Blocks(size) => bytes.div_ceil(size).to_string(),
            Self::Human(base) => human(bytes, base),
        }
    }
}

struct Row {
    source: String,
    space: Option<Space>,
    target: String,
}

/// 그 경로가 있는 파일 시스템: (`C:`, 붙은 자리). `/c/…`로 보이는 것은 `/c`에, 나머지는 `/`에 붙어 있다.
fn volume(path: &str) -> (String, String) {
    let native = vpath::mounts().to_windows(path);
    let bytes = native.as_bytes();
    let source = if bytes.len() >= 2 && bytes[1] == b':' {
        native[..2].to_uppercase()
    } else {
        native.clone()
    };
    let shown = path.as_bytes();
    let drive = shown.len() >= 2
        && shown[0] == b'/'
        && shown[1].is_ascii_alphabetic()
        && matches!(shown.get(2), None | Some(b'/'));
    (source, if drive { &path[..2] } else { "/" }.to_string())
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let portable = parsed.has("portability");
    let inodes = parsed.has("inodes");
    let mut unit = Unit::Blocks(1024);
    // `-BG`처럼 숫자 없이 단위만 적으면 값 뒤에 그 단위를 붙인다.
    let mut suffix = String::new();
    let mut label = if portable { "1024-blocks" } else { "1K-blocks" }.to_string();
    for (name, value) in &parsed.options {
        match *name {
            "human-readable" => unit = Unit::Human(1024),
            "si" => unit = Unit::Human(1000),
            "k" => (unit, label) = (Unit::Blocks(1024), "1K-blocks".to_string()),
            "m" => (unit, label) = (Unit::Blocks(1 << 20), "1M-blocks".to_string()),
            "block-size" => {
                let value = value.as_deref().unwrap_or("");
                let digits = value.bytes().take_while(u8::is_ascii_digit).count();
                let sized = if digits == 0 {
                    text::size(&format!("1{value}"))
                } else {
                    text::size(value)
                };
                match sized {
                    Some(size) if size > 0 => {
                        unit = Unit::Blocks(size);
                        label = format!("{value}-blocks");
                        suffix.clear();
                        if digits == 0 {
                            suffix = value.to_string();
                            label = format!("1{value}-blocks");
                        } else if value[digits..].is_empty() {
                            label = match size {
                                size if size % (1 << 20) == 0 => format!("{}M-blocks", size >> 20),
                                size if size % 1024 == 0 => format!("{}K-blocks", size >> 10),
                                size => format!("{size}B-blocks"),
                            };
                        }
                    }
                    _ => {
                        context.error(format_args!("invalid -B argument '{value}'"));
                        return Ok(FAILURE);
                    }
                }
            }
            _ => {}
        }
    }

    let mut status = ExitStatus::SUCCESS;
    let mut rows = Vec::new();
    if parsed.operands.is_empty() {
        let mut targets = vec!["/".to_string()];
        targets.extend(context.files.volumes());
        for target in targets {
            let (source, target) = volume(&target);
            // 준비되지 않은 드라이브(빈 CD 등)는 건너뛴다.
            if let Ok(space) = context.files.space(&target) {
                rows.push(Row {
                    source,
                    space: Some(space),
                    target,
                });
            }
        }
    } else {
        for name in &parsed.operands {
            let path = context.resolve(name);
            match context.files.space(&path) {
                Ok(space) => {
                    let (source, target) = volume(&path);
                    rows.push(Row {
                        source,
                        space: Some(space),
                        target,
                    });
                }
                Err(error) => {
                    context.error(format_args!("{name}: {}", describe(&error)));
                    status = FAILURE;
                }
            }
        }
    }
    if rows.is_empty() {
        if status == ExitStatus::SUCCESS {
            context.error(format_args!("no file systems processed"));
        }
        return Ok(FAILURE);
    }
    if parsed.has("total") {
        let mut total = Space {
            total: 0,
            free: 0,
            available: 0,
        };
        for space in rows.iter().filter_map(|row| row.space) {
            total.total += space.total;
            total.free += space.free;
            total.available += space.available;
        }
        rows.push(Row {
            source: "total".to_string(),
            space: Some(total),
            target: "-".to_string(),
        });
    }

    // 칸: (머리말, 왼쪽 맞춤인가, 값들).
    let human_sizes = matches!(unit, Unit::Human(_));
    let mut columns: Vec<(String, bool, Vec<String>)> = Vec::new();
    columns.push((
        "Filesystem".to_string(),
        true,
        rows.iter().map(|row| row.source.clone()).collect(),
    ));
    if parsed.has("print-type") {
        columns.push((
            "Type".to_string(),
            true,
            rows.iter()
                .map(|row| if row.target == "-" { "-" } else { "ntfs" }.to_string())
                .collect(),
        ));
    }
    let percent = |row: &Row| match row.space {
        Some(space) => {
            let used = space.total - space.free;
            let whole = used + space.available;
            if whole == 0 {
                "-".to_string()
            } else {
                format!("{}%", (u128::from(used) * 100).div_ceil(u128::from(whole)))
            }
        }
        None => "-".to_string(),
    };
    if inodes {
        // Windows의 파일 시스템에는 아이노드 수가 없다.
        for header in ["Inodes", "IUsed", "IFree", "IUse%"] {
            columns.push((header.to_string(), false, vec!["-".to_string(); rows.len()]));
        }
    } else {
        let sizes = |pick: &dyn Fn(&Space) -> u64| -> Vec<String> {
            rows.iter()
                .map(|row| {
                    row.space
                        .map_or("-".to_string(), |space| unit.show(pick(&space)) + &suffix)
                })
                .collect()
        };
        let (size, available) = if human_sizes {
            ("Size".to_string(), "Avail")
        } else {
            (label, "Available")
        };
        columns.push((size, false, sizes(&|space| space.total)));
        columns.push((
            "Used".to_string(),
            false,
            sizes(&|space| space.total - space.free),
        ));
        columns.push((
            available.to_string(),
            false,
            sizes(&|space| space.available),
        ));
        columns.push((
            if portable { "Capacity" } else { "Use%" }.to_string(),
            false,
            rows.iter().map(percent).collect(),
        ));
    }
    let last = columns.len();
    columns.push((
        "Mounted on".to_string(),
        true,
        rows.iter().map(|row| row.target.clone()).collect(),
    ));
    let mut lines = vec![String::new(); rows.len() + 1];
    for (index, (header, left, cells)) in columns.iter().enumerate() {
        let mut width = cells
            .iter()
            .map(|cell| cell.chars().count())
            .chain([header.chars().count()])
            .max()
            .unwrap_or(0);
        if index == 0 {
            width = width.max(14);
        } else if human_sizes && !inodes && !*left && index + 2 < last + 1 && index < last - 1 {
            width = width.max(5);
        }
        for (line, cell) in lines.iter_mut().zip(std::iter::once(header).chain(cells)) {
            if index > 0 {
                line.push(' ');
            }
            if index == last {
                line.push_str(cell);
            } else if *left {
                line.push_str(&format!("{cell:<width$}"));
            } else {
                line.push_str(&format!("{cell:>width$}"));
            }
        }
    }
    for line in lines {
        writeln!(context.stdout, "{line}")?;
    }
    Ok(status)
}
