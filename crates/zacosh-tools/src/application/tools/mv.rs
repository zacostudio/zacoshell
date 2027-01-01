//! `mv`: 파일과 디렉터리의 이름을 바꾸거나 옮긴다.

use std::io;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::protected::Guard;

use super::transfer::{self, CopyOptions};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::path::normalize;

pub(crate) const TOOL: Tool = Tool {
    name: "mv",
    run,
    help: "\
Usage: mv [OPTION]... [-T] SOURCE DEST
  or:  mv [OPTION]... SOURCE... DIRECTORY
  or:  mv [OPTION]... -t DIRECTORY SOURCE...
Rename SOURCE to DEST, or move SOURCE(s) to DIRECTORY.

  -f, --force                  do not prompt before overwriting
  -i, --interactive            prompt before overwrite
  -n, --no-clobber             do not overwrite an existing file
      --no-preserve-root       move files out of a system folder such as
                                 /c/Windows too
  -t, --target-directory=DIRECTORY  move all SOURCE arguments into DIRECTORY
  -T, --no-target-directory    treat DEST as a normal file
  -u, --update                 move only when the SOURCE file is newer than
                                 the destination file or when it is missing
  -v, --verbose                explain what is being done
      --help                   display this help and exit
      --version                output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("f", "force"),
    Spec::new("i", "interactive"),
    Spec::new("n", "no-clobber"),
    Spec::long("no-preserve-root"),
    Spec::new("t", "target-directory").value(),
    Spec::new("T", "no-target-directory"),
    Spec::short("u"),
    Spec::long("update").optional(),
    Spec::new("v", "verbose"),
];

struct Options {
    /// 시스템 폴더의 파일을 옮기지 않는다. 폴더는 이것과 상관없이 옮기지 않는다.
    preserve_root: bool,
    interactive: bool,
    /// 쓸 수 없는 파일을 덮을 때도 묻지 않는다.
    force: bool,
    no_clobber: bool,
    update: bool,
    verbose: bool,
}

/// 하나를 옮긴다. 성공했으면 `true`다. 실패는 알리고 `false`를 돌려준다.
fn rename(
    context: &mut ToolContext<'_>,
    options: &Options,
    source: &str,
    target: &str,
) -> io::Result<bool> {
    context.check()?;
    let (source_path, target_path) = (context.resolve(source), context.resolve(target));
    let metadata = match context.files.link_metadata(&source_path) {
        Ok(metadata) => metadata,
        Err(error) => {
            context.error(format_args!("cannot stat '{source}': {}", describe(&error)));
            return Ok(false);
        }
    };
    // 폴더를 옮기면 있던 자리에서는 통째로 사라진 것과 같다. 다른 드라이브로 옮기면 정말로 지운다.
    if metadata.is_directory() && context.files.guard(&source_path, false) != Guard::Free {
        transfer::report_guarded(
            context,
            format_args!("cannot move '{source}' to '{target}'"),
            source,
        );
        return Ok(false);
    }
    if !metadata.is_directory()
        && options.preserve_root
        && transfer::refuses_one(
            context,
            format_args!("cannot move '{source}' to '{target}'"),
            source,
        )
    {
        return Ok(false);
    }
    // 대소문자만 바꾸는 것은 같은 파일이어도 된다 (`mv File file`).
    let case_only =
        source_path != target_path && source_path.to_lowercase() == target_path.to_lowercase();
    let existing = if case_only {
        None
    } else {
        context.files.link_metadata(&target_path).ok()
    };
    if let Some(existing) = &existing {
        // 링크는 그것이 가리키는 파일로 덮을 수 있고, 링크를 그 파일의 다른 이름 위로 옮길 수도 있다. 두 이름이 같은
        // 파일인 것(하드 링크)은 GNU처럼 그대로 둔다.
        let files = context.files;
        let same = if existing.is_link() {
            transfer::same_name(context, &source_path, &target_path)
        } else {
            files.same_file(&source_path, &target_path, [true, true])
                && (!metadata.is_link()
                    || match (files.canonical(&source_path), files.canonical(&target_path)) {
                        (Ok(source), Ok(target)) => source.to_lowercase() == target.to_lowercase(),
                        _ => true,
                    })
        };
        if same && !options.no_clobber {
            context.error(format_args!("'{source}' and '{target}' are the same file"));
            return Ok(false);
        }
        if options.no_clobber || (options.update && existing.modified >= metadata.modified) {
            return Ok(true);
        }
        if options.interactive && !context.confirm(format_args!("overwrite '{target}'?"))? {
            return Ok(true);
        }
        // 쓸 수 없는 파일을 덮기 전에는 터미널에서 물어본다. 아니면 그냥 덮는다: 되는지는 디렉터리의 권한이 정한다.
        if !options.interactive
            && !options.force
            && context.stdin_terminal
            && !existing.is_directory()
            && let Some(mode) = transfer::write_protected(context, &target_path, existing)
            && !context.confirm(format_args!(
                "replace '{target}', overriding mode {mode:04o} ({})?",
                &super::unix::mode_text(mode)[1..]
            ))?
        {
            return Ok(true);
        }
        match (metadata.is_directory(), existing.is_directory()) {
            (false, true) => {
                context.error(format_args!(
                    "cannot overwrite directory '{target}' with non-directory"
                ));
                return Ok(false);
            }
            (true, false) => {
                context.error(format_args!(
                    "cannot overwrite non-directory '{target}' with directory '{source}'"
                ));
                return Ok(false);
            }
            // 빈 디렉터리는 바꿔치기할 수 있다. Windows는 있는 디렉터리 위로 옮기지 못하므로 먼저 지운다.
            (true, true) => {
                if context.files.guard(&target_path, false) != Guard::Free {
                    transfer::report_guarded(
                        context,
                        format_args!("cannot move '{source}' to '{target}'"),
                        target,
                    );
                    return Ok(false);
                }
                if let Err(error) = context.files.remove_directory(&target_path) {
                    context.error(format_args!(
                        "cannot move '{source}' to '{target}': {}",
                        describe(&error)
                    ));
                    return Ok(false);
                }
            }
            (false, false) => {}
        }
    }
    if metadata.is_directory()
        && !case_only
        && transfer::lands_within(context, &source_path, &target_path)
    {
        context.error(format_args!(
            "cannot move '{source}' to a subdirectory of itself, '{target}'"
        ));
        return Ok(false);
    }

    // `이름/`은 디렉터리의 이름이다.
    if existing.is_none() && !metadata.is_directory() && target.ends_with('/') {
        context.error(format_args!(
            "cannot move '{source}' to '{target}': Not a directory"
        ));
        return Ok(false);
    }
    // 상대 경로를 적은 링크는 옮긴 자리에서 다른 곳을 가리킨다.
    if metadata.is_link()
        && let Ok(pointed) = context.files.read_link(&source_path)
        && context.files.link_refused(&pointed, &target_path)
    {
        transfer::report_refused_link(
            context,
            format_args!("cannot move '{source}' to '{target}'"),
            &pointed,
        );
        return Ok(false);
    }
    let mut result = context.files.rename(&source_path, &target_path);
    // 다른 드라이브로는 이름을 바꿀 수 없다. 복사한 뒤 원본을 지운다.
    if let Err(error) = &result
        && error.kind() == io::ErrorKind::CrossesDevices
    {
        let copy = CopyOptions {
            recursive: true,
            preserve: true,
            follow_links: false,
            follow_operands: false,
            force: true,
            interactive: false,
            no_clobber: false,
            update: false,
            verbose: false,
            hard_link: false,
            symbolic_link: false,
        };
        // `링크/`라고 적었어도 옮기는 것은 링크다.
        let link = metadata.is_link().then(|| normalize(&source_path));
        context.files.stay();
        if !transfer::copy(context, &copy, link.as_deref().unwrap_or(source), target)? {
            return Ok(false);
        }
        result = transfer::remove_tree(context, &source_path);
        if let Err(error) = &result {
            context.error(format_args!(
                "cannot remove '{source}': {}",
                describe(error)
            ));
            return Ok(false);
        }
    }
    match result {
        Ok(()) => {
            if options.verbose {
                writeln!(context.stdout, "renamed '{source}' -> '{target}'")?;
            }
            Ok(true)
        }
        Err(error) => {
            context.error(format_args!(
                "cannot move '{source}' to '{target}': {}",
                describe(&error)
            ));
            Ok(false)
        }
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let mut options = Options {
        preserve_root: !parsed.has("no-preserve-root"),
        interactive: false,
        force: false,
        no_clobber: false,
        update: false,
        verbose: false,
    };
    for (key, _) in &parsed.options {
        match *key {
            "force" => {
                (options.force, options.interactive, options.no_clobber) = (true, false, false);
            }
            "interactive" => {
                (options.force, options.interactive, options.no_clobber) = (false, true, false);
            }
            "no-clobber" => {
                (options.force, options.interactive, options.no_clobber) = (false, false, true);
            }
            "u" | "update" => options.update = true,
            "verbose" => options.verbose = true,
            _ => {}
        }
    }
    let (sources, target, into) = match transfer::split_operands(
        context,
        &parsed.operands,
        parsed.value("target-directory"),
        parsed.has("no-target-directory"),
    ) {
        Ok(split) => split,
        Err(error) => return Ok(transfer::report(context, error)),
    };
    if sources.len() > 1 {
        context.files.stay();
    }
    let mut status = ExitStatus::SUCCESS;
    for source in sources {
        let destination = if into {
            transfer::inside(target, source)
        } else {
            target.to_string()
        };
        if !rename(context, &options, source, &destination)? {
            status = FAILURE;
        }
    }
    Ok(status)
}
