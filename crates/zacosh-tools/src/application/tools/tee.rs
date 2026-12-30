//! `tee`: 표준 입력을 표준 출력과 파일들에 함께 쓴다.

use std::io::{self, Write};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::port::Create;

pub(crate) const TOOL: Tool = Tool {
    name: "tee",
    run,
    help: "\
Usage: tee [OPTION]... [FILE]...
Copy standard input to each FILE, and also to standard output.

  -a, --append              append to the given FILEs, do not overwrite
  -i, --ignore-interrupts   (ignored)
  -p                        (ignored)
      --help                display this help and exit
      --version             output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("a", "append"),
    Spec::new("i", "ignore-interrupts"),
    Spec::short("p"),
];

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let how = if parsed.has("append") {
        Create::Append
    } else {
        Create::Truncate
    };
    let mut status = ExitStatus::SUCCESS;
    let mut files: Vec<(&str, Box<dyn Write>)> = Vec::new();
    for name in &parsed.operands {
        match context.files.create(&context.resolve(name), how) {
            Ok(file) => files.push((name, file)),
            Err(error) => {
                context.error(format_args!("{name}: {}", describe(&error)));
                status = FAILURE;
            }
        }
    }
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let count = match context.stdin.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) => {
                context.error(format_args!("read error: {}", describe(&error)));
                return Ok(FAILURE);
            }
        };
        let chunk = &buffer[..count];
        // 받은 대로 바로 내보낸다. 뒤따르는 프로그램이 기다리지 않게 한다.
        context.stdout.write_all(chunk)?;
        context.stdout.flush()?;
        let mut kept = Vec::with_capacity(files.len());
        for (name, mut file) in files {
            match file.write_all(chunk) {
                Ok(()) => kept.push((name, file)),
                Err(error) => {
                    context.error(format_args!("{name}: {}", describe(&error)));
                    status = FAILURE;
                }
            }
        }
        files = kept;
    }
    Ok(status)
}
