//! `yes`: 같은 줄을 끝없이 쓴다.

use std::io;

use zacosh_kernel::domain::ExitStatus;

use crate::application::{Tool, ToolContext};
use crate::domain::options::Mode;

pub(crate) const TOOL: Tool = Tool {
    name: "yes",
    run,
    help: "\
Usage: yes [STRING]...
Repeatedly output a line with all specified STRING(s), or 'y'.

      --help     display this help and exit
      --version  output version information and exit
",
    usage_status: 1,
};

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(&[], arguments, Mode::STOP_AT_OPERAND)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let mut line = if parsed.operands.is_empty() {
        "y".to_string()
    } else {
        parsed.operands.join(" ")
    };
    line.push('\n');
    // 한 번에 여러 줄씩 쓴다.
    let block = line.repeat((8192 / line.len()).max(1));
    // 받는 쪽이 닫히거나 중단 요청이 오면 쓰기가 실패해 끝난다.
    loop {
        context.stdout.write_all(block.as_bytes())?;
    }
}
