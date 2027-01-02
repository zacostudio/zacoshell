//! `mkdir`: 디렉터리를 만든다.

use std::io;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::path::is_separator;

pub(crate) const TOOL: Tool = Tool {
    name: "mkdir",
    run,
    help: "\
Usage: mkdir [OPTION]... DIRECTORY...
Create the DIRECTORY(ies), if they do not already exist.

  -m, --mode=MODE   set file mode (as in chmod), not a=rwx - umask
  -p, --parents     no error if existing, make parent directories as needed
  -v, --verbose     print a message for each created directory
      --help        display this help and exit
      --version     output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("m", "mode").value(),
    Spec::new("p", "parents"),
    Spec::new("v", "verbose"),
];

/// `a/b/c`의 앞부분들: `a`, `a/b`, `a/b/c`. 뿌리(`/`, `C:/`)는 건너뛴다.
pub(super) fn prefixes(name: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut in_component = false;
    for (at, c) in name.char_indices() {
        if is_separator(c) {
            if in_component {
                found.push(&name[..at]);
            }
            in_component = false;
        } else {
            in_component = true;
        }
    }
    if in_component {
        found.push(name);
    }
    // 드라이브 이름만 있는 앞부분(`C:`)은 만들 것이 아니다.
    found.retain(|prefix| !(prefix.len() == 2 && prefix.ends_with(':')));
    found
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    if parsed.operands.is_empty() {
        return Ok(context.usage_error(format_args!("missing operand")));
    }
    let (parents, verbose) = (parsed.has("parents"), parsed.has("verbose"));
    // `-m`: `chmod`처럼 읽는다. 기준은 `a=rwx`다.
    let mode = match parsed.value("mode") {
        Some(text) => match super::chmod::wanted(text) {
            Some(wanted) => Some(super::chmod::apply(
                &wanted,
                0o777,
                true,
                super::unix::mask(context),
            )),
            None => {
                context.error(format_args!("invalid mode '{text}'"));
                return Ok(FAILURE);
            }
        },
        None => None,
    };
    let mut status = ExitStatus::SUCCESS;
    for name in &parsed.operands {
        context.check()?;
        let steps = if parents {
            prefixes(name)
        } else {
            vec![name.as_str()]
        };
        let last = steps.len().saturating_sub(1);
        for (index, step) in steps.into_iter().enumerate() {
            let path = context.resolve(step);
            if parents
                && context
                    .files
                    .metadata(&path)
                    .is_ok_and(|m| m.is_directory())
            {
                continue;
            }
            // 권한은 마지막 디렉터리에만 준다. 중간 것들은 `umask`대로다.
            let wanted = mode.filter(|_| index == last);
            match context
                .files
                .create_directory_mode(&path, wanted.unwrap_or(0o777))
            {
                Ok(()) => {
                    // `-m`에는 `umask`가 듣지 않는다.
                    if let Some(mode) = wanted {
                        let _ = zacosh_kernel::domain::permission::world().set_mode(
                            &super::unix::identity(context),
                            &path,
                            mode,
                        );
                    }
                    if verbose {
                        writeln!(context.stdout, "mkdir: created directory '{step}'")?;
                    }
                }
                Err(error) => {
                    // 중간 요소가 디렉터리가 아닌 파일이다.
                    let reason = if index < last && error.kind() == io::ErrorKind::AlreadyExists {
                        "Not a directory".to_string()
                    } else {
                        describe(&error)
                    };
                    context.error(format_args!("cannot create directory '{step}': {reason}"));
                    status = FAILURE;
                    break;
                }
            }
        }
    }
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::prefixes;

    #[test]
    fn prefixes_skip_roots_and_repeated_separators() {
        assert_eq!(prefixes("a/b//c/"), ["a", "a/b", "a/b//c"]);
        assert_eq!(prefixes("/top/sub"), ["/top", "/top/sub"]);
        assert_eq!(prefixes("C:/x/y"), ["C:/x", "C:/x/y"]);
        assert_eq!(prefixes(r"C:\x"), [r"C:\x"]);
        assert_eq!(prefixes("one"), ["one"]);
    }
}
