//! 파일과 디렉터리를 옮겨 적는 일. `cp`와 `mv`가 함께 쓴다.

use std::io::{self, Write};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::protected::Guard;

use crate::application::{FAILURE, ToolContext};
use crate::domain::path::{base_name, directory_name, dots, is_separator, join, normalize};
use crate::domain::port::{Create, Kind, Metadata, SAME_FILE, STREAMS_LEFT};

pub(crate) struct CopyOptions {
    pub recursive: bool,
    /// 시각을 원본과 같게 한다. 아니면 지금 시각이 된다.
    pub preserve: bool,
    /// 원본의 링크를 따라가서 가리키는 것을 복사한다. 아니면 링크를 다시 만든다.
    pub follow_links: bool,
    /// 명령에 적은 링크만 따라간다 (`-H`).
    pub follow_operands: bool,
    /// 열 수 없는 대상 파일은 지우고 다시 만든다.
    pub force: bool,
    pub interactive: bool,
    pub no_clobber: bool,
    /// 대상이 원본보다 오래됐을 때만 복사한다.
    pub update: bool,
    pub verbose: bool,
    /// 복사하지 않고 하드 링크를 만든다.
    pub hard_link: bool,
    /// 복사하지 않고 심벌릭 링크를 만든다.
    pub symbolic_link: bool,
}

/// 피연산자가 잘못됐을 때 알릴 말.
pub(crate) enum OperandError {
    /// 사용법이 틀렸다. `--help`를 보라는 말을 덧붙인다.
    Usage(String),
    /// 대상이 디렉터리가 아니다.
    Target(String),
}

/// 피연산자 오류를 알리고 종료 상태를 돌려준다.
pub(crate) fn report(context: &mut ToolContext<'_>, error: OperandError) -> ExitStatus {
    match error {
        OperandError::Usage(message) => context.usage_error(format_args!("{message}")),
        OperandError::Target(message) => {
            context.error(format_args!("{message}"));
            FAILURE
        }
    }
}

/// 지킬 폴더에 닿는 링크를 만들지 않았다고 알린다. Linux에는 없는 제한이므로 까닭도 적는다.
pub(crate) fn report_refused_link(
    context: &mut ToolContext<'_>,
    what: std::fmt::Arguments<'_>,
    target: &str,
) {
    context.error(format_args!("{what}: Operation not permitted"));
    context.error(format_args!(
        "'{target}' leads to a system folder or one above it: deleting such a link by mistake could delete the real files"
    ));
}

/// 지킬 폴더를 지우거나 옮기지 않았다고 알린다.
pub(crate) fn report_guarded(
    context: &mut ToolContext<'_>,
    what: std::fmt::Arguments<'_>,
    name: &str,
) {
    context.error(format_args!("{what}: Operation not permitted"));
    context.error(format_args!(
        "'{name}' is a system folder, inside one or above one"
    ));
}

/// 통째로 다루면 안 되는 폴더면 알리고 참을 돌려준다: 지킬 폴더 자신, 그 안, 그것을 품은 폴더. `follow`가 아니면
/// 링크 자체를 본다.
pub(crate) fn refuses_whole(context: &mut ToolContext<'_>, name: &str, follow: bool) -> bool {
    if context.files.guard(&context.resolve(name), follow) == Guard::Free {
        return false;
    }
    context.error(format_args!(
        "it is dangerous to operate recursively on '{name}'"
    ));
    context.error(format_args!(
        "use --no-preserve-root to override this failsafe"
    ));
    true
}

/// 시스템 폴더에 든 것 하나를 지우거나 옮기려 하면 알리고 참을 돌려준다. 링크면 링크가 놓인 자리를 본다.
pub(crate) fn refuses_one(
    context: &mut ToolContext<'_>,
    what: std::fmt::Arguments<'_>,
    name: &str,
) -> bool {
    if !context.files.in_system_folder(&context.resolve(name)) {
        return false;
    }
    context.error(format_args!("{what}: Operation not permitted"));
    context.error(format_args!(
        "'{name}' belongs to a system folder; use --no-preserve-root to override this failsafe"
    ));
    true
}

/// 받은 피연산자를 (원본들, 대상, 대상이 디렉터리인가)로 나눈다.
///
/// `target_directory`는 `-t DIR`, `no_target_directory`는 `-T`다.
pub(crate) fn split_operands<'a>(
    context: &ToolContext<'_>,
    operands: &'a [String],
    target_directory: Option<&'a str>,
    no_target_directory: bool,
) -> Result<(&'a [String], &'a str, bool), OperandError> {
    let usage = |message: String| Err(OperandError::Usage(message));
    let not_a_directory = |what: &str, name: &str, found: io::Result<Metadata>| {
        let reason = match found {
            Ok(_) => "Not a directory".to_string(),
            Err(error) => describe(&error),
        };
        Err(OperandError::Target(format!("{what} '{name}': {reason}")))
    };
    if let Some(directory) = target_directory {
        if operands.is_empty() {
            return usage("missing file operand".to_string());
        }
        return match context.files.metadata(&context.resolve(directory)) {
            Ok(metadata) if metadata.is_directory() => Ok((operands, directory, true)),
            Ok(_) => Err(OperandError::Target(format!(
                "target '{directory}' is not a directory"
            ))),
            Err(error) => Err(OperandError::Target(format!(
                "failed to access '{directory}': {}",
                describe(&error)
            ))),
        };
    }
    let (target, sources) = match operands {
        [] => return usage("missing file operand".to_string()),
        [only] => return usage(format!("missing destination file operand after '{only}'")),
        [sources @ .., target] => (target.as_str(), sources),
    };
    let found = context.files.metadata(&context.resolve(target));
    let is_directory = found.as_ref().is_ok_and(|metadata| metadata.is_directory());
    // 없는 것이면 만들 이름이다. 볼 수도 없는 것(빈 드라이브, 권한)은 여기서 그만둔다. `ln`은 만들다가 알린다.
    if let Err(error) = &found
        && !no_target_directory
        && context.tool.name != "ln"
        && describe(error) != describe(&io::ErrorKind::NotFound.into())
    {
        return Err(OperandError::Target(format!(
            "failed to access '{target}': {}",
            describe(error)
        )));
    }
    if no_target_directory {
        return match sources {
            [_] => Ok((sources, target, false)),
            _ => usage(format!("extra operand '{target}'")),
        };
    }
    if sources.len() > 1 && !is_directory {
        // `ln`만 까닭을 따로 적는다.
        if context.tool.name == "ln" {
            return not_a_directory("target", target, found);
        }
        return Err(OperandError::Target(format!(
            "target '{target}' is not a directory"
        )));
    }
    Ok((sources, target, is_directory))
}

/// 대상이 디렉터리일 때 원본이 들어갈 이름.
pub(crate) fn inside(directory: &str, source: &str) -> String {
    join(directory, &base_name(source))
}

/// `inner`가 `outer`와 같거나 그 안에 있는가. 둘 다 절대 경로다.
pub(crate) fn is_within(outer: &str, inner: &str) -> bool {
    let (outer, inner) = (
        normalize(outer).to_lowercase(),
        normalize(inner).to_lowercase(),
    );
    inner == outer || inner.starts_with(&format!("{}/", outer.trim_end_matches('/')))
}

/// `이름/`과 `이름/.`은 디렉터리의 이름이다. 이름이 링크여도 그것이 가리키는 디렉터리를 말한다.
pub(super) fn names_directory(name: &str) -> bool {
    name.strip_suffix('.')
        .unwrap_or(name)
        .ends_with(is_separator)
}

/// 링크를 따라가지 않고 본다. 디렉터리의 이름으로 적은 것만 따라가고, 디렉터리가 아니면 오류다.
pub(super) fn look(context: &ToolContext<'_>, path: &str) -> io::Result<Metadata> {
    if !names_directory(path) {
        return context.files.link_metadata(path);
    }
    let found = context.files.metadata(path)?;
    if found.is_directory() {
        Ok(found)
    } else {
        Err(io::ErrorKind::NotADirectory.into())
    }
}

/// 디렉터리 `source`를 `target`이라는 이름으로 두면 자기 안에 들게 되는가. 둘 다 절대 경로다. `target`까지 가는 길의 링크가
/// `source`의 안으로 이어질 수도 있으므로 적힌 이름만이 아니라 실제 자리도 본다.
pub(crate) fn lands_within(context: &ToolContext<'_>, source: &str, target: &str) -> bool {
    if is_within(source, target) {
        return true;
    }
    let files = context.files;
    // 만들 이름이면 아직 없다. 그것이 놓일 디렉터리를 본다.
    let there = look(context, target).is_ok_and(|found| found.is_directory());
    let folder = if there {
        files.canonical(target)
    } else {
        files.canonical(&directory_name(target))
    };
    let (Ok(source), Ok(folder)) = (files.canonical(source), folder) else {
        return false;
    };
    // 실제 자리의 이름은 대소문자까지 디스크에 적힌 그대로다. 대소문자만 다른 이웃 디렉터리는 다른 것이다.
    folder == source || folder.starts_with(&format!("{}/", source.trim_end_matches('/')))
}

/// 두 경로가 한 디렉터리의 같은 이름인가. 하드 링크의 다른 이름은 아니다.
pub(crate) fn same_name(context: &ToolContext<'_>, first: &str, second: &str) -> bool {
    let (first, second) = (normalize(first), normalize(second));
    if first.to_lowercase() == second.to_lowercase() {
        return true;
    }
    let files = context.files;
    // 이름이 하나뿐인 파일이면 다르게 적었어도(Windows의 짧은 이름) 같은 이름이다.
    files.same_file(&first, &second, [false, false])
        && (files.links(&first, false).is_ok_and(|names| names <= 1)
            || is_listed_alike(context, &first, &second)
            || base_name(&first).to_lowercase() == base_name(&second).to_lowercase()
                && files.same_file(
                    &directory_name(&first),
                    &directory_name(&second),
                    [true, true],
                ))
}

/// 이름이 여럿인 파일의 두 경로가 디스크에 적힌 한 이름에 이르는가. 짧은 이름과 긴 이름이 그렇다.
fn is_listed_alike(context: &ToolContext<'_>, first: &str, second: &str) -> bool {
    let files = context.files;
    // 링크를 따라간 곳이 같은 것은 그 링크들이 같은 이름이라는 뜻이 아니다.
    let listed = |path: &str| {
        let found = files.link_metadata(path).ok()?;
        (!found.is_link())
            .then(|| files.canonical(path).ok())
            .flatten()
    };
    listed(first).is_some_and(|name| listed(second) == Some(name))
}

/// 대상이 이미 있을 때 덮어써도 되는지 본다. 건너뛰어야 하면 `false`다.
fn may_replace(
    context: &mut ToolContext<'_>,
    options: &CopyOptions,
    source: &Metadata,
    target_name: &str,
    target: &Metadata,
) -> io::Result<bool> {
    if options.no_clobber {
        return Ok(false);
    }
    if options.update && target.modified >= source.modified {
        return Ok(false);
    }
    if options.interactive {
        return context.confirm(format_args!("overwrite '{target_name}'?"));
    }
    Ok(true)
}

/// `source`를 `target`이라는 이름으로 복사한다. 성공했으면 `true`다. 실패는 알리고 `false`를 돌려준다.
pub(crate) fn copy(
    context: &mut ToolContext<'_>,
    options: &CopyOptions,
    source: &str,
    target: &str,
) -> io::Result<bool> {
    copy_entry(context, options, source, target, true)
}

/// [`copy`]와 같다. 디렉터리 안의 것을 옮기는 중이면 `first`가 거짓이다.
fn copy_entry(
    context: &mut ToolContext<'_>,
    options: &CopyOptions,
    source: &str,
    target: &str,
    first: bool,
) -> io::Result<bool> {
    context.check()?;
    let (source_path, target_path) = (context.resolve(source), context.resolve(target));
    let follow = options.follow_links || first && options.follow_operands;
    let stat = if follow && !names_directory(source) {
        context.files.metadata(&source_path)
    } else {
        look(context, &source_path)
    };
    let metadata = match stat {
        Ok(metadata) => metadata,
        Err(error) => {
            context.error(format_args!("cannot stat '{source}': {}", describe(&error)));
            return Ok(false);
        }
    };
    let existing = look(context, &target_path).ok();
    let same = |follow| {
        context
            .files
            .same_file(&source_path, &target_path, [follow, follow])
    };
    // 이미 같은 파일의 이름이면 이름을 더 만들 것이 없다.
    if options.hard_link
        && !metadata.is_directory()
        && existing
            .as_ref()
            .is_some_and(|existing| !existing.is_link())
        && same(true)
    {
        return Ok(true);
    }
    let itself = match &existing {
        None => false,
        Some(_) if options.no_clobber => false,
        // 링크를 링크로 바꾸는 것은 둘이 같은 것을 가리켜도 된다.
        Some(existing)
            if existing.is_link()
                && (metadata.is_link()
                    || options.force && (options.hard_link || options.symbolic_link)) =>
        {
            same_name(context, &source_path, &target_path)
        }
        Some(_) => same(true),
    };
    if itself {
        context.error(format_args!("'{source}' and '{target}' are the same file"));
        return Ok(false);
    }

    if metadata.is_directory() {
        if !options.recursive {
            context.error(format_args!(
                "-r not specified; omitting directory '{source}'"
            ));
            return Ok(false);
        }
        // 링크를 따라가지 않으면 그 안의 디렉터리들은 처음 것과 함께 이미 본 셈이다.
        let inside_itself = if first || options.follow_links {
            lands_within(context, &source_path, &target_path)
        } else {
            is_within(&source_path, &target_path)
        };
        if inside_itself {
            context.error(format_args!(
                "cannot copy a directory, '{source}', into itself, '{target}'"
            ));
            return Ok(false);
        }
        match &existing {
            Some(existing) if existing.is_directory() => {}
            Some(_) => {
                context.error(format_args!(
                    "cannot overwrite non-directory '{target}' with directory '{source}'"
                ));
                return Ok(false);
            }
            None => {
                if let Err(error) = context.files.create_directory(&target_path) {
                    context.error(format_args!(
                        "cannot create directory '{target}': {}",
                        describe(&error)
                    ));
                    return Ok(false);
                }
            }
        }
        if options.verbose {
            writeln!(context.stdout, "'{source}' -> '{target}'")?;
        }
        let mut entries = match context.files.read_directory(&source_path) {
            Ok(entries) => entries,
            Err(error) => {
                context.error(format_args!(
                    "cannot access '{source}': {}",
                    describe(&error)
                ));
                return Ok(false);
            }
        };
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let mut complete = true;
        for entry in entries {
            complete &= copy_entry(
                context,
                options,
                &join(source, &entry.name),
                &join(target, &entry.name),
                false,
            )?;
        }
        if options.preserve {
            let _ = context.files.set_times(
                &target_path,
                Some(metadata.accessed),
                Some(metadata.modified),
            );
            keep_attributes(context, &source_path, &target_path);
        }
        return Ok(complete);
    }

    if let Some(existing) = &existing {
        if existing.is_directory() {
            context.error(format_args!(
                "cannot overwrite directory '{target}' with non-directory"
            ));
            return Ok(false);
        }
        if !may_replace(context, options, &metadata, target, existing)? {
            return Ok(true);
        }
    } else if names_directory(target) {
        context.error(format_args!(
            "cannot create regular file '{target}': Not a directory"
        ));
        return Ok(false);
    }

    // `-r`은 장치를 읽지 않고 같은 장치를 만들려고 한다. 그것은 할 수 없다.
    if options.recursive && metadata.kind == Kind::Character {
        context.error(format_args!(
            "cannot create special file '{target}': Operation not permitted"
        ));
        return Ok(false);
    }

    // 소켓은 읽으려고 열 수 없다.
    if metadata.kind == Kind::Socket
        && !(options.recursive || options.hard_link || options.symbolic_link)
    {
        context.error(format_args!(
            "cannot open '{source}' for reading: No such device or address"
        ));
        return Ok(false);
    }

    let files = context.files;
    let clock = context.clock;
    let now = || clock.now();
    // 유닉스의 `cp`처럼 새 파일은 지금 시각을 갖게 한다. 옮기면서 적었으면 다시 적지 않는다.
    let timed = std::cell::Cell::new(false);
    let make = || -> io::Result<()> {
        if metadata.is_link() {
            let link = files.read_link(&source_path)?;
            files.symbolic_link(&link, &target_path, metadata.directory_link)
        } else if options.hard_link {
            files.hard_link(&source_path, &target_path)
        } else if options.symbolic_link {
            files.symbolic_link(&source_path, &target_path, false)
        } else if options.recursive && matches!(metadata.kind, Kind::Pipe | Kind::Socket) {
            // `-r`이면 그런 자리를 새로 만든다. 있던 것은 GNU의 `cp`처럼 치운다.
            if existing.is_some() {
                files.remove_file(&target_path)?;
            }
            let facts = zacosh_kernel::domain::permission::world().facts(&source_path);
            let mode = facts.map_or(0o666, |facts| facts.mode & 0o777);
            files.create_node(&target_path, metadata.kind, mode)
        } else if metadata.kind == Kind::Pipe {
            // 파이프를 지나가는 내용을 옮긴다.
            let mut source = files.open(&source_path)?;
            let mut target = files.create(&target_path, over(existing.is_some()))?;
            io::copy(&mut source, &mut target)?;
            target.flush()
        } else if options.preserve {
            files.copy_file(&source_path, &target_path).map(|_| ())
        } else {
            timed.set(true);
            files
                .copy_file_now(&source_path, &target_path, &now)
                .map(|_| ())
        }
    };
    // 있던 것을 지우기 전에 가린다.
    let pointed = if metadata.is_link() {
        files.read_link(&source_path).ok()
    } else {
        (options.hard_link || options.symbolic_link).then(|| source_path.clone())
    };
    if let Some(pointed) = pointed
        && files.link_refused(&pointed, &target_path)
    {
        let kind = if options.hard_link && !metadata.is_link() {
            "hard"
        } else {
            "symbolic"
        };
        report_refused_link(
            context,
            format_args!("cannot create {kind} link '{target}'"),
            &pointed,
        );
        return Ok(false);
    }
    // 링크는 있는 이름 위에 만들 수 없다. 있던 것을 지우고 만든다.
    let replaces = metadata.is_link() || options.hard_link || options.symbolic_link;
    let remove_existing = || match &existing {
        Some(existing) if existing.is_link() && existing.directory_link => {
            files.remove_directory(&target_path)
        }
        Some(_) => files.remove_file(&target_path),
        None => Ok(()),
    };
    if replaces && existing.is_some() {
        let _ = remove_existing();
    }
    // 표준 입력은 이름으로 열지 못한다. 도구가 받은 것을 읽어 옮긴다. `-`는 그런 이름의 파일이다.
    let from_input = !replaces && source != "-" && context.is_standard_input(source);
    let mut result = if from_input {
        copy_input(context, &target_path, over(existing.is_some()))
    } else {
        make()
    };
    // 이름을 볼 때는 달랐는데 여는 사이에 같은 파일이 되었다. 지우면 원본을 잃을 수 있다.
    if let Err(error) = &result
        && error.raw_os_error() == Some(SAME_FILE)
    {
        context.error(format_args!("'{source}' and '{target}' are the same file"));
        return Ok(false);
    }
    // 본문은 옮겼으므로 `-f`여도 대상을 지우지 않는다. `mv`는 원본을 남긴다.
    if let Err(error) = &result
        && error.raw_os_error() == Some(STREAMS_LEFT)
    {
        context.error(format_args!(
            "cannot copy all other data streams of '{source}' to '{target}'; the content itself is copied"
        ));
        return Ok(false);
    }
    // 읽기 전용인 대상에는 쓸 수 없다. `-f`면 지우고 다시 만든다. 원본을 읽지 못한 것이면 지워도 다시 만들 수 없으므로 그대로
    // 둔다. 파이프는 여는 것만으로 상대를 기다리게 되므로 열어 보지 않는다.
    if !from_input
        && result.is_err()
        && options.force
        && existing.is_some()
        && (replaces || metadata.kind == Kind::Pipe || files.open(&source_path).is_ok())
        && remove_existing().is_ok()
    {
        result = make();
    }
    if let Err(error) = result {
        if error.kind() == io::ErrorKind::StorageFull {
            context.error(format_args!(
                "error writing '{target}': {}",
                describe(&error)
            ));
            return Ok(false);
        }
        // 만들지 못한 것이 아니라 원본을 읽지 못한 것이다.
        if !replaces
            && !from_input
            && error.kind() == io::ErrorKind::PermissionDenied
            && files.open(&source_path).is_err()
        {
            context.error(format_args!(
                "cannot open '{source}' for reading: {}",
                describe(&error)
            ));
            return Ok(false);
        }
        let what = if metadata.is_link() || options.symbolic_link {
            "cannot create symbolic link"
        } else if options.hard_link {
            "cannot create hard link"
        } else {
            "cannot create regular file"
        };
        context.error(format_args!("{what} '{target}': {}", describe(&error)));
        return Ok(false);
    }
    if !options.preserve && !replaces && !timed.get() {
        let now = now();
        let _ = context.files.set_times(&target_path, Some(now), Some(now));
    }
    if options.preserve && metadata.is_link() {
        let world = zacosh_kernel::domain::permission::world();
        if super::unix::identity(context).is_root()
            && let Some(from) = world.link_facts(&source_path)
        {
            let _ = world.set_owner(
                &super::unix::identity(context),
                &target_path,
                Some(from.user),
                Some(from.group),
                false,
            );
        }
        let _ = context.files.set_link_times(
            &target_path,
            Some(metadata.accessed),
            Some(metadata.modified),
        );
    }
    if options.preserve && !metadata.is_link() && !options.symbolic_link && !options.hard_link {
        keep_attributes(context, &source_path, &target_path);
        // 장치의 권한과 시각은 파일에 적혀 있지 않다.
        if let Some(device) = zacosh_kernel::domain::devices::reached(&source_path) {
            let world = zacosh_kernel::domain::permission::world();
            let _ = world.set_mode(&super::unix::identity(context), &target_path, device.mode);
            let _ = files.set_times(
                &target_path,
                Some(metadata.accessed),
                Some(metadata.modified),
            );
        }
    }
    if options.verbose {
        writeln!(context.stdout, "'{source}' -> '{target}'")?;
    }
    Ok(true)
}

/// GNU의 `cp`는 있는 파일을 `O_CREAT` 없이 연다.
fn over(existing: bool) -> Create {
    if existing {
        Create::Over
    } else {
        Create::Truncate
    }
}

/// 표준 입력을 끝까지 읽어 `target`에 쓴다 (`cp /dev/stdin 파일`).
fn copy_input(context: &mut ToolContext<'_>, target: &str, how: Create) -> io::Result<()> {
    let mut file = context.files.create(target, how)?;
    io::copy(context.stdin, &mut file)?;
    file.flush()
}

/// `cp -p`: 원본의 권한을 그대로 옮긴다. 주인과 그룹은 Linux처럼 옮길 수 있을 때만 옮긴다
/// (`root`는 둘 다, 다른 사용자는 자기가 든 그룹만).
fn keep_attributes(context: &ToolContext<'_>, source: &str, target: &str) {
    let world = zacosh_kernel::domain::permission::world();
    let Some(from) = world.facts(source) else {
        return;
    };
    let who = super::unix::identity(context);
    if who.is_root() {
        let _ = world.set_owner(&who, target, Some(from.user), Some(from.group), true);
    } else if who.groups.contains(&from.group) {
        let _ = world.set_owner(&who, target, None, Some(from.group), true);
    }
    if from.exact {
        let _ = world.set_mode(&who, target, from.mode);
    }
}

/// 지금 사용자가 쓸 수 없는 파일이면 그 권한. 덮거나 지우기 전에 터미널에서 물어볼 때 쓴다. 링크에는 권한이 없다.
pub(crate) fn write_protected(
    context: &ToolContext<'_>,
    path: &str,
    metadata: &Metadata,
) -> Option<u32> {
    if metadata.is_link() {
        return None;
    }
    closed_to_write(context, path)
}

/// [`write_protected`]와 같되, `path`가 링크가 아닌 것을 이미 안다.
pub(crate) fn closed_to_write(context: &ToolContext<'_>, path: &str) -> Option<u32> {
    use zacosh_kernel::domain::permission::{self, Wish};
    let world = permission::world();
    let who = super::unix::identity(context);
    world.access(&who, path, Wish::Write).err()?;
    world.facts(path).map(|facts| facts.mode & 0o7777)
}

/// 디렉터리와 그 안의 것을 모두 지운다. 링크는 따라가지 않는다.
pub(crate) fn remove_tree(context: &ToolContext<'_>, path: &str) -> io::Result<()> {
    context.check()?;
    // 지울 수 없는 이름이면 그 안의 것도 건드리지 않는다.
    if dots(path).is_some() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let metadata = context.files.link_metadata(path)?;
    if metadata.is_link() {
        return if metadata.directory_link {
            context.files.remove_directory(path)
        } else {
            context.files.remove_file(path)
        };
    }
    if !metadata.is_directory() {
        return context.files.remove_file(path);
    }
    for entry in context.files.read_directory(path)? {
        let path = &join(path, &entry.name);
        if entry.is_file {
            context.check()?;
            context.files.remove_file(path)?;
        } else {
            remove_tree(context, path)?;
        }
    }
    context.files.remove_directory(path)
}
