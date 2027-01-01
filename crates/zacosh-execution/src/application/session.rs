//! 유스케이스: 대화형 세션. 줄을 하나씩 받아 실행하고, 프롬프트와 완성 후보를 만든다.
//!
//! 줄을 어떻게 읽는지는 모른다. 줄 편집기는 다른 컨텍스트(`zacosh-interactive`)에 있고 조립 루트가 잇는다.
//! 편집기 없이도 돌 수 있게, 표준 입력에서 줄을 읽는 단순한 방식(`run_plain`)을 함께 둔다.

use std::mem;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;
use zacosh_syntax::application::parse_lines_from;

use crate::application::builtins;
use crate::application::context::{Host, Interrupt, print_error};
use crate::application::executor::Executor;
use crate::application::hang_up_background;
use crate::application::run_source::{self, Frame};
use crate::application::zone;
use crate::domain::model::{CallFrame, ShellState};
use crate::domain::port::write_all;
use crate::domain::service::calendar::DateTime;
use crate::domain::service::path;
use crate::domain::service::prompt::{INVISIBLE_END, INVISIBLE_START};

/// bash의 기본 프롬프트.
const DEFAULT_PS1: &str = "\\s-\\v\\$ ";
const DEFAULT_PS2: &str = "> ";

/// 줄 하나를 넘긴 결과.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fed {
    /// 명령이 아직 끝나지 않았다. 다음 줄을 `PS2`로 더 받는다.
    Incomplete,
    /// 실행했다.
    Done,
    /// `exit`: 쉘을 끝낸다.
    Exit(ExitStatus),
}

/// 완성 후보 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    /// 단어를 대신할 글. 디렉터리는 `/`로 끝난다.
    pub replacement: String,
    /// 목록에 보일 이름.
    pub display: String,
    /// 뒤에 더 이어 쓸 수 있는가 (디렉터리).
    pub open: bool,
}

/// 시작할 때 읽을 파일을 고르는 방법.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartupFiles {
    /// 로그인 쉘이다 (`-l`, `--login`): `~/.bash_profile`, `~/.bash_login`, `~/.profile` 가운데 처음 있는 것.
    pub login: bool,
    /// `--noprofile`
    pub no_profile: bool,
    /// `--norc`
    pub no_rc: bool,
    /// `--rcfile 파일`: `~/.bashrc` 대신 읽을 파일.
    pub rc_file: Option<String>,
    /// `--init-command 줄`: 시작 파일을 읽은 뒤, 첫 프롬프트를 보이기 전에 한 번 실행할 명령 줄.
    pub init_command: Option<String>,
}

/// 대화형 세션 하나.
pub struct Session {
    state: ShellState,
    host: Host,
    /// 아직 끝나지 않은 명령의 앞 줄들.
    pending: String,
    /// 다음에 받을 줄의 번호.
    line: usize,
    /// 지금까지 실행한 명령의 수 (`\#`).
    commands: usize,
    /// 첫 프롬프트 전에 실행할 명령 줄 (`--init-command`).
    init_command: Option<String>,
}

impl Session {
    pub fn new(mut state: ShellState, host: Host) -> Self {
        state.interactive = true;
        state.foreground = Some(Default::default());
        state.options.set_shopt("expand_aliases", true);
        for (name, value) in [("PS1", DEFAULT_PS1), ("PS2", DEFAULT_PS2)] {
            if state.get(name).is_none() {
                let _ = state.set(name, value.to_string());
            }
        }
        Self {
            state,
            host,
            pending: String::new(),
            line: 1,
            commands: 0,
            init_command: None,
        }
    }

    /// `--init-command`로 받은 줄을 한 번 실행한다. 프롬프트에서 친 것과 똑같이 읽고 실행한다: 도중의
    /// Ctrl+C는 그 명령만 끊고, Ctrl+Z로 멈출 수 있고, 종료 상태는 `$?`에 남는다. 쉘은 아무것도 덧붙여
    /// 찍지 않는다. 그 줄이 `exit`를 하면 그 상태를 돌려준다.
    pub fn run_init_command(&mut self) -> Option<ExitStatus> {
        let line = self.init_command.take()?;
        match self.feed(&line) {
            Fed::Exit(status) => Some(status),
            // 끝맺지 않은 줄은 구문 오류로 알리고 프롬프트로 간다.
            Fed::Incomplete => {
                self.end_of_input();
                None
            }
            Fed::Done => None,
        }
    }

    /// 변수의 값. 조립 루트가 `HISTFILE`, `HISTSIZE` 등을 읽는다.
    pub fn variable(&self, name: &str) -> Option<String> {
        self.state.value(name)
    }

    /// 히스토리 파일 `name`을 `read`로 읽는다. 이 세션의 사용자가 읽을 수 없는 것이면 읽지 않는다.
    pub fn load_history(
        &self,
        name: &str,
        read: impl FnOnce(&str) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        crate::application::builtins::load_history(&self.state, self.host.files, name, read)
    }

    /// 히스토리 파일 `name`을 `write`로 쓴다. 이 세션의 사용자가 쓸 수 없는 곳이면 쓰지 않는다.
    pub fn save_history(
        &self,
        name: &str,
        write: impl FnOnce(&str) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        crate::application::builtins::save_history(&self.state, self.host.files, name, write)
    }

    /// 그 시각(UTC 초)의 현지 시각. 프롬프트처럼 `TZ`를 따른다.
    pub fn local_time(&self, epoch: i64) -> DateTime {
        zone::local_time(&self.state, self.host.files, self.host.clock, epoch)
    }

    /// 변수에 값을 넣는다 (`HISTFILE`의 기본값 등). 읽기 전용이면 그대로 둔다.
    pub fn set_variable(&mut self, name: &str, value: String) {
        let _ = self.state.set(name, value);
    }

    /// fd가 콘솔에 이어져 있는가.
    pub fn is_terminal(&self, fd: u32) -> bool {
        self.state
            .descriptors
            .get(fd)
            .is_some_and(|stream| stream.is_terminal())
    }

    /// 명령이 아직 끝나지 않아 다음 줄을 기다리는 중인가.
    pub fn is_continuing(&self) -> bool {
        !self.pending.is_empty()
    }

    /// 소스를 지금 쉘에서 실행한다. `exit`이면 그 종료 상태를 돌려준다.
    fn execute(&mut self, source: &str, name: &str, line_base: usize) -> Option<ExitStatus> {
        let frame = Frame {
            name,
            syntax_prefix: format!("{name}: "),
            fixed_line: None,
            line_base,
        };
        match run_source::execute(source, &frame, &mut self.state, self.host, 0) {
            Err(Interrupt::Exit(status)) => Some(status),
            _ => None,
        }
    }

    /// 시작 파일을 읽어 실행한다. 파일 안의 `exit`은 쉘을 끝낸다.
    pub fn run_startup_files(&mut self, files: &StartupFiles) -> Option<ExitStatus> {
        self.init_command.clone_from(&files.init_command);
        let home = self.state.get("HOME").unwrap_or_default().to_string();
        let in_home = |name: &str| format!("{}/{name}", home.trim_end_matches('/'));
        let mut chosen = Vec::new();
        if files.login {
            if !files.no_profile && !home.is_empty() {
                let candidates = [".bash_profile", ".bash_login", ".profile"].map(in_home);
                chosen.extend(
                    candidates
                        .into_iter()
                        .find(|file| self.host.files.is_file(file)),
                );
            }
        } else if !files.no_rc {
            match &files.rc_file {
                Some(file) => chosen.push(path::resolve(self.state.directory(), file)),
                None if !home.is_empty() => chosen.push(in_home(".bashrc")),
                None => {}
            }
        }
        for file in chosen {
            let bytes = match run_source::read(&file, &self.state, self.host) {
                Ok(bytes) => bytes,
                Err(error) => {
                    // 없는 시작 파일은 말없이 넘어간다.
                    if error.kind() == std::io::ErrorKind::PermissionDenied {
                        let reason = describe(&error);
                        print_error(&self.state, format_args!("zacosh: {file}: {reason}"));
                    }
                    continue;
                }
            };
            let source = run_source::decode(&bytes);
            self.state.frames.push(CallFrame {
                function: None,
                source: file.clone(),
                line: 0,
                sourced: true,
            });
            let exited = self.execute(&source, &file, 0);
            self.state.frames.pop();
            if exited.is_some() {
                return exited;
            }
        }
        None
    }

    /// 줄 하나를 받는다. 명령이 끝났으면 실행한다.
    pub fn feed(&mut self, line: &str) -> Fed {
        self.pending.push_str(line);
        self.pending.push('\n');
        let parsed = parse_lines_from(&self.pending, self.line);
        if parsed.error.is_some_and(|error| error.incomplete) {
            return Fed::Incomplete;
        }
        self.run_pending()
    }

    fn run_pending(&mut self) -> Fed {
        let source = mem::take(&mut self.pending);
        if source.trim().is_empty() {
            self.line += source.lines().count().max(1);
            return Fed::Done;
        }
        let name = self.state.shell_name.clone();
        let line_base = self.line - 1;
        self.line += source.lines().count().max(1);
        self.commands += 1;
        if let Some(status) = self.execute(&source, &name, line_base) {
            return Fed::Exit(status);
        }
        // 마지막 명령이 도는 동안 온 Ctrl+C의 트랩은 다음 명령을 기다리지 않고 지금 실행한다.
        match Executor::new(&mut self.state, self.host, &name, 0).settle_signals() {
            Some(status) => Fed::Exit(status),
            None => Fed::Done,
        }
    }

    /// 이 쉘을 대신할 명령(계정의 로그인 쉘)을 실행하고, 그것이 끝난 상태로 이 쉘을 끝낸다.
    ///
    /// 그 명령 안에서 누른 Ctrl+C는 이 쉘에도 온다. 그것을 이 쉘의 것으로 다루면 종료 상태가 130이 되고
    /// (터미널이 "오류로 끝났다"며 창을 닫지 않는다), 뒤따르는 명령은 건너뛰게 된다. 그래서 이 쉘은 그동안
    /// Ctrl+C를 무시한다 (`trap '' INT`). 무시한다는 것은 띄운 프로그램에 물려주지 않는다.
    pub fn hand_over(mut self, line: &str) -> ExitStatus {
        const SIGINT: u16 = 2;
        self.state.traps.set(SIGINT, String::new());
        let name = self.state.shell_name.clone();
        let exited = self.execute(line, &name, self.line.saturating_sub(1));
        let status = exited.unwrap_or(self.state.last_status);
        self.finish(Some(status))
    }

    /// 입력이 끝났다. 끝나지 않은 명령이 남아 있으면 구문 오류로 알린다.
    pub fn end_of_input(&mut self) {
        if self.is_continuing() {
            self.run_pending();
        }
    }

    /// Ctrl+C: 쓰던 명령을 버린다. `$?`는 bash처럼 130이 된다.
    pub fn discard(&mut self) {
        self.pending.clear();
        self.state.last_status = ExitStatus::new(130);
    }

    /// 다음 줄을 받기 전에 보일 프롬프트. 새 명령이면 `PROMPT_COMMAND`를 먼저 실행하고 `PS1`을,
    /// 이어 받는 줄이면 `PS2`를 푼다. `history_number`는 이 명령이 받을 히스토리 번호다 (`\!`).
    pub fn prompt(&mut self, history_number: usize) -> String {
        let continuing = self.is_continuing();
        if !continuing
            && let Some(command) = self
                .state
                .get("PROMPT_COMMAND")
                .filter(|command| !command.is_empty())
                .map(str::to_string)
        {
            let status = self.state.last_status;
            let name = self.state.shell_name.clone();
            self.execute(&command, &name, self.line.saturating_sub(1));
            self.state.last_status = status;
        }
        let raw = self
            .state
            .get(if continuing { "PS2" } else { "PS1" })
            .unwrap_or_default()
            .to_string();
        let name = self.state.shell_name.clone();
        let command_number = self.commands + 1;
        Executor::new(&mut self.state, self.host, &name, 0).prompt_text(
            &raw,
            history_number,
            command_number,
        )
    }

    /// 끝난 백그라운드 작업들을 알리는 줄. 알린 작업은 표에서 뺀다. 프롬프트를 보이기 전에 부른다.
    pub fn notifications(&mut self) -> Vec<String> {
        let mut table = self
            .state
            .jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (current, previous) = table.current();
        let finished: Vec<_> = table
            .jobs()
            .iter()
            .filter(|job| job.status().is_some())
            .cloned()
            .collect();
        finished
            .iter()
            .map(|job| {
                table.remove(job.number);
                builtins::jobs::describe(job, current, previous, false)
            })
            .collect()
    }

    /// 쉘을 끝낸다: `EXIT` 트랩을 실행하고, 쉘 안에서 도는 백그라운드 작업을 마저 기다린다.
    pub fn finish(mut self, status: Option<ExitStatus>) -> ExitStatus {
        let status = status.unwrap_or(self.state.last_status);
        let name = self.state.shell_name.clone();
        let status = Executor::new(&mut self.state, self.host, &name, 0)
            .conclude(Err(Interrupt::Exit(status)));
        // 멈춘 작업을 그대로 두면 영영 멈춘 프로세스가 남는다. bash가 SIGHUP으로 끝내듯 끝낸다.
        let stopped: Vec<_> = {
            let table = self
                .state
                .jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            table
                .jobs()
                .iter()
                .filter(|job| job.is_stopped())
                .cloned()
                .collect()
        };
        for job in stopped {
            for process in job.processes() {
                self.host.launcher.end(process);
            }
        }
        hang_up_background(&mut self.state);
        status
    }

    // ---- 자동 완성 ----

    /// `word`를 완성할 후보들. `command`는 명령 이름이 올 자리인가이다.
    pub fn completions(&self, word: &str, command: bool) -> Vec<Completion> {
        let closed = |name: String| Completion {
            replacement: name.clone(),
            display: name,
            open: false,
        };
        // `$이름`: 변수.
        if let Some(prefix) = word.strip_prefix('$')
            && prefix
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return self
                .state
                .variables()
                .map(|(name, _)| name)
                .filter(|name| name.starts_with(prefix))
                .map(|name| closed(format!("${name}")))
                .collect();
        }
        let mut found = Vec::new();
        if command && !word.contains(['/', '\\']) {
            found.extend(self.command_names(word).into_iter().map(closed));
        }
        if found.is_empty() {
            found = self.paths(word);
        }
        found
    }

    /// `prefix`로 시작하는 명령 이름: 별명, 함수, 내장 명령, 예약어, `PATH`의 실행 파일.
    fn command_names(&self, prefix: &str) -> Vec<String> {
        if prefix.is_empty() {
            return Vec::new();
        }
        builtins::misc::command_names(&self.state, self.host.files, self.host.tools, prefix)
    }

    /// `word`로 시작하는 파일과 디렉터리.
    fn paths(&self, word: &str) -> Vec<Completion> {
        let split = word.rfind(['/', '\\']).map_or(0, |index| index + 1);
        let (typed_directory, prefix) = word.split_at(split);
        // `~/`는 찾을 때만 홈 디렉터리로 바꾸고, 줄에는 쓴 그대로 둔다.
        let home = self.state.get("HOME").unwrap_or_default();
        let lookup = match typed_directory {
            "" => ".".to_string(),
            tilde if tilde == "~/" || tilde.starts_with("~/") => {
                format!("{home}/{}", &tilde[2..])
            }
            other => other.replace('\\', "/"),
        };
        let directory = path::resolve(self.state.directory(), &lookup);
        let Ok(mut entries) = self.host.files.read_directory(&directory) else {
            return Vec::new();
        };
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let lower = prefix.to_lowercase();
        entries
            .into_iter()
            .filter(|entry| entry.name.to_lowercase().starts_with(&lower))
            // 점으로 시작하는 이름은 점을 쳤을 때만 보인다.
            .filter(|entry| prefix.starts_with('.') || !entry.name.starts_with('.'))
            .map(|entry| {
                let slash = if entry.is_directory { "/" } else { "" };
                Completion {
                    replacement: format!("{typed_directory}{}{slash}", entry.name),
                    display: format!("{}{slash}", entry.name),
                    open: entry.is_directory,
                }
            })
            .collect()
    }

    // ---- 편집기 없는 대화형 모드 ----

    /// 표준 입력에서 한 줄을 읽는다. 입력이 끝났으면 `None`.
    fn read_plain_line(&self) -> Option<String> {
        let stream = self.state.descriptors.get(0)?.clone();
        let mut bytes = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            match stream.read(&mut byte) {
                Ok(1) if byte[0] == b'\n' => break,
                Ok(1) => bytes.push(byte[0]),
                _ if bytes.is_empty() => return None,
                _ => break,
            }
        }
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
        Some(zacosh_kernel::domain::raw_bytes::text(&bytes))
    }

    fn write_error(&self, text: &str) {
        if let Some(stream) = self.state.descriptors.get(2) {
            let _ = write_all(&**stream, text.as_bytes());
        }
    }

    /// 줄 편집기 없이 세션을 끝까지 돌린다: 프롬프트를 표준 오류에 쓰고 표준 입력에서 줄을 읽는다.
    /// `zacosh -i < 파일`이나 콘솔을 열 수 없는 경우에 쓴다. bash도 그렇게 한다.
    pub fn run_plain(mut self) -> ExitStatus {
        if let Some(status) = self.run_init_command() {
            return self.finish(Some(status));
        }
        loop {
            for line in self.notifications() {
                print_error(&self.state, line);
            }
            let prompt: String = self
                .prompt(0)
                .chars()
                .filter(|c| !matches!(*c, INVISIBLE_START | INVISIBLE_END))
                .collect();
            self.write_error(&prompt);
            let Some(line) = self.read_plain_line() else {
                self.end_of_input();
                print_error(&self.state, "exit");
                return self.finish(None);
            };
            if let Fed::Exit(status) = self.feed(&line) {
                print_error(&self.state, "exit");
                return self.finish(Some(status));
            }
        }
    }
}
