//! `whoami`: 사용자 이름을 보여 준다.

use std::io;

use zacosh_kernel::domain::ExitStatus;

use super::unix;
use crate::application::{Tool, ToolContext};
use crate::domain::options::Mode;

pub(crate) const TOOL: Tool = Tool {
    name: "whoami",
    run,
    help: "\
Usage: whoami [OPTION]...
Print the user name associated with the current effective user ID.
Same as id -un.

      --help     display this help and exit
      --version  output version information and exit
",
    usage_status: 1,
};

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(&[], arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    if let Some(extra) = parsed.operands.first() {
        return Ok(context.usage_error(format_args!("extra operand '{extra}'")));
    }
    let user = unix::user(context);
    context.stdout.write_all(format!("{user}\n").as_bytes())?;
    Ok(ExitStatus::SUCCESS)
}
