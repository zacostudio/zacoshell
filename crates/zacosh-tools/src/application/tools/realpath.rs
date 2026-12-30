//! `realpath`: 링크를 모두 따라간 절대 경로를 적는다.

use std::io;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::path::{
    base_name, directory_name, is_root, is_separator, join, normalize, relative,
};

pub(crate) const TOOL: Tool = Tool {
    name: "realpath",
    run,
    help: "\
Usage: realpath [OPTION]... FILE...
Print the resolved absolute file name; all but the last component must exist.

  -e, --canonicalize-existing  all components of the path must exist
  -m, --canonicalize-missing   no path components need exist or be a directory
  -L, --logical                resolve '..' components before symlinks
  -P, --physical               resolve symlinks as encountered (default)
  -q, --quiet                  suppress most error messages
      --relative-to=DIR        print the resolved path relative to DIR
      --relative-base=DIR      print absolute paths unless paths below DIR
  -s, --strip, --no-symlinks   don't expand symlinks
  -z, --zero                   end each output line with NUL, not newline
      --help                   display this help and exit
      --version                output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("e", "canonicalize-existing"),
    Spec::new("m", "canonicalize-missing"),
    Spec::new("L", "logical"),
    Spec::new("P", "physical"),
    Spec::new("q", "quiet"),
    Spec::long("relative-to").value(),
    Spec::long("relative-base").value(),
    Spec::new("s", "strip"),
    Spec::long("no-symlinks"),
    Spec::new("z", "zero"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Existence {
    /// 마지막 요소만 없어도 된다.
    Parent,
    All,
    None,
}

/// 있는 데까지는 링크를 따라가고, 없는 뒷부분은 그대로 붙인다.
fn canonical(context: &ToolContext<'_>, absolute: &str) -> String {
    let mut missing: Vec<String> = Vec::new();
    let mut current = absolute.to_string();
    loop {
        if let Ok(found) = context.files.canonical(&current) {
            return missing
                .iter()
                .rev()
                .fold(found, |path, name| join(&path, name));
        }
        if is_root(&current) || current.is_empty() {
            return absolute.to_string();
        }
        missing.push(base_name(&current));
        current = directory_name(&current);
    }
}

fn resolve(
    context: &ToolContext<'_>,
    name: &str,
    existence: Existence,
    follow: bool,
) -> io::Result<String> {
    if name.is_empty() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let absolute = normalize(&context.resolve(name));
    let must_exist = match existence {
        Existence::All => Some(absolute.clone()),
        Existence::Parent if !is_root(&absolute) => Some(directory_name(&absolute)),
        _ => None,
    };
    if let Some(path) = must_exist {
        let metadata = context.files.metadata(&path)?;
        if existence == Existence::Parent && !metadata.is_directory() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
    }
    // 끝에 `/`를 붙였으면 디렉터리여야 한다.
    if name.ends_with(is_separator)
        && context
            .files
            .metadata(&absolute)
            .is_ok_and(|metadata| !metadata.is_directory())
    {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    Ok(if follow {
        canonical(context, &absolute)
    } else {
        absolute
    })
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    if parsed.operands.is_empty() {
        return Ok(context.usage_error(format_args!("missing operand")));
    }
    let mut existence = Existence::Parent;
    for (key, _) in &parsed.options {
        match *key {
            "canonicalize-existing" => existence = Existence::All,
            "canonicalize-missing" => existence = Existence::None,
            _ => {}
        }
    }
    let follow = !(parsed.has("strip") || parsed.has("no-symlinks"));
    let quiet = parsed.has("quiet");
    let end = if parsed.has("zero") { "\0" } else { "\n" };
    let mut anchor = |key: &str| -> Result<Option<String>, ExitStatus> {
        let Some(directory) = parsed.value(key) else {
            return Ok(None);
        };
        match resolve(context, directory, existence, follow) {
            Ok(path) => Ok(Some(path)),
            Err(error) => {
                context.error(format_args!("{directory}: {}", describe(&error)));
                Err(FAILURE)
            }
        }
    };
    let relative_to = match anchor("relative-to") {
        Ok(path) => path,
        Err(status) => return Ok(status),
    };
    let relative_base = match anchor("relative-base") {
        Ok(path) => path,
        Err(status) => return Ok(status),
    };
    let below = |base: &str, path: &str| {
        let (base, path) = (base.to_lowercase(), path.to_lowercase());
        path == base || path.starts_with(&format!("{}/", base.trim_end_matches('/')))
    };
    let mut status = ExitStatus::SUCCESS;
    for name in &parsed.operands {
        let path = match resolve(context, name, existence, follow) {
            Ok(path) => path,
            Err(error) => {
                if !quiet {
                    context.error(format_args!("{name}: {}", describe(&error)));
                }
                status = FAILURE;
                continue;
            }
        };
        // `--relative-base`: 그 아래에 있는 경로만 상대 경로로 적는다.
        let from = match (&relative_to, &relative_base) {
            (to, Some(base)) if below(base, &path) => Some(to.as_ref().unwrap_or(base)),
            (_, Some(_)) => None,
            (to, None) => to.as_ref(),
        };
        let shown = from.and_then(|from| relative(from, &path)).unwrap_or(path);
        write!(context.stdout, "{shown}{end}")?;
    }
    Ok(status)
}
