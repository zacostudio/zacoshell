//! `ln`: 하드 링크와 심벌릭 링크를 만든다.

use std::io;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use super::transfer;
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::path::{directory_name, normalize, relative, resolve};

pub(crate) const TOOL: Tool = Tool {
    name: "ln",
    run,
    help: "\
Usage: ln [OPTION]... [-T] TARGET LINK_NAME
  or:  ln [OPTION]... TARGET
  or:  ln [OPTION]... TARGET... DIRECTORY
  or:  ln [OPTION]... -t DIRECTORY TARGET...
Create a link to TARGET with the name LINK_NAME, or links to each TARGET in
DIRECTORY.  Create hard links by default, symbolic links with --symbolic.

Windows lets ordinary users create symbolic links only when Developer Mode
is on; otherwise it needs an elevated shell.

  -f, --force                 remove existing destination files
  -n, --no-dereference        treat LINK_NAME as a normal file if it is a
                                symbolic link to a directory
  -r, --relative              with -s, create links relative to link location
  -s, --symbolic              make symbolic links instead of hard links
  -t, --target-directory=DIRECTORY  create the links in DIRECTORY
  -T, --no-target-directory   treat LINK_NAME as a normal file always
  -v, --verbose               print name of each linked file
      --help                  display this help and exit
      --version               output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("f", "force"),
    Spec::new("n", "no-dereference"),
    Spec::new("r", "relative"),
    Spec::new("s", "symbolic"),
    Spec::new("t", "target-directory").value(),
    Spec::new("T", "no-target-directory"),
    Spec::new("v", "verbose"),
];

struct Options {
    force: bool,
    relative: bool,
    symbolic: bool,
    verbose: bool,
}

/// `-r`: 링크가 놓일 디렉터리에서 본 대상의 상대 경로. 드라이브가 다르면 절대 경로 그대로다.
fn relative_target(context: &ToolContext<'_>, target: &str, link: &str) -> String {
    // 아직 없는 것은 글자로만 푼다.
    let real = |path: &str| {
        let found = context.files.canonical(path);
        zacosh_kernel::domain::vpath::mounts()
            .to_windows(&found.unwrap_or_else(|_| normalize(path)))
    };
    let path = context.resolve(target);
    relative(&real(&directory_name(link)), &real(&path)).unwrap_or(path)
}

fn link(
    context: &mut ToolContext<'_>,
    options: &Options,
    target: &str,
    name: &str,
) -> io::Result<bool> {
    let link_path = context.resolve(name);
    let what = if options.symbolic {
        "symbolic link"
    } else {
        "hard link"
    };
    let nearer;
    let target = if options.relative {
        nearer = relative_target(context, target, &link_path);
        nearer.as_str()
    } else {
        target
    };
    // 심벌릭 링크의 대상은 링크가 있는 디렉터리를 기준으로 읽힌다.
    let target_path = if options.symbolic {
        resolve(&directory_name(&link_path), target)
    } else {
        context.resolve(target)
    };
    let target_metadata = context.files.metadata(&target_path);
    // GNU는 하드 링크를 만들지 못하면 원본도 적는다. 이름이 이미 있거나 디스크 탓이면 적지 않는다.
    let failed = |reason: &str| {
        let plain = [
            "File exists",
            "No space left on device",
            "Read-only file system",
        ];
        if options.symbolic || plain.contains(&reason) {
            format!("failed to create {what} '{name}'")
        } else {
            format!("failed to create {what} '{name}' => '{target}'")
        }
    };
    if !options.symbolic {
        match &target_metadata {
            Ok(metadata) if metadata.is_directory() => {
                context.error(format_args!(
                    "{target}: hard link not allowed for directory"
                ));
                return Ok(false);
            }
            Ok(_) => {}
            Err(error) => {
                context.error(format_args!(
                    "failed to access '{target}': {}",
                    describe(error)
                ));
                return Ok(false);
            }
        }
    }
    // `이름/`은 디렉터리의 이름이라 링크가 될 수 없다. 거기에 닿을 수 없는 것(도는 링크, 빈 드라이브)도 여기서 안다.
    let missing = "No such file or directory";
    let existing = match context.files.link_metadata(&link_path) {
        _ if name.is_empty() => Err(missing.to_string()),
        Err(_) if name.ends_with('/') => Err(missing.to_string()),
        Err(error) if describe(&error) != missing => Err(describe(&error)),
        found => Ok(found.ok()),
    };
    let existing = match existing {
        Ok(existing) => existing,
        Err(reason) => {
            context.error(format_args!("{}: {reason}", failed(&reason)));
            return Ok(false);
        }
    };
    if existing.is_none() || options.force {
        // 있던 것을 지우기 전에 가린다.
        let pointed = if options.symbolic {
            target
        } else {
            &target_path
        };
        if context.files.link_refused(pointed, &link_path) {
            transfer::report_refused_link(
                context,
                format_args!("{}", failed("Operation not permitted")),
                target,
            );
            return Ok(false);
        }
    }
    if let Some(existing) = existing {
        if !options.force {
            context.error(format_args!(
                "failed to create {what} '{name}': File exists"
            ));
            return Ok(false);
        }
        if !options.symbolic && context.files.same_file(&target_path, &link_path) {
            context.error(format_args!("'{target}' and '{name}' are the same file"));
            return Ok(false);
        }
        let removed = if existing.is_directory() {
            Err(io::Error::from(io::ErrorKind::IsADirectory))
        } else if existing.is_link() && existing.directory_link {
            context.files.remove_directory(&link_path)
        } else {
            if existing.readonly {
                let _ = context.files.set_readonly(&link_path, false);
            }
            context.files.remove_file(&link_path)
        };
        if let Err(error) = removed {
            context.error(format_args!("cannot remove '{name}': {}", describe(&error)));
            return Ok(false);
        }
    }
    // 남의 디렉터리에는 링크를 놓지 못한다. Windows에 링크 권한이 없는 것과는 다른 까닭이라 먼저 가린다.
    if !zacosh_kernel::domain::account::may_change_entry(
        zacosh_kernel::domain::vpath::mounts(),
        super::unix::current(context),
        &link_path,
    ) {
        context.error(format_args!(
            "{}: Permission denied",
            failed("Permission denied")
        ));
        return Ok(false);
    }
    let result = if options.symbolic {
        let directory = target_metadata.is_ok_and(|metadata| metadata.is_directory());
        context.files.symbolic_link(target, &link_path, directory)
    } else {
        context.files.hard_link(&target_path, &link_path)
    };
    match result {
        Ok(()) => {
            if options.verbose {
                let arrow = if options.symbolic { "->" } else { "=>" };
                writeln!(context.stdout, "'{name}' {arrow} '{target}'")?;
            }
            Ok(true)
        }
        Err(error) => {
            // 심볼릭 링크를 만들 권한이 없는 것은 Linux의 말로 "허락되지 않은 일"이다.
            let reason = if options.symbolic && error.kind() == io::ErrorKind::PermissionDenied {
                "Operation not permitted".to_string()
            } else {
                describe(&error)
            };
            context.error(format_args!("{}: {reason}", failed(&reason)));
            Ok(false)
        }
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let options = Options {
        force: parsed.has("force"),
        relative: parsed.has("relative"),
        symbolic: parsed.has("symbolic"),
        verbose: parsed.has("verbose"),
    };
    if options.relative && !options.symbolic {
        context.error(format_args!("cannot do --relative without --symbolic"));
        return Ok(FAILURE);
    }
    let here = [".".to_string()];
    // `ln TARGET`: 현재 디렉터리에 같은 이름으로 만든다.
    let operands: Vec<String> = match parsed.operands.as_slice() {
        [only] if !parsed.has("target-directory") => vec![only.clone(), here[0].clone()],
        operands => operands.to_vec(),
    };
    // `-n`: 링크 이름이 디렉터리를 가리키는 링크면 그 안에 만들지 않고 링크 자체를 바꾼다.
    let plain_name = parsed.has("no-target-directory")
        || (parsed.has("no-dereference")
            && operands.len() == 2
            && context
                .files
                .link_metadata(&context.resolve(&operands[1]))
                .is_ok_and(|metadata| metadata.is_link()));
    let (targets, name, into) = match transfer::split_operands(
        context,
        &operands,
        parsed.value("target-directory"),
        plain_name,
    ) {
        Ok(split) => split,
        Err(error) => return Ok(transfer::report(context, error)),
    };
    let mut status = ExitStatus::SUCCESS;
    for target in targets {
        let link_name = if into {
            transfer::inside(name, target)
        } else {
            name.to_string()
        };
        if !link(context, &options, target, &link_name)? {
            status = FAILURE;
        }
    }
    Ok(status)
}
