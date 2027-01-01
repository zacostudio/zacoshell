//! `chmod`: 파일의 권한을 바꾼다.
//!
//! 권한 비트는 파일에 적어 둔다 (`zacosh_kernel::domain::permission`, NTFS의 확장 속성).
//! 주인의 쓰기 권한은 Windows의 읽기 전용 속성과도 맞춰 둔다: Windows 프로그램도 그 파일을 고치지 못한다.

use std::io;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use super::{transfer, unix};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Parsed, Spec};
use crate::domain::path::join;
use crate::domain::port::Kind;

pub(crate) const TOOL: Tool = Tool {
    name: "chmod",
    run,
    help: "\
Usage: chmod [OPTION]... MODE[,MODE]... FILE...
  or:  chmod [OPTION]... OCTAL-MODE FILE...
  or:  chmod [OPTION]... --reference=RFILE FILE...
Change the mode of each FILE to MODE.
With --reference, change the mode of each FILE to that of RFILE.

  -c, --changes          like verbose but report only when a change is made
  -f, --silent, --quiet  suppress most error messages
  -v, --verbose          output a diagnostic for every file processed
      --no-preserve-root  do not treat '/' and system folders specially
      --preserve-root    fail to operate recursively on '/', a drive root or a
                           folder of the system such as /c/Windows (default)
      --reference=RFILE  use RFILE's mode instead of MODE values
  -R, --recursive        change files and directories recursively
      --help     display this help and exit
      --version  output version information and exit

Each MODE is of the form '[ugoa]*([-+=]([rwxXst]*|[ugo]))+|[-+=][0-7]+'.
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("c", "changes"),
    Spec::new("f", "silent"),
    Spec::long("quiet"),
    Spec::new("v", "verbose"),
    Spec::long("no-preserve-root"),
    Spec::long("preserve-root"),
    Spec::long("reference").value(),
    Spec::new("R", "recursive"),
];

/// 권한을 바꾸는 한 마디 (`u+x`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Change {
    /// 누구의 것인가: 주인 4, 그룹 2, 남 1의 합. 적지 않았으면 0(모두, `umask`를 따름)이다.
    who: u32,
    operation: u8,
    /// `rwx`의 비트 (4, 2, 1).
    bits: u32,
    /// `X`: 디렉터리이거나 이미 누군가 실행할 수 있을 때만 실행 권한.
    conditional: bool,
    /// `s`와 `t`.
    set_id: bool,
    sticky: bool,
    /// `g=u`처럼 다른 쪽의 것을 베낀다: 그쪽이 권한 값에서 차지하는 자리(6, 3, 0).
    copy: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Wanted {
    /// 8진수로 적은 권한.
    Exactly(u32),
    Changes(Vec<Change>),
}

pub(crate) fn wanted(text: &str) -> Option<Wanted> {
    if !text.is_empty() && text.bytes().all(|byte| (b'0'..=b'7').contains(&byte)) {
        let value = u32::from_str_radix(text, 8).ok()?;
        return (value <= 0o7777).then_some(Wanted::Exactly(value));
    }
    let mut changes = Vec::new();
    for clause in text.split(',') {
        let bytes = clause.as_bytes();
        let mut at = 0;
        let mut who = 0;
        while let Some(letter) = bytes.get(at) {
            who |= match letter {
                b'u' => 4,
                b'g' => 2,
                b'o' => 1,
                b'a' => 7,
                _ => break,
            };
            at += 1;
        }
        let mut any = false;
        while let Some(operation @ (b'+' | b'-' | b'=')) = bytes.get(at).copied() {
            at += 1;
            any = true;
            let mut change = Change {
                who,
                operation,
                bits: 0,
                conditional: false,
                set_id: false,
                sticky: false,
                copy: None,
            };
            if let Some(from @ (b'u' | b'g' | b'o')) = bytes.get(at).copied() {
                change.copy = Some(match from {
                    b'u' => 6,
                    b'g' => 3,
                    _ => 0,
                });
                at += 1;
            } else {
                while let Some(letter) = bytes.get(at) {
                    match letter {
                        b'r' => change.bits |= 4,
                        b'w' => change.bits |= 2,
                        b'x' => change.bits |= 1,
                        b'X' => change.conditional = true,
                        b's' => change.set_id = true,
                        b't' => change.sticky = true,
                        _ => break,
                    }
                    at += 1;
                }
            }
            changes.push(change);
        }
        if !any || at != bytes.len() {
            return None;
        }
    }
    Some(Wanted::Changes(changes))
}

/// 바꾼 뒤의 권한.
pub(crate) fn apply(wanted: &Wanted, old: u32, directory: bool, umask: u32) -> u32 {
    let changes = match wanted {
        Wanted::Exactly(value) => {
            // 디렉터리의 setuid, setgid는 숫자로 지우지 못한다 (GNU와 같다).
            return if directory {
                value | old & 0o6000
            } else {
                *value
            };
        }
        Wanted::Changes(changes) => changes,
    };
    let mut mode = old;
    for change in changes {
        let everyone = change.who == 0;
        let who = if everyone { 7 } else { change.who };
        let mut bits = match change.copy {
            Some(shift) => mode >> shift & 7,
            None => change.bits,
        };
        if change.conditional && (directory || mode & 0o111 != 0) {
            bits |= 1;
        }
        let mut value = 0;
        let mut mask = 0;
        for (flag, shift) in [(4, 6), (2, 3), (1, 0)] {
            if who & flag != 0 {
                value |= bits << shift;
                mask |= 7 << shift;
            }
        }
        if change.set_id {
            if who & 4 != 0 {
                value |= 0o4000;
            }
            if who & 2 != 0 {
                value |= 0o2000;
            }
        }
        if change.sticky && (everyone || who == 7) {
            value |= 0o1000;
        }
        if everyone {
            value &= !umask;
        }
        match change.operation {
            b'+' => mode |= value,
            b'-' => mode &= !value,
            _ => {
                // 적은 쪽의 것만 갈아 끼운다. 디렉터리의 setuid, setgid는 남는다.
                let special = if directory {
                    0
                } else {
                    0o6000 & (mask * 0o1000)
                };
                let clear = if everyone {
                    mask & !umask | mask & value
                } else {
                    mask
                };
                mode = mode & !(clear | special) | value;
            }
        }
    }
    mode
}

/// `0644 (rw-r--r--)`.
fn shown(mode: u32) -> String {
    let mut letters: Vec<char> = unix::mode_text(mode)[1..].chars().collect();
    for (bit, at, set, bare) in [
        (0o4000, 2, 's', 'S'),
        (0o2000, 5, 's', 'S'),
        (0o1000, 8, 't', 'T'),
    ] {
        if mode & bit != 0 {
            letters[at] = if letters[at] == 'x' { set } else { bare };
        }
    }
    format!(
        "{:04o} ({})",
        mode & 0o7777,
        letters.iter().collect::<String>()
    )
}

struct Job<'a> {
    wanted: &'a Wanted,
    extensions: Vec<String>,
    mask: u32,
    verbose: bool,
    changes: bool,
    quiet: bool,
    recursive: bool,
}

impl Job<'_> {
    /// 파일 하나(와 `-R`이면 그 아래)를 바꾼다. 모두 잘 되었으면 참이다.
    fn change(&self, context: &mut ToolContext<'_>, name: &str, top: bool) -> io::Result<bool> {
        context.check()?;
        let path = context.resolve(name);
        // 명령줄에 적은 링크는 따라가고, 훑다가 만난 링크는 건드리지 않는다.
        let found = if top {
            context.files.metadata(&path)
        } else {
            context.files.link_metadata(&path)
        };
        let metadata = match found {
            Ok(metadata) => metadata,
            Err(error) => {
                if !self.quiet {
                    context.error(format_args!("cannot access '{name}': {}", describe(&error)));
                }
                if self.verbose {
                    let none = shown(0);
                    writeln!(
                        context.stdout,
                        "failed to change mode of '{name}' from {none} to {none}"
                    )?;
                }
                return Ok(false);
            }
        };
        if metadata.kind == Kind::Link {
            return Ok(true);
        }
        let path = context.files.opened_name(&path, top).into_owned();
        // 권한은 주인과 root만 바꾼다. 바뀌는 것이 없어도 Linux는 거절한다.
        let world = zacosh_kernel::domain::permission::world();
        // 장치의 권한은 적어 둘 곳이 없다.
        if metadata.kind == Kind::Character || world.owned(&unix::identity(context), &path).is_err()
        {
            if !self.quiet {
                context.error(format_args!(
                    "changing permissions of '{name}': Operation not permitted"
                ));
            }
            return Ok(false);
        }
        let directory = metadata.kind == Kind::Directory;
        let old = unix::seen(&path, &metadata, name, &self.extensions).mode & 0o7777;
        let new = apply(self.wanted, old, directory, self.mask);
        let mut fine = true;
        // 적을 수 없는 파일 시스템(FAT 등)이면 전처럼 읽기 전용 속성만 남는다.
        if let Err(error) = world.set_mode(&unix::identity(context), &path, new)
            && error.raw_os_error() == Some(zacosh_kernel::domain::permission::NOT_PERMITTED)
        {
            if !self.quiet {
                context.error(format_args!(
                    "changing permissions of '{name}': {}",
                    describe(&error)
                ));
            }
            return Ok(false);
        }
        // 남길 수 있는 것: 주인의 쓰기 권한. 디렉터리의 읽기 전용 속성은 뜻이 달라 건드리지 않는다.
        if !directory
            && (new & 0o200 == 0) != metadata.readonly
            && let Err(error) = context.files.set_readonly(&path, new & 0o200 == 0)
        {
            if !self.quiet {
                context.error(format_args!(
                    "changing permissions of '{name}': {}",
                    describe(&error)
                ));
            }
            fine = false;
        }
        if fine && new != old && (self.verbose || self.changes) {
            writeln!(
                context.stdout,
                "mode of '{name}' changed from {} to {}",
                shown(old),
                shown(new)
            )?;
        } else if fine && self.verbose {
            writeln!(
                context.stdout,
                "mode of '{name}' retained as {}",
                shown(old)
            )?;
        }
        if self.recursive && directory {
            match context.files.read_directory(&path) {
                Ok(mut entries) => {
                    entries.sort_by(|left, right| left.name.cmp(&right.name));
                    for entry in entries {
                        fine &= self.change(context, &join(name, &entry.name), false)?;
                    }
                }
                Err(error) => {
                    if !self.quiet {
                        context.error(format_args!(
                            "cannot read directory '{name}': {}",
                            describe(&error)
                        ));
                    }
                    fine = false;
                }
            }
        }
        Ok(fine)
    }
}

/// 지킬 폴더를 통째로 바꾸지 못하게 하는가. GNU와 달리 처음부터 그렇다. 뒤에 적은 옵션이 이긴다.
pub(crate) fn preserves(parsed: &Parsed) -> bool {
    parsed
        .options
        .iter()
        .rev()
        .find_map(|(key, _)| match *key {
            "preserve-root" => Some(true),
            "no-preserve-root" => Some(false),
            _ => None,
        })
        .unwrap_or(true)
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    // `-x`, `-rw`처럼 `-`로 시작하는 권한은 옵션이 아니다. 먼저 골라낸다.
    let mut arguments = arguments.to_vec();
    let mut early = None;
    for (index, argument) in arguments.iter().enumerate() {
        if argument == "--" {
            break;
        }
        let letters = argument.strip_prefix('-').unwrap_or("");
        if !letters.is_empty()
            && !letters.starts_with('-')
            && letters.starts_with(['r', 'w', 'x', 'X', 's', 't', 'u', 'g', 'o'])
            && wanted(argument).is_some()
        {
            early = Some(index);
            break;
        }
    }
    let early = early.map(|index| arguments.remove(index));
    let parsed = match context.parse(SPECS, &arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let reference = parsed.value("reference");
    let mut operands = parsed.operands.iter();
    let mode_text = match (&early, reference) {
        (Some(text), _) => Some(text.clone()),
        (None, Some(_)) => None,
        (None, None) => operands.next().cloned(),
    };
    let files: Vec<&String> = operands.collect();
    if files.is_empty() {
        return Ok(match (&mode_text, parsed.operands.last()) {
            (None, _) | (_, None) if early.is_none() && reference.is_none() => {
                context.usage_error(format_args!("missing operand"))
            }
            _ => {
                let last = mode_text
                    .or_else(|| reference.map(str::to_string))
                    .unwrap_or_default();
                context.usage_error(format_args!("missing operand after '{last}'"))
            }
        });
    }
    let extensions = unix::extensions(context);
    let wanted = match (&mode_text, reference) {
        (Some(text), _) => match wanted(text) {
            Some(wanted) => wanted,
            None => return Ok(context.usage_error(format_args!("invalid mode: '{text}'"))),
        },
        (None, Some(reference)) => match context.files.metadata(&context.resolve(reference)) {
            Ok(metadata) => Wanted::Exactly(
                unix::seen(
                    &context.files.opened_name(&context.resolve(reference), true),
                    &metadata,
                    reference,
                    &extensions,
                )
                .mode
                    & 0o7777,
            ),
            Err(error) => {
                context.error(format_args!(
                    "failed to get attributes of '{reference}': {}",
                    describe(&error)
                ));
                return Ok(FAILURE);
            }
        },
        (None, None) => return Ok(context.usage_error(format_args!("missing operand"))),
    };
    let job = Job {
        wanted: &wanted,
        extensions,
        mask: unix::mask(context),
        verbose: parsed.has("verbose"),
        changes: parsed.has("changes"),
        quiet: parsed.has("silent") || parsed.has("quiet"),
        recursive: parsed.has("recursive"),
    };
    let preserve = preserves(&parsed);
    let mut status = ExitStatus::SUCCESS;
    for name in files {
        if job.recursive && preserve && transfer::refuses_whole(context, name, true) {
            status = FAILURE;
            continue;
        }
        if !job.change(context, name, true)? {
            status = FAILURE;
        }
    }
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changed(text: &str, old: u32) -> u32 {
        apply(&wanted(text).unwrap(), old, false, 0o022)
    }

    #[test]
    fn symbolic_modes_change_the_named_bits() {
        assert_eq!(changed("u+x", 0o644), 0o744);
        assert_eq!(changed("u+x,g-w", 0o664), 0o744);
        assert_eq!(changed("-w", 0o644), 0o444);
        assert_eq!(changed("+w", 0o444), 0o644);
        assert_eq!(changed("+x", 0o644), 0o755);
        assert_eq!(changed("a=r,u+w", 0o777), 0o644);
        assert_eq!(changed("ug=rw,o=", 0o644), 0o660);
        assert_eq!(changed("g=u", 0o644), 0o664);
        assert_eq!(changed("o+X", 0o644), 0o644);
        assert_eq!(changed("o+X", 0o744), 0o745);
        assert_eq!(changed("u+s,+t", 0o755), 0o5755);
        // 누구인지 적지 않으면 umask가 가린 비트는 그대로 둔다.
        assert_eq!(changed("=rw", 0o777), 0o666);
        assert_eq!(changed("=rw", 0o755), 0o644);
        assert_eq!(changed("600", 0o644), 0o600);
        assert_eq!(apply(&wanted("a+X").unwrap(), 0o644, true, 0o022), 0o755);
    }

    #[test]
    fn bad_modes_are_refused() {
        for text in ["abc", "99", "u+", "", "u", "u+q", "77777", "u+x,"] {
            let found = wanted(text);
            assert!(
                found.is_none() || text == "u+",
                "{text} was read as {found:?}"
            );
        }
        assert_eq!(wanted("7777"), Some(Wanted::Exactly(0o7777)));
    }

    #[test]
    fn modes_are_shown_both_ways() {
        assert_eq!(shown(0o644), "0644 (rw-r--r--)");
        assert_eq!(shown(0o2755), "2755 (rwxr-sr-x)");
        assert_eq!(shown(0o1644), "1644 (rw-r--r-T)");
    }
}
