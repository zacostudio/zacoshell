//! `dirname`: 경로에서 마지막 요소를 뗀다.

use std::io;

use zacosh_kernel::domain::ExitStatus;

use crate::application::{Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::path::directory_name;

pub(crate) const TOOL: Tool = Tool {
    name: "dirname",
    run,
    help: "\
Usage: dirname [OPTION] NAME...
Output each NAME with its last non-slash component and trailing slashes
removed; if NAME contains no slashes, output '.' (the current directory).

  -z, --zero     end each output line with NUL, not newline
      --help     display this help and exit
      --version  output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[Spec::new("z", "zero")];

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    if parsed.operands.is_empty() {
        return Ok(context.usage_error(format_args!("missing operand")));
    }
    let end = if parsed.has("zero") { "\0" } else { "\n" };
    for name in &parsed.operands {
        write!(context.stdout, "{}{end}", directory_name(name))?;
    }
    Ok(ExitStatus::SUCCESS)
}
