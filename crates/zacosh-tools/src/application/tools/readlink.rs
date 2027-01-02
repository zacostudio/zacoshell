//! `readlink`: 링크에 적힌 것이나 링크를 모두 따라간 절대 경로를 적는다.

use std::io;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use super::ls::quoted;
use super::realpath::{Existence, Links, canonicalize};
use super::transfer;
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "readlink",
    run,
    help: "\
Usage: readlink [OPTION]... FILE...
Print value of a symbolic link or canonical file name

  -f, --canonicalize            canonicalize by following every symlink in
                                every component of the given name recursively;
                                all but the last component must exist
  -e, --canonicalize-existing   canonicalize by following every symlink in
                                every component of the given name recursively,
                                all components must exist
  -m, --canonicalize-missing    canonicalize by following every symlink in
                                every component of the given name recursively,
                                without requirements on components existence
  -n, --no-newline              do not output the trailing delimiter
  -q, --quiet
  -s, --silent                  suppress most error messages (on by default)
  -v, --verbose                 report error messages
  -z, --zero                    end each output line with NUL, not newline
      --help     display this help and exit
      --version  output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("f", "canonicalize"),
    Spec::new("e", "canonicalize-existing"),
    Spec::new("m", "canonicalize-missing"),
    Spec::new("n", "no-newline"),
    Spec::new("q", "quiet"),
    Spec::new("s", "silent"),
    Spec::new("v", "verbose"),
    Spec::new("z", "zero"),
];

/// 링크에 적힌 그대로. 링크가 아니면 오류다. `링크/`는 링크가 아니라 그것이 가리키는 디렉터리의 이름이다.
fn written(context: &ToolContext<'_>, name: &str) -> io::Result<String> {
    if name.is_empty() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let path = context.resolve(name);
    if transfer::look(context, &path)?.is_link() {
        context.files.read_link(&path)
    } else {
        Err(io::ErrorKind::InvalidInput.into())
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
    let (mut existence, mut verbose) = (None, false);
    for (key, _) in &parsed.options {
        match *key {
            "canonicalize" => existence = Some(Existence::Parent),
            "canonicalize-existing" => existence = Some(Existence::All),
            "canonicalize-missing" => existence = Some(Existence::None),
            "quiet" | "silent" => verbose = false,
            "verbose" => verbose = true,
            _ => {}
        }
    }
    let mut end = if parsed.has("zero") { "\0" } else { "\n" };
    if parsed.has("no-newline") {
        if parsed.operands.len() > 1 {
            context.error(format_args!(
                "ignoring --no-newline with multiple arguments"
            ));
        } else {
            end = "";
        }
    }
    let mut status = ExitStatus::SUCCESS;
    for name in &parsed.operands {
        let found = match existence {
            Some(existence) => canonicalize(context, name, existence, Links::Resolve),
            None => written(context, name),
        };
        match found {
            Ok(text) => write!(context.stdout, "{text}{end}")?,
            Err(error) => {
                if verbose {
                    context.error(format_args!("{}: {}", quoted(name), describe(&error)));
                }
                status = FAILURE;
            }
        }
    }
    Ok(status)
}
