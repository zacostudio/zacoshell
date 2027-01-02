//! 도구 컨텍스트를 쉘에 잇는다.

use std::io::{self, IsTerminal, Read, Write};
use std::os::windows::io::{AsHandle, AsRawHandle};

use zacosh_execution::application::{ToolCall, ToolCommand, Tools};
use zacosh_execution::domain::port::Descriptor;
use zacosh_execution::infrastructure::win32_stream::Win32Stream;
use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::descriptor::Opened;
use zacosh_tools::domain::port::Descriptors;
use zacosh_tools::infrastructure::SYSTEM;
use zacosh_tools::interface::multicall::{self, CommandRequest, Commands, Invocation, Standard};

/// 쉘에 함께 들어 있는 도구 세트.
pub struct Bundled;

impl Tools for Bundled {
    fn names(&self) -> Vec<&'static str> {
        multicall::names().collect()
    }

    fn has(&self, name: &str) -> bool {
        multicall::has(name)
    }

    fn run(&self, name: &str, call: ToolCall<'_>) -> Option<ExitStatus> {
        multicall::run(
            name,
            Invocation {
                arguments: call.arguments,
                standard: Standard {
                    stdin: call.stdin,
                    stdout: call.stdout,
                    stderr: call.stderr,
                    stdin_terminal: call.stdin_terminal,
                    stdout_terminal: call.stdout_terminal,
                    stdin_size: call.stdin_size,
                    touch_stdout: call.touch_stdout,
                    descriptors: &Held(call.descriptors),
                    interrupted: call.interrupted,
                    commands: &ShellCommands(call.run),
                },
                system: SYSTEM,
                directory: call.directory,
                environment: call.environment,
            },
        )
    }
}

/// 도구가 이름으로 찾는 fd들.
struct Held<'a>(&'a [(u32, Descriptor)]);

impl Held<'_> {
    fn find(&self, number: u32) -> Option<&Descriptor> {
        let (_, stream) = self.0.iter().find(|(held, _)| *held == number)?;
        Some(stream)
    }

    fn shared(&self, number: u32) -> io::Result<Box<Shared>> {
        let stream = self.find(number).ok_or(io::ErrorKind::NotFound)?;
        Ok(Box::new(Shared(stream.clone())))
    }
}

impl Descriptors for Held<'_> {
    fn numbers(&self) -> Vec<u32> {
        self.0.iter().map(|(number, _)| *number).collect()
    }

    fn opened(&self, number: u32) -> Option<Opened> {
        self.find(number).map(|stream| stream.opened())
    }

    fn reader(&self, number: u32) -> io::Result<Box<dyn Read>> {
        Ok(self.shared(number)?)
    }

    fn writer(&self, number: u32) -> io::Result<Box<dyn Write>> {
        Ok(self.shared(number)?)
    }
}

/// 쉘과 함께 쓰는 스트림.
struct Shared(Descriptor);

impl Read for Shared {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer)
    }
}

impl Write for Shared {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// 쉘 안에서 도는 도구가 부탁한 명령은 쉘이 실행한다.
struct ShellCommands<'a>(&'a dyn Fn(ToolCommand<'_>) -> Option<ExitStatus>);

impl Commands for ShellCommands<'_> {
    fn run(&self, request: CommandRequest<'_>) -> Option<ExitStatus> {
        (self.0)(for_shell(request))
    }
}

/// 도구의 부탁을 쉘이 받는 꼴로 옮긴다.
fn for_shell(request: CommandRequest<'_>) -> ToolCommand<'_> {
    ToolCommand {
        arguments: request.arguments,
        environment: request.environment,
        directory: request.directory,
        null_input: request.null_input,
        shell: request.shell,
        input: request.input,
        capture: request.capture,
        limit: request
            .limit
            .map(|limit| zacosh_execution::application::ToolLimit {
                after: limit.after,
                signal: limit.signal,
                kill_after: limit.kill_after,
                expired: limit.expired,
                killed: limit.killed,
            }),
        process: request.process,
    }
}

/// 실행 파일로 불린 도구가 쉘 명령줄을 실행할 때 쓸 쉘: 이 도구와 함께 놓인 `zacosh`.
fn own_shell() -> Option<std::path::PathBuf> {
    let executable = std::env::current_exe().ok()?;
    // `root`의 권한을 쥐고 있으면 옆에 놓인 다른 파일이 아니라 자기 자신만 쓴다.
    if zacosh_tools::infrastructure::win32_authority::held() {
        return Some(executable);
    }
    let directory = executable.parent()?;
    [
        directory.join("sh.exe"),
        directory.join("zacosh.exe"),
        directory.parent()?.join("zacosh.exe"),
    ]
    .into_iter()
    .find(|candidate| candidate.is_file())
}

/// 실행 파일로 불린 도구가 부탁한 명령을 실행한다.
///
/// `PATH`가 쉘의 꼴(`/usr/bin:/c/…`)이면 Linux 프로그램(`make`)이나 이 쉘에서 온 것이다. 쉘이 찾는 것과 같은
/// 프로그램이 돌도록 쉘의 규칙으로 찾고 실행한다: Windows에 맡기면 `.exe`만 찾아서 `/usr/bin`의 Linux 프로그램을
/// 지나친다. Windows 꼴이면 Windows 프로그램이 부른 것이라 Windows의 규칙대로 새 프로세스로 실행한다.
struct ProcessCommands<'a> {
    name: &'a str,
    descriptors: &'a [(u32, Descriptor)],
    /// 쉘의 규칙으로 실행할 때 쓰는 쉘 상태. 처음 쓸 때 만든다.
    state: std::cell::OnceCell<zacosh_execution::application::ShellState>,
}

/// 쉘의 규칙으로 찾을 부탁인가. 부탁한 환경에 `PATH`가 없거나 비었으면 이 프로세스가 받은 것의 꼴을 본다.
fn by_rules_of_the_shell(environment: &[(String, String)]) -> bool {
    use zacosh_kernel::domain::vpath::is_windows_list;
    let asked = environment
        .iter()
        .find(|(name, value)| name.eq_ignore_ascii_case("PATH") && !value.is_empty());
    match asked {
        Some((_, list)) => !is_windows_list(list),
        None => std::env::var_os("PATH")
            .is_some_and(|list| !list.is_empty() && !is_windows_list(&list.to_string_lossy())),
    }
}

impl Commands for ProcessCommands<'_> {
    fn run(&self, request: CommandRequest<'_>) -> Option<ExitStatus> {
        use std::process::{Command, Stdio};
        let mounts = zacosh_kernel::domain::vpath::mounts();
        // 쉘이 스스로 하는 명령(`true`, `pwd` 등)은 프로그램으로는 없다. 함께 놓인 쉘에게 시킨다.
        let by_shell = !request.shell
            && request.arguments.first().is_some_and(|name| {
                zacosh_tools::application::SHELL_PROGRAMS.contains(&name.as_str())
            });
        // `root`의 권한을 쥐고 있으면 도구와 쉘은 도구 폴더의 파일(사용자가 고칠 수 있다)이 아니라 이 실행
        // 파일로 실행한다.
        let held = zacosh_tools::infrastructure::win32_authority::held();
        let own_name = (held && !request.shell)
            .then(|| request.arguments.first())
            .flatten()
            .and_then(|first| {
                let name = first.rsplit('/').next().unwrap_or(first);
                let in_tools = !first.contains('/')
                    || mounts
                        .to_windows(first)
                        .rsplit_once('/')
                        .is_some_and(|(folder, _)| folder.eq_ignore_ascii_case(&mounts.tools));
                (in_tools && mounts.names_tool(name)).then(|| name.to_string())
            });
        if !request.shell && own_name.is_none() && by_rules_of_the_shell(request.environment) {
            use zacosh_execution::application::executor;
            let state = self
                .state
                .get_or_init(|| executor::standalone(self.name, self.descriptors));
            return executor::run_for_standalone(state, crate::host(), for_shell(request));
        }
        let mut command = if let Some(name) = own_name {
            let mut command = Command::new(own_shell()?);
            if matches!(name.as_str(), "sh" | "bash" | "zacosh") {
                command.args(&request.arguments[1..]);
            } else {
                command
                    .args(["-c", "\"$0\" \"$@\"", &name])
                    .args(&request.arguments[1..]);
            }
            command
        } else if by_shell {
            let mut command = Command::new(own_shell()?);
            command
                .args(["-c", "\"$0\" \"$@\""])
                .args(request.arguments);
            command
        } else if request.shell {
            // 명령줄은 다른 쉘이 아니라 함께 놓인 이 쉘이 읽는다. 그 쉘은 가상 경로를 안다.
            let mut command = Command::new(own_shell()?);
            command.arg("-c").args(request.arguments);
            command
        } else {
            // 띄울 프로그램은 가상 경로를 모른다고 보고 Windows 경로로 바꿔 넘긴다.
            let arguments = mounts.arguments_to_windows(request.arguments);
            let (program, arguments) = arguments.split_first()?;
            let mut command = Command::new(mounts.to_windows(program));
            command.args(arguments);
            command
        };
        command
            .env_clear()
            .envs(mounts.environment_to_windows(request.environment, true))
            .current_dir(mounts.to_windows(request.directory));
        if request.null_input {
            command.stdin(Stdio::null());
        }
        if request.input.is_some() {
            command.stdin(Stdio::piped());
        }
        if request.capture.is_some() {
            command.stdout(Stdio::piped());
        }
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
            Err(_) => return Some(ExitStatus::new(126)),
        };
        if let Some(process) = request.process {
            process.set(child.id());
        }
        let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
        std::thread::scope(|scope| {
            // 쓰는 일과 읽는 일을 함께 해야 서로 막히지 않는다.
            if let (Some(mut stdin), Some(bytes)) = (stdin, request.input) {
                scope.spawn(move || {
                    // 명령이 다 읽지 않고 끝나도 괜찮다.
                    let _ = stdin.write_all(bytes);
                });
            }
            if let (Some(mut stdout), Some(output)) = (stdout, request.capture) {
                let _ = stdout.read_to_end(output);
            }
        });
        if let Some(limit) = request.limit {
            // 시간 제한: 때가 되면 프로세스를 끝낸다. Windows에는 신호가 없어 어느 신호든 강제 종료다.
            let started = std::time::Instant::now();
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        return Some(ExitStatus::new(status.code().unwrap_or(1) as u8));
                    }
                    Ok(None) => {}
                    Err(_) => return Some(ExitStatus::new(126)),
                }
                if !limit.after.is_zero() && started.elapsed() >= limit.after {
                    limit
                        .expired
                        .store(true, std::sync::atomic::Ordering::SeqCst);
                    let _ = child.kill();
                    let _ = child.wait();
                    return Some(ExitStatus::new(128 + limit.signal));
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        match child.wait() {
            // Windows의 종료 코드는 32비트다. 쉘처럼 아래 8비트만 쓴다.
            Ok(status) => Some(ExitStatus::new(status.code().unwrap_or(1) as u8)),
            Err(_) => Some(ExitStatus::new(126)),
        }
    }
}

/// 실행 파일이 도구 이름으로 불렸을 때: 프로세스의 표준 입출력, 현재 디렉터리, 환경 변수로 도구를 실행한다.
pub fn run_standalone(
    program: &str,
    arguments: &[String],
    descriptors: &[(u32, Descriptor)],
) -> Option<ExitStatus> {
    let name = multicall::invoked_as(program)?;
    crate::install_mounts();
    let lossy = |text: std::ffi::OsString| text.to_string_lossy().into_owned();
    let environment: Vec<(String, String)> = std::env::vars_os()
        .map(|(name, value)| (lossy(name), lossy(value)))
        .collect();
    zacosh_linux::infrastructure::machine::publish(zacosh_kernel::domain::account::effective(
        &environment,
    ));
    run_named(name, arguments, &environment, descriptors)
}

/// 이 프로세스의 표준 입력이나 표준 출력이 가리키는 것.
fn standard_file(standard: &impl AsHandle) -> io::Result<Descriptor> {
    let handle = standard.as_handle();
    // 닫힌 채로 받았으면(`<&-`) 핸들이 비어 있다. 표준 라이브러리는 그것도 탈 없이 베껴 주는데, 그것을 명령에게 물려주면
    // 명령이 뜨지 못한다. 쉘에서 닫은 것처럼 없는 것으로 친다.
    if handle.as_raw_handle().is_null() {
        return Err(io::ErrorKind::NotFound.into());
    }
    Ok(Win32Stream::from_file(handle.try_clone_to_owned()?.into()))
}

/// 이 프로세스의 표준 입출력과 현재 디렉터리로, 주어진 환경에서 도구를 실행한다. `descriptors`는 fd 3 이상이다.
pub fn run_named(
    name: &str,
    arguments: &[String],
    environment: &[(String, String)],
    descriptors: &[(u32, Descriptor)],
) -> Option<ExitStatus> {
    let directory = match std::env::current_dir() {
        Ok(directory) => {
            zacosh_kernel::domain::vpath::mounts().to_virtual(&directory.to_string_lossy())
        }
        Err(error) => {
            eprintln!(
                "{name}: cannot determine the current directory: {}",
                zacosh_kernel::domain::io_text::describe(&error)
            );
            return Some(ExitStatus::new(2));
        }
    };
    let (stdin, stdout, stderr) = (io::stdin(), io::stdout(), io::stderr());
    let (stdin_terminal, stdout_terminal) = (stdin.is_terminal(), stdout.is_terminal());
    let held: Vec<(u32, Descriptor)> = [
        (0, standard_file(&stdin)),
        (1, standard_file(&stdout)),
        (2, standard_file(&stderr)),
    ]
    .into_iter()
    .filter_map(|(number, stream)| Some((number, stream.ok()?)))
    .chain(descriptors.iter().cloned())
    .collect();
    multicall::run(
        name,
        Invocation {
            arguments,
            standard: Standard {
                stdin: &mut stdin.lock(),
                stdout: &mut stdout.lock(),
                stderr: &mut stderr.lock(),
                stdin_terminal,
                stdout_terminal,
                stdin_size: &|| standard_file(&io::stdin()).ok()?.file_size(),
                touch_stdout: &|accessed, modified| {
                    standard_file(&io::stdout())?.set_times(accessed, modified)
                },
                descriptors: &Held(&held),
                interrupted: &|| false,
                commands: &ProcessCommands {
                    name,
                    descriptors: &held,
                    state: std::cell::OnceCell::new(),
                },
            },
            system: SYSTEM,
            directory: &directory,
            environment,
        },
    )
}
