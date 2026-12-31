//! 가상 터미널 안의 Windows 콘솔 프로그램에게 진짜 콘솔을 준다. `tmux`나 `script` 안에서 띄운 `cmd`, `powershell`, 편집기가
//! 콘솔 함수로 글쇠를 읽고 화면을 그릴 수 있게, 가상 콘솔(ConPTY)에 띄우고 이쪽의 터미널과 잇는다.
//!
//! 그동안 터미널은 글자를 있는 그대로 나른다: 줄 고치기와 Ctrl+C는 콘솔이 한다. 멈춤 글쇠만 이쪽이 받아 작업을 멈춘다.

use std::fs;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use zacosh_kernel::domain::exit_status;
use zacosh_win32::process::{Child, SpawnRequest};
use zacosh_win32::pty::{Headless, Relay};

use super::{fifo, roster, tty};
use crate::domain::errno::Errno;
use crate::domain::port::{File, Passed, Spawn};
use crate::domain::signals::Info;
use crate::domain::terminal::Settings;

/// 글쇠가 오는지 다시 보는 사이.
const LIMIT: Duration = Duration::from_millis(10);
/// 터미널이 커서의 자리를 답하지 않으면 대신 답하기까지의 시간.
const PATIENCE: Duration = Duration::from_millis(500);
const SIGTSTP: u32 = 20;

/// 이어 준 콘솔 하나.
struct Bridge {
    child: u32,
    console: Headless,
    terminal: Arc<tty::Shared>,
    /// 콘솔에 내주기 전의 터미널 설정. 글쇠를 옮기는 쪽이 적는다.
    before: Arc<Mutex<Option<Settings>>>,
    over: Arc<AtomicBool>,
    typing: JoinHandle<()>,
    drawing: JoinHandle<()>,
}

static BRIDGES: Mutex<Vec<Bridge>> = Mutex::new(Vec::new());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 표준 입출력이 모두 같은 가상 터미널이고, 그 터미널에 화면이 있으면(크기와 `TERM`이 있으면) 그 터미널.
pub(super) fn whole<'a>(
    request: &Spawn<'a>,
    environment: &[(String, String)],
) -> Option<&'a Passed> {
    let number = |passed: Option<&Passed>| match passed {
        Some(Passed::Terminal { number, .. }) => Some(*number),
        _ => None,
    };
    let first = number(request.standard[0])?;
    let draws = environment
        .iter()
        .find(|(name, _)| name == "TERM")
        .is_some_and(|(_, value)| !value.is_empty() && value != "dumb");
    let sized = tty::Shared::existing(first)?
        .state()
        .is_some_and(|state| state.size[0] != 0 && state.size[1] != 0);
    (draws
        && sized
        && request.standard[1..]
            .iter()
            .all(|passed| number(*passed) == Some(first)))
    .then_some(request.standard[0])
    .flatten()
}

fn size(terminal: &tty::Shared) -> Option<(i16, i16)> {
    let [rows, columns, ..] = terminal.state()?.size;
    let side = |count: u16| i16::try_from(count.max(1)).unwrap_or(i16::MAX);
    Some((side(columns), side(rows)))
}

/// `request`를 새 콘솔에 띄우고 `passed`의 터미널과 잇는다. 이을 수 없으면 `None`이다.
pub(super) fn spawn(
    passed: &Passed,
    request: &SpawnRequest<'_>,
) -> Option<Result<Child, zacosh_win32::Win32Error>> {
    let open = || tty::End::adopt(&fifo::duplicate(passed)?).ok();
    let (input, output) = (open()?, open()?);
    let terminal = input.shared();
    let (console, screen) = Headless::open(size(&terminal)?, true).ok()?;
    let over = Arc::new(AtomicBool::new(false));
    let before = Arc::new(Mutex::new(None));
    let asked = Arc::new(Mutex::new(None));
    let drawing = {
        let asked = Arc::clone(&asked);
        std::thread::Builder::new()
            .stack_size(128 << 10)
            .spawn(move || draw(screen, output, &asked))
            .ok()?
    };
    let keys = Typist {
        input,
        keys: console.keys.try_clone().ok()?,
        terminal: Arc::clone(&terminal),
        before: Arc::clone(&before),
        over: Arc::clone(&over),
        asked,
    };
    let typing = std::thread::Builder::new()
        .stack_size(128 << 10)
        .spawn(move || keys.run())
        .ok()?;
    // Ctrl+C를 무시하는가는 이 프로세스에게서 물려받는다. 프로그램이 `SIGINT`를 무시하기로 했을 때만 그렇게 한다.
    let _ = if exit_status::ignored(request.environment) & 1 << 2 == 0 {
        zacosh_win32::signal::accept_interrupts()
    } else {
        zacosh_win32::signal::ignore_interrupts()
    };
    let result = console.run(request);
    let bridge = Bridge {
        child: result.as_ref().map_or(0, Child::id),
        console,
        terminal,
        before,
        over,
        typing,
        drawing,
    };
    if result.is_ok() {
        lock(&BRIDGES).push(bridge);
    } else {
        bridge.close();
    }
    Some(result)
}

/// 프로그램 `child`가 끝났다. 화면을 마저 옮기고 터미널을 되돌린다.
pub(super) fn finish(child: u32) {
    let found = {
        let mut bridges = lock(&BRIDGES);
        let at = bridges.iter().position(|bridge| bridge.child == child);
        at.map(|at| bridges.remove(at))
    };
    if let Some(bridge) = found {
        bridge.close();
    }
}

/// 창의 크기가 바뀌었으면 콘솔에 알린다.
fn fit(terminal: &tty::Shared, told: &mut Option<(i16, i16)>) {
    let now = size(terminal);
    if now.is_some() && now != *told {
        if let (Some(size), true) = (now, told.is_some())
            && let Some(bridge) = lock(&BRIDGES)
                .iter()
                .find(|bridge| std::ptr::eq(&raw const *bridge.terminal, terminal))
        {
            bridge.console.resize(size);
        }
        *told = now;
    }
}

impl Bridge {
    fn close(self) {
        self.over.store(true, Ordering::SeqCst);
        let _ = self.typing.join();
        // 콘솔을 닫으면 남은 화면을 마저 내보낸다. 그 콘솔에 붙은 다른 프로그램이 남아 있으면 오래 걸리므로 한없이 기다리지는
        // 않는다.
        let console = self.console;
        let closing = std::thread::spawn(move || drop(console));
        let deadline = Instant::now() + Duration::from_secs(3);
        while !(closing.is_finished() && self.drawing.is_finished()) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        // 뒤에서 도는 작업이 끝난 것이면 지금의 설정은 앞쪽 작업의 것이다.
        if let Some(before) = lock(&self.before).take()
            && fifo::is_front(&self.terminal)
        {
            self.terminal.set(before);
        }
    }
}

/// 콘솔이 그린 것을 터미널에 옮긴다. 콘솔이 닫히면 끝난다.
fn draw(mut screen: fs::File, mut output: tty::End, asked: &Mutex<Option<Instant>>) {
    let Some(pause) = output.pause() else {
        return;
    };
    let mut relay = Relay::default();
    let mut buffer = vec![0; 16 << 10];
    let mut put = |bytes: &[u8]| {
        let mut rest = bytes;
        while !rest.is_empty() {
            match output.write(rest) {
                Ok(count) => rest = &rest[count..],
                Err(Errno::EAGAIN) => pause.wait(true, LIMIT),
                // 터미널의 주인이 떠났다. 콘솔이 막히지 않게 읽기는 계속한다.
                Err(_) => return,
            }
        }
    };
    while let Ok(count) = screen.read(&mut buffer)
        && count > 0
    {
        let (bytes, asks) = relay.pass(&buffer[..count]);
        if asks {
            *lock(asked) = Some(Instant::now());
        }
        put(&bytes);
    }
    put(&relay.finish());
}

/// 터미널에 친 것을 콘솔에 옮기는 쪽.
struct Typist {
    input: tty::End,
    keys: fs::File,
    terminal: Arc<tty::Shared>,
    before: Arc<Mutex<Option<Settings>>>,
    over: Arc<AtomicBool>,
    /// 콘솔이 커서의 자리를 물은 때.
    asked: Arc<Mutex<Option<Instant>>>,
}

impl Typist {
    fn run(mut self) {
        let Some(pause) = self.input.pause() else {
            return;
        };
        let mut buffer = [0; 4096];
        let mut told = None;
        // 터미널을 콘솔에 내주었는가.
        let mut given = false;
        // 멈추라고 한 때. 작업이 뒤로 갈 때까지 터미널을 다시 가져오지 않는다.
        let mut stopping: Option<Instant> = None;
        while !self.over.load(Ordering::SeqCst) {
            if !fifo::is_front(&self.terminal) {
                (given, stopping) = (false, None);
                std::thread::sleep(LIMIT);
                continue;
            }
            if stopping.is_some_and(|since| since.elapsed() < PATIENCE) {
                std::thread::sleep(LIMIT);
                continue;
            }
            stopping = None;
            if !given {
                given = true;
                self.give();
            }
            fit(&self.terminal, &mut told);
            self.answer();
            match self.input.read(&mut buffer) {
                Ok(count) if count > 0 => {
                    let typed = &buffer[..count];
                    let suspends =
                        |byte: &u8| lock(&self.before).is_some_and(|before| before.suspends(*byte));
                    let end = typed.iter().position(suspends).unwrap_or(count);
                    if typed[..end].contains(&b'R') {
                        *lock(&self.asked) = None;
                    }
                    if self.keys.write_all(&typed[..end]).is_err() {
                        return;
                    }
                    if end < count {
                        (given, stopping) = (false, Some(Instant::now()));
                        self.suspend();
                    }
                }
                Err(Errno::EAGAIN) => pause.wait(false, LIMIT),
                _ => return,
            }
        }
    }

    /// 터미널을 콘솔에 내준다. 되돌릴 설정은 처음의 것이다: 멈췄다가 돌아오면 쉘이 콘솔에 내준 때의 설정을 되살려 놓는다.
    fn give(&self) {
        if let Some(state) = self.terminal.state() {
            lock(&self.before).get_or_insert(state.settings);
            self.terminal.set(state.settings.raw());
        }
    }

    fn suspend(&self) {
        if let Some(before) = *lock(&self.before) {
            self.terminal.set(before);
        }
        if let Some(state) = self.terminal.state() {
            let _ = roster::signal_group(state.group, SIGTSTP, &Info::from_kernel(), 0, None);
        }
    }

    /// 커서의 자리를 아무도 답하지 않으면(화면 없이 받아 적기만 하는 주인) 맨 처음이라고 대신 답한다.
    fn answer(&mut self) {
        let late = lock(&self.asked)
            .take_if(|since| since.elapsed() > PATIENCE)
            .is_some();
        if late {
            let _ = self.keys.write_all(b"\x1b[1;1R");
        }
    }
}
