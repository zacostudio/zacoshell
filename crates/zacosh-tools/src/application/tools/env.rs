//! `env`: 환경 변수를 바꿔서 명령을 실행하거나, 환경 변수를 보여 준다.

use std::io;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use crate::application::{Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "env",
    run,
    help: "\
Usage: env [OPTION]... [-] [NAME=VALUE]... [COMMAND [ARG]...]
Set each NAME to VALUE in the environment and run COMMAND.
If no COMMAND, print the resulting environment.

  -i, --ignore-environment  start with an empty environment
  -0, --null           end each output line with NUL, not newline
  -u, --unset=NAME     remove variable from the environment
  -C, --chdir=DIR      change working directory to DIR
      --help           display this help and exit
      --version        output version information and exit

A mere - implies -i.
",
    usage_status: 125,
};

const SPECS: &[Spec] = &[
    Spec::new("i", "ignore-environment"),
    Spec::new("0", "null"),
    Spec::new("u", "unset").value(),
    Spec::new("C", "chdir").value(),
];

/// Windows처럼 이름의 대소문자를 가리지 않고 변수를 찾는다.
fn position(environment: &[(String, String)], name: &str) -> Option<usize> {
    environment
        .iter()
        .position(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::STOP_AT_OPERAND)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let mut operands = parsed.operands.as_slice();
    let mut clear = parsed.has("ignore-environment");
    if operands.first().is_some_and(|first| first == "-") {
        clear = true;
        operands = &operands[1..];
    }
    let mut environment: Vec<(String, String)> = if clear {
        // 누구로 도는가는 환경을 비워도 그대로다 (유닉스에서 사용자 번호는 환경 변수가 아니다).
        let mut kept = Vec::new();
        zacosh_kernel::domain::account::mark(
            &mut kept,
            zacosh_kernel::domain::account::effective(context.environment),
        );
        kept
    } else {
        context.environment.to_vec()
    };
    // 누구로 도는가(`ZACOSH_EUID`)는 `root`만 바꾼다: 유닉스에서 사용자 번호는 환경 변수가 아니다.
    let who = zacosh_kernel::domain::account::effective(context.environment);
    let own = |name: &str| {
        who != zacosh_kernel::domain::account::ROOT
            && name.eq_ignore_ascii_case(zacosh_kernel::domain::account::VARIABLE)
    };
    for (key, value) in &parsed.options {
        if let ("unset", Some(name)) = (*key, value) {
            if name.is_empty() || name.contains('=') {
                return Ok(
                    context.usage_error(format_args!("cannot unset '{name}': Invalid argument"))
                );
            }
            if let Some(at) = position(&environment, name) {
                environment.remove(at);
            }
        }
    }
    // 앞쪽의 `이름=값`들은 환경에 넣는다. 그렇지 않은 첫 인자부터가 명령이다.
    while let Some((name, value)) = operands.first().and_then(|first| first.split_once('=')) {
        if name.is_empty() {
            break;
        }
        if !own(name) {
            match position(&environment, name) {
                Some(at) => environment[at] = (name.to_string(), value.to_string()),
                None => environment.push((name.to_string(), value.to_string())),
            }
        }
        operands = &operands[1..];
    }

    let directory = match parsed.value("chdir") {
        Some(directory) => {
            let path = context.resolve(directory);
            match context.files.metadata(&path) {
                Ok(metadata) if metadata.is_directory() => path,
                found => {
                    let reason = match found {
                        Ok(_) => "Not a directory".to_string(),
                        Err(error) => describe(&error),
                    };
                    context.error(format_args!(
                        "cannot change directory to '{directory}': {reason}"
                    ));
                    return Ok(ExitStatus::new(125));
                }
            }
        }
        None => context.directory.to_string(),
    };

    if operands.is_empty() {
        if parsed.has("chdir") {
            return Ok(context.usage_error(format_args!("must specify command with --chdir (-C)")));
        }
        let end = if parsed.has("null") { "\0" } else { "\n" };
        for (name, value) in &environment {
            write!(context.stdout, "{name}={value}{end}")?;
        }
        return Ok(ExitStatus::SUCCESS);
    }
    if parsed.has("null") {
        return Ok(context.usage_error(format_args!("cannot specify --null (-0) with command")));
    }
    match context.run_command(operands, &environment, &directory, false)? {
        Some(status) => Ok(status),
        None => {
            context.error(format_args!("'{}': No such file or directory", operands[0]));
            Ok(ExitStatus::new(127))
        }
    }
}
