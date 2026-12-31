//! 작업 제어가 프로세스들 사이에서 나누는 상태: 어느 프로세스가 멈춰 있는가, 터미널의 앞쪽에 있는 것은
//! 누구인가.
//!
//! Windows에는 멈춘 프로세스를 부모에게 알려 주는 것도, 터미널의 앞쪽 프로세스 그룹도 없다. 그래서 작은
//! 파일로 적어 둔다 (`%LOCALAPPDATA%\zacosh\tty\jobs`). 쉘과 Linux 프로그램을 돌리는 쪽이 함께 본다. 같은
//! 사용자의 프로세스만 읽고 쓴다.

use std::fs;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::PathBuf;

use windows_sys::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

use crate::fifo::{owned, wide};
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

/// 이 프로세스가 띄운 것들을 멈추고 이 프로세스도 멈춘다. 다른 프로세스가 다시 돌리면 돌아온다.
pub fn stop_self() {
    stop_below();
    suspend_self();
}

/// 스스로 멈추는 프로세스가 "아직 멈추라고 적혀 있는지 보고 멈추는" 동안 쥐는 문. 멈춰 있는 동안에도 쥐고 있고, 다시 돌면
/// 놓는다. 깨우는 쪽은 적힌 것을 지운 다음 이 문이 열릴 때까지 깨우면 된다: 언제 멈추든 놓치지 않는다.
struct Door(OwnedHandle);

impl Door {
    fn new(process_id: u32) -> Option<Self> {
        let name = wide(&format!("Local\\zacosh-halt-{process_id}"));
        // SAFETY: 이름은 0으로 끝나는 UTF-16이고 부르는 동안 살아 있다. 처음부터 쥐지는 않는다.
        owned(unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) })
            .ok()
            .map(Self)
    }

    /// 길어야 `milliseconds` 동안 기다려 쥔다. 쥔 프로세스가 죽었으면 바로 쥐어진다.
    fn hold(&self, milliseconds: u32) -> bool {
        // SAFETY: 살아 있는 뮤텍스 핸들이다.
        let outcome = unsafe { WaitForSingleObject(self.0.as_raw_handle(), milliseconds) };
        matches!(outcome, WAIT_OBJECT_0 | WAIT_ABANDONED)
    }

    /// 쥔 스레드가 놓는다.
    fn release(&self) {
        // SAFETY: 살아 있는 뮤텍스 핸들이다. 쥐지 않은 스레드가 부르면 실패할 뿐이다.
        unsafe { ReleaseMutex(self.0.as_raw_handle()) };
    }
}

/// `known_as`가 아직 멈췄다고 적혀 있으면 이 프로세스를 멈춘다. [`mark_stopped`]와 [`stop_below`] 다음에 부른다. 그사이에
/// 누가 다시 돌렸으면 멈추지 않고, 멈춰 둔 자손들을 다시 돌린다.
pub fn halt(known_as: u32) {
    let door = Door::new(known_as).filter(|door| door.hold(u32::MAX));
    if stopped(known_as).is_some() {
        suspend_self();
    } else {
        let own = process::own_id();
        for id in process::tree(own).into_iter().rev() {
            if id != own {
                let _ = process::resume(id);
            }
        }
    }
    if let Some(door) = door {
        door.release();
    }
}

/// 이 프로세스를 멈춘다. 함께 보는 메모리를 쥔 채로 멈추지 않게 한다.
pub fn suspend_self() {
    let _still = crate::shared::still();
    let _ = process::suspend(process::own_id());
}

/// 이 프로세스가 띄운 것들을 멈춘다.
pub fn stop_below() {
    let own = process::own_id();
    let mut stopped: Vec<u32> = Vec::new();
    for _ in 0..8 {
        let fresh: Vec<u32> = process::tree(own)
            .into_iter()
            .filter(|id| *id != own && !stopped.contains(id))
            .collect();
        if fresh.is_empty() {
            break;
        }
        for id in fresh {
            let _ = process::suspend(id);
            stopped.push(id);
        }
    }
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
    process::resume_tree(process_id);
    // 스스로 멈추는 프로세스는 멈췄다고 적은 뒤에야 멈춘다. 그 사이에 깨우면 깨운 것이 헛일이 되고 프로세스는 영영
    // 멈춘다. 문이 열릴 때까지 다시 깨운다. 문이 열렸으면 다시 돌고 있거나, 아직 멈추지 않았고 지운 것을 보게 된다.
    // 그사이 누가 다시 멈추라고 했으면 그만둔다.
    let door = Door::new(process_id);
    for _ in 0..500 {
        if door.as_ref().is_none_or(|door| door.hold(10)) {
            break;
        }
        if stopped(process_id).is_some() {
            return;
        }
        process::resume_tree(process_id);
    }
    if let Some(door) = door {
        door.release();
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
