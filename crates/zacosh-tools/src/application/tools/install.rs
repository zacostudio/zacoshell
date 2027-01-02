//! `install`: 파일을 복사하면서 권한과 주인을 정한다 (`make install`).
//!
//! `cp`와 달리 있던 대상은 지우고 새로 만든다. 돌고 있는 프로그램이나 다른 이름(하드 링크)의 내용을 바꾸지 않고, 새 파일은 생긴
//! 때부터 정한 권한보다 넓지 않다.

use std::collections::HashSet;
use std::io::{self, Read, Write};

use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::permission::{self, Refusal};
use zacosh_kernel::domain::{ExitStatus, account};

use super::backup::Backup;
use super::ls::always_quoted;
use super::{chmod, chown, mkdir, transfer, unix};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Parsed, Spec};
use crate::domain::path::{dots, normalize};
use crate::domain::port::{Kind, Made, Metadata, STREAMS_LEFT};

pub(crate) const TOOL: Tool = Tool {
    name: "install",
    run,
    help: "\
Usage: install [OPTION]... [-T] SOURCE DEST
  or:  install [OPTION]... SOURCE... DIRECTORY
  or:  install [OPTION]... -t DIRECTORY SOURCE...
  or:  install [OPTION]... -d DIRECTORY...

This install program copies files (often just compiled) into destination
locations you choose.  If you want to download and install a ready-to-use
package on a GNU/Linux system, you should instead be using a package manager
like yum(1) or apt-get(1).

In the first three forms, copy SOURCE to DEST or multiple SOURCE(s) to
the existing DIRECTORY, while setting permission modes and owner/group.
In the 4th form, create all components of the given DIRECTORY(ies).

Mandatory arguments to long options are mandatory for short options too.
      --backup[=CONTROL]  make a backup of each existing destination file
  -b                  like --backup but does not accept an argument
  -c                  (ignored)
  -C, --compare       compare each pair of source and destination files, and
                        in some cases, do not modify the destination at all
  -d, --directory     treat all arguments as directory names; create all
                        components of the specified directories
  -D                  create all leading components of DEST except the last,
                        or all components of --target-directory,
                        then copy SOURCE to DEST
  -g, --group=GROUP   set group ownership, instead of process' current group
  -m, --mode=MODE     set permission mode (as in chmod), instead of rwxr-xr-x
  -o, --owner=OWNER   set ownership (super-user only)
  -p, --preserve-timestamps   apply access/modification times of SOURCE files
                        to corresponding destination files
  -s, --strip         strip symbol tables
      --strip-program=PROGRAM  program used to strip binaries
  -S, --suffix=SUFFIX  override the usual backup suffix
  -t, --target-directory=DIRECTORY  copy all SOURCE arguments into DIRECTORY
  -T, --no-target-directory  treat DEST as a normal file
  -v, --verbose       print the name of each directory as it is created
  -P, --preserve-context  preserve SELinux security context (-P deprecated)
  -Z                      set SELinux security context of destination
                            file and each created directory to default type
      --context[=CTX]     like -Z, or if CTX is specified then set the
                            SELinux or SMACK security context to CTX
      --help     display this help and exit
      --version  output version information and exit

The backup suffix is '~', unless set with --suffix or SIMPLE_BACKUP_SUFFIX.
The version control method may be selected via the --backup option or through
the VERSION_CONTROL environment variable.  Here are the values:

  none, off       never make backups (even if --backup is given)
  numbered, t     make numbered backups
  existing, nil   numbered if numbered backups exist, simple otherwise
  simple, never   always make simple backups
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::long("backup").optional(),
    Spec::short("b"),
    Spec::short("c"),
    Spec::new("C", "compare"),
    Spec::new("d", "directory"),
    Spec::short("D"),
    Spec::new("g", "group").value(),
    Spec::new("m", "mode").value(),
    Spec::new("o", "owner").value(),
    Spec::new("p", "preserve-timestamps"),
    Spec::new("s", "strip"),
    Spec::long("strip-program").value(),
    Spec::new("S", "suffix").value(),
    Spec::new("t", "target-directory").value(),
    Spec::new("T", "no-target-directory"),
    Spec::new("v", "verbose"),
    Spec::short("P"),
    Spec::long("preserve-context"),
    Spec::short("Z"),
    Spec::long("context").optional(),
];

/// `-m`이 없을 때의 권한.
const DEFAULT_MODE: u32 = 0o755;

struct Options {
    mode: u32,
    /// `-m`에 적은 것. 디렉터리에는 적은 비트만 바꾼다.
    wanted: Option<chmod::Wanted>,
    owner: Option<u32>,
    group: Option<u32>,
    backup: Option<Backup>,
    compare: bool,
    preserve: bool,
    /// 기호를 떼어 낼 프로그램 (`-s`).
    strip: Option<String>,
    verbose: bool,
}

impl Options {
    /// 주인이나 그룹을 정했는가.
    fn gives(&self) -> bool {
        self.owner.is_some() || self.group.is_some()
    }
}

/// 주인과 그룹을 정한 대로 바꾼다. 다 그대로면 아무것도 하지 않는다.
fn give(context: &ToolContext<'_>, options: &Options, path: &str) -> io::Result<()> {
    if !options.gives() {
        return Ok(());
    }
    let world = permission::world();
    let who = unix::identity(context);
    let facts = world.facts(path).ok_or(io::ErrorKind::NotFound)?;
    let old = (facts.user, facts.group);
    let new = (
        options.owner.unwrap_or(old.0),
        options.group.unwrap_or(old.1),
    );
    if !chown::may_give(&who, old, new) {
        return Err(Refusal::NotPermitted.into());
    }
    if old == new && facts.exact {
        return Ok(());
    }
    world.set_owner(&who, path, options.owner, options.group, true)
}

/// 두 파일의 내용이 같은가. 읽지 못하면 다르다고 한다.
fn same_content(context: &ToolContext<'_>, first: &str, second: &str) -> bool {
    let compare = || -> io::Result<bool> {
        let mut first = io::BufReader::with_capacity(64 * 1024, context.files.open(first)?);
        let mut second = context.files.open(second)?;
        let (mut left, mut right) = (vec![0u8; 64 * 1024], vec![0u8; 64 * 1024]);
        loop {
            context.check()?;
            let count = second.read(&mut right)?;
            if count == 0 {
                return Ok(first.read(&mut left[..1])? == 0);
            }
            if first.read_exact(&mut left[..count]).is_err() || left[..count] != right[..count] {
                return Ok(false);
            }
        }
    };
    compare().unwrap_or(false)
}

/// `-C`: 이미 그대로 있어서 대상을 건드릴 것이 없는가.
fn is_current(context: &ToolContext<'_>, options: &Options, source: &str, target: &str) -> bool {
    let (Ok(from), Ok(to)) = (
        transfer::look(context, source),
        transfer::look(context, target),
    ) else {
        return false;
    };
    if from.kind != Kind::File || to.kind != Kind::File || from.size != to.size {
        return false;
    }
    let extensions = unix::extensions(context);
    let special = |mode: u32| mode & 0o7000 != 0;
    let seen = unix::seen(target, &to, target, &extensions);
    let who = unix::identity(context);
    !special(options.mode)
        && !special(unix::seen(source, &from, source, &extensions).mode)
        && seen.mode & 0o7777 == options.mode
        && seen.user == options.owner.unwrap_or(who.user)
        && seen.group == options.group.unwrap_or(who.group)
        && same_content(context, source, target)
}

/// 대상을 치우고 새로 만들어도 원본이 남는가.
fn is_same(
    context: &ToolContext<'_>,
    options: &Options,
    source: &str,
    target: &str,
    existing: &Metadata,
) -> bool {
    // 링크는 링크만 지워진다. 원본이 바로 그 링크면 원본이 사라진다.
    if existing.is_link() {
        return transfer::same_name(context, source, target);
    }
    if !context.files.same_file(source, target, [true, true]) {
        return false;
    }
    // 원본이 대상으로 가는 링크면 대상을 치우고 나서 읽을 것이 없다. 하드 링크의 다른 이름은 괜찮다.
    context
        .files
        .link_metadata(source)
        .is_ok_and(|found| found.is_link())
        || transfer::same_name(context, source, target)
        // 그 다른 이름이 바로 대상을 남겨 둘 이름이면 덮인다.
        || options.backup.is_some() && context.files.links(target, false).is_ok_and(|n| n <= 1)
}

/// 대상이 놓일 자리에 이미 있는 것을 치운다. 남겨 두었으면 그 이름을 준다. 실패하면 알리고 `Err`다.
fn clear(
    context: &mut ToolContext<'_>,
    options: &Options,
    [from, to]: [&str; 2],
    existing: &Metadata,
) -> io::Result<Result<Option<String>, ()>> {
    let target = context.resolve(to);
    // 시스템 폴더의 것은 지우거나 바꾸지 않는다. 새로 놓는 것은 괜찮다.
    if context.files.in_system_folder(&target) {
        transfer::report_guarded(
            context,
            format_args!("cannot replace {}", always_quoted(to)),
            to,
        );
        return Ok(Err(()));
    }
    // GNU는 대상을 지운 다음에야 안다. 읽지 못할 것 때문에 있던 것을 잃지 않는다.
    if unreadable(context, from) {
        let why = match context.files.open(&context.resolve(from)) {
            Err(error) => describe(&error),
            Ok(_) => "Permission denied".to_string(),
        };
        context.error(format_args!(
            "cannot open {} for reading: {why}",
            always_quoted(from)
        ));
        return Ok(Err(()));
    }
    if let Some(backup) = options.backup.as_ref().filter(|_| dots(from).is_none()) {
        let simple = context.resolve(&backup.simple(to));
        if !backup.is_numbered()
            && context
                .files
                .same_file(&context.resolve(from), &simple, [true, true])
        {
            context.error(format_args!(
                "backing up {} might destroy source;  {} not copied",
                always_quoted(to),
                always_quoted(from)
            ));
            return Ok(Err(()));
        }
        return Ok(match backup.keep(context, to) {
            Ok(kept) => Ok(Some(kept)),
            // 그사이에 다른 프로그램이 치웠다. 남겨 둘 것이 없다.
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => return Err(error),
            Err(error) => {
                context.error(format_args!(
                    "cannot backup {}: {}",
                    always_quoted(to),
                    describe(&error)
                ));
                Err(())
            }
        });
    }
    let removed = if existing.is_link() && existing.directory_link {
        context.files.remove_directory(&target)
    } else {
        context.files.remove_file(&target)
    };
    match removed {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            context.error(format_args!(
                "cannot remove {}: {}",
                always_quoted(to),
                describe(&error)
            ));
            Ok(Err(()))
        }
        _ => {
            if options.verbose {
                writeln!(context.stdout, "removed {}", always_quoted(to))?;
            }
            Ok(Ok(None))
        }
    }
}

/// 원본의 내용을 권한이 `mode`인 새 파일로 옮긴다. 실패하면 오류 문구다. 만든 파일의 번호를 `made`에 적는다.
fn copy(
    context: &mut ToolContext<'_>,
    options: &Options,
    [from, to]: [&str; 2],
    mode: u32,
    made: &Made,
) -> Result<(), String> {
    let (source, target) = (context.resolve(from), context.resolve(to));
    let (files, clock) = (context.files, context.clock);
    // 표준 입력은 이름으로 열지 못한다. `-`는 그런 이름의 파일이다.
    let result = if from != "-" && context.is_standard_input(from) {
        files
            .create_exact(&target, mode, made)
            .and_then(|mut file| {
                io::copy(context.stdin, &mut file)?;
                file.flush()
            })
    } else {
        let now = || clock.now();
        let now: Option<&dyn Fn() -> std::time::SystemTime> =
            if options.preserve { None } else { Some(&now) };
        files.copy_new(&source, &target, mode, now, made).map(drop)
    };
    let Err(error) = result else {
        return Ok(());
    };
    Err(if error.raw_os_error() == Some(STREAMS_LEFT) {
        format!(
            "cannot copy all other data streams of {} to {}; the content itself is copied",
            always_quoted(from),
            always_quoted(to)
        )
    } else if error.kind() == io::ErrorKind::StorageFull {
        format!("error writing {}: {}", always_quoted(to), describe(&error))
    } else if files.link_metadata(&target).is_err() && unreadable(context, from) {
        format!(
            "cannot open {} for reading: {}",
            always_quoted(from),
            describe(&error)
        )
    } else {
        format!(
            "cannot create regular file {}: {}",
            always_quoted(to),
            describe(&error)
        )
    })
}

/// 원본을 읽을 수 없는가. 여는 것만으로 상대를 기다리게 되는 파이프는 열어 보지 않는다.
fn unreadable(context: &ToolContext<'_>, from: &str) -> bool {
    let path = context.resolve(from);
    context
        .files
        .metadata(&path)
        .is_ok_and(|found| found.kind == Kind::File)
        && context.files.open(&path).is_err()
}

/// 기호를 떼어 낸다. 되지 않으면 알리고 거짓이다.
fn strip(context: &mut ToolContext<'_>, program: &str, to: &str) -> io::Result<bool> {
    let name = if to.starts_with('-') {
        format!("./{to}")
    } else {
        to.to_string()
    };
    // 프로그램은 쉘을 거쳐 띄운다. `make`처럼 쉘이 아닌 것이 `install`을 불렀어도 Linux 프로그램이 경로를 그대로 받는다.
    let quote = |text: &str| format!("'{}'", text.replace('\'', "'\\''"));
    let (command, name) = (quote(program), quote(&name));
    context.stdout.flush()?;
    let status = context
        .run_shell(
            &format!(
                "if command -v {command} >/dev/null 2>&1; then command {command} {name}; \
                 else (exit 127); fi"
            ),
            None,
            false,
        )?
        .map(|(status, _)| status)
        .filter(|status| *status != ExitStatus::new(127));
    if status.is_none() {
        context.error(format_args!(
            "cannot run {}: No such file or directory",
            always_quoted(program)
        ));
    }
    if status != Some(ExitStatus::SUCCESS) {
        context.error(format_args!("strip process terminated abnormally"));
        return Ok(false);
    }
    Ok(true)
}

/// 파일 하나를 놓는다. `made`에는 이번에 만든 것들을 적는다.
fn install(
    context: &mut ToolContext<'_>,
    options: &Options,
    from: &str,
    to: &str,
    made: &mut HashSet<String>,
) -> io::Result<bool> {
    context.check()?;
    let (source, target) = (context.resolve(from), context.resolve(to));
    if options.compare && is_current(context, options, &source, &target) {
        return Ok(true);
    }
    let found = if transfer::names_directory(from) {
        transfer::look(context, &source)
    } else {
        context.files.metadata(&source)
    };
    let metadata = match found {
        Ok(metadata) if metadata.is_directory() => {
            context.error(format_args!("omitting directory {}", always_quoted(from)));
            return Ok(false);
        }
        Ok(metadata) => metadata,
        Err(error) => {
            context.error(format_args!(
                "cannot stat {}: {}",
                always_quoted(from),
                describe(&error)
            ));
            return Ok(false);
        }
    };
    let existing = match transfer::look(context, &target) {
        Ok(existing) => Some(existing),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => {
            context.error(format_args!(
                "cannot stat {}: {}",
                always_quoted(to),
                describe(&error)
            ));
            return Ok(false);
        }
    };
    let mut kept = None;
    if let Some(existing) = &existing {
        let problem = if is_same(context, options, &source, &target, existing) {
            Some(format!(
                "{} and {} are the same file",
                always_quoted(from),
                always_quoted(to)
            ))
        } else if existing.is_directory() {
            Some(format!(
                "cannot overwrite directory {} with non-directory",
                always_quoted(to)
            ))
        } else if options
            .backup
            .as_ref()
            .is_none_or(|backup| !backup.is_numbered())
            && made.contains(&normalize(&target).to_lowercase())
        {
            Some(format!(
                "will not overwrite just-created {} with {}",
                always_quoted(to),
                always_quoted(from)
            ))
        } else {
            None
        };
        if let Some(problem) = problem {
            context.error(format_args!("{problem}"));
            return Ok(false);
        }
        kept = match clear(context, options, [from, to], existing)? {
            Ok(kept) => kept,
            Err(()) => return Ok(false),
        };
    } else if transfer::names_directory(to) {
        context.error(format_args!(
            "cannot create regular file {}: Not a directory",
            always_quoted(to)
        ));
        return Ok(false);
    }
    if options.verbose {
        write!(
            context.stdout,
            "{} -> {}",
            always_quoted(from),
            always_quoted(to)
        )?;
        if let Some(kept) = &kept {
            write!(context.stdout, " (backup: {})", always_quoted(kept))?;
        }
        writeln!(context.stdout)?;
    }
    // 남에게 줄 것이거나 아직 손댈 것이면 다 될 때까지 만든 사람만 읽는다.
    let first = if options.gives() || options.strip.is_some() {
        0o600
    } else {
        options.mode
    };
    let number = Made::default();
    if let Err(problem) = copy(context, options, [from, to], first, &number) {
        context.error(format_args!("{problem}"));
        if let Some(kept) = &kept {
            restore(context, options, [kept, to], number.get())?;
        }
        return Ok(false);
    }
    made.insert(normalize(&target).to_lowercase());
    if let Some(program) = &options.strip {
        // 원본의 읽기 전용 속성이 따라왔으면 고쳐 쓰지 못한다.
        if metadata.readonly {
            let _ = context.files.set_readonly(&target, false);
        }
        if !strip(context, program, to)? {
            if let Err(error) = context.files.remove_file(&target) {
                context.error(format_args!(
                    "cannot unlink {}: {}",
                    always_quoted(to),
                    describe(&error)
                ));
            }
            return Ok(false);
        }
    }
    if options.preserve
        && let Err(error) =
            context
                .files
                .set_times(&target, Some(metadata.accessed), Some(metadata.modified))
    {
        context.error(format_args!(
            "cannot set timestamps for {}: {}",
            always_quoted(to),
            describe(&error)
        ));
        return Ok(false);
    }
    // 주인을 바꾸면 setuid와 setgid가 지워지므로 권한이 나중이다.
    if let Err(error) = give(context, options, &target) {
        context.error(format_args!(
            "cannot change ownership of {}: {}",
            always_quoted(to),
            describe(&error)
        ));
        return Ok(false);
    }
    if first != options.mode || options.gives() {
        let who = unix::identity(context);
        if let Err(error) = permission::world().set_mode(&who, &target, options.mode)
            && error.raw_os_error() == Some(permission::NOT_PERMITTED)
        {
            context.error(format_args!(
                "cannot change permissions of {}: {}",
                always_quoted(to),
                describe(&error)
            ));
            return Ok(false);
        }
    }
    // `chmod`처럼 Windows의 읽기 전용 속성도 맞춘다.
    let readonly = options.mode & 0o200 == 0;
    if readonly != (metadata.readonly && options.strip.is_none())
        && let Err(error) = context.files.set_readonly(&target, readonly)
    {
        context.error(format_args!(
            "cannot change permissions of {}: {}",
            always_quoted(to),
            describe(&error)
        ));
        return Ok(false);
    }
    Ok(true)
}

/// 새 파일을 다 만들지 못했으면 남겨 둔 것을 제자리에 돌려놓는다. 만들다 만 것(`made`)은 치우지만, 그사이에 다른 프로그램이
/// 놓은 것은 덮지 않는다: 둘 다 두고 그렇다고 알린다.
fn restore(
    context: &mut ToolContext<'_>,
    options: &Options,
    [kept, to]: [&str; 2],
    made: Option<(u64, u64)>,
) -> io::Result<()> {
    let (path, target) = (context.resolve(kept), context.resolve(to));
    if let Some(made) = made {
        // 치우지 못했으면 아래에서 이름이 쓰이고 있다고 알린다.
        let _ = context.files.remove_made(&target, made);
    }
    match context.files.rename_new(&path, &target) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            context.error(format_args!(
                "cannot un-backup {}: {}; the old file stays in {}",
                always_quoted(to),
                describe(&error),
                always_quoted(kept)
            ));
        }
        Err(error) => context.error(format_args!(
            "cannot un-backup {}: {}",
            always_quoted(to),
            describe(&error)
        )),
        Ok(()) if options.verbose => writeln!(
            context.stdout,
            "{} -> {} (unbackup)",
            always_quoted(kept),
            always_quoted(to)
        )?,
        Ok(()) => {}
    }
    Ok(())
}

/// 디렉터리를 꼭 그 권한으로 만든다. `umask`는 듣지 않는다.
fn create_directory(
    context: &mut ToolContext<'_>,
    options: &Options,
    name: &str,
    mode: u32,
) -> io::Result<io::Result<()>> {
    let path = context.resolve(name);
    // 남에게 줄 것이면 다 될 때까지 만든 사람만 들어간다.
    let first = if options.gives() { mode & 0o700 } else { mode };
    if let Err(error) = context.files.create_directory_mode(&path, first & 0o777) {
        return Ok(Err(error));
    }
    if options.verbose {
        writeln!(
            context.stdout,
            "install: creating directory {}",
            always_quoted(name)
        )?;
    }
    Ok(Ok(()))
}

/// `name`까지 가는 길의 없는 디렉터리들을 만든다. 실패하면 알리고 거짓이다.
fn make_ancestors(
    context: &mut ToolContext<'_>,
    options: &Options,
    name: &str,
) -> io::Result<bool> {
    let steps = mkdir::prefixes(name);
    let Some((_, ancestors)) = steps.split_last() else {
        return Ok(true);
    };
    let plain = Options {
        owner: None,
        group: None,
        backup: None,
        wanted: None,
        strip: None,
        ..*options
    };
    for step in ancestors {
        let path = context.resolve(step);
        let reason = match context.files.metadata(&path) {
            Ok(found) if found.is_directory() => continue,
            Ok(_) => "Not a directory".to_string(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                match create_directory(context, &plain, step, DEFAULT_MODE)? {
                    Ok(()) => {
                        settle_mode(context, &path, DEFAULT_MODE);
                        continue;
                    }
                    Err(error) => describe(&error),
                }
            }
            Err(error) => describe(&error),
        };
        context.error(format_args!(
            "cannot create directory {}: {reason}",
            always_quoted(step)
        ));
        return Ok(false);
    }
    Ok(true)
}

/// 방금 만든 디렉터리에서 `umask`가 가린 비트를 되돌린다. 위의 디렉터리에서 물려받은 setgid는 남는다.
fn settle_mode(context: &ToolContext<'_>, path: &str, mode: u32) {
    if unix::mask(context) & mode != 0 {
        let world = permission::world();
        let inherited = world.facts(path).map_or(0, |facts| facts.mode & 0o7000);
        let _ = world.set_mode(&unix::identity(context), path, mode | inherited);
    }
}

/// `-d`: 디렉터리 하나를 만들거나, 있으면 권한과 주인을 맞춘다.
fn make_directory(
    context: &mut ToolContext<'_>,
    options: &Options,
    name: &str,
) -> io::Result<bool> {
    context.check()?;
    if !make_ancestors(context, options, name)? {
        return Ok(false);
    }
    let path = context.resolve(name);
    let existing = context.files.metadata(&path);
    let target_mode = |old: u32| match &options.wanted {
        Some(wanted) => chmod::apply(wanted, old, true, 0),
        None => DEFAULT_MODE,
    };
    let problem = match &existing {
        Ok(found) if found.is_directory() => None,
        Ok(_) => Some(io::ErrorKind::AlreadyExists.into()),
        Err(_) => create_directory(context, options, name, target_mode(0))?.err(),
    };
    if let Some(error) = problem {
        context.error(format_args!(
            "cannot create directory {}: {}",
            always_quoted(name),
            describe(&error)
        ));
        return Ok(false);
    }
    let made = existing.is_err();
    let who = unix::identity(context);
    let world = permission::world();
    let extensions = unix::extensions(context);
    let result = give(context, options, &path).and_then(|()| {
        let found = context.files.metadata(&path)?;
        let old = unix::seen(&path, &found, name, &extensions).mode & 0o7777;
        // 새로 만든 것은 적은 비트 말고는 물려받은 것뿐이다.
        let new = target_mode(if made { old & 0o7000 } else { old });
        if new == old {
            return Ok(());
        }
        world.owned(&who, &path)?;
        world.set_mode(&who, &path, new)
    });
    if let Err(error) = result {
        let what = if options.gives() {
            "owner and permissions"
        } else {
            "permissions"
        };
        context.error(format_args!(
            "cannot change {what} of {}: {}",
            always_quoted(name),
            describe(&error)
        ));
        return Ok(false);
    }
    Ok(true)
}

/// 이름이나 숫자로 적은 사용자나 그룹의 번호.
fn number(known: Option<u32>, text: &str) -> Option<u32> {
    known.or_else(|| {
        text.bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| text.parse().ok())
            .flatten()
    })
}

/// 잘못 쓴 것을 알릴 말.
enum Misuse {
    /// `--help`를 보라는 말을 덧붙인다.
    Usage(String),
    Plain(String),
}

/// 마지막 피연산자가 파일들을 놓을 디렉터리인가.
fn is_target_directory(context: &ToolContext<'_>, name: &str) -> Result<bool, Misuse> {
    let found = context.files.metadata(&context.resolve(name));
    let (directory, error) = match found {
        Ok(found) => (found.is_directory(), None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (false, Some(error)),
        Err(error) => {
            return Err(Misuse::Plain(format!(
                "failed to access {}: {}",
                always_quoted(name),
                describe(&error)
            )));
        }
    };
    if !directory && (name.is_empty() || name.ends_with('/')) {
        let why = error.map_or_else(String::new, |error| format!(": {}", describe(&error)));
        return Err(Misuse::Plain(format!(
            "target {} is not a directory{why}",
            always_quoted(name)
        )));
    }
    Ok(directory)
}

/// 할 일: 무엇을 어디에.
struct Plan<'p> {
    operands: &'p [String],
    /// 파일들을 놓을 디렉터리. 없으면 둘째 피연산자가 놓을 이름이다.
    directory: Option<&'p str>,
    options: Options,
}

fn plan<'p>(context: &mut ToolContext<'_>, parsed: &'p Parsed) -> Result<Plan<'p>, Misuse> {
    let plain = |message: &str| Err(Misuse::Plain(message.to_string()));
    let usage = |message: &str| Err(Misuse::Usage(message.to_string()));
    let mut target: Option<&str> = None;
    for (key, value) in &parsed.options {
        match *key {
            "target-directory" => {
                if target.is_some() {
                    return plain("multiple target directories specified");
                }
                target = value.as_deref();
            }
            "P" | "preserve-context" => {
                if *key == "P" {
                    context.error(format_args!(
                        "warning: option '-P' is deprecated, please use '--preserve-context' instead"
                    ));
                }
                context.error(format_args!(
                    "WARNING: ignoring --preserve-context; this kernel is not SELinux-enabled"
                ));
            }
            "context" if value.is_some() => context.error(format_args!(
                "warning: ignoring --context; it requires an SELinux-enabled kernel"
            )),
            _ => {}
        }
    }
    let making = parsed.has("directory");
    if making && parsed.has("strip") {
        return plain("the strip option may not be used when installing a directory");
    }
    if making && target.is_some() {
        return plain("target directory not allowed when installing a directory");
    }
    if let Some(name) = target {
        match context.files.metadata(&context.resolve(name)) {
            Ok(found) if !found.is_directory() => {
                return Err(Misuse::Plain(format!(
                    "target {} is not a directory",
                    always_quoted(name)
                )));
            }
            Err(error) if !parsed.has("D") => {
                return Err(Misuse::Plain(format!(
                    "failed to access {}: {}",
                    always_quoted(name),
                    describe(&error)
                )));
            }
            _ => {}
        }
    }
    let backup = if ["backup", "b", "suffix"].iter().any(|key| parsed.has(key)) {
        let control = parsed
            .options
            .iter()
            .rev()
            .find_map(|(key, value)| value.as_deref().filter(|_| *key == "backup"));
        Backup::read(context, control, parsed.value("suffix")).map_err(Misuse::Usage)?
    } else {
        None
    };
    let mut operands = parsed.operands.as_slice();
    match operands {
        [] => return usage("missing file operand"),
        [only] if !making && target.is_none() => {
            return Err(Misuse::Usage(format!(
                "missing destination file operand after {}",
                always_quoted(only)
            )));
        }
        _ => {}
    }
    if parsed.has("no-target-directory") {
        if target.is_some() {
            return plain("cannot combine --target-directory (-t) and --no-target-directory (-T)");
        }
        if let Some(extra) = operands.get(2) {
            return Err(Misuse::Usage(format!(
                "extra operand {}",
                always_quoted(extra)
            )));
        }
    } else if !making
        && target.is_none()
        && let [sources @ .., last] = operands
    {
        if is_target_directory(context, last)? {
            (operands, target) = (sources, Some(last.as_str()));
        } else if sources.len() > 1 {
            return Err(Misuse::Plain(format!(
                "target {} is not a directory",
                always_quoted(last)
            )));
        }
    }
    let wanted = match parsed.value("mode") {
        None => None,
        Some(text) => match chmod::wanted(text) {
            Some(wanted) => Some(wanted),
            None => return Err(Misuse::Plain(format!("invalid mode '{text}'"))),
        },
    };
    let mode = wanted
        .as_ref()
        .map_or(DEFAULT_MODE, |wanted| chmod::apply(wanted, 0, false, 0));
    let stripping = parsed.has("strip");
    if parsed.has("strip-program") && !stripping {
        context.error(format_args!(
            "WARNING: ignoring --strip-program option as -s option was not specified"
        ));
    }
    let (compare, preserve) = (parsed.has("compare"), parsed.has("preserve-timestamps"));
    if compare && preserve {
        return usage("options --compare (-C) and --preserve-timestamps are mutually exclusive");
    }
    if compare && stripping {
        return usage("options --compare (-C) and --strip are mutually exclusive");
    }
    if compare && mode & 0o7000 != 0 {
        context.error(format_args!(
            "the --compare (-C) option is ignored when you specify a mode with non-permission bits"
        ));
    }
    let book = account::accounts();
    let owner = match parsed.value("owner") {
        None => None,
        Some(name) => match number(unix::find_user(context, name), name) {
            Some(id) => Some(id),
            None => return Err(Misuse::Plain(format!("invalid user '{name}'"))),
        },
    };
    let group = match parsed.value("group") {
        None => None,
        Some(name) => match number(book.group(name).map(|group| group.id), name) {
            Some(id) => Some(id),
            None => return Err(Misuse::Plain(format!("invalid group '{name}'"))),
        },
    };
    Ok(Plan {
        operands,
        directory: target,
        options: Options {
            mode,
            wanted,
            owner,
            group,
            backup,
            compare,
            preserve,
            strip: stripping.then(|| {
                let program = parsed.value("strip-program").unwrap_or("strip");
                program.to_string()
            }),
            verbose: parsed.has("verbose"),
        },
    })
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let Plan {
        operands,
        directory,
        options,
    } = match plan(context, &parsed) {
        Ok(plan) => plan,
        Err(Misuse::Usage(message)) => return Ok(context.usage_error(format_args!("{message}"))),
        Err(Misuse::Plain(message)) => {
            context.error(format_args!("{message}"));
            return Ok(FAILURE);
        }
    };
    if operands.len() > 1 {
        context.files.stay();
    }
    let mut fine = true;
    if parsed.has("directory") {
        for name in operands {
            fine &= make_directory(context, &options, name)?;
        }
    } else {
        let mut made = HashSet::new();
        let targets: Vec<(&String, String)> = match (directory, operands) {
            (None, [from, to, ..]) => vec![(from, to.clone())],
            (directory, sources) => sources
                .iter()
                .map(|from| (from, transfer::inside(directory.unwrap_or("."), from)))
                .collect(),
        };
        for (index, (from, to)) in targets.iter().enumerate() {
            if index == 0 && parsed.has("D") && !make_ancestors(context, &options, to)? {
                fine = false;
                continue;
            }
            fine &= install(context, &options, from, to, &mut made)?;
        }
    }
    Ok(if fine { ExitStatus::SUCCESS } else { FAILURE })
}
