//! `df`: 파일 시스템의 남은 자리를 보여 준다. 어느 것이 붙어 있는지는 `/proc/self/mountinfo`가 답한다.

use std::io::{self, Read};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::mounts::Room;

use super::df_table::{Field, Row, Style, Table};
use super::units::Unit;
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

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
      --direct          show statistics for a file instead of mount point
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
    Spec::long("direct"),
    Spec::long("output").optional(),
    Spec::short("v"),
    Spec::long("sync"),
    Spec::long("no-sync"),
    Spec::new("t", "type").value(),
    Spec::new("x", "exclude-type").value(),
];

/// 붙어 있는 것 하나 (`/proc/self/mountinfo`의 한 줄).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Mount {
    source: String,
    root: String,
    point: String,
    kind: String,
    /// `st_dev`.
    device: u64,
}

impl Mount {
    /// 자리를 차지하지 않는, 만들어 보여 주는 것인가. 이름으로 묻지 않으면 `-a`에만 보인다.
    fn dummy(&self) -> bool {
        matches!(
            self.kind.as_str(),
            "autofs"
                | "proc"
                | "subfs"
                | "debugfs"
                | "devpts"
                | "fusectl"
                | "fuse.portal"
                | "mqueue"
                | "rpc_pipefs"
                | "sysfs"
                | "devfs"
                | "kernfs"
                | "ignore"
                | "none"
        )
    }

    /// 다른 컴퓨터의 것인가. GNU는 이름에 `:`이 있으면 그렇게 본다. 드라이브의 이름 `C:`도 그렇다.
    fn remote(&self) -> bool {
        self.source.contains(':')
    }
}

/// `\\040`처럼 8진수로 적은 글자를 되돌린다.
fn unescaped(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, after @ ..] = rest {
        let code = after.get(..3).and_then(|digits| {
            let digits = std::str::from_utf8(digits).ok()?;
            u8::from_str_radix(digits, 8).ok()
        });
        match code {
            Some(code) if *first == b'\\' => (rest, _) = (&after[3..], out.push(code)),
            _ => (rest, _) = (after, out.push(*first)),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn mount(line: &str) -> Option<Mount> {
    let (before, after) = line.split_once(" - ")?;
    let mut before = before.split(' ').skip(2);
    let (major, minor) = before.next()?.split_once(':')?;
    let (root, point) = (before.next()?, before.next()?);
    let (kind, source) = after.split_once(' ')?;
    Some(Mount {
        source: unescaped(source.split(' ').next()?),
        root: unescaped(root),
        point: unescaped(point),
        kind: unescaped(kind),
        device: major.parse::<u64>().ok()? << 8 | minor.parse::<u64>().ok()?,
    })
}

/// 붙어 있는 것들. 진짜 `df`와 같은 파일을 읽는다.
fn mounts(context: &ToolContext<'_>) -> io::Result<Vec<Mount>> {
    let mut text = String::new();
    let mut file = context.files.open("/proc/self/mountinfo")?;
    file.read_to_string(&mut text)?;
    Ok(text.lines().filter_map(mount).collect())
}

struct Job {
    all: bool,
    local: bool,
    selected: Vec<String>,
    excluded: Vec<String>,
    /// 파일을 적어 물었다.
    named: bool,
}

impl Job {
    fn takes(&self, kind: &str) -> bool {
        (self.selected.is_empty() || self.selected.iter().any(|one| one == kind))
            && !self.excluded.iter().any(|one| one == kind)
    }

    /// 같은 파일 시스템이 여러 자리에 붙어 있으면 최상위에 가까운 하나만 남긴다.
    fn distinct(&self, mounts: Vec<Mount>) -> Vec<Mount> {
        if self.all {
            return mounts;
        }
        let mut kept: Vec<Mount> = Vec::new();
        for mount in mounts {
            let skipped = mount.remote() && self.local
                || mount.dummy() && !self.named
                || !self.takes(&mount.kind);
            let seen = kept.iter_mut().find(|seen| seen.device == mount.device);
            let Some(seen) = seen.filter(|_| !skipped) else {
                kept.push(mount);
                continue;
            };
            let nearer = seen.point.len() > mount.point.len();
            let inside = seen.root.len() < mount.root.len();
            if nearer && !inside || seen.source != mount.source && seen.point == mount.point {
                *seen = mount;
            }
        }
        kept
    }

    /// 그 파일 시스템의 줄. 보이지 않을 것이면 `None`이다.
    fn row(
        &self,
        context: &ToolContext<'_>,
        mount: &Mount,
        file: Option<&str>,
    ) -> io::Result<Option<Row>> {
        if mount.remote() && self.local
            || mount.dummy() && !self.all && !self.named
            || !self.takes(&mount.kind)
        {
            return Ok(None);
        }
        let room = match super::unix::room(context, &mount.point) {
            Ok(room) if room.blocks == 0 && !self.all && !self.named => return Ok(None),
            Ok(room) => Some(room),
            // 표에는 있지만 지금 없거나 볼 수 없는 자리는 진짜 `df`도 말없이 넘어간다. `-a`면 값 없이 보인다.
            Err(error)
                if !self.named
                    && matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                    ) =>
            {
                if !self.all {
                    return Ok(None);
                }
                None
            }
            Err(error) => return Err(error),
        };
        Ok(Some(Row {
            source: Some(mount.source.clone()),
            kind: room.is_some().then(|| mount.kind.clone()),
            file: file.map(str::to_string),
            target: mount.point.clone(),
            room,
        }))
    }
}

/// `path`(링크를 모두 푼 경로)가 있는 곳. 이름의 앞부분이 가장 길게 맞는 자리이되 번호도 같아야 한다.
fn holder<'m>(mounts: &'m [Mount], path: &str, device: u64) -> Option<&'m Mount> {
    let holds = |point: &str| {
        point == "/"
            || path
                .strip_prefix(point)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    let by_name = mounts
        .iter()
        .filter(|mount| holds(&mount.point))
        .max_by_key(|mount| mount.point.len())
        .filter(|mount| mount.device == device);
    by_name.or_else(|| mounts.iter().rfind(|mount| mount.device == device))
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let mut job = Job {
        all: parsed.has("all"),
        local: parsed.has("local"),
        selected: Vec::new(),
        excluded: Vec::new(),
        named: !parsed.operands.is_empty(),
    };
    let (mut style, mut unit) = (Style::Plain, None);
    let (mut portable, mut kinds, mut fields) = (false, false, Vec::new());
    let clash = |context: &mut ToolContext<'_>, option: &str| {
        Ok(context.usage_error(format_args!(
            "options {option} and --output are mutually exclusive"
        )))
    };
    for (name, value) in &parsed.options {
        let value = value.as_deref();
        let given = value.unwrap_or("");
        match *name {
            "human-readable" => unit = Some(Unit::Human(1024)),
            "si" => unit = Some(Unit::Human(1000)),
            "k" => unit = Some(Unit::blocks(1024)),
            "m" => unit = Some(Unit::blocks(1 << 20)),
            "block-size" => match Unit::parse(given) {
                Ok(parsed) => unit = Some(parsed),
                Err(problem) => {
                    let long = arguments.iter().any(|argument| argument.starts_with("--b"));
                    let message = problem.text(if long { "--block-size" } else { "-B" }, given);
                    context.error(format_args!("{message}"));
                    return Ok(FAILURE);
                }
            },
            "inodes" if style == Style::Chosen => return clash(context, "-i"),
            "inodes" => style = Style::Inodes,
            "portability" if style == Style::Chosen => return clash(context, "-P"),
            "portability" => portable = true,
            "print-type" if style == Style::Chosen => return clash(context, "-T"),
            "print-type" => kinds = true,
            "type" => job.selected.push(given.to_string()),
            "exclude-type" => job.excluded.push(given.to_string()),
            "output" => {
                if style == Style::Inodes {
                    return clash(context, "-i");
                } else if portable {
                    return clash(context, "-P");
                } else if kinds {
                    return clash(context, "-T");
                }
                style = Style::Chosen;
                for word in value.into_iter().flat_map(|value| value.split(',')) {
                    let Some(field) = Field::named(word) else {
                        return Ok(context
                            .usage_error(format_args!("option --output: field '{word}' unknown")));
                    };
                    if fields.contains(&field) {
                        return Ok(context.usage_error(format_args!(
                            "option --output: field '{word}' used more than once"
                        )));
                    }
                    fields.push(field);
                }
            }
            _ => {}
        }
    }
    let direct = parsed.has("direct");
    if direct && job.local {
        return Ok(context.usage_error(format_args!(
            "options --direct and --local (-l) are mutually exclusive"
        )));
    }
    let unit = unit.unwrap_or_else(|| {
        if portable {
            // 이때는 단위를 정하는 환경 변수를 보지 않는다.
            let strict = context.variable("POSIXLY_CORRECT").is_some();
            Unit::blocks(if strict { 512 } else { 1024 })
        } else {
            Unit::from_environment(context, "DF_BLOCK_SIZE")
        }
    });
    if style == Style::Plain {
        style = match unit {
            Unit::Human(_) => Style::Human,
            Unit::Blocks { .. } if portable => Style::Portable,
            Unit::Blocks { .. } => Style::Plain,
        };
    }
    if fields.is_empty() {
        fields = match style {
            Style::Chosen => Field::all(),
            Style::Inodes => vec![
                Field::Source,
                Field::Files,
                Field::UsedFiles,
                Field::FreeFiles,
                Field::FilesPercent,
                Field::Target,
            ],
            _ => vec![
                Field::Source,
                Field::Size,
                Field::Used,
                Field::Available,
                Field::Percent,
                Field::Target,
            ],
        };
        if kinds {
            fields.insert(1, Field::Kind);
        }
    }
    let both = job
        .selected
        .iter()
        .filter(|kind| job.excluded.contains(kind));
    let both: Vec<String> = both.cloned().collect();
    if !both.is_empty() {
        for kind in both {
            context.error(format_args!(
                "file system type '{kind}' both selected and excluded"
            ));
        }
        return Ok(FAILURE);
    }

    let mut status = ExitStatus::SUCCESS;
    // 없는 파일은 표보다 먼저 알린다.
    let mut asked = Vec::new();
    for name in &parsed.operands {
        let path = context.resolve(name);
        let found = if name.is_empty() {
            Err(io::ErrorKind::NotFound.into())
        } else {
            super::unix::look(context, name, true)
        };
        match found {
            Ok(_) => asked.push((name, path)),
            Err(error) => {
                let name = super::ls::quoted(name);
                context.error(format_args!("{name}: {}", describe(&error)));
                status = FAILURE;
            }
        }
    }
    let mounts = match mounts(context) {
        Ok(mounts) => mounts,
        Err(error) => {
            context.error(format_args!(
                "cannot read table of mounted file systems: {}",
                describe(&error)
            ));
            return Ok(FAILURE);
        }
    };
    let mut rows = Vec::new();
    let mut add =
        |context: &mut ToolContext<'_>, name: &str, row: io::Result<Option<Row>>| match row {
            Ok(row) => rows.extend(row),
            Err(error) => {
                let name = super::ls::quoted(name);
                context.error(format_args!("{name}: {}", describe(&error)));
                status = FAILURE;
            }
        };
    if job.named {
        for (name, path) in &asked {
            if direct {
                let row = super::unix::room(context, path).map(|room| {
                    Some(Row {
                        file: Some((*name).clone()),
                        target: (*name).clone(),
                        room: Some(room),
                        ..Row::default()
                    })
                });
                add(context, name, row);
                continue;
            }
            // 보는 사이에 없어졌으면 넘어간다.
            let whole = super::unix::whole(context, name);
            let Ok(metadata) = context.files.metadata(&whole) else {
                continue;
            };
            let device = super::unix::device_of(context, &whole, &metadata);
            if let Some(mount) = holder(&mounts, &whole, device) {
                let row = job.row(context, mount, Some(name));
                add(context, name, row);
            }
        }
    } else {
        for mount in job.distinct(mounts) {
            context.check()?;
            let row = job.row(context, &mount, None);
            add(context, &mount.point, row);
        }
    }
    if rows.is_empty() {
        if status == ExitStatus::SUCCESS {
            context.error(format_args!("no file systems processed"));
        }
        return Ok(FAILURE);
    }
    if parsed.has("total") {
        let mut total = Room::default();
        for room in rows.iter().filter_map(|row| row.room) {
            total.blocks += room.blocks;
            total.free += room.free;
            total.available += room.available;
            total.files += room.files;
            total.free_files += room.free_files;
        }
        let target = if fields.contains(&Field::Source) {
            "-"
        } else {
            "total"
        };
        rows.push(Row {
            source: Some("total".to_string()),
            target: target.to_string(),
            room: Some(total),
            ..Row::default()
        });
    }
    let table = Table {
        fields,
        style,
        unit,
        direct,
    };
    for line in table.lines(&rows) {
        writeln!(context.stdout, "{line}")?;
    }
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> Vec<Mount> {
        "21 1 18:52 /a\\040b / rw,relatime - ext4 C: rw
22 21 0:21 / /proc rw,nosuid - proc proc rw
24 21 0:5 / /dev rw,relatime - devtmpfs devtmpfs rw
27 21 18:52 /Temp /tmp rw,relatime - ext4 C: rw
42 21 18:52 / /c rw,relatime - ext4 C: rw
43 21 18:53 / /d rw,relatime - ext4 D: rw"
            .lines()
            .filter_map(mount)
            .collect()
    }

    fn job(all: bool) -> Job {
        Job {
            all,
            local: false,
            selected: Vec::new(),
            excluded: Vec::new(),
            named: false,
        }
    }

    #[test]
    fn the_mount_table_is_read_as_linux_writes_it() {
        let table = table();
        assert_eq!(table.len(), 6);
        assert_eq!(table[0].root, "/a b");
        assert_eq!((table[0].device, &*table[0].source), (0x1234, "C:"));
    }

    #[test]
    fn a_volume_seen_at_several_places_is_listed_once() {
        let points = |all| -> Vec<String> {
            let kept = job(all).distinct(table());
            kept.into_iter().map(|mount| mount.point).collect()
        };
        assert_eq!(points(false), ["/", "/proc", "/dev", "/d"]);
        assert_eq!(points(true).len(), 6);
    }

    #[test]
    fn a_file_belongs_to_the_longest_mount_of_its_own_device() {
        let table = table();
        let point = |path, device| holder(&table, path, device).map(|mount| &*mount.point);
        assert_eq!(point("/c/Windows", 0x1234), Some("/c"));
        assert_eq!(point("/tmpfile", 0x1234), Some("/"));
        assert_eq!(point("/proc/self", 21), Some("/proc"));
        // 이름으로는 최상위지만 다른 드라이브로 가는 링크를 거친 것.
        assert_eq!(point("/e/x", 0x1235), Some("/d"));
        assert_eq!(point("/e/x", 0x9999), None);
    }
}
