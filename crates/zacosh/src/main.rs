use std::process::ExitCode;
use std::thread;

use zacosh::{Invocation, SHELL_STACK_SIZE};

fn main() -> ExitCode {
    // 처음 쓸 때 올리는 DLL이 있다 (`build.rs`). 다른 일을 하기 전에 찾는 곳부터 정한다.
    zacosh::restrict_libraries();
    let mut descriptors = Vec::new();
    // 유니코드로 표현할 수 없는 인자는 대체 문자로 바뀐다.
    let mut arguments = std::env::args_os().map(|text| text.to_string_lossy().into_owned());
    if let Some(program) = arguments.next() {
        let arguments: Vec<String> = arguments.collect();
        // Linux 프로그램을 실행하라고 불렸다. 쉘이 자기 자신을 이렇게 다시 띄운다.
        match arguments.first().map(String::as_str) {
            Some("--linux-exec") => {
                let name = arguments.get(1).cloned().unwrap_or_default();
                return ExitCode::from(zacosh::linux::execute(&name, &arguments[1..]));
            }
            // 쉘이 쓰는 꼴: 프로그램이 불린 이름을 따로 준다.
            Some("--linux-exec-as") if arguments.len() >= 3 => {
                return ExitCode::from(zacosh::linux::execute(&arguments[1], &arguments[2..]));
            }
            // Linux 프로그램의 `fork`가 만든 자식.
            Some("--linux-fork") => {
                return ExitCode::from(zacosh::linux::resume(&arguments[1..]));
            }
            _ => {}
        }
        // 띄운 쪽이 물려준 3번부터의 파일 (`zacosh -c 'echo x >&3' 3> 파일`). 다른 것을 띄우기 전에 받아야 한다.
        descriptors = zacosh::accept_descriptors();
        // `sudo`가 `root`의 권한을 얻는 길: 전달자, 도우미, 작업자.
        if matches!(
            arguments.first().map(String::as_str),
            Some("--setuid" | "--sudo-helper" | "--sudo-worker")
        ) {
            // 작업자는 도구(`sudo` 아래의 `dnf` 등)를 실행하므로 스택이 큰 스레드에서 한다.
            let work = thread::Builder::new()
                .name("authority".to_string())
                .stack_size(SHELL_STACK_SIZE)
                .spawn(move || zacosh::run_for_authority(&arguments));
            return match work.map(thread::JoinHandle::join) {
                Ok(Ok(code)) => ExitCode::from(code.unwrap_or(1)),
                _ => ExitCode::from(101),
            };
        }
        // 설치 파일로 불렸다.
        if let Some(code) = zacosh::run_as_setup(&program, &arguments) {
            return ExitCode::from(code);
        }
        // 도구가 돌리는 스크립트의 서브쉘: 도구의 이름(`xargs.exe`)으로 떴어도 쉘이다.
        if arguments.first().map(String::as_str) == Some(zacosh::SUBSHELL_OPTION) {
            return shell(descriptors);
        }
        // 도구로 불렸다. Ctrl+C는 Windows의 기본 동작대로 프로세스를 끝낸다.
        // 깊이 되부르는 도구(`awk`의 함수, `find`)가 있으므로 쉘처럼 스택이 큰 스레드에서 실행한다.
        let tool = thread::Builder::new()
            .name("tool".to_string())
            .stack_size(SHELL_STACK_SIZE)
            .spawn({
                let descriptors = descriptors.clone();
                move || zacosh::run_as_tool(&program, &arguments, &descriptors)
            });
        match tool.map(thread::JoinHandle::join) {
            Ok(Ok(Some(status))) => return ExitCode::from(status.code()),
            Ok(Ok(None)) => {}
            Ok(Err(_)) => return ExitCode::from(101),
            Err(error) => {
                eprintln!(
                    "zacosh: failed to start the tool thread: {}",
                    zacosh_kernel::domain::io_text::describe(&error)
                );
                return ExitCode::from(2);
            }
        }
    }
    shell(descriptors)
}

/// 쉘로 돈다.
fn shell(descriptors: Vec<(u32, zacosh::Descriptor)>) -> ExitCode {
    zacosh::handle_console_events();
    // 쉘이 끝날 때까지 쥐고 있다가 원래 코드 페이지로 되돌린다.
    let _console = zacosh::utf8_console();
    let shell = thread::Builder::new()
        .name("shell".to_string())
        .stack_size(SHELL_STACK_SIZE)
        .spawn(move || run_shell(descriptors));
    match shell.map(thread::JoinHandle::join) {
        Ok(Ok(code)) => ExitCode::from(code),
        // 쉘 스레드가 패닉했다. 패닉 메시지는 이미 표준 오류로 나갔다.
        Ok(Err(_)) => ExitCode::from(101),
        Err(error) => {
            eprintln!(
                "zacosh: failed to start the shell thread: {}",
                zacosh_kernel::domain::io_text::describe(&error)
            );
            ExitCode::from(2)
        }
    }
}

fn run_shell(descriptors: Vec<(u32, zacosh::Descriptor)>) -> u8 {
    // 유니코드로 표현할 수 없는 인자와 환경 변수는 대체 문자로 바뀐다.
    let lossy = |text: std::ffi::OsString| text.to_string_lossy().into_owned();
    let arguments: Vec<String> = std::env::args_os().skip(1).map(lossy).collect();
    zacosh::install_mounts();
    let mut environment = std::env::vars_os()
        .map(|(name, value)| (lossy(name), lossy(value)))
        .collect();
    zacosh::add_tools_to_path(&mut environment);
    let directory = match std::env::current_dir() {
        Ok(directory) => directory.to_string_lossy().into_owned(),
        Err(error) => {
            eprintln!(
                "zacosh: cannot determine the current directory: {}",
                zacosh_kernel::domain::io_text::describe(&error)
            );
            return 2;
        }
    };
    let stdio = match zacosh::standard_streams() {
        Ok(stdio) => stdio,
        Err(error) => {
            eprintln!(
                "zacosh: cannot open the standard streams: {}",
                zacosh_kernel::domain::io_text::describe(&error)
            );
            return 2;
        }
    };
    zacosh::run(Invocation {
        arguments: &arguments,
        environment,
        directory,
        process_id: std::process::id(),
        owns_process: true,
        stdio,
        descriptors,
    })
    .code()
}
