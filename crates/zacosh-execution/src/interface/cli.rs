//! 명령줄 진입점: `zacosh` 실행 파일의 인자를 해석해 유스케이스를 호출한다.
//!
//! 형식은 bash를 따른다.
//!
//! ```text
//! zacosh -c 명령문자열 [이름 [인자...]]
//! zacosh [-s] [인자...]              표준 입력에서 읽는다
//! zacosh 스크립트파일 [인자...]
//! zacosh --version | --help
//! ```

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::account;

use crate::application::context::{print_error, print_output};
use crate::application::{
    Descriptor, Host, Session, ShellState, StartupFiles, finish_background, run_command_string,
    run_script_file, run_standard_input,
};

/// 쉘 프로세스가 시작할 때 물려받은 것.
pub struct Startup {
    pub environment: Vec<(String, String)>,
    /// 현재 디렉터리의 절대 경로.
    pub directory: String,
    pub process_id: u32,
    /// 이 프로세스가 곧 이 쉘인가. 시험처럼 다른 프로그램이 제 안에서 쉘을 돌리면 아니다: 그 프로그램의 표준
    /// 핸들을 건드리면 안 된다.
    pub owns_process: bool,
    /// 표준 입력, 표준 출력, 표준 오류.
    pub stdio: [Descriptor; 3],
    /// 띄운 쪽이 물려준 fd 3 이상.
    pub descriptors: Vec<(u32, Descriptor)>,
}

const USAGE: &str = "\
Usage: zacosh [option] ... [script-file [argument ...]]
       zacosh -c command-string [name [argument ...]]
Options:
  -c         read commands from the command string
  -s         read commands from standard input
  --no-logo  do not show the logo when an interactive shell starts
  --init-command line
             run this command line once before the first prompt
  --help     show this help
  --version  show the version";

/// `args`는 프로그램 이름을 뺀 명령줄 인자다.
pub fn run(args: &[String], startup: Startup, host: Host) -> ExitStatus {
    match start(args, startup, host) {
        Start::Finished(status) => status,
        // 줄 편집기가 없다. 표준 입력에서 줄을 읽는다.
        Start::Interactive(session) => session.run_plain(),
    }
}

/// 쉘을 시작한 결과.
pub enum Start {
    /// 스크립트나 명령 문자열을 실행하고 끝났다.
    Finished(ExitStatus),
    /// 대화형 쉘이다. 시작 파일까지 읽었다. 부른 쪽이 줄을 읽어 세션에 넘긴다.
    Interactive(Box<Session>),
}

/// 명령줄을 해석해 쉘을 시작한다. 대화형이 아니면 끝까지 실행한다.
pub fn start(args: &[String], startup: Startup, host: Host) -> Start {
    // `sudo`가 띄운 쉘은 환경 변수로 `root`임을 전해 받는다. Windows의 관리자 권한으로 띄운 쉘도 `root`다.
    let told = startup
        .environment
        .iter()
        .any(|(name, _)| name == account::VARIABLE);
    let (user, mask) = (
        account::effective(&startup.environment),
        zacosh_kernel::domain::permission::mask(&startup.environment),
    );
    let inherited = startup.environment.clone();
    let mut state = ShellState::new(startup.environment, &startup.directory, startup.process_id);
    state.owns_process = startup.owns_process;
    state.adopt_ignored(&inherited);
    state.parent_process_id = host.launcher.parent_id().unwrap_or(0);
    state.uid = if !told && host.launcher.is_elevated() {
        account::ROOT
    } else {
        user
    };
    host.launcher.publish(state.uid);
    state.umask = mask;
    // 쉘이 백그라운드 서브쉘을 돌리라고 자기 자신을 띄웠다 (`{ a; b; } &`, `함수 &`).
    if let [option, places @ ..] = args
        && option == crate::application::executor::SUBSHELL_OPTION
    {
        return Start::Finished(crate::application::executor::resume(
            places,
            startup.stdio,
            startup.descriptors,
            state,
            host,
        ));
    }
    for (fd, stream) in startup.descriptors {
        state.descriptors.set(fd, stream);
    }
    let mut files = StartupFiles::default();
    match run_shell(args, startup.stdio, &mut state, host, &mut files) {
        Some(status) => {
            finish_background(&mut state);
            Start::Finished(status)
        }
        None => {
            let mut session = Session::new(state, host);
            match session.run_startup_files(&files) {
                Some(status) => Start::Finished(session.finish(Some(status))),
                None => Start::Interactive(Box::new(session)),
            }
        }
    }
}

/// 대화형이 아니면 실행하고 종료 상태를 돌려준다. 대화형이면 `None`이다.
fn run_shell(
    args: &[String],
    stdio: [Descriptor; 3],
    state: &mut ShellState,
    host: Host,
    files: &mut StartupFiles,
) -> Option<ExitStatus> {
    let mut interactive = false;
    let stdin_is_terminal = stdio[0].is_terminal();
    for (fd, stream) in (0..).zip(stdio) {
        state.descriptors.set(fd, stream);
    }
    let mut command_string = false;
    let mut from_stdin = false;
    let mut rest = args;
    while let Some(first) = rest.first() {
        match first.as_str() {
            "--version" => {
                print_output(
                    state,
                    format_args!("ZacoShell, version {}", env!("CARGO_PKG_VERSION")),
                );
                return Some(ExitStatus::SUCCESS);
            }
            "--help" => {
                print_output(state, USAGE);
                return Some(ExitStatus::SUCCESS);
            }
            "--" | "-" => {
                rest = &rest[1..];
                break;
            }
            "--login" => files.login = true,
            "--norc" => files.no_rc = true,
            // 시작할 때 로고를 보여 주지 않는다. 쉘을 품은 프로그램이 자기 로고를 이미 보여 줄 때 쓴다.
            "--no-logo" => {
                let _ = state.set("ZACOSH_LOGO", "0".to_string());
            }
            "--noprofile" => files.no_profile = true,
            "--rcfile" | "--init-file" => {
                rest = &rest[1..];
                let Some(file) = rest.first() else {
                    print_error(
                        state,
                        format_args!("zacosh: {first}: option requires an argument"),
                    );
                    return Some(ExitStatus::SHELL_ERROR);
                };
                files.rc_file = Some(file.clone());
            }
            "--init-command" => {
                rest = &rest[1..];
                let Some(line) = rest.first() else {
                    print_error(
                        state,
                        format_args!("zacosh: {first}: option requires an argument"),
                    );
                    return Some(ExitStatus::SHELL_ERROR);
                };
                files.init_command = Some(line.clone());
            }
            // `-euxo pipefail`처럼 `set`의 옵션을 그대로 받는다. `-c`와 `-s`도 함께 묶을 수 있다.
            option if option.starts_with(['-', '+']) && option.len() > 1 => {
                let on = option.starts_with('-');
                for flag in option[1..].chars() {
                    let known = match flag {
                        'c' if on => {
                            command_string = true;
                            true
                        }
                        's' if on => {
                            from_stdin = true;
                            true
                        }
                        'i' if on => {
                            interactive = true;
                            true
                        }
                        'l' if on => {
                            files.login = true;
                            true
                        }
                        'o' => {
                            rest = &rest[1..];
                            let Some(name) = rest.first() else {
                                print_error(state, "zacosh: -o: option requires an argument");
                                return Some(ExitStatus::SHELL_ERROR);
                            };
                            if !state.options.set(name, on) {
                                print_error(
                                    state,
                                    format_args!("zacosh: {name}: invalid option name"),
                                );
                                return Some(ExitStatus::SHELL_ERROR);
                            }
                            true
                        }
                        flag => state.set_option_flag(flag, on),
                    };
                    if !known {
                        print_error(state, format_args!("zacosh: {option}: invalid option"));
                        print_error(state, USAGE);
                        return Some(ExitStatus::SHELL_ERROR);
                    }
                }
            }
            _ => break,
        }
        rest = &rest[1..];
    }

    if command_string {
        let Some((script, operands)) = rest.split_first() else {
            print_error(state, "zacosh: -c: option requires an argument");
            return Some(ExitStatus::SHELL_ERROR);
        };
        state.command_string = true;
        // `-c` 뒤의 첫 인자는 `$0`, 나머지는 위치 매개변수다.
        if let Some((name, positional)) = operands.split_first() {
            state.shell_name = name.clone();
            state.positional = positional.to_vec();
        }
        return Some(run_command_string(script, state, host));
    }
    if !from_stdin && let Some((script, positional)) = rest.split_first() {
        state.shell_name = script.clone();
        state.positional = positional.to_vec();
        return Some(run_script_file(script, state, host));
    }
    state.positional = rest.to_vec();
    // bash처럼 `-i`를 주었거나, 스크립트 없이 터미널에서 시작했으면 대화형이다.
    if interactive || stdin_is_terminal {
        return None;
    }
    Some(run_standard_input(state, host))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::{
        Clock, DirectoryEntry, FileSystem, MemoryStream, NoHistory, NoTools, OpenMode, Process,
        ProcessLauncher, ProcessRequest, Signals, Streams, Zone,
    };
    use std::io;
    use std::sync::Arc;

    /// 파일 하나(`/c/work/script.sh`)와 디렉터리 하나(`/c/work`)만 있는 대역.
    struct Files;

    impl FileSystem for Files {
        fn is_file(&self, path: &str) -> bool {
            path == "/c/work/script.sh"
        }
        fn is_directory(&self, path: &str) -> bool {
            matches!(path, "/c/work" | "/c" | "/")
        }
        fn read(&self, path: &str) -> io::Result<Vec<u8>> {
            if self.is_file(path) {
                Ok(b"\xef\xbb\xbfecho \"$0|$1|$#\"\r\nexit 5\r\necho unreachable\r\n".to_vec())
            } else {
                Err(io::ErrorKind::NotFound.into())
            }
        }
        fn read_prefix(&self, path: &str, _: usize) -> io::Result<Vec<u8>> {
            self.read(path)
        }
        fn read_directory(&self, _: &str) -> io::Result<Vec<DirectoryEntry>> {
            Ok(vec![DirectoryEntry {
                is_link: false,
                name: "script.sh".to_string(),
                is_directory: false,
            }])
        }
    }

    /// 어떤 프로그램도 실행하지 못하고 어떤 파일도 열지 못하는 대역.
    struct Nothing;

    impl ProcessLauncher for Nothing {
        fn spawn(
            &self,
            _: &ProcessRequest,
            _: [Option<&Descriptor>; 3],
            _: &[(u32, &Descriptor)],
        ) -> io::Result<Box<dyn Process>> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    impl Signals for Nothing {}

    impl Clock for Nothing {
        fn zone_at(&self, _: i64) -> Zone {
            Zone::default()
        }
    }

    impl Streams for Nothing {
        fn open(&self, _: &str, _: OpenMode) -> io::Result<Descriptor> {
            Err(io::ErrorKind::NotFound.into())
        }
        fn open_judged(
            &self,
            _: &str,
            _: OpenMode,
            _: zacosh_kernel::domain::permission::Judge<'_>,
        ) -> io::Result<Descriptor> {
            Err(io::ErrorKind::NotFound.into())
        }
        fn pipe(&self) -> io::Result<(Descriptor, Descriptor)> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    #[test]
    fn init_command_runs_once_before_the_first_line() {
        let (status, stdout, _) = run_with(
            &["-i", "--norc", "--init-command", "echo 'a  b'; (exit 7)"],
            "echo st=$?\n",
            false,
        );
        assert_eq!((status, stdout.as_str()), (0, "a  b\nst=7\n"));
        let (status, _, stderr) = run_with(&["--init-command"], "", false);
        assert_eq!(status, 2);
        assert!(stderr.contains("option requires an argument"));
    }

    fn run_with(args: &[&str], stdin: &str, terminal: bool) -> (u8, String, String) {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        let input = if terminal {
            MemoryStream::terminal()
        } else {
            MemoryStream::with_input(stdin.as_bytes())
        };
        let (stdout, stderr) = (
            Arc::new(MemoryStream::default()),
            Arc::new(MemoryStream::default()),
        );
        let status = run(
            &args,
            Startup {
                environment: vec![("PATH".to_string(), "/c/work".to_string())],
                directory: "/c/work".to_string(),
                process_id: 1,
                owns_process: false,
                stdio: [Arc::new(input), stdout.clone(), stderr.clone()],
                descriptors: Vec::new(),
            },
            Host {
                launcher: &Nothing,
                files: &Files,
                streams: &Nothing,
                clock: &Nothing,
                signals: &Nothing,
                history: &NoHistory,
                tools: &NoTools,
            },
        );
        (
            status.code(),
            String::from_utf8(stdout.written()).unwrap(),
            String::from_utf8(stderr.written()).unwrap(),
        )
    }

    fn run_cli(args: &[&str]) -> (u8, String, String) {
        run_with(args, "", false)
    }

    #[test]
    fn version_and_help() {
        let (status, stdout, stderr) = run_cli(&["--version"]);
        assert_eq!((status, stderr.as_str()), (0, ""));
        assert_eq!(
            stdout,
            format!("ZacoShell, version {}\n", env!("CARGO_PKG_VERSION"))
        );
        let (status, stdout, _) = run_cli(&["--help"]);
        assert_eq!(status, 0);
        assert!(stdout.starts_with("Usage: zacosh"));
    }

    #[test]
    fn dash_c_runs_the_command_string_with_name_and_arguments() {
        assert_eq!(
            run_cli(&["-c", "echo hi"]),
            (0, "hi\n".to_string(), String::new())
        );
        let (_, stdout, _) = run_cli(&["-c", "echo \"$0|$1|$2|$#\"", "name", "a b", "c"]);
        assert_eq!(stdout, "name|a b|c|2\n");
        let (_, _, stderr) = run_cli(&["-c", "nosuch; if", "name"]);
        assert_eq!(
            stderr,
            "name: -c: line 2: syntax error: unexpected end of file from `if' command on line 1\n"
        );
        let (_, _, stderr) = run_cli(&["-c", "nosuch", "name"]);
        assert_eq!(stderr, "name: line 1: nosuch: command not found\n");
        let (_, stdout, _) = run_cli(&["-c", "echo \"$0|$#\""]);
        assert_eq!(stdout, "zacosh|0\n");
    }

    #[test]
    fn dash_c_without_a_script_is_a_usage_error() {
        let (status, stdout, stderr) = run_cli(&["-c"]);
        assert_eq!((status, stdout.as_str()), (2, ""));
        assert_eq!(stderr, "zacosh: -c: option requires an argument\n");
    }

    #[test]
    fn unknown_options_are_rejected() {
        let (status, _, stderr) = run_cli(&["--frobnicate"]);
        assert_eq!(status, 2);
        assert!(
            stderr.starts_with("zacosh: --frobnicate: invalid option\nUsage:"),
            "{stderr}"
        );
    }

    #[test]
    fn a_script_file_runs_with_its_arguments_and_exit_status() {
        let (status, stdout, stderr) = run_cli(&["script.sh", "x y"]);
        assert_eq!(stderr, "");
        assert_eq!(stdout, "script.sh|x y|1\n");
        assert_eq!(status, 5);
    }

    #[test]
    fn a_missing_script_file_is_reported_like_bash() {
        let (status, _, stderr) = run_cli(&["nope.sh"]);
        assert_eq!(status, 127);
        assert_eq!(stderr, "zacosh: nope.sh: No such file or directory\n");
    }

    #[test]
    fn commands_are_read_from_standard_input() {
        let (status, stdout, _) = run_with(&[], "echo from stdin\nfalse\n", false);
        assert_eq!((status, stdout.as_str()), (1, "from stdin\n"));
        let (_, stdout, _) = run_with(&["-s", "a", "b"], "echo $# $2", false);
        assert_eq!(stdout, "2 b\n");
    }

    #[test]
    fn a_terminal_without_a_script_starts_an_interactive_session() {
        // 입력이 곧바로 끝나면 프롬프트 한 번과 `exit`만 나온다.
        let (status, stdout, stderr) = run_with(&[], "", true);
        assert_eq!(status, 0);
        assert_eq!(stdout, "");
        assert!(stderr.ends_with("$ exit\n"), "{stderr:?}");
    }

    #[test]
    fn a_script_found_on_path_runs_in_its_own_shell_state() {
        let (status, stdout, stderr) = run_cli(&["-c", "x=1; script.sh arg; echo \"$? $x\""]);
        assert_eq!(stderr, "");
        assert_eq!(stdout, "/c/work/script.sh|arg|1\n5 1\n");
        assert_eq!(status, 0);
    }

    #[test]
    fn redirections_move_descriptors_without_touching_files() {
        let (_, stdout, stderr) = run_cli(&["-c", "echo to-err >&2; echo closed >&-; echo out"]);
        assert_eq!(stdout, "out\n");
        assert_eq!(
            stderr,
            "to-err\nzacosh: line 1: echo: write error: Bad file descriptor\n"
        );
        let (status, stdout, stderr) = run_cli(&["-c", "echo x > nope/file; echo $?"]);
        assert_eq!(
            stderr,
            "zacosh: line 1: nope/file: No such file or directory\n"
        );
        assert_eq!((status, stdout.as_str()), (0, "1\n"));
        let (_, _, stderr) = run_cli(&["-c", "echo x >&7"]);
        assert_eq!(stderr, "zacosh: line 1: 7: Bad file descriptor\n");
        let (_, stdout, _) = run_cli(&[
            "-c",
            "{ echo a; echo b >&2; } 2>&1; (x=1; exit 3); echo \"$? [$x]\"",
        ]);
        assert_eq!(stdout, "a\nb\n3 []\n");
    }
}
