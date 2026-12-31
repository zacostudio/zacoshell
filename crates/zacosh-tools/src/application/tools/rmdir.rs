//! `rmdir`: 빈 디렉터리를 지운다.

use std::io;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::path::{directory_name, is_separator};

pub(crate) const TOOL: Tool = Tool {
    name: "rmdir",
    run,
    help: "\
Usage: rmdir [OPTION]... DIRECTORY...
Remove the DIRECTORY(ies), if they are empty.

      --ignore-fail-on-non-empty
                    ignore each failure to remove a non-empty directory
  -p, --parents     remove DIRECTORY and its ancestors;
                    e.g., 'rmdir -p a/b' is similar to 'rmdir a/b a'
  -v, --verbose     output a diagnostic for every directory processed
      --help        display this help and exit
      --version     output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::long("ignore-fail-on-non-empty"),
    Spec::new("p", "parents"),
    Spec::new("v", "verbose"),
];

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    if parsed.operands.is_empty() {
        return Ok(context.usage_error(format_args!("missing operand")));
    }
    let (parents, verbose) = (parsed.has("parents"), parsed.has("verbose"));
    let tolerant = parsed.has("ignore-fail-on-non-empty");
    let mut status = ExitStatus::SUCCESS;
    for operand in &parsed.operands {
        let mut name = operand.trim_end_matches(is_separator).to_string();
        if name.is_empty() {
            name = operand.clone();
        }
        let mut what = "";
        loop {
            context.check()?;
            if verbose {
                writeln!(context.stdout, "rmdir: removing directory, '{name}'")?;
            }
            // Windows의 폴더 지우기는 폴더를 가리키는 링크도 지운다. Linux에서 링크는 폴더가 아니다.
            let path = context.resolve(&name);
            let link = context
                .files
                .link_metadata(&path)
                .is_ok_and(|metadata| metadata.is_link());
            let removed = if link {
                Err(io::ErrorKind::NotADirectory.into())
            } else {
                context.files.remove_directory(&path)
            };
            if let Err(error) = removed {
                if !(tolerant && error.kind() == io::ErrorKind::DirectoryNotEmpty) {
                    context.error(format_args!(
                        "failed to remove {what}'{name}': {}",
                        describe(&error)
                    ));
                    status = FAILURE;
                }
                break;
            }
            if !parents {
                break;
            }
            let parent = directory_name(&name);
            // 더 올라갈 곳이 없다: 현재 디렉터리이거나 뿌리다.
            if parent == "." || parent == name || parent.ends_with(is_separator) {
                break;
            }
            name = parent;
            what = "directory ";
        }
    }
    Ok(status)
}
