//! 대화형 쉘: 줄 편집기(`zacosh-interactive`)가 읽은 줄을 실행 컨텍스트(`zacosh-execution`)의 세션에 넘긴다.
//!
//! 두 컨텍스트는 서로를 모른다. 여기서 잇는다: 히스토리는 편집기의 것을 `history` 내장 명령에 보여 주고,
//! 완성 후보는 세션에게 물어 편집기에 준다.

use std::io;
use std::sync::{Mutex, MutexGuard};

use zacosh_execution::application::{Completion, Fed, HistoryLog, Session};
use zacosh_interactive::application::{
    Candidate, CandidateSource, History, HistoryControl, HistoryStore, Read, Terminal, read_line,
};
use zacosh_interactive::infrastructure::history_file::HistoryFile;
use zacosh_interactive::infrastructure::win32_terminal::{self, Win32Terminal};
use zacosh_kernel::domain::ExitStatus;

/// `HISTFILE`의 기본값. 홈 디렉터리 아래에 둔다.
const DEFAULT_HISTORY_FILE: &str = ".bash_history";

/// 이 프로세스의 명령 히스토리. 줄 편집기가 채우고 `history` 내장 명령이 들여다본다.
pub struct SharedHistory(Mutex<History>);

/// 프로세스에 하나뿐인 히스토리.
pub static HISTORY: SharedHistory = SharedHistory(Mutex::new(History::new(History::DEFAULT_LIMIT)));

impl SharedHistory {
    fn lock(&self) -> MutexGuard<'_, History> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl HistoryLog for SharedHistory {
    fn entries(&self) -> Vec<String> {
        self.lock().entries().to_vec()
    }

    fn clear(&self) {
        self.lock().clear();
    }

    fn delete(&self, index: usize) -> bool {
        self.lock().remove(index)
    }

    fn add(&self, line: &str) {
        self.lock().add(line, HistoryControl::default());
    }

    fn read_file(&self, path: &str) -> io::Result<()> {
        let text = HistoryFile.read(path)?;
        self.lock().load(&text);
        Ok(())
    }

    fn write_file(&self, path: &str) -> io::Result<()> {
        let text = self.lock().dump(usize::MAX);
        HistoryFile.write(path, &text)
    }
}

/// 세션이 아는 것(명령 이름, 변수, 파일)으로 완성 후보를 댄다.
struct SessionCandidates<'a>(&'a Session);

impl CandidateSource for SessionCandidates<'_> {
    fn candidates(&self, word: &str, command: bool) -> Vec<Candidate> {
        self.0
            .completions(word, command)
            .into_iter()
            .map(|completion| {
                let Completion {
                    replacement,
                    display,
                    open,
                } = completion;
                Candidate {
                    replacement,
                    display,
                    open,
                }
            })
            .collect()
    }
}

/// 수로 된 변수의 값 (`HISTSIZE`).
fn number(session: &Session, name: &str) -> Option<usize> {
    session.variable(name)?.trim().parse().ok()
}

/// 히스토리 파일의 경로를 정한다. `HISTFILE`이 없으면 기본값을 넣어 둔다.
fn history_file(session: &mut Session) -> Option<String> {
    if session.variable("HISTFILE").is_none() {
        let home = session.variable("HOME").filter(|home| !home.is_empty())?;
        session.set_variable(
            "HISTFILE",
            format!("{}/{DEFAULT_HISTORY_FILE}", home.trim_end_matches('/')),
        );
    }
    session.variable("HISTFILE").filter(|file| !file.is_empty())
}

/// 히스토리를 파일에 쓴다. `HISTFILE`은 세션 중에 바뀌었을 수 있으니 다시 읽는다.
fn save_history(session: &Session) {
    let Some(file) = session.variable("HISTFILE").filter(|file| !file.is_empty()) else {
        return;
    };
    let limit = number(session, "HISTFILESIZE")
        .or_else(|| number(session, "HISTSIZE"))
        .unwrap_or(History::DEFAULT_LIMIT);
    let text = HISTORY.lock().dump(limit);
    // 쓰지 못해도(읽기 전용 홈 등) 쉘을 끝내는 데는 지장이 없다.
    let _ = HistoryFile.write(&file, &text);
}

/// 대화형 세션을 끝까지 돌린다.
///
/// 표준 입력과 표준 오류가 콘솔이면 줄 편집기를 쓰고, 아니면(`zacosh -i < 파일`) 표준 입력에서 줄을 읽는다.
pub fn run(mut session: Session) -> ExitStatus {
    if !(session.is_terminal(0) && session.is_terminal(2)) {
        return session.run_plain();
    }
    let Ok(mut terminal) = Win32Terminal::open() else {
        return session.run_plain();
    };
    terminal.enable_virtual_terminal();
    win32_terminal::accept_interrupts();

    // 예전 판(0.1.12까지)은 `sudo`를 처음 쓸 때 루트 폴더를 관리자의 것으로 잠갔다. 잠긴 곳에서는 쉘이 홈도
    // 만들지 못한다. 이제는 잠그지 않으므로 풀어 둔다. Windows가 한 번 확인한다.
    {
        use zacosh_tools::infrastructure::win32_authority as authority;
        if authority::protected() && !authority::is_elevated() {
            crate::unlock_root();
        }
    }

    // 터미널과 시작 메뉴는 쉘을 Windows의 사용자 폴더에서 띄운다. 홈이 그곳이 아니면 홈에서 시작한다.
    if let (Some(here), Ok(profile)) = (session.variable("PWD"), std::env::var("USERPROFILE")) {
        let profile = zacosh_kernel::domain::vpath::mounts().to_virtual(&profile);
        let elsewhere = session
            .variable("HOME")
            .is_some_and(|home| !home.is_empty() && !home.eq_ignore_ascii_case(&here));
        if here.eq_ignore_ascii_case(&profile) && elsewhere {
            let _ = session.feed("cd");
        }
    }

    greet(&session);

    // 계정의 로그인 쉘이 다른 쉘이면(`chsh -s /usr/bin/zsh`) 그것을 띄우고, 끝나면 같이 끝난다.
    if let Some(shell) = login_shell(&session) {
        let quoted = shell.replace('\'', "'\\''");
        if let Fed::Exit(status) = session.feed(&format!("SHELL='{quoted}' '{quoted}' -l; exit")) {
            return status;
        }
    }

    if let Some(limit) = number(&session, "HISTSIZE") {
        HISTORY.lock().set_limit(limit);
    }
    if let Some(file) = history_file(&mut session)
        && let Ok(text) = HistoryFile.read(&file)
    {
        HISTORY.lock().load(&text);
    }

    // 여러 줄에 걸친 명령은 히스토리에 한 항목으로 넣는다.
    let mut entry = String::new();
    let mut recorded = false;
    loop {
        for line in session.notifications() {
            let _ = terminal.write(&format!("{line}\r\n"));
        }
        // 편집하는 동안 `history` 내장 명령이 돌 일은 없지만, 잠금을 쥔 채 키를 기다리지 않게 사본을 쓴다.
        let snapshot = HISTORY.lock().clone();
        let prompt = session.prompt(snapshot.len() + 1);
        let read = read_line(
            &mut terminal,
            &prompt,
            &snapshot,
            &SessionCandidates(&session),
        );
        match read {
            Ok(Read::Line(line)) => {
                // 실행하기 전에 히스토리에 넣는다. `history` 명령이 자기 자신도 보여야 한다.
                if entry.is_empty() {
                    entry.push_str(&line);
                    let control =
                        HistoryControl::parse(&session.variable("HISTCONTROL").unwrap_or_default());
                    if let Some(limit) = number(&session, "HISTSIZE") {
                        HISTORY.lock().set_limit(limit);
                    }
                    recorded = HISTORY.lock().add(&entry, control);
                } else {
                    entry.push('\n');
                    entry.push_str(&line);
                    if recorded {
                        HISTORY.lock().replace_last(&entry);
                    }
                }
                let fed = session.feed(&line);
                if fed == Fed::Incomplete {
                    continue;
                }
                entry.clear();
                if let Fed::Exit(status) = fed {
                    let _ = terminal.write("exit\r\n");
                    save_history(&session);
                    return session.finish(Some(status));
                }
            }
            Ok(Read::Interrupted) => {
                entry.clear();
                session.discard();
            }
            Ok(Read::Eof) if session.is_continuing() => {
                // 명령을 쓰다 만 채로 입력을 끝냈다. bash처럼 구문 오류로 알리고 계속한다.
                entry.clear();
                session.end_of_input();
            }
            Ok(Read::Eof) | Err(_) => {
                let _ = terminal.write("exit\r\n");
                save_history(&session);
                return session.finish(None);
            }
        }
    }
}

/// 쉘이 처음 뜰 때 보여 주는 로고: 큰 글자로 쓴 `ZACO`.
const LOGO: [&str; 6] = [
    "███████╗ █████╗  ██████╗ ██████╗ ",
    "╚══███╔╝██╔══██╗██╔════╝██╔═══██╗",
    "  ███╔╝ ███████║██║     ██║   ██║",
    " ███╔╝  ██╔══██║██║     ██║   ██║",
    "███████╗██║  ██║╚██████╗╚██████╔╝",
    "╚══════╝╚═╝  ╚═╝ ╚═════╝ ╚═════╝ ",
];

/// 로고와 판 번호를 보여 준다. 터미널에서 사람이 처음 띄운 쉘일 때만이다: 쉘 안에서 다시 띄운 쉘
/// 맨 바깥 쉘이 대신 띄울 로그인 쉘. `/etc/passwd`에 적힌 것이 bash나 sh가 아니고 실제로 있을 때만이다.
/// `ZACOSH_LOGIN_SHELL=0`이면 띄우지 않는다 (그 쉘이 망가졌을 때 빠져나오는 길).
fn login_shell(session: &Session) -> Option<String> {
    use zacosh_kernel::domain::{account, vpath};
    if session.variable("SHLVL").is_some_and(|level| level != "1")
        || session
            .variable("ZACOSH_LOGIN_SHELL")
            .is_some_and(|value| value == "0")
    {
        return None;
    }
    let id = session
        .variable(account::VARIABLE)
        .and_then(|id| id.parse().ok())
        .unwrap_or(account::USER);
    let shell = account::accounts().user_by_id(id)?.shell.clone();
    let name = shell.rsplit('/').next().unwrap_or("");
    if matches!(name, "" | "bash" | "sh" | "zacosh" | "nologin" | "false") {
        return None;
    }
    if !std::path::Path::new(&vpath::mounts().to_windows(&shell)).is_file() {
        eprintln!("zacosh: login shell {shell} not found; staying in zacosh");
        return None;
    }
    Some(shell)
}

/// (`SHLVL`이 1보다 크다)과 `--no-logo`, `ZACOSH_LOGO=0`, 홈에 `.hushlogin`을 둔 사람(Linux에서 로그인 인사를 끄는 방법)에게는 보여 주지
/// 않는다.
fn greet(session: &Session) {
    if !session.is_terminal(1) || session.variable("SHLVL").is_some_and(|level| level != "1") {
        return;
    }
    // `--no-logo`로 띄웠거나 환경에 `ZACOSH_LOGO=0`이 있다.
    if session
        .variable("ZACOSH_LOGO")
        .is_some_and(|value| value == "0")
    {
        return;
    }
    let mounts = zacosh_kernel::domain::vpath::mounts();
    if let Some(home) = session.variable("HOME").filter(|home| !home.is_empty())
        && std::path::Path::new(&mounts.to_windows(&format!("{home}/.hushlogin"))).exists()
    {
        return;
    }
    let colour = std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty());
    let (green, dim, plain) = if colour {
        ("\x1b[38;5;42m", "\x1b[2m", "\x1b[0m")
    } else {
        ("", "", "")
    };
    // 지금의 현지 시각.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64);
    let zone = {
        use zacosh_execution::domain::port::Clock;
        zacosh_execution::infrastructure::win32_clock::Win32Clock.zone_at(now)
    };
    let when =
        zacosh_kernel::domain::calendar::DateTime::new(now, zone).format("%Y-%m-%d %H:%M:%S");
    let mut text = String::from("\n");
    for line in LOGO {
        text.push_str(&format!("{green}{line}{plain}\n"));
    }
    text.push_str(&format!(
        "{dim}Shell v{} · {when}{plain}\n\n",
        env!("CARGO_PKG_VERSION")
    ));
    print!("{text}");
    let _ = std::io::Write::flush(&mut std::io::stdout());
}
