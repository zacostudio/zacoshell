//! `realpath`: 링크를 모두 따라간 절대 경로를 적는다.

use std::collections::HashSet;
use std::io;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use super::ls::quoted;
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::path::relative;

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
pub(super) enum Existence {
    /// 마지막 요소만 없어도 된다.
    Parent,
    All,
    None,
}

/// 풀어 가는 자리에서 링크를 어떻게 볼 것인가.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Links {
    Resolve,
    /// 링크도 가리키는 것처럼 본다 (`-s`).
    Keep,
}

/// 이름을 앞에서부터 한 요소씩 푼 절대 경로. GNU의 `canonicalize_filename_mode`와 같은 차례로 본다.
pub(super) fn canonicalize(
    context: &ToolContext<'_>,
    name: &str,
    existence: Existence,
    links: Links,
) -> io::Result<String> {
    if name.is_empty() {
        return Err(io::ErrorKind::NotFound.into());
    }
    // `/dev/fd/3`은 열려 있는 파일을 가리키는 링크다.
    let opened = context.resolve(name);
    let opened = match context.files.opened_name(&opened, true) {
        std::borrow::Cow::Owned(opened) if matches!(links, Links::Resolve) => Some(opened),
        _ => None,
    };
    let name = opened.as_deref().unwrap_or(name);
    // Windows의 이름(`C:\\폴더`)은 쉘의 이름으로 바꾸고 푼다. 나머지는 `..`을 미리 지우지 않는다.
    let mut rest = if name.starts_with('/') {
        name.to_string()
    } else if name.contains('\\') || name.as_bytes().get(1) == Some(&b':') {
        context.resolve(name)
    } else {
        format!("{}/{name}", context.directory)
    };
    let mut found = String::new();
    let mut seen = HashSet::new();
    loop {
        let start = rest.len() - rest.trim_start_matches('/').len();
        rest.drain(..start);
        if rest.is_empty() {
            break;
        }
        let end = rest.find('/').unwrap_or(rest.len());
        let part: String = rest.drain(..end).collect();
        if part == "." {
            continue;
        }
        if part == ".." {
            found.truncate(found.rfind('/').unwrap_or(0));
            continue;
        }
        let above = found.len();
        found.push('/');
        found.push_str(&part);
        let look = match links {
            Links::Resolve => context.files.link_metadata(&found),
            Links::Keep => context.files.metadata(&found),
        };
        let metadata = match look {
            Ok(metadata) => metadata,
            Err(_) if existence == Existence::None => continue,
            Err(error)
                if existence == Existence::Parent
                    && error.kind() == io::ErrorKind::NotFound
                    && rest.trim_start_matches('/').is_empty() =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        if metadata.is_link() {
            if !seen.insert((found.clone(), rest.clone())) {
                if existence == Existence::None {
                    continue;
                }
                // ERROR_CANT_RESOLVE_FILENAME: 링크가 돌고 돈다.
                return Err(io::Error::from_raw_os_error(1921));
            }
            let target = context.files.read_link(&found)?;
            found.truncate(if target.starts_with('/') { 0 } else { above });
            rest = target + &rest;
        } else if !metadata.is_directory() && !rest.is_empty() && existence != Existence::None {
            return Err(io::ErrorKind::NotADirectory.into());
        }
    }
    if found.is_empty() {
        found.push('/');
    }
    Ok(found)
}

/// 명령줄에 적은 옵션대로 푼다.
#[derive(Clone, Copy)]
struct How {
    existence: Existence,
    links: Links,
    /// `-L`: `..`을 먼저 지우고 나서 링크를 푼다.
    twice: bool,
}

impl How {
    fn resolve(self, context: &ToolContext<'_>, name: &str) -> io::Result<String> {
        let path = canonicalize(context, name, self.existence, self.links)?;
        if self.twice {
            canonicalize(context, &path, self.existence, Links::Resolve)
        } else {
            Ok(path)
        }
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    if parsed.operands.is_empty() {
        return Ok(context.usage_error(format_args!("missing operand")));
    }
    let mut how = How {
        existence: Existence::Parent,
        links: Links::Resolve,
        twice: false,
    };
    for (key, _) in &parsed.options {
        match *key {
            "canonicalize-existing" => how.existence = Existence::All,
            "canonicalize-missing" => how.existence = Existence::None,
            "logical" => (how.links, how.twice) = (Links::Keep, true),
            "physical" => (how.links, how.twice) = (Links::Resolve, false),
            "strip" | "no-symlinks" => (how.links, how.twice) = (Links::Keep, false),
            _ => {}
        }
    }
    let quiet = parsed.has("quiet");
    let end = if parsed.has("zero") { "\0" } else { "\n" };
    let mut anchor = |key: &str| -> Result<Option<String>, ExitStatus> {
        let Some(directory) = parsed.value(key) else {
            return Ok(None);
        };
        let found = how.resolve(context, directory).and_then(|path| {
            // `-e`면 디렉터리여야 한다.
            if how.existence == Existence::All && !context.files.metadata(&path)?.is_directory() {
                return Err(io::ErrorKind::NotADirectory.into());
            }
            Ok(path)
        });
        match found {
            Ok(path) => Ok(Some(path)),
            Err(error) => {
                context.error(format_args!("{}: {}", quoted(directory), describe(&error)));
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
        let path = match how.resolve(context, name) {
            Ok(path) => path,
            Err(error) => {
                if !quiet {
                    context.error(format_args!("{}: {}", quoted(name), describe(&error)));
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
