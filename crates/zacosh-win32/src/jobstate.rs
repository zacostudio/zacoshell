//! 작업 제어가 프로세스들 사이에서 나누는 상태: 어느 프로세스가 멈춰 있는가, 터미널의 앞쪽에 있는 것은
//! 누구인가.
//!
//! Windows에는 멈춘 프로세스를 부모에게 알려 주는 것도, 터미널의 앞쪽 프로세스 그룹도 없다. 그래서 작은
//! 파일로 적어 둔다 (`%LOCALAPPDATA%\zacosh\tty\jobs`). 쉘과 Linux 프로그램을 돌리는 쪽이 함께 본다. 같은
//! 사용자의 프로세스만 읽고 쓴다.

use std::fs;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::PathBuf;

use std::sync::atomic::{AtomicU32, Ordering};

use windows_sys::Win32::System::Threading::{
    EVENT_MODIFY_STATE, INFINITE, OpenEventW, ResetEvent, WaitForSingleObject,
};

use crate::fifo::{event, owned, set, wide};
use crate::process;

fn folder() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join("zacosh\\tty\\jobs"))
}

fn stop_file(process_id: u32) -> Option<PathBuf> {
    Some(folder()?.join(format!("stop-{process_id}")))
}

fn write(path: PathBuf, text: &str) {
    // 폴더는 처음 한 번만 만든다.
    if fs::write(&path, text).is_err()
        && let Some(parent) = path.parent()
        && fs::create_dir_all(parent).is_ok()
    {
        let _ = fs::write(path, text);
    }
}

/// 그 프로세스가 `signal`로 멈췄다고 적는다.
pub fn mark_stopped(process_id: u32, signal: u8) {
    // 프로세스 번호는 다시 쓰인다. 만들어진 때를 함께 적어 다른 프로세스의 표시와 헷갈리지 않게 한다.
    if let (Some(path), Some(born)) = (stop_file(process_id), process::created(process_id)) {
        write(path, &format!("{signal} {born}"));
    }
}

/// 그 프로세스가 다시 돈다 (또는 끝났다).
pub fn clear_stopped(process_id: u32) {
    if let Some(path) = stop_file(process_id) {
        let _ = fs::remove_file(path);
    }
}

/// 그 프로세스가 멈춰 있으면 멈춘 신호. 끝난 프로세스의 표시는 지운다.
pub fn stopped(process_id: u32) -> Option<u8> {
    let path = stop_file(process_id)?;
    let text = fs::read_to_string(&path).ok()?;
    let marked = text
        .trim()
        .split_once(' ')
        .and_then(|(signal, born)| Some((signal.parse::<u8>().ok()?, born.parse::<u64>().ok()?)));
    match marked {
        Some((signal, born))
            if process::is_running(process_id) && process::created(process_id) == Some(born) =>
        {
            Some(signal)
        }
        // 막 적고 있는 표시는 아직 비어 있다. 지우면 멈춘 것을 아무도 모르게 된다. 끝난 프로세스의 것이면 아래에서 지운다.
        None if process::is_running(process_id) => None,
        _ => {
            let _ = fs::remove_file(path);
            None
        }
    }
}

/// 이 프로세스(작업을 다루는 쉘)가 멈춘 채로 쥐고 있는 작업들: 프로세스 번호마다 묶음과, 끈이 켜져 있는지.
static HELD: std::sync::Mutex<Vec<(u32, crate::job::JobObject, bool)>> =
    std::sync::Mutex::new(Vec::new());

fn held() -> std::sync::MutexGuard<'static, Vec<(u32, crate::job::JobObject, bool)>> {
    HELD.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// [`stopped`]와 같되, 작업을 다루는 쉘이 제 작업을 볼 때 쓴다: 멈춘 작업을 이 쉘에 묶어 둔다.
///
/// 멈춘 프로세스는 스스로 끝나지 못한다. 쉘이 죽으면(창을 닫지 않고 쉘만 끝내면) 멈춘 채로 영영 남는다.
/// 묶음의 끈을 켜 두면 쉘이 어떻게 끝나든 함께 끝난다. 다시 돌릴 때 끈을 끈다([`continue_tree`]).
pub fn watched(process_id: u32) -> Option<u8> {
    let signal = stopped(process_id)?;
    let mut held = held();
    held.retain(|(id, _, _)| *id == process_id || process::is_running(*id));
    match held.iter_mut().find(|(id, _, _)| *id == process_id) {
        Some((_, _, true)) => {}
        Some((_, job, on)) => *on = job.set_kill_on_close(true).is_ok(),
        None => {
            if let Ok(job) = crate::job::JobObject::new() {
                // 지금 있는 자손은 하나씩 넣는다. 뒤에 생기는 자손은 저절로 들어온다.
                for id in process::tree(process_id) {
                    let _ = process::join(&job, id);
                }
                let on = job.set_kill_on_close(true).is_ok();
                held.push((process_id, job, on));
            }
        }
    }
    Some(signal)
}

/// 다시 도는 작업은 쉘이 끝나도 계속 돈다: 끈을 끈다.
fn release(process_id: u32) {
    if let Some((_, job, on)) = held().iter_mut().find(|(id, _, _)| *id == process_id)
        && *on
    {
        *on = job.set_kill_on_close(false).is_err();
    }
}

/// 프로세스와 그것이 띄운 것들을 멈추고 멈췄다고 적는다.
pub fn stop_tree(process_id: u32, signal: u8) {
    process::suspend_tree(process_id);
    mark_stopped(process_id, signal);
}

/// 프로세스가 스스로 멈춰 있는 동안에도 도는 스레드의 번호 ([`stay_awake`]). 없으면 0이다.
static AWAKE: AtomicU32 = AtomicU32::new(0);

/// 부른 스레드는 이 프로세스가 [`Halt::sleep`]으로 멈춰 있는 동안에도 돈다. 밖에서 오는 편지를 받는 스레드가 부른다: 멈춘 프로세스에
/// 편지를 넣는 쪽이 기다리지 않게 한다. 이 스레드는 다른 스레드가 쥐고 있을 수 있는 잠금을 기다리면 안 된다.
pub fn stay_awake() {
    // SAFETY: 인자가 없고 실패하지 않는다.
    let own = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    AWAKE.store(own, Ordering::SeqCst);
}

/// 스스로 멈추는 일 하나. 멈췄다고 적기 전에 만들고, 적은 다음 [`Halt::sleep`]으로 잔다.
///
/// 깨우는 쪽은 적힌 것을 지우고 이 이벤트를 올린다. 이벤트는 올라간 채로 남으므로, 막 자려던 참이어도 놓치지 않는다.
#[derive(Debug)]
pub struct Halt(OwnedHandle);

fn halt_name(process_id: u32) -> String {
    format!("Local\\zacosh-halt-{process_id}")
}

impl Halt {
    pub fn new(known_as: u32) -> Option<Self> {
        let wake = event(&halt_name(known_as), true).ok()?;
        // 쥔 수를 적는 자리를 미리 만든다. 만드는 중인 스레드를 멈춰 세우면 그 수를 볼 수 없다.
        drop(crate::shared::busy());
        // SAFETY: 살아 있는 이벤트 핸들이다. 지난번에 올라간 것을 내린다.
        unsafe { ResetEvent(wake.as_raw_handle()) };
        Some(Self(wake))
    }

    /// 깨운다. 아직 자지 않았으면 자지 않고 지나간다.
    pub fn wake(&self) {
        set(&self.0);
    }

    /// 이 프로세스가 띄운 것들과 이 프로세스의 스레드들을 멈추고, 깨울 때까지 잔다. 깨면 멈춘 것만 도로 돌린다.
    pub fn sleep(&self) {
        let below = stop_below();
        let others = process::suspend_others(AWAKE.load(Ordering::SeqCst));
        // SAFETY: 살아 있는 이벤트 핸들이다.
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), INFINITE) };
        others.thaw();
        for frozen in below.iter().rev() {
            frozen.thaw();
        }
    }
}

fn bell_of(process_id: u32) -> Option<OwnedHandle> {
    let name = wide(&halt_name(process_id));
    // SAFETY: 이름은 0으로 끝나는 UTF-16이고 부르는 동안 살아 있다.
    owned(unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) }).ok()
}

/// 그 프로세스가 스스로 멈춰 있는가([`Halt`]). 그렇다면 편지는 받는다.
pub fn rests(process_id: u32) -> bool {
    bell_of(process_id).is_some()
}

/// 이 프로세스가 띄운 것들을 멈춘다.
fn stop_below() -> Vec<process::Frozen> {
    let own = process::own_id();
    let mut seen = vec![own];
    let mut frozen = Vec::new();
    for _ in 0..8 {
        let fresh: Vec<u32> = process::tree(own)
            .into_iter()
            .filter(|id| !seen.contains(id))
            .collect();
        if fresh.is_empty() {
            break;
        }
        for id in fresh {
            frozen.extend(process::suspend(id));
            seen.push(id);
        }
    }
    frozen
}

/// [`stop_tree`]나 스스로 멈춘 프로세스를 다시 돌린다.
///
/// 멈췄다고 적힌 프로세스만 건드린다: 다른 도구(디버거 등)가 멈춰 둔 것을 풀지 않는다.
pub fn continue_tree(process_id: u32) {
    if stopped(process_id).is_none() {
        return;
    }
    release(process_id);
    clear_stopped(process_id);
    // 스스로 멈춘 것은 스스로 일어나며 제가 멈춘 것들을 돌린다. 여기서 돌리면 멈춘 수가 어긋난다.
    match bell_of(process_id) {
        Some(bell) => set(&bell),
        None => process::resume_tree(process_id),
    }
}

/// 멈춘 프로세스와 그것이 띄운 것들을 모두 끝낸다. 멈춘 채로 남는 것이 없게 한다.
pub fn end_tree(process_id: u32) {
    let tree = process::tree(process_id);
    for id in &tree {
        let _ = process::terminate(*id, 129);
    }
    // 끝내는 사이에 멈춰 있던 것이 다시 돌 일은 없지만, 끝내지 못한 것이 있으면 멈춘 채로 두지 않는다.
    for id in tree.iter().rev() {
        let _ = process::resume(*id);
        clear_stopped(*id);
    }
}

/// 터미널의 앞쪽: 프로세스 그룹의 번호와, 그렇게 정한 프로세스(작업 제어를 하는 쉘)의 ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Foreground {
    pub group: u32,
    pub shell: u32,
}

fn foreground_file() -> Option<PathBuf> {
    let console = crate::console::identity()?;
    Some(folder()?.join(format!("fg-{console:x}")))
}

/// 이 콘솔의 앞쪽을 정한다.
pub fn set_foreground(foreground: Foreground) {
    // 프로세스 번호는 다시 쓰인다. 쉘이 만들어진 때를 함께 적어, 끝난 쉘의 기록을 다른 프로세스의 것으로
    // 잘못 보지 않게 한다.
    if let (Some(path), Some(born)) = (foreground_file(), process::created(foreground.shell)) {
        write(
            path,
            &format!("{} {} {born}", foreground.group, foreground.shell),
        );
    }
}

/// 앞쪽 기록의 글을 읽는다. 적힌 쉘이 지금도 그 프로세스일 때만 믿는다.
fn parse_foreground(text: &str) -> Option<Foreground> {
    let mut fields = text.split_whitespace();
    let group: u32 = fields.next()?.parse().ok()?;
    let shell: u32 = fields.next()?.parse().ok()?;
    let born: u64 = fields.next()?.parse().ok()?;
    (process::is_running(shell) && process::created(shell) == Some(born))
        .then_some(Foreground { group, shell })
}

/// 이 콘솔의 앞쪽. 정한 쉘이 이미 끝났으면 없다.
pub fn foreground() -> Option<Foreground> {
    parse_foreground(&fs::read_to_string(foreground_file()?).ok()?)
}

/// 주인이 사라진 기록을 치운다: 끝난 프로세스의 멈춤 표시와, 끝난 쉘이 남긴 앞쪽 기록.
pub fn sweep() {
    let Some(entries) = folder().and_then(|folder| fs::read_dir(folder).ok()) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(process_id) = name.strip_prefix("stop-") {
            match process_id.parse() {
                // 살아 있는지 물으면 죽은 것의 표시는 지워진다.
                Ok(process_id) => drop(stopped(process_id)),
                Err(_) => drop(fs::remove_file(entry.path())),
            }
        } else if name.starts_with("fg-") {
            let alive = fs::read_to_string(entry.path())
                .ok()
                .and_then(|text| parse_foreground(&text));
            if alive.is_none() {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

/// 이 프로세스가 정해 둔 앞쪽을 지운다 (쉘이 끝날 때).
pub fn forget_foreground(shell: u32) {
    if let Some(path) = foreground_file()
        && foreground().is_none_or(|foreground| foreground.shell == shell)
    {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::Block;
    use std::process::{Child, Command};
    use std::time::{Duration, Instant};

    /// 자식 쪽이 할 일을 고르는 환경 변수. 값은 `할 일:덩이의 이름`이다.
    const ROLE: &str = "ZACOSH_JOBSTATE_CHILD";

    fn child(role: &str, name: &str) -> Child {
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "jobstate::tests::child_side"])
            .env(ROLE, format!("{role}:{name}"))
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    }

    fn count(block: &Block) -> u32 {
        let mut value = [0; 4];
        block.hold().unwrap().read(0, &mut value);
        u32::from_le_bytes(value)
    }

    /// `done`이 참이 될 때까지 길어야 10초 기다린다.
    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let limit = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < limit, "{what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn only_marks_that_no_one_is_writing_are_cleaned_up() {
        let mut child = child("sleep", "-");
        let id = child.id();
        let path = stop_file(id).unwrap();
        // 만들어졌지만 아직 적히지 않은 표시: 멈춘 것은 아니고, 지우지도 않는다.
        write(path.clone(), "");
        let empty = (stopped(id), path.exists());
        // 번호를 먼저 쓰던 프로세스의 표시: 새 프로세스가 멈춘 것으로 보이지 않고, 지워진다.
        write(path.clone(), "19 1");
        let reused = (stopped(id), path.exists());
        child.kill().unwrap();
        child.wait().unwrap();
        // 끝난 프로세스의 것은 비어 있어도 지워진다.
        write(path.clone(), "");
        let gone = (stopped(id), path.exists());
        assert_eq!(
            (empty, reused, gone),
            ((None, true), (None, false), (None, false))
        );
    }

    /// 쉬지 않고 덩이를 쥐었다 놓는다. 멈춰 세워지기 가장 나쁜 프로세스다.
    fn churn(block: &Block) -> ! {
        loop {
            let grip = block.hold().unwrap();
            let mut value = [0; 4];
            grip.read(0, &mut value);
            grip.write(
                0,
                &(u32::from_le_bytes(value).wrapping_add(1)).to_le_bytes(),
            );
        }
    }

    /// 아래 테스트들이 자식으로 실행하는 쪽. 직접 실행되면 아무것도 하지 않는다.
    #[test]
    fn child_side() {
        let Ok(role) = std::env::var(ROLE) else {
            return;
        };
        let (role, name) = role.split_once(':').unwrap();
        if role == "sleep" {
            std::thread::sleep(Duration::from_secs(60));
            return;
        }
        let (block, _) = Block::create(name, 64).unwrap();
        if role == "churn" {
            churn(&block);
        }
        let own = process::own_id();
        let name = name.to_string();
        std::thread::spawn(move || churn(&Block::create(&name, 64).unwrap().0));
        for _ in 0..20 {
            let halt = Halt::new(own).unwrap();
            mark_stopped(own, 19);
            halt.sleep();
            std::thread::sleep(Duration::from_millis(2));
        }
        std::process::exit(7);
    }

    #[test]
    fn a_suspended_process_holds_nothing_others_wait_for() {
        let name = format!("jobstate-test-{}-churn", std::process::id());
        let (block, _) = Block::create(&name, 64).unwrap();
        let mut child = child("churn", &name);
        until("the child works", || count(&block) != 0);
        let mut frozen_rounds = 0;
        for _ in 0..200 {
            let Ok(frozen) = process::suspend(child.id()) else {
                continue;
            };
            frozen_rounds += 1;
            let asked = Instant::now();
            let before = count(&block);
            assert!(asked.elapsed() < Duration::from_millis(500));
            assert_eq!(count(&block), before, "it runs while suspended");
            frozen.thaw();
        }
        assert!(frozen_rounds > 100, "{frozen_rounds}");
        let before = count(&block);
        until("it runs again", || count(&block) != before);
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn a_process_that_stopped_itself_is_woken_however_early() {
        let name = format!("jobstate-test-{}-halt", std::process::id());
        let (block, _) = Block::create(&name, 64).unwrap();
        let mut child = child("halt", &name);
        let id = child.id();
        for round in 0..20 {
            until("it stops", || stopped(id).is_some());
            // 절반은 막 멈추려는 참에, 절반은 다 멈춘 뒤에 깨운다.
            if round % 2 == 1 {
                std::thread::sleep(Duration::from_millis(100));
                let before = count(&block);
                std::thread::sleep(Duration::from_millis(5));
                assert_eq!(count(&block), before, "a thread runs while stopped");
            }
            continue_tree(id);
        }
        until("it ends", || child.try_wait().unwrap().is_some());
        assert_eq!(child.wait().unwrap().code(), Some(7));
    }
}
