//! 유스케이스: 쉘 소스를 실행한다 (`zacosh -c "..."`, `zacosh script.sh`, 표준 입력).
//!
//! 소스 전체를 먼저 분석하지만 결과는 bash가 한 줄씩 읽으며 실행한 것과 같다.
//! 뒤쪽에 구문 오류가 있어도 그 앞줄까지의 명령은 실행하고, 그 뒤에 오류를 알린다.

use std::io;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::permission::{self, Intent};
use zacosh_syntax::application::parse_lines_from;

use crate::application::context::{Host, Interrupt, print_error};
use crate::application::executor::Executor;
use crate::domain::model::{CallFrame, ShellState};
use crate::domain::port::read_to_end;
use crate::domain::service::path;

/// 소스가 어디서 왔는지. 오류 메시지의 앞머리가 달라진다.
enum Origin<'a> {
    /// `-c`의 인자.
    CommandString,
    StandardInput,
    Script(&'a str),
}

fn run(
    source: &str,
    origin: Origin<'_>,
    state: &mut ShellState,
    host: Host,
    depth: usize,
) -> ExitStatus {
    // bash와 같은 앞머리: `bash: -c: line 1: ...`, `script.sh: line 1: ...`, `bash: line 1: ...`
    // 쉘 자신의 이름 자리에는 bash처럼 `$0`를 쓴다.
    let shell_name = state.shell_name.clone();
    let (name, syntax_prefix) = match origin {
        Origin::CommandString => (shell_name.as_str(), format!("{shell_name}: -c: ")),
        Origin::StandardInput => (shell_name.as_str(), format!("{shell_name}: ")),
        Origin::Script(path) => (path, format!("{path}: ")),
    };
    let frame = Frame {
        name,
        syntax_prefix,
        fixed_line: None,
        line_base: 0,
    };
    if let Origin::Script(path) = origin {
        state.frames.push(CallFrame {
            function: None,
            source: path.to_string(),
            line: 0,
            sourced: false,
        });
    }
    let result = execute(source, &frame, state, host, depth);
    // 쉘이 끝나는 자리다. `EXIT` 트랩을 실행한다.
    Executor::new(state, host, name, depth).conclude(result)
}

/// 소스를 실행하는 자리.
pub(crate) struct Frame<'a> {
    /// 실행 오류 앞에 붙는 이름.
    pub name: &'a str,
    /// 구문 오류 앞에 붙는 말 (`zacosh: -c: `).
    pub syntax_prefix: String,
    /// 있으면 안의 모든 명령이 이 줄에서 실행된 것으로 본다 (`eval`).
    pub fixed_line: Option<usize>,
    /// 소스의 첫 줄 번호 - 1. 구문 오류의 줄 번호가 여기서부터 센 것이 된다 (`eval`이 있는 줄 - 1).
    pub line_base: usize,
}

/// 소스를 지금 쉘 상태에서 실행한다. `exit`, `return` 같은 사건은 부른 쪽으로 넘긴다.
///
/// bash처럼 구문 오류가 난 줄 앞까지의 명령은 실행하고, 그 뒤에 오류를 알린다.
pub(crate) fn execute(
    source: &str,
    frame: &Frame<'_>,
    state: &mut ShellState,
    host: Host,
    depth: usize,
) -> Result<ExitStatus, Interrupt> {
    let parsed = parse_lines_from(source, frame.line_base + 1);
    for warning in &parsed.warnings {
        print_error(state, format_args!("{}: {warning}", frame.name));
    }
    let mut executor = Executor::new(state, host, frame.name, depth);
    executor.fixed_line = frame.fixed_line;
    let status = executor.run_program(&parsed.program)?;
    let Some(error) = parsed.error else {
        return Ok(status);
    };
    let source_line = source
        .lines()
        .nth(error.line.saturating_sub(frame.line_base + 1));
    if state.interactive {
        // 대화형 쉘은 bash처럼 줄 번호도 문제의 줄도 보이지 않는다.
        let message = format!("{}: {}", state.shell_name, error.message);
        print_error(state, message);
        state.last_status = ExitStatus::SHELL_ERROR;
        return Ok(ExitStatus::SHELL_ERROR);
    }
    let prefix = &frame.syntax_prefix;
    print_error(state, format_args!("{prefix}{error}"));
    if error.show_source
        && let Some(source_line) = source_line
    {
        print_error(
            state,
            format_args!("{prefix}line {}: `{source_line}'", error.line),
        );
    }
    state.last_status = ExitStatus::SHELL_ERROR;
    Ok(ExitStatus::SHELL_ERROR)
}

/// 파일 내용을 소스 문자열로 바꾼다. UTF-8 BOM은 떼고, UTF-8이 아닌 바이트도 잃지 않는다.
pub(crate) fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    zacosh_kernel::domain::raw_bytes::text(bytes)
}

/// `zacosh -c "명령 문자열"`.
pub fn run_command_string(script: &str, state: &mut ShellState, host: Host) -> ExitStatus {
    run(script, Origin::CommandString, state, host, 0)
}

/// 쉘이 스스로 읽는 파일의 내용. 이 쉘의 사용자가 읽을 수 있는 것이어야 한다.
pub(crate) fn read(path: &str, state: &ShellState, host: Host) -> io::Result<Vec<u8>> {
    let (world, who) = (permission::world(), state.identity());
    let target = world.readable(&who, path)?;
    host.files.read_judged(&target, &|stored, file| {
        Ok(world.judge(&who, &target, stored, file, Intent::READ)?)
    })
}

/// `zacosh script.sh`. 파일을 읽지 못하면 bash처럼 오류를 내고 127로, 읽을 권한이 없으면 126으로 끝낸다.
pub fn run_script_file(path: &str, state: &mut ShellState, host: Host) -> ExitStatus {
    let file = path::resolve(state.directory(), path);
    match read(&file, state, host) {
        Ok(bytes) => run(&decode(&bytes), Origin::Script(path), state, host, 0),
        Err(error) => {
            let reason = describe(&error);
            print_error(state, format_args!("zacosh: {path}: {reason}"));
            ExitStatus::new(match error.kind() {
                io::ErrorKind::PermissionDenied => 126,
                _ => 127,
            })
        }
    }
}

/// 명령으로 불린 스크립트 파일을 실행한다. 파일을 읽지 못하면 그 까닭을 준다.
pub(crate) fn run_file(
    path: &str,
    state: &mut ShellState,
    host: Host,
    depth: usize,
) -> io::Result<ExitStatus> {
    let bytes = read(path, state, host)?;
    Ok(run(
        &decode(&bytes),
        Origin::Script(path),
        state,
        host,
        depth,
    ))
}

/// 표준 입력을 끝까지 읽어 실행한다.
pub fn run_standard_input(state: &mut ShellState, host: Host) -> ExitStatus {
    let input = match state.descriptors.get(0) {
        Some(stream) => read_to_end(&**stream),
        None => Ok(Vec::new()),
    };
    match input {
        Ok(bytes) => run(&decode(&bytes), Origin::StandardInput, state, host, 0),
        Err(error) => {
            print_error(
                state,
                format_args!("zacosh: cannot read standard input: {}", describe(&error)),
            );
            ExitStatus::SHELL_ERROR
        }
    }
}
