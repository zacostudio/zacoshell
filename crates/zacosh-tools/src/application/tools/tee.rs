//! `tee`: 표준 입력을 표준 출력과 파일들에 함께 쓴다.

use std::io::{self, Write};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::descriptor::{self, Opened};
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
    // 표준 출력이나 표준 오류를 가리키는 이름(`/dev/stderr`)은 파일로 열지 않고 그 흐름에 쓴다.
    let mut files: Vec<(&str, Option<Box<dyn Write>>)> = Vec::new();
    for name in &parsed.operands {
        if standard(context, name).is_some() {
            files.push((name, None));
            continue;
        }
        match context.files.create(&context.resolve(name), how) {
            Ok(file) => files.push((name, Some(file))),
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
            let written = match (&mut file, standard(context, name)) {
                (Some(file), _) => file.write_all(chunk),
                (None, Some(2)) => context.stderr.write_all(chunk),
                (None, _) => context
                    .stdout
                    .write_all(chunk)
                    .and_then(|()| context.stdout.flush()),
            };
            match written {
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

/// 이름이 표준 출력(1)이나 표준 오류(2)를 가리키면 그 번호. 파일이면 여느 파일처럼 이름으로 연다.
fn standard(context: &ToolContext<'_>, name: &str) -> Option<u32> {
    let number = descriptor::number(&context.resolve(name), true)?;
    let shared = matches!(number, 1 | 2)
        && !matches!(
            context.descriptors.opened(number),
            None | Some(Opened::File(_))
        );
    shared.then_some(number)
}
