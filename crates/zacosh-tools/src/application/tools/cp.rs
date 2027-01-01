//! `cp`: 파일과 디렉터리를 복사한다.

use std::io;

use zacosh_kernel::domain::ExitStatus;

use super::transfer::{self, CopyOptions};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "cp",
    run,
    help: "\
Usage: cp [OPTION]... [-T] SOURCE DEST
  or:  cp [OPTION]... SOURCE... DIRECTORY
  or:  cp [OPTION]... -t DIRECTORY SOURCE...
Copy SOURCE to DEST, or multiple SOURCE(s) to DIRECTORY.

  -a, --archive                same as -dR --preserve=all
  -d                           same as --no-dereference --preserve=links
  -f, --force                  if an existing destination file cannot be
                                 opened, remove it and try again
  -i, --interactive            prompt before overwrite
  -H                           follow command-line symbolic links in SOURCE
  -l, --link                   hard link files instead of copying
  -L, --dereference            always follow symbolic links in SOURCE
  -n, --no-clobber             do not overwrite an existing file
  -P, --no-dereference         never follow symbolic links in SOURCE
  -p                           same as --preserve=mode,ownership,timestamps
      --preserve[=ATTR_LIST]   preserve the specified attributes
  -R, -r, --recursive          copy directories recursively
  -s, --symbolic-link          make symbolic links instead of copying
  -t, --target-directory=DIRECTORY  copy all SOURCE arguments into DIRECTORY
  -T, --no-target-directory    treat DEST as a normal file
  -u, --update                 copy only when the SOURCE file is newer than
                                 the destination file or when it is missing
  -v, --verbose                explain what is being done
      --help                   display this help and exit
      --version                output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("a", "archive"),
    Spec::short("d"),
    Spec::new("f", "force"),
    Spec::new("i", "interactive"),
    Spec::new("l", "link"),
    Spec::new("L", "dereference"),
    Spec::new("n", "no-clobber"),
    Spec::new("P", "no-dereference"),
    Spec::short("p"),
    Spec::long("preserve").optional(),
    Spec::long("no-preserve").value(),
    Spec::new("R", "recursive"),
    Spec::short("r"),
    Spec::new("s", "symbolic-link"),
    Spec::new("t", "target-directory").value(),
    Spec::new("T", "no-target-directory"),
    Spec::short("u"),
    Spec::long("update").optional(),
    Spec::new("v", "verbose"),
    Spec::new("x", "one-file-system"),
    Spec::long("reflink").optional(),
    Spec::long("sparse").value(),
    Spec::short("H"),
];

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let mut options = CopyOptions {
        recursive: false,
        preserve: false,
        follow_links: true,
        follow_operands: false,
        force: false,
        interactive: false,
        no_clobber: false,
        update: false,
        verbose: false,
        hard_link: false,
        symbolic_link: false,
    };
    // 링크를 따라갈지를 따로 정하지 않았으면, 디렉터리째 복사할 때는 따라가지 않는다.
    let mut follow: Option<bool> = None;
    let mut operands = false;
    for (key, _) in &parsed.options {
        // 링크를 어떻게 할지 적은 것 가운데 마지막 것을 따른다.
        if matches!(
            *key,
            "archive" | "d" | "no-dereference" | "dereference" | "H"
        ) {
            operands = *key == "H";
        }
        match *key {
            "archive" => {
                (options.recursive, options.preserve) = (true, true);
                follow = Some(false);
            }
            "d" | "no-dereference" | "H" => follow = Some(false),
            "dereference" => follow = Some(true),
            "force" => options.force = true,
            "interactive" => (options.interactive, options.no_clobber) = (true, false),
            "no-clobber" => (options.no_clobber, options.interactive) = (true, false),
            "link" => options.hard_link = true,
            "p" | "preserve" => options.preserve = true,
            "recursive" | "r" => options.recursive = true,
            "symbolic-link" => options.symbolic_link = true,
            "u" | "update" => options.update = true,
            "verbose" => options.verbose = true,
            _ => {}
        }
    }
    options.follow_links = follow.unwrap_or(!options.recursive);
    options.follow_operands = operands;

    let (sources, target, into) = match transfer::split_operands(
        context,
        &parsed.operands,
        parsed.value("target-directory"),
        parsed.has("no-target-directory"),
    ) {
        Ok(split) => split,
        Err(error) => return Ok(transfer::report(context, error)),
    };
    if options.recursive || sources.len() > 1 {
        context.files.stay();
    }
    let mut status = ExitStatus::SUCCESS;
    for source in sources {
        let destination = if into {
            transfer::inside(target, source)
        } else {
            target.to_string()
        };
        if !transfer::copy(context, &options, source, &destination)? {
            status = FAILURE;
        }
    }
    Ok(status)
}
