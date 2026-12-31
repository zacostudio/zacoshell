//! `stat`: 파일이나 파일 시스템의 정보를 보여 준다.

use std::io;
use std::time::SystemTime;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::calendar::DateTime;
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::mounts::{self, Room, filesystem};

use super::unix;
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::port::{BLOCK, Clock, Kind, Metadata};

pub(crate) const TOOL: Tool = Tool {
    name: "stat",
    run,
    help: "\
Usage: stat [OPTION]... FILE...
Display file or file system status.

Mandatory arguments to long options are mandatory for short options too.
  -L, --dereference     follow links
  -f, --file-system     display file system status instead of file status
      --cached=MODE     specify how to use cached attributes;
                          useful on remote file systems. See MODE below
  -c  --format=FORMAT   use the specified FORMAT instead of the default;
                          output a newline after each use of FORMAT
      --printf=FORMAT   like --format, but interpret backslash escapes,
                          and do not output a mandatory trailing newline;
                          if you want a newline, include \\n in FORMAT
  -t, --terse           print the information in terse form
      --help     display this help and exit
      --version  output version information and exit

The --cached MODE argument can be; always, never, or default.
`always` will use cached attributes if available, while
`never` will try to synchronize with the latest attributes, and
`default` will leave it up to the underlying file system.

The valid format sequences for files (without --file-system):

  %a   permission bits in octal (note '#' and '0' printf flags)
  %A   permission bits and file type in human readable form
  %b   number of blocks allocated (see %B)
  %B   the size in bytes of each block reported by %b
  %C   SELinux security context string
  %d   device number in decimal
  %D   device number in hex
  %f   raw mode in hex
  %F   file type
  %g   group ID of owner
  %G   group name of owner
  %h   number of hard links
  %i   inode number
  %m   mount point
  %n   file name
  %N   quoted file name with dereference if symbolic link
  %o   optimal I/O transfer size hint
  %s   total size, in bytes
  %t   major device type in hex, for character/block device special files
  %T   minor device type in hex, for character/block device special files
  %u   user ID of owner
  %U   user name of owner
  %w   time of file birth, human-readable; - if unknown
  %W   time of file birth, seconds since Epoch; 0 if unknown
  %x   time of last access, human-readable
  %X   time of last access, seconds since Epoch
  %y   time of last data modification, human-readable
  %Y   time of last data modification, seconds since Epoch
  %z   time of last status change, human-readable
  %Z   time of last status change, seconds since Epoch

Valid format sequences for file systems:

  %a   free blocks available to non-superuser
  %b   total data blocks in file system
  %c   total file nodes in file system
  %d   free file nodes in file system
  %f   free blocks in file system
  %i   file system ID in hex
  %l   maximum length of filenames
  %n   file name
  %s   block size (for faster transfers)
  %S   fundamental block size (for block counts)
  %t   file system type in hex
  %T   file system type in human readable form

--terse is equivalent to the following FORMAT:
    %n %s %b %f %u %g %D %i %h %t %T %X %Y %Z %W %o
--terse --file-system is equivalent to the following FORMAT:
    %n %i %l %t %s %S %b %f %a %c %d

NOTE: your shell may have its own version of stat, which usually supersedes
the version described here.  Please refer to your shell's documentation
for details about the options it supports.
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("L", "dereference"),
    Spec::new("f", "file-system"),
    Spec::new("c", "format").value(),
    Spec::long("printf").value(),
    Spec::new("t", "terse"),
    Spec::long("cached").value(),
];

/// `%\u{1}`은 따옴표 없는 이름(링크면 `이름 -> 대상`)이다. `%\u{2}`는 링크 수(장치면 그 번호까지)다. 둘 다 기본 출력만 쓴다.
const FILE_FORMAT: &str = "  File: %\u{1}\n  Size: %-10s\tBlocks: %-10b IO Block: %-6o %F\n\
Device: %Dh/%dd\tInode: %-10i  Links: %\u{2}\n\
Access: (%04a/%10.10A)  Uid: (%5u/%8U)   Gid: (%5g/%8G)\n\
Access: %x\nModify: %y\nChange: %z\n Birth: %w\n";
const FILE_TERSE: &str = "%n %s %b %f %u %g %D %i %h %t %T %X %Y %Z %W %o\n";
const SYSTEM_FORMAT: &str = "  File: \"%n\"\n    ID: %-8i Namelen: %-7l Type: %T\n\
Block size: %-10s Fundamental block size: %S\n\
Blocks: Total: %-10b Free: %-10f Available: %a\n\
Inodes: Total: %-10c Free: %d\n";
const SYSTEM_TERSE: &str = "%n %i %l %t %s %S %b %f %a %c %d\n";

/// 형식의 한 자리에 들어갈 값.
enum Value {
    Text(String),
    Number(i128),
    Octal(u64),
    Hex(u64),
    /// 유닉스 시간: 초와 나노초. 정밀도를 주면 소수 자리도 적는다.
    Time(i64, u32),
    Unknown,
}

/// `%` 뒤의 꾸밈: 깃발, 폭, 정밀도.
#[derive(Default)]
struct Shape {
    left: bool,
    zero: bool,
    alternate: bool,
    plus: bool,
    space: bool,
    width: usize,
    precision: Option<usize>,
}

fn render(value: Value, shape: &Shape) -> String {
    let (mut body, numeric) = match value {
        Value::Text(text) => (
            match shape.precision {
                Some(precision) => text.chars().take(precision).collect(),
                None => text,
            },
            false,
        ),
        Value::Number(number) => {
            let sign = if number < 0 {
                "-"
            } else if shape.plus {
                "+"
            } else if shape.space {
                " "
            } else {
                ""
            };
            let digits = number.unsigned_abs().to_string();
            let least = shape.precision.unwrap_or(1);
            (
                format!(
                    "{sign}{}{digits}",
                    "0".repeat(least.saturating_sub(digits.len()))
                ),
                true,
            )
        }
        Value::Octal(number) => {
            let digits = format!("{number:o}");
            let least = shape.precision.unwrap_or(1);
            let mut text = format!("{}{digits}", "0".repeat(least.saturating_sub(digits.len())));
            if shape.alternate && !text.starts_with('0') {
                text.insert(0, '0');
            }
            (text, true)
        }
        Value::Hex(number) => {
            let digits = format!("{number:x}");
            let least = shape.precision.unwrap_or(1);
            let text = format!("{}{digits}", "0".repeat(least.saturating_sub(digits.len())));
            (
                if shape.alternate && number != 0 {
                    format!("0x{text}")
                } else {
                    text
                },
                true,
            )
        }
        Value::Time(seconds, nanos) => (
            match shape.precision {
                Some(precision) if precision > 0 => {
                    let fraction = format!("{nanos:09}");
                    let shown: String = fraction
                        .chars()
                        .chain(std::iter::repeat('0'))
                        .take(precision)
                        .collect();
                    format!("{seconds}.{shown}")
                }
                _ => seconds.to_string(),
            },
            true,
        ),
        // GNU는 모르는 글자를 폭도 보지 않고 `?` 하나로 적는다.
        Value::Unknown => return "?".to_string(),
    };
    let length = body.chars().count();
    if length < shape.width {
        let pad = shape.width - length;
        if shape.left {
            body.push_str(&" ".repeat(pad));
        } else if shape.zero && numeric {
            let at = usize::from(body.starts_with(['-', '+', ' ']));
            body.insert_str(at, &"0".repeat(pad));
        } else {
            body.insert_str(0, &" ".repeat(pad));
        }
    }
    body
}

/// 형식을 채운다. `value`가 글자마다 값을 준다. `escapes`면 `\n` 같은 것도 푼다 (`--printf`).
///
/// `%`와 `%%` 사이나 뒤에 폭 같은 것이 있으면 오류다. 그 앞까지 채운 것과 잘못 적은 것을 준다.
fn fill(
    format: &str,
    escapes: bool,
    value: &dyn Fn(char) -> Value,
) -> Result<Vec<u8>, (Vec<u8>, String)> {
    let bytes = format.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        at += 1;
        if byte == b'\\' && escapes {
            let Some(next) = bytes.get(at).copied() else {
                out.push(b'\\');
                break;
            };
            at += 1;
            match next {
                b'a' => out.push(7),
                b'b' => out.push(8),
                b'e' => out.push(27),
                b'f' => out.push(12),
                b'n' => out.push(b'\n'),
                b'r' => out.push(b'\r'),
                b't' => out.push(b'\t'),
                b'v' => out.push(11),
                b'\\' => out.push(b'\\'),
                b'"' => out.push(b'"'),
                b'0'..=b'7' => {
                    let mut number = u32::from(next - b'0');
                    let mut count = 1;
                    while count < 3 && bytes.get(at).is_some_and(|b| (b'0'..=b'7').contains(b)) {
                        number = number * 8 + u32::from(bytes[at] - b'0');
                        at += 1;
                        count += 1;
                    }
                    out.push(number as u8);
                }
                b'x' if bytes.get(at).is_some_and(u8::is_ascii_hexdigit) => {
                    let mut number = 0u32;
                    let mut count = 0;
                    while count < 2 && bytes.get(at).is_some_and(u8::is_ascii_hexdigit) {
                        number = number * 16 + char::from(bytes[at]).to_digit(16).unwrap_or(0);
                        at += 1;
                        count += 1;
                    }
                    out.push(number as u8);
                }
                other => {
                    out.push(b'\\');
                    out.push(other);
                }
            }
            continue;
        }
        if byte != b'%' {
            out.push(byte);
            continue;
        }
        let start = at;
        let mut shape = Shape::default();
        while let Some(flag) = bytes.get(at) {
            match flag {
                b'-' => shape.left = true,
                b'0' => shape.zero = true,
                b'#' => shape.alternate = true,
                b'+' => shape.plus = true,
                b' ' => shape.space = true,
                b'\'' => {}
                _ => break,
            }
            at += 1;
        }
        while let Some(digit) = bytes.get(at).filter(|b| b.is_ascii_digit()) {
            shape.width = shape.width * 10 + usize::from(digit - b'0');
            at += 1;
        }
        if bytes.get(at) == Some(&b'.') {
            at += 1;
            let mut precision = 0;
            while let Some(digit) = bytes.get(at).filter(|b| b.is_ascii_digit()) {
                precision = precision * 10 + usize::from(digit - b'0');
                at += 1;
            }
            shape.precision = Some(precision);
        }
        match bytes.get(at) {
            None | Some(b'%') if at > start => {
                let end = (at + 1).min(bytes.len());
                return Err((out, format[start - 1..end].to_string()));
            }
            None | Some(b'%') => {
                out.push(b'%');
                at += 1;
            }
            Some(&byte) => {
                // GNU는 바이트 하나를 글자로 본다. 여러 바이트 글자의 나머지는 그대로 적힌다.
                let letter = char::from(byte);
                at += 1;
                out.extend(render(value(letter), &shape).into_bytes());
            }
        }
    }
    Ok(out)
}

/// 이름을 따옴표로 감싼다 (`%N`).
fn quoted(name: &str) -> String {
    if name.contains('\'') && !name.contains(['"', '\\', '$', '`']) {
        format!("\"{name}\"")
    } else {
        format!("'{}'", name.replace('\'', "'\\''"))
    }
}

fn time_text(clock: &dyn Clock, time: SystemTime) -> String {
    let (seconds, nanos) = unix::epoch(time);
    let moment = DateTime::new(seconds, clock.zone_at(seconds));
    format!(
        "{}.{nanos:09} {}",
        moment.format("%Y-%m-%d %H:%M:%S"),
        moment.format("%z")
    )
}

/// 파일 하나에 대해 형식의 글자가 뜻하는 값.
struct FileFacts<'a> {
    clock: &'a dyn Clock,
    name: &'a str,
    path: &'a str,
    inode: u64,
    links: u64,
    /// 파일이 있는 파일 시스템의 번호.
    home: u64,
    /// 장치 파일의 번호 (큰 번호, 작은 번호).
    device: (u64, u64),
    /// 상태가 바뀐 시각.
    changed: SystemTime,
    metadata: &'a Metadata,
    mode: u32,
    user: &'a str,
    group: &'a str,
    /// 소유자와 그룹의 번호.
    owner: u32,
    group_id: u32,
    target: Option<String>,
}

impl FileFacts<'_> {
    fn value(&self, letter: char) -> Value {
        let metadata = self.metadata;
        let seconds = |time: SystemTime| {
            let (seconds, nanos) = unix::epoch(time);
            Value::Time(seconds, nanos)
        };
        match letter {
            'a' => Value::Octal(u64::from(self.mode & 0o7777)),
            'A' => Value::Text(unix::mode_text_marked(self.mode)),
            'b' => Value::Number(i128::from(metadata.blocks())),
            'B' => Value::Number(i128::from(BLOCK)),
            'd' => Value::Number(i128::from(self.home)),
            'D' => Value::Hex(self.home),
            'f' => Value::Hex(u64::from(self.mode)),
            'F' => Value::Text(
                match metadata.kind {
                    Kind::Directory => "directory",
                    Kind::Link => "symbolic link",
                    Kind::Character => "character special file",
                    Kind::Pipe => "fifo",
                    Kind::Socket => "socket",
                    Kind::File if metadata.size == 0 => "regular empty file",
                    Kind::File => "regular file",
                }
                .to_string(),
            ),
            'u' => Value::Number(i128::from(self.owner)),
            'g' => Value::Number(i128::from(self.group_id)),
            'U' => Value::Text(self.user.to_string()),
            'G' => Value::Text(self.group.to_string()),
            'h' => Value::Number(i128::from(self.links)),
            'i' => Value::Number(i128::from(self.inode)),
            // 드라이브 아래로 보이는 경로(`/c/…`)면 그 드라이브, 가상 루트 안이면 `/`다.
            'm' => {
                let bytes = self.path.as_bytes();
                let drive = bytes.len() >= 2
                    && bytes[0] == b'/'
                    && bytes[1].is_ascii_alphabetic()
                    && matches!(bytes.get(2), None | Some(b'/'));
                Value::Text(if drive { &self.path[..2] } else { "/" }.to_string())
            }
            'n' => Value::Text(self.name.to_string()),
            '\u{1}' => Value::Text(match &self.target {
                Some(target) => format!("{} -> {target}", self.name),
                None => self.name.to_string(),
            }),
            'N' => Value::Text(match &self.target {
                Some(target) => format!("{} -> {}", quoted(self.name), quoted(target)),
                None => quoted(self.name),
            }),
            // `/proc`만 한 번에 1KiB씩 읽으라고 한다.
            'o' if self.home == filesystem::PROCESSES => Value::Number(1024),
            'o' => Value::Number(4096),
            // 기본 출력의 링크 수. 장치면 그 번호가 뒤따른다.
            '\u{2}' if metadata.kind == Kind::Character => Value::Text(format!(
                "{:<5} Device type: {:x},{:x}",
                self.links, self.device.0, self.device.1
            )),
            '\u{2}' => Value::Number(i128::from(self.links)),
            's' => Value::Number(i128::from(metadata.size)),
            't' => Value::Hex(self.device.0),
            'T' => Value::Hex(self.device.1),
            'w' if metadata.created == SystemTime::UNIX_EPOCH => Value::Text("-".to_string()),
            'w' => Value::Text(time_text(self.clock, metadata.created)),
            'W' => seconds(metadata.created),
            'x' => Value::Text(time_text(self.clock, metadata.accessed)),
            'X' => seconds(metadata.accessed),
            'y' => Value::Text(time_text(self.clock, metadata.modified)),
            'Y' => seconds(metadata.modified),
            'z' => Value::Text(time_text(self.clock, self.changed)),
            'Z' => seconds(self.changed),
            _ => Value::Unknown,
        }
    }
}

/// 파일 시스템의 종류를 나타내는 수에 GNU의 `stat`이 붙이는 이름.
fn system_name(magic: u64) -> String {
    match magic {
        0xEF53 => "ext2/ext3",
        0x9fa0 => "proc",
        0x6265_6572 => "sysfs",
        0x1cd1 => "devpts",
        0x0102_1994 => "tmpfs",
        _ => return format!("UNKNOWN (0x{magic:x})"),
    }
    .to_string()
}

/// 파일 시스템에 대해 형식의 글자가 뜻하는 값.
fn system_value(name: &str, magic: u64, room: &Room, letter: char) -> Value {
    match letter {
        'a' => Value::Number(i128::from(room.available)),
        'b' => Value::Number(i128::from(room.blocks)),
        'c' => Value::Number(i128::from(room.files)),
        'd' => Value::Number(i128::from(room.free_files)),
        'f' => Value::Number(i128::from(room.free)),
        'i' => Value::Hex(0),
        'l' => Value::Number(255),
        'n' => Value::Text(name.to_string()),
        's' | 'S' => Value::Number(i128::from(mounts::BLOCK)),
        't' => Value::Hex(magic),
        'T' => Value::Text(system_name(magic)),
        _ => Value::Unknown,
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    // 이 파일 시스템에는 따로 담아 둔 정보가 없어서 어느 값이든 언제나 새로 읽는다. 값이 맞는지만 본다.
    for (_, value) in parsed.options.iter().filter(|(name, _)| *name == "cached") {
        let word = value.as_deref().unwrap_or("");
        let words = [("default", 0), ("never", 1), ("always", 2)];
        if let Err(problem) = super::text::choose(word, &words) {
            return Ok(context.usage_error(format_args!(
                "{problem} argument '{word}' for '--cached'\nValid arguments are:\n  - 'default'\n  - 'never'\n  - 'always'"
            )));
        }
    }
    if parsed.operands.is_empty() {
        return Ok(context.usage_error(format_args!("missing operand")));
    }
    let follow = parsed.has("dereference");
    let system = parsed.has("file-system");
    // 뒤에 적은 것이 이긴다. `-c`는 줄바꿈을 붙이고 `--printf`는 `\` 표기를 푼다.
    let custom = parsed
        .options
        .iter()
        .rev()
        .find(|(name, _)| matches!(*name, "format" | "printf"))
        .map(|(name, value)| (*name == "printf", value.clone().unwrap_or_default()));
    let (format, escapes) = match custom.clone() {
        Some((true, format)) => (format, true),
        Some((false, format)) => (format, false),
        None => (
            match (system, parsed.has("terse")) {
                (false, false) => FILE_FORMAT,
                (false, true) => FILE_TERSE,
                (true, false) => SYSTEM_FORMAT,
                (true, true) => SYSTEM_TERSE,
            }
            .to_string(),
            false,
        ),
    };
    // `-c`는 파일마다 줄을 바꾼다. 형식의 끝에 있는 `%`가 그 줄바꿈을 먹지 않게 따로 적는다.
    let end = if matches!(custom, Some((false, _))) {
        "\n"
    } else {
        ""
    };
    let extensions = unix::extensions(context);
    let mut status = ExitStatus::SUCCESS;
    for name in &parsed.operands {
        context.check()?;
        // `-`는 표준 입력이다. `-f`는 파일이 있는 곳을 물어서 이름이 있어야 한다.
        if system && name == "-" {
            context.error(format_args!(
                "using '-' to denote standard input does not work in file system mode"
            ));
            status = FAILURE;
            continue;
        }
        let (at, follow) = match name.as_str() {
            "-" => ("/dev/stdin", true),
            _ => (name.as_str(), follow),
        };
        let path = context.resolve(at);
        if system {
            match unix::room(context, name) {
                Ok(room) => {
                    let magic = mounts::magic(&unix::whole(context, name));
                    let text = fill(&format, escapes, &|letter| {
                        system_value(name, magic, &room, letter)
                    });
                    if !print(context, end, text)? {
                        return Ok(FAILURE);
                    }
                }
                Err(error) => {
                    context.error(format_args!(
                        "cannot read file system information for '{name}': {}",
                        describe(&error)
                    ));
                    status = FAILURE;
                }
            }
            continue;
        }
        let metadata = match unix::look(context, at, follow) {
            Ok(metadata) => metadata,
            Err(error) => {
                context.error(format_args!("cannot statx '{name}': {}", describe(&error)));
                status = FAILURE;
                continue;
            }
        };
        let path = context.files.opened_name(&path, follow).into_owned();
        let seen = unix::seen(&path, &metadata, name, &extensions);
        let owner = seen.user;
        let user = unix::user_name(context, owner);
        let group = unix::group_name(context, seen.group);
        let facts = FileFacts {
            clock: context.clock,
            name,
            path: &path,
            inode: unix::inode_of(context, &path, &metadata),
            links: unix::links_of(context, &path, &metadata),
            home: unix::device_of(context, &path, &metadata),
            device: if metadata.kind == Kind::Character {
                let (major, minor) = unix::device_numbers(&path);
                (u64::from(major), u64::from(minor))
            } else {
                (0, 0)
            },
            changed: unix::changed_of(context, &path, &metadata),
            mode: seen.mode,
            owner,
            group_id: seen.group,
            group: &group,
            user: &user,
            target: if metadata.kind == Kind::Link {
                context.files.read_link(&path).ok()
            } else {
                None
            },
            metadata: &metadata,
        };
        let text = fill(&format, escapes, &|letter| facts.value(letter));
        if !print(context, end, text)? {
            return Ok(FAILURE);
        }
    }
    Ok(status)
}

/// 채운 형식을 적는다. 형식이 틀렸으면 거기까지 적고 알린 뒤 거짓을 준다.
fn print(
    context: &mut ToolContext<'_>,
    end: &str,
    text: Result<Vec<u8>, (Vec<u8>, String)>,
) -> io::Result<bool> {
    let (text, wrong) = match text {
        Ok(text) => (text, None),
        Err((text, wrong)) => (text, Some(wrong)),
    };
    context.stdout.write_all(&text)?;
    if let Some(wrong) = &wrong {
        context.error(format_args!("'{wrong}': invalid directive"));
    } else {
        context.stdout.write_all(end.as_bytes())?;
    }
    Ok(wrong.is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(format: &str, escapes: bool) -> String {
        let bytes = fill(format, escapes, &|letter| match letter {
            's' => Value::Number(6),
            'a' => Value::Octal(0o644),
            'A' => Value::Text("-rw-r--r--".to_string()),
            'D' => Value::Hex(0x802),
            'X' => Value::Time(1_700_000_000, 123_456_789),
            _ => Value::Unknown,
        });
        String::from_utf8(bytes.unwrap()).unwrap()
    }

    #[test]
    fn directives_take_flags_and_widths() {
        assert_eq!(
            filled("%10s|%-10s|%010s|%5a|%#a|%04a", false),
            "         6|6         |0000000006|  644|0644|0644"
        );
        assert_eq!(
            filled("%D %#D %10.4A| %.3X %X", false),
            "802 0x802       -rw-| 1700000000.123 1700000000"
        );
        assert_eq!(filled("100%% %q %", false), "100% ? %");
    }

    #[test]
    fn printf_understands_backslashes() {
        assert_eq!(filled("%s\\t\\101\\x41\\n\\q\\\\", true), "6\tAA\n\\q\\");
        assert_eq!(filled("%s\\n", false), "6\\n");
    }

    #[test]
    fn names_are_quoted_for_the_shell() {
        assert_eq!(quoted("a b"), "'a b'");
        assert_eq!(quoted("it's"), "\"it's\"");
        assert_eq!(quoted("it's \"x\""), "'it'\\''s \"x\"'");
    }
}
