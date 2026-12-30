//! `basename`: 경로에서 디렉터리 부분과 접미사를 뗀다.

use std::io;

use zacosh_kernel::domain::ExitStatus;

use crate::application::{Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::path::base_name;

pub(crate) const TOOL: Tool = Tool {
    name: "basename",
    run,
    help: "\
Usage: basename NAME [SUFFIX]
  or:  basename OPTION... NAME...
Print NAME with any leading directory components removed.
If specified, also remove a trailing SUFFIX.

  -a, --multiple       support multiple arguments and treat each as a NAME
  -s, --suffix=SUFFIX  remove a trailing SUFFIX; implies -a
  -z, --zero           end each output line with NUL, not newline
      --help           display this help and exit
      --version        output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("a", "multiple"),
    Spec::new("s", "suffix").value(),
    Spec::new("z", "zero"),
];

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let multiple = parsed.has("multiple") || parsed.has("suffix");
    let end = if parsed.has("zero") { "\0" } else { "\n" };
    let (names, suffix) = match parsed.operands.as_slice() {
        [] => return Ok(context.usage_error(format_args!("missing operand"))),
        names if multiple => (names, parsed.value("suffix")),
        [name] => (std::slice::from_ref(name), None),
        [name, suffix] => (std::slice::from_ref(name), Some(suffix.as_str())),
        [_, _, extra, ..] => {
            return Ok(context.usage_error(format_args!("extra operand '{extra}'")));
        }
    };
    for name in names {
        let base = base_name(name);
        // 이름 전체가 접미사와 같으면 떼지 않는다.
        let shown = suffix
            .and_then(|suffix| base.strip_suffix(suffix))
            .filter(|stem| !stem.is_empty())
            .unwrap_or(&base);
        write!(context.stdout, "{shown}{end}")?;
    }
    Ok(ExitStatus::SUCCESS)
}
