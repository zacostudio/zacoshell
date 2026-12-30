//! `hostname`: 이 컴퓨터의 이름을 보여 준다.

use std::io;

use zacosh_kernel::domain::ExitStatus;

use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "hostname",
    run,
    help: "\
Usage: hostname [NAME]
  or:  hostname OPTION
Print or set the hostname of the current system.

      --help     display this help and exit
      --version  output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("s", "short"),
    Spec::new("f", "fqdn"),
    Spec::long("long"),
];

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    if !parsed.operands.is_empty() {
        // 이름을 바꾸는 것은 Windows를 바꾸는 일이라 하지 않는다.
        context.error(format_args!("you must be root to change the host name"));
        return Ok(FAILURE);
    }
    let name = context.machine.host_name();
    let shown = if parsed.has("short") {
        name.split('.').next().unwrap_or(&name)
    } else {
        &name
    };
    context.stdout.write_all(format!("{shown}\n").as_bytes())?;
    Ok(ExitStatus::SUCCESS)
}
