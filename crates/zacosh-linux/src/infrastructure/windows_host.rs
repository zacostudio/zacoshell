//! 손님이 보는 파일과 시계를 Windows의 것으로 댄다. 경로는 쉘과 같은 가상 경로다.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::fs;
use std::io::{self, IsTerminal, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::{FileExt, FileTypeExt, MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, IntoRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use zacosh_kernel::domain::links::{self, hashed, since_1970};
use zacosh_kernel::domain::{exit_status, permission, vpath};
use zacosh_win32::io::{FileFacts, HandleKind};
use zacosh_win32::process::{self, Child, SpawnRequest};

use super::pipe::Pipe;
use super::{fifo, guarded, roster, tty};

use super::lock_table::{self, Keeper};
use crate::domain::errno::Errno;
use crate::domain::lent::Lent;
use crate::domain::locks::Lock;
use crate::domain::port::{
    Allocate, Birth, Children, Courier, Ends, Entry, File, Host, Kind, Machine, Member, Mount,
    Open, Outside, Passed, Program, Ready, Recorded, Rest, Socket, Spawn, Status, Stream, Terminal,
    Waiter, Whence, device_number, filesystem,
};
use crate::domain::signals::Info;

#[derive(Default)]
pub struct WindowsHost {
    children: Arc<WindowsChildren>,
    /// 자식을 이 프로세스에 묶어 둔 끈들. 이 프로세스가 끝날 때 함께 닫힌다.
    ties: Vec<zacosh_win32::job::JobObject>,
    /// 방금 상태를 알아본 링크와 장부에 적힌 그 주인. 바로 이어서 묻는 주인을 장부에서 또 찾지 않는다.
    last_owner: Option<(String, Option<(u32, u32)>)>,
    /// 이 프로세스가 쥔 파일 잠금의 임자.
    keeper: Option<Keeper>,
    /// 안에 만드는 디렉터리가 저절로 이름의 대소문자를 가리는 디렉터리와, 그것을 알아본 때.
    distinct: Option<(String, std::time::Instant)>,
}

/// 이 프로세스가 만든 자식들.
#[derive(Default)]
struct WindowsChildren {
    list: Mutex<Vec<Arc<Child>>>,
}

impl WindowsChildren {
    fn list(&self) -> std::sync::MutexGuard<'_, Vec<Arc<Child>>> {
        self.list
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl Children for WindowsChildren {
    fn reap(&self, id: Option<u32>, block: bool) -> Result<Option<(u32, i32)>, Errno> {
        loop {
            let candidates: Vec<Arc<Child>> = self
                .list()
                .iter()
                .filter(|child| id.is_none_or(|id| child.id() == id))
                .cloned()
                .collect();
            if candidates.is_empty() {
                return Err(Errno::ECHILD);
            }
            for child in &candidates {
                if let Ok(Some(code)) = child.try_wait() {
                    let mut list = self.list();
                    // 다른 스레드가 먼저 거뒀으면 다시 본다.
                    if let Some(at) = list.iter().position(|other| Arc::ptr_eq(other, child)) {
                        list.remove(at);
                        drop(list);
                        // 가상 콘솔에서 돌았으면 남은 출력을 다 옮기고 터미널을 거둔다.
                        zacosh_win32::pty::finish(child.id());
                        fifo::finish(child.id());
                        super::conpty::finish(child.id());
                        return Ok(Some((child.id(), code as i32)));
                    }
                }
            }
            if !block {
                return Ok(None);
            }
            let waiting: Vec<&Child> = candidates.iter().map(Arc::as_ref).collect();
            // 아무 자식이나 기다릴 때는 그사이 새로 생긴 자식도 보도록 가끔 다시 센다.
            process::wait_any(&waiting, id.is_none().then_some(200));
        }
    }

    fn kill(&self, id: u32, status: i32) -> Result<(), Errno> {
        let child = self
            .list()
            .iter()
            .find(|child| child.id() == id)
            .cloned()
            .ok_or(Errno::ESRCH)?;
        // 이미 끝난 자식을 끝내려 하면 실패하지만, 결과는 같다.
        let _ = child.terminate(status as u32);
        Ok(())
    }

    fn has(&self, id: u32) -> bool {
        self.list().iter().any(|child| child.id() == id)
    }

    fn all(&self) -> Vec<u32> {
        self.list().iter().map(|child| child.id()).collect()
    }

    fn pause(&self, id: Option<u32>, limit: Duration) {
        let candidates: Vec<Arc<Child>> = self
            .list()
            .iter()
            .filter(|child| id.is_none_or(|id| child.id() == id))
            .cloned()
            .collect();
        let waiting: Vec<&Child> = candidates.iter().map(Arc::as_ref).collect();
        let limit = u32::try_from(limit.as_millis())
            .unwrap_or(u32::MAX - 1)
            .max(1);
        if waiting.is_empty() {
            std::thread::sleep(Duration::from_millis(u64::from(limit)));
        } else {
            process::wait_any(&waiting, Some(limit));
        }
    }

    fn watch(&self, id: u32, gone: Box<dyn FnOnce(i32) + Send>) {
        let found = self.list().iter().find(|child| child.id() == id).cloned();
        let Some(child) = found else {
            return;
        };
        // 기다리기만 하는 스레드다. 스택은 작게 잡는다.
        let _ = std::thread::Builder::new()
            .stack_size(64 << 10)
            .spawn(move || {
                loop {
                    if let Ok(Some(code)) = child.try_wait() {
                        gone(code as i32);
                        return;
                    }
                    if process::wait_any(&[&child], None).is_none() {
                        return;
                    }
                }
            });
    }

    fn ended(&self, among: &[u32]) -> Option<(u32, i32)> {
        self.list()
            .iter()
            .filter(|child| among.contains(&child.id()))
            .find_map(|child| Some((child.id(), child.try_wait().ok()?? as i32)))
    }

    fn usage(&self, id: u32) -> (u64, u64) {
        self.list()
            .iter()
            .find(|child| child.id() == id)
            .and_then(|child| child.times())
            .map_or((0, 0), |times| (times.user, times.kernel))
    }

    fn bequeath(&self, heir: u32) -> Vec<(u32, u64)> {
        self.list()
            .iter()
            .filter_map(|child| Some((child.id(), child.give(heir).ok()?)))
            .collect()
    }

    fn pass(&self) -> Vec<(u32, u64)> {
        self.list()
            .iter()
            .filter_map(|child| Some((child.id(), child.pass().ok()?)))
            .collect()
    }

    fn adopt(&self, id: u32, handle: u64) -> bool {
        let Some(child) = Child::adopt(id, handle) else {
            return false;
        };
        let mut list = self.list();
        if list.iter().all(|other| other.id() != id) {
            list.push(Arc::new(child));
        }
        true
    }
}

impl Rest for zacosh_win32::jobstate::Halt {
    fn wake(&self) {
        self.wake();
    }

    fn sleep(&self) {
        self.sleep();
    }
}

/// 신호를 다른 프로세스의 우편함에 넣는다.
pub(super) struct Mailman;

impl Courier for Mailman {
    fn signal(&self, target: u32, signal: u32) -> bool {
        let letter = exit_status::signal_letter(signal, std::process::id());
        let post = |name: String| zacosh_win32::mailbox::post_to(target, &name, &letter).is_ok();
        // Linux 프로그램이면 그 우편함으로, 쉘(zacosh)이면 쉘의 우편함으로 간다.
        post(exit_status::signal_box(target))
            || (exit_status::shell_takes(signal) && post(exit_status::shell_box(target)))
    }

    fn send(&self, target: u32, signal: u32, info: &Info) -> bool {
        let mut letter = exit_status::signal_letter(signal, std::process::id()).to_vec();
        letter.extend(info.encode());
        zacosh_win32::mailbox::post_to(target, &exit_status::signal_box(target), &letter).is_ok()
            || (exit_status::shell_takes(signal)
                && zacosh_win32::mailbox::post_to(
                    target,
                    &exit_status::shell_box(target),
                    // 쉘은 딸린 정보를 모른다.
                    &letter[..8],
                )
                .is_ok())
    }

    fn rename(&self, process: u32, name: [u8; 16]) {
        roster::rename(process, name);
    }

    fn names(&self) -> Vec<(u32, String)> {
        roster::names()
    }

    fn join(&self, member: Member) -> Member {
        roster::join(member)
    }

    fn member(&self, process: u32) -> Option<Member> {
        roster::member(process)
    }

    fn change(&self, process: u32, work: &mut dyn FnMut(&mut Member)) {
        roster::change(process, work);
    }

    fn session_of(&self, group: u32) -> Option<u32> {
        roster::session_of(group)
    }

    fn depart(&self, process: u32, usage: (u64, u64)) {
        roster::depart(process, usage);
    }

    fn group_of(&self, known_as: u32) -> Option<u32> {
        roster::group_of(known_as)
    }

    fn usage_of(&self, known_as: u32) -> Option<(u64, u64)> {
        roster::usage_of(known_as)
    }

    fn parent_of(&self, process: u32) -> Option<u32> {
        roster::parent_of(process)
    }

    fn reaps(&self, process: u32, wanted: Option<bool>) -> bool {
        roster::reaps(process, wanted)
    }

    fn heir_of(&self, process: u32) -> Option<u32> {
        roster::heir_of(process)
    }

    fn leave_handles(&self, handles: &[(u32, u64)]) {
        roster::leave_handles(handles);
    }

    fn take_orphans(&self, process: u32) -> Vec<(u32, u64)> {
        roster::take_orphans(process)
    }

    fn watch(&self, process: u32, gone: Box<dyn FnOnce() + Send>) {
        let Some(watched) = Child::adopt(process, 0) else {
            return;
        };
        // 기다리기만 하는 스레드다. 스택은 작게 잡는다.
        let _ = std::thread::Builder::new()
            .stack_size(64 << 10)
            .spawn(move || {
                if process::wait_any(&[&watched], None).is_some() {
                    gone();
                }
            });
    }

    fn members(&self) -> Vec<Member> {
        roster::members()
    }

    fn bury(&self, known_as: u32) {
        roster::bury(known_as);
    }

    fn files_of(&self, process: u32) -> Option<Vec<(u32, String)>> {
        super::inquiry::files_of(process)
    }

    fn answer(&self, asker: u32, question: u32, files: &[(u32, String)]) {
        super::inquiry::answer(asker, question, files);
    }

    fn shed_elsewhere(&self, identity: (u64, u64)) {
        super::inquiry::shed_elsewhere(identity);
    }

    fn shed_question(&self, asker: u32, question: u32) -> Option<(u64, u64)> {
        super::inquiry::shed_question(asker, question)
    }

    fn deliver(&self, process: u32, signal: u32, info: &Info) -> bool {
        roster::signal(process, signal, info)
    }

    fn leave(&self, process: u32, signal: u32, info: &Info) {
        roster::leave(process, signal, info);
    }

    fn take_pending(&self, process: u32) -> Vec<(u32, Option<Info>)> {
        roster::take_pending(process)
    }

    fn signal_group(
        &self,
        group: u32,
        signal: u32,
        info: &Info,
        except: u32,
        sender: Option<&Member>,
    ) -> Result<(), Errno> {
        roster::signal_group(group, signal, info, except, sender)
    }

    fn may_reach(&self, me: &Member, target: u32, signal: u32) -> Result<(), Errno> {
        use zacosh_win32::system::Verdict;
        match roster::weigh(me, target, signal) {
            Verdict::Allowed => Ok(()),
            Verdict::Denied => Err(Errno::EPERM),
            Verdict::Absent => Err(Errno::ESRCH),
        }
    }

    fn is_shell(&self, process: u32) -> bool {
        zacosh_win32::system::published(process).is_some()
    }

    fn is_stranger(&self, process: u32) -> bool {
        !roster::strangers(Some(process)).is_empty()
    }

    fn forget_terminal(&self, session: u32, terminal: u32) {
        roster::forget_terminal(session, terminal);
    }

    fn may_stop(&self, process: u32) -> bool {
        roster::may_stop(process)
    }

    fn prepare_stop(&self, known_as: u32) -> Option<Arc<dyn Rest>> {
        Some(Arc::new(zacosh_win32::jobstate::Halt::new(known_as)?))
    }

    fn stop_self(
        &self,
        rest: &dyn Rest,
        known_as: u32,
        signal: u32,
        parent: u32,
        files: &[(u32, String)],
    ) {
        const SIGCHLD: u32 = 17;
        // 다시 돌 때까지 쥐고 있는다.
        let _shown = super::inquiry::leave(process::own_id(), files);
        zacosh_win32::jobstate::mark_stopped(known_as, signal as u8);
        let me = roster::member(process::own_id()).unwrap_or_default();
        let info = Info {
            code: 5,
            first: known_as,
            second: me.user,
            third: u64::from(signal),
        };
        let _ = roster::signal(parent, SIGCHLD, &info) || self.signal(parent, SIGCHLD);
        rest.sleep();
        // 편지로 깨었으면 적힌 것이 남아 있다.
        zacosh_win32::jobstate::clear_stopped(known_as);
    }

    fn stop(&self, process: u32, known_as: u32, signal: u32) {
        zacosh_win32::process::suspend_tree(process);
        zacosh_win32::jobstate::mark_stopped(known_as, signal as u8);
    }

    fn resume(&self, process: u32) {
        zacosh_win32::jobstate::continue_tree(process);
    }

    fn stopped(&self, process: u32) -> Option<u32> {
        zacosh_win32::jobstate::stopped(process).map(u32::from)
    }

    fn stopped_child(&self, process: u32) -> Option<u32> {
        zacosh_win32::jobstate::watched(process).map(u32::from)
    }

    fn foreground(&self) -> Option<(u32, u32)> {
        zacosh_win32::jobstate::foreground().map(|front| (front.group, front.shell))
    }

    fn set_foreground(&self, group: u32, shell: u32) {
        zacosh_win32::jobstate::set_foreground(zacosh_win32::jobstate::Foreground { group, shell });
    }
}

/// 터미널에서 멈춤 글쇠(Ctrl+Z)를 받았다: 앞쪽에 있는 작업에 `SIGTSTP`을 보낸다. 작업 제어를 하는 쉘이
/// 없으면 아무것도 하지 않고 `false`를 돌려준다.
fn terminal_stop() -> bool {
    const SIGTSTP: u32 = 20;
    let Some(front) = zacosh_win32::jobstate::foreground() else {
        return false;
    };
    let post = |target: u32, letter: [u8; 8]| {
        zacosh_win32::mailbox::post_to(target, &exit_status::signal_box(target), &letter).is_ok()
    };
    // 앞쪽을 정한 것이 Linux 쉘이면 그 쉘이 제 작업에 전한다. 아니면(이 쉘의 프롬프트에서 띄운 것이면)
    // 앞쪽의 프로그램이 직접 받는다.
    // 둘 다 받지 못하면 그만둔다: 기록에 적힌 번호만 믿고 프로세스를 멈추지는 않는다.
    let _ = post(front.shell, exit_status::group_letter(SIGTSTP, front.group))
        || post(front.group, exit_status::signal_letter(SIGTSTP, 0));
    true
}

/// 가상 콘솔에서 도는 프로그램 `child`에게 터미널을 내줄 때와 거둘 때를 지켜본다.
///
/// 유닉스에서는 터미널이 앞쪽 작업에게만 글쇠를 준다. 여기서는 이 프로세스가 그 일을 한다: 이 프로세스의
/// 그룹 `group`이 터미널의 앞쪽이고 멈춰 있지 않을 때만 글쇠를 전한다. 쉘의 `fg`가 앞쪽을 바꾸고 다시 돌리면
/// 글쇠가 돌아오고, `bg`로 뒤에서 돌 때는 오지 않는다.
fn watch_terminal(child: u32, group: u32, known_as: u32, keyed: Arc<Mutex<Option<Instant>>>) {
    /// 멈춤 글쇠를 받은 뒤 멈춤이 적힐 때까지 기다려 주는 시간.
    const SETTLE: Duration = Duration::from_secs(2);
    let watch = move || {
        loop {
            std::thread::sleep(Duration::from_millis(100));
            if !zacosh_win32::pty::owns(child) {
                return;
            }
            let front = zacosh_win32::jobstate::foreground();
            // 이 프로그램이 멈췄거나, 이 프로그램이 든 작업 전체가 멈췄다.
            let held = zacosh_win32::jobstate::stopped(known_as).is_some()
                || front
                    .is_some_and(|front| zacosh_win32::jobstate::stopped(front.group).is_some());
            {
                // 멈춤 글쇠를 막 받았다. 멈춤이 적히기 전에 글쇠를 도로 내주지 않는다.
                let mut keyed = keyed
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                match *keyed {
                    Some(since) if !held && since.elapsed() < SETTLE => continue,
                    _ => *keyed = None,
                }
            }
            if !held && front.is_some_and(|front| front.group == group) {
                zacosh_win32::pty::bring_front(child);
            } else {
                zacosh_win32::pty::detach(child);
            }
        }
    };
    let _ = std::thread::Builder::new()
        .name("terminal watch".to_string())
        .stack_size(64 << 10)
        .spawn(watch);
}

/// 넘기려고 복제한 핸들을 잠깐 쥔다. 놓을 때 닫지 않으려면 [`lend`]로 되돌린다.
fn borrow_passed(value: u64) -> Option<OwnedHandle> {
    process::adopt_handle(value)
}

/// [`borrow_passed`]로 쥔 것을 닫지 않고 놓는다.
fn lend(handles: Vec<OwnedHandle>) {
    for handle in handles {
        let _ = handle.into_raw_handle();
    }
}

/// `fork`로 만든 자식이라는 표시.
const FORK: &str = "--linux-fork";

/// 이 프로세스를 띄운 Windows 프로그램들 위의 Linux 프로그램. 가상 터미널 안에서 도는 Windows 쉘이 띄운 것이면 그 세션에 든다.
fn launcher() -> Option<Member> {
    static FOUND: OnceLock<Option<Member>> = OnceLock::new();
    *FOUND.get_or_init(|| {
        let found = process::ancestors().into_iter().find_map(roster::living)?;
        // 그 터미널이 지금도 그 세션의 것일 때만 믿는다.
        let state = tty::find(found.terminal)?.state()?;
        (found.has_pseudo() && state.session == found.session).then_some(found)
    })
}

/// Windows 프로그램에게 가상 터미널 대신 준 파이프([`zacosh_win32::io::terminal_pipe`])를 물려받았으면, 그 터미널을 바로 연다.
fn terminal_behind(handle: BorrowedHandle<'_>) -> Option<Stream> {
    let name = zacosh_win32::io::pipe_name(handle)?;
    let name = name.strip_prefix('\\').unwrap_or(&name);
    if !name.starts_with("msys-") && !name.starts_with("zacosh-") {
        return None;
    }
    let (_, rest) = name.split_once("-pty")?;
    let (number, _) = rest.strip_suffix("-master")?.split_once('-')?;
    let number: u32 = number.parse().ok()?;
    // 진짜 MSYS의 터미널에도 번호가 있다. 이 계층의 것은 지금의 세션에 적혀 있는 것뿐이다.
    if launcher()?.terminal != number {
        return None;
    }
    Some(Stream {
        file: Box::new(tty::End::open(number).ok()?),
        path: format!("/dev/pts/{number}"),
        flags: 2,
    })
}

/// 물려받은 표준 입출력이 파일이나 파이프, `NUL`이면 그것으로 다룬다. 그래야 `stat`과 자리 옮기기, `/dev/stdin`으로 다시
/// 여는 것이 Linux와 같다. 터미널이거나 알 수 없는 것이면 `None`이다.
fn inherited(number: u32) -> Option<Stream> {
    taken_over(standard_handle(number)?, number)
}

/// 물려받은 핸들을 그것이 가리키는 것으로 다룬다. `number`는 표준 입출력의 번호이고, 다른 번호의 것이면 읽는 것은 0, 쓰는
/// 것은 1이다.
fn taken_over(handle: BorrowedHandle<'_>, number: u32) -> Option<Stream> {
    // FILE_READ_DATA, FILE_WRITE_DATA, FILE_APPEND_DATA.
    let access = zacosh_win32::io::access_of(handle).unwrap_or(if number == 0 { 1 } else { 2 });
    let (reads, writes) = (access & 1 != 0, access & 6 != 0);
    let owned = || handle.try_clone_to_owned().ok().map(fs::File::from);
    match zacosh_win32::io::handle_kind(handle) {
        HandleKind::Disk => {
            let native = zacosh_win32::io::current_path(handle).unwrap_or_default();
            // 끝에 덧붙일 권한만 있으면 `>>`로 연 것이다.
            let append = access & 6 == 4;
            let flags = match (reads, writes) {
                (true, true) => 2,
                (false, true) => 1,
                _ => 0,
            } | if append { 0x8400 } else { 0x8000 };
            Some(Stream {
                path: if native.is_empty() {
                    String::new()
                } else {
                    vpath::mounts().to_virtual(&native)
                },
                file: Box::new(Regular::new(owned()?, native, append)),
                flags,
            })
        }
        HandleKind::Pipe => {
            if let Some(stream) = terminal_behind(handle) {
                return Some(stream);
            }
            Pipe::inherited(handle, number)
        }
        HandleKind::Character => Some(Stream {
            file: Box::new(Standard { number }),
            path: "/dev/null".to_string(),
            flags: if reads && writes {
                2
            } else {
                u64::from(writes)
            },
        }),
        HandleKind::Unknown => None,
    }
}

/// 쉘이 넘겨준 파일 하나. 다룰 수 없는 종류(이벤트, 프로세스 등)면 `None`이다.
fn lent_stream(handle: OwnedHandle, lent: &Lent, keeper: Option<Keeper>) -> Option<Stream> {
    let borrowed = handle.as_handle();
    // 화면이나 글쇠: Linux에서는 모두 같은 터미널이다.
    if zacosh_win32::console::is_console(borrowed) {
        return Some(Stream {
            file: Box::new(Standard {
                number: CONTROLLING,
            }),
            path: String::new(),
            flags: 2,
        });
    }
    let disk = zacosh_win32::io::handle_kind(borrowed) == HandleKind::Disk;
    let mut stream = taken_over(borrowed, u32::from(lent.write))?;
    if disk {
        let native = zacosh_win32::io::current_path(borrowed).unwrap_or_default();
        let append = stream.flags & 0x400 != 0;
        let file = fs::File::from(handle);
        let keeper = Kept::new(keeper);
        stream.file = if file.metadata().is_ok_and(|found| found.is_dir()) {
            Box::new(Directory {
                path: native,
                keeper,
            })
        } else {
            Box::new(Regular {
                keeper,
                ..Regular::new(file, native, append)
            })
        };
    }
    Some(stream)
}

/// 이 프로세스의 표준 입출력 핸들. 없으면 `None`이다. 번호가 [`CONTROLLING`]이면 터미널의 화면이다.
fn standard_handle(number: u32) -> Option<BorrowedHandle<'static>> {
    static STREAMS: OnceLock<(io::Stdin, io::Stdout, io::Stderr)> = OnceLock::new();
    let (input, output, error) = STREAMS.get_or_init(|| (io::stdin(), io::stdout(), io::stderr()));
    let (raw, handle) = match number {
        0 => (input.as_raw_handle(), input.as_handle()),
        1 => (output.as_raw_handle(), output.as_handle()),
        CONTROLLING => return console_output().map(AsHandle::as_handle),
        _ => (error.as_raw_handle(), error.as_handle()),
    };
    (!raw.is_null() && raw as isize != -1).then_some(handle)
}

fn windows(path: &str) -> String {
    vpath::mounts().to_windows(path)
}

/// 이 프로그램이 시작할 때 받은 `PATH`의 폴더들을 견주는 꼴로. 상대 경로와 빈 칸(현재 폴더)은 넣지 않는다.
fn program_folders() -> &'static [String] {
    static FOLDERS: OnceLock<Vec<String>> = OnceLock::new();
    FOLDERS.get_or_init(|| {
        let list = std::env::var_os("PATH").unwrap_or_default();
        vpath::split_list(&list.to_string_lossy())
            .iter()
            .filter(|entry| vpath::is_absolute(entry))
            .map(|entry| folder_key(&windows(entry)))
            .collect()
    })
}

/// 폴더의 이름을 견주는 꼴.
fn folder_key(native: &str) -> String {
    native
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_lowercase()
}

pub(super) fn errno(error: io::Error) -> Errno {
    Errno::from_io(&zacosh_win32::attributes::precise(error))
}

/// 새로 만들다 난 오류. 지워진 이름을 다른 프로그램이 계속 잡고 있으면 그 이름을 쓸 수 없을 뿐, 권한이 없거나 폴더가 없는 것이
/// 아니다.
pub(super) fn unmade(error: io::Error) -> Errno {
    if zacosh_win32::attributes::is_going(&error) {
        Errno::EBUSY
    } else {
        errno(error)
    }
}

/// 1970년부터의 초와 나노초. 그 전이면 초가 음수다 (나노초는 언제나 앞으로 센다).
pub(super) fn time(time: io::Result<SystemTime>) -> (i64, u32) {
    time.map_or((0, 0), since_1970)
}

/// [`time`]의 반대. NTFS가 적을 수 있는 때(1601년부터 30828년까지)를 벗어나면, Linux의 파일 시스템이 하듯 그 끝으로
/// 당긴다. 1601년의 첫 순간은 Windows에서 "바꾸지 않는다"는 뜻이라 한 눈금 뒤로 한다.
fn moment((seconds, nanos): (i64, u32)) -> SystemTime {
    /// 1601년부터 1970년까지, 100나노초로.
    const BEFORE: i128 = 116_444_736_000_000_000;
    let ticks = i128::from(seconds) * 10_000_000 + i128::from(nanos / 100);
    let ticks = ticks.clamp(1 - BEFORE, i128::from(i64::MAX) - BEFORE);
    let apart = ticks.unsigned_abs();
    let apart = Duration::new(
        (apart / 10_000_000) as u64,
        (apart % 10_000_000) as u32 * 100,
    );
    if ticks < 0 {
        UNIX_EPOCH - apart
    } else {
        UNIX_EPOCH + apart
    }
}

/// 볼륨의 장치 번호. 주 번호는 12비트, 부 번호는 8비트에 담는다: `stat`과 `statx`가 같은 값을 보여 주는 크기다.
/// 만들어 보여 주는 것들(`/proc`, 터미널, 파이프)의 주 번호는 0이고 볼륨의 것은 0이 아니다.
fn device_of(volume: u64) -> u64 {
    let mixed = (volume ^ volume >> 32).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    ((mixed >> 32) % 0xfff + 1) << 8 | mixed >> 56
}

/// Windows의 폴더 `native`가 있는 볼륨의 장치 번호. 볼 수 없으면(빈 드라이브) 없다.
pub(super) fn volume_device(native: &str) -> Option<u64> {
    let look = Look::at(native, true).ok()?;
    Some(look.facts.map_or(2, |facts| device_of(facts.volume)))
}

/// 이 프로세스의 표준 입출력: 번호, 가리키는 것, `fdinfo`에 적을 것.
pub(super) fn standard_details() -> Vec<(u32, String, zacosh_kernel::domain::procfs::Details)> {
    use zacosh_kernel::domain::{mounts, procfs::Details};
    (0..3)
        .filter_map(|number| {
            let handle = standard_handle(number)?;
            let mut stream = if handle.is_terminal() {
                None
            } else {
                inherited(number)
            }
            .unwrap_or_else(|| Stream {
                file: Box::new(Standard { number }),
                path: "/dev/pts/0".to_string(),
                flags: 2,
            });
            let status = stream.file.status().ok()?;
            let (mount, target) = if stream.path.is_empty() {
                (status.device, format!("pipe:[{}]", status.inode))
            } else {
                (
                    mounts::mount_of(&stream.path, vpath::mounts()).0,
                    stream.path,
                )
            };
            let details = Details {
                position: stream.file.seek(0, Whence::Current).unwrap_or(0),
                flags: stream.flags,
                mount,
                inode: status.inode,
            };
            Some((number, target, details))
        })
        .collect()
}

/// 경로를 한 번만 열어 알아낸 것.
pub(super) struct Look {
    metadata: fs::Metadata,
    /// 파일 번호와 이름의 수. 열지 못했으면 없다.
    facts: Option<FileFacts>,
    /// 재분석 지점이면 그 태그.
    tag: u32,
    /// 속성까지 쳐서 마지막으로 바뀐 때. 파일 시스템이 적지 않으면 없다.
    changed: Option<(i64, u32)>,
    /// 디스크에서 차지하는 바이트 수.
    room: u64,
    /// 파일에 적힌 주인, 그룹, 권한. 셋이 다 적혀 있고 읽을 수 있을 때만 있다.
    marks: Option<(u32, u32, u32)>,
}

/// NTFS가 시각을 적는 꼴(1601년부터 100나노초로 센 것)을 1970년부터의 초와 나노초로. 0은 적히지 않은 것이다.
fn from_ticks(ticks: i64) -> Option<(i64, u32)> {
    const BEFORE: i64 = 116_444_736_000_000_000;
    (ticks > 0).then(|| {
        let ticks = ticks - BEFORE;
        (
            ticks.div_euclid(10_000_000),
            ticks.rem_euclid(10_000_000) as u32 * 100,
        )
    })
}

impl Look {
    /// `follow`면 링크를 따라간다.
    fn at(native: &str, follow: bool) -> io::Result<Self> {
        let flags = if follow {
            0x0200_0000
        } else {
            0x0200_0000 | 0x0020_0000
        };
        let open = |access| {
            fs::OpenOptions::new()
                .access_mode(access)
                .custom_flags(flags)
                .open(native)
        };
        // 적힌 주인과 권한도 같은 핸들에서 읽는다. 그럴 권한이 없는 파일이면 상태만 본다.
        let opened = open(zacosh_win32::attributes::READ_ACCESS)
            .or_else(|error| match error.raw_os_error() {
                Some(5) => open(0),
                _ => Err(error),
            })
            // 지워지는 중인 것은 없는 것이다.
            .map_err(zacosh_win32::attributes::precise);
        match opened {
            Ok(file) => Self::of(&file),
            // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION: 열 수 없는 파일(`pagefile.sys`)도 디렉터리의 목록에서는
            // 알 수 있다.
            Err(error) if matches!(error.raw_os_error(), Some(5 | 32)) => {
                let metadata = if follow {
                    fs::metadata(native)?
                } else {
                    fs::symlink_metadata(native)?
                };
                Ok(Self {
                    room: metadata.len(),
                    metadata,
                    facts: listed_facts(native),
                    tag: 0,
                    changed: None,
                    marks: None,
                })
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn of(file: &fs::File) -> io::Result<Self> {
        let metadata = file.metadata()?;
        let tag = if metadata.file_attributes() & 0x400 != 0 {
            zacosh_win32::io::reparse_tag(file.as_handle()).unwrap_or(0)
        } else {
            0
        };
        // 구멍이 있는 파일(0x200)은 크기보다 적게 차지한다.
        let room = if metadata.file_attributes() & 0x200 != 0 {
            let length = metadata.len();
            let _ = zacosh_win32::io::settle(file.as_handle());
            // 1: FILE_READ_DATA. 상태를 물으려고 연 핸들에는 이 권한이 없다.
            zacosh_win32::io::reopen(file.as_handle(), 1)
                .and_then(|file| zacosh_win32::io::allocated_within(file.as_handle(), length))
                .or_else(|_| zacosh_win32::io::allocated_size(file.as_handle()))
                .map_or(length, |taken| taken.min(length))
        } else {
            metadata.len()
        };
        Ok(Self {
            metadata,
            facts: zacosh_win32::io::file_facts(file.as_handle()).ok(),
            tag,
            changed: zacosh_win32::io::change_time(file.as_handle())
                .ok()
                .and_then(from_ticks),
            room,
            marks: match zacosh_win32::attributes::read(file.as_handle()) {
                Ok((Some(user), Some(group), Some(mode))) => Some((user, group, mode)),
                _ => None,
            },
        })
    }

    /// 그 자리에 놓인 것의 (볼륨, 번호).
    fn identity(&self) -> Option<(u64, u64)> {
        self.facts.map(|facts| (facts.volume, facts.index))
    }
}

/// 열 수 없는 파일의 번호를 그것이 든 디렉터리의 목록에서 찾는다.
fn listed_facts(native: &str) -> Option<FileFacts> {
    let (above, name) = native.rsplit_once('/')?;
    let folder = open_directory(&format!("{above}/")).ok()?;
    let facts = zacosh_win32::io::file_facts(folder.as_handle()).ok()?;
    let listed = zacosh_win32::io::list_with_ids(folder.as_handle()).ok()?;
    // 대소문자만 다른 이름이 나란히 있을 수 있으므로 똑같은 이름을 먼저 찾는다.
    let entry = listed.iter().find(|entry| entry.name == name).or_else(|| {
        listed
            .iter()
            .find(|entry| entry.name.eq_ignore_ascii_case(name))
    })?;
    Some(FileFacts {
        volume: facts.volume,
        index: entry.index,
        links: 1,
    })
}

/// 새로 만든 디렉터리 `path`가 이름의 대소문자를 가리게 한다. 위의 디렉터리가 이미 그러면 저절로 그렇게 되지만, Windows
/// 프로그램이 만든 것 안에서는 그렇지 않다. Windows 드라이브(`/mnt`)는 그대로 둔다: Windows 프로그램이 함께 쓴다. 저절로
/// 그렇게 되어 있었으면 `true`다.
fn distinguish_case(path: &str, native: &str) -> bool {
    if path.starts_with("/mnt/") {
        return false;
    }
    // 0x180: 속성을 읽고 쓴다. 0x0200_0000: 디렉터리를 연다.
    let folder = fs::OpenOptions::new()
        .access_mode(0x180)
        .custom_flags(0x0200_0000)
        .open(native);
    // 그 기능이 없는 파일 시스템이면 그냥 둔다.
    let Ok(folder) = folder else {
        return false;
    };
    if zacosh_win32::io::is_case_sensitive(folder.as_handle()) {
        return true;
    }
    let _ = zacosh_win32::io::set_case_sensitive(folder.as_handle());
    false
}

/// Linux 프로그램이 도는 프로세스의 Windows 현재 폴더. 프로그램의 현재 디렉터리를 쓰지 않는다: Windows는 어느 프로세스의
/// 현재 폴더인 것을 지우거나 옮기지 못하게 한다.
fn aside() -> PathBuf {
    std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from("C:\\"), PathBuf::from)
}

/// 쉘이 띄워 준 폴더에서 비켜난다. 현재 디렉터리는 커널이 이미 적어 두었다.
pub(super) fn step_aside() {
    let _ = std::env::set_current_dir(aside());
}

/// 목록을 읽을 수 있게 디렉터리를 연다.
fn open_directory(native: &str) -> io::Result<fs::File> {
    // 1: FILE_LIST_DIRECTORY. 0x0200_0000: 디렉터리를 연다.
    fs::OpenOptions::new()
        .access_mode(1)
        .custom_flags(0x0200_0000)
        .open(native)
}

/// 디렉터리도 링크도 아닌 것이 무엇인가. `tag`는 재분석 지점의 태그다.
fn kind_of(tag: u32) -> Kind {
    match tag {
        zacosh_win32::io::FIFO_TAG => Kind::Pipe,
        zacosh_win32::io::SOCKET_TAG => Kind::Socket,
        _ => Kind::Regular,
    }
}

/// 실행할 수 있는 파일인가. Windows의 파일에는 실행 권한이 없어서 첫머리로 알아본다: Linux 프로그램,
/// Windows 프로그램, `#!`로 시작하는 스크립트. 파일마다 열어 보면 느리므로, 프로그램의 이름일 법한 것만 본다
/// (확장자가 없거나 스크립트·프로그램의 확장자).
///
/// 이미 연 파일(`open`)이면 경로로 다시 찾지 않고 그 핸들에서 연다: 더 빠르고, 그사이 이름이 바뀌었어도 그 파일이다.
fn runs(path: &str, length: u64, open: Option<&fs::File>) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let likely = match name.rsplit_once('.') {
        None => true,
        Some((_, extension)) => {
            matches!(
                extension,
                "sh" | "py" | "pl" | "exe" | "bash" | "rb" | "awk"
            ) || extension.chars().all(|c| c.is_ascii_digit())
        }
    };
    if !likely || length < 2 {
        return false;
    }
    let mut head = [0u8; 4];
    // 상태를 묻는 것만으로 접근 시각이 바뀌면 안 된다. 0x80: FILE_READ_ATTRIBUTES, 0x100: FILE_WRITE_ATTRIBUTES.
    const QUIET: u32 = 0x1 | 0x80 | 0x100;
    let quiet = open
        .and_then(|file| zacosh_win32::io::reopen(file.as_handle(), QUIET).ok())
        .map(fs::File::from)
        .map_or_else(|| fs::OpenOptions::new().access_mode(QUIET).open(path), Ok)
        .inspect(|file| {
            let _ = zacosh_win32::io::keep_access_time(file.as_handle());
        });
    // 속성을 고칠 권한이 없는 파일(Windows 폴더의 것)은 읽으면 접근 시각이 바뀐다: Windows에는 막을 길이 없다. 이름으로 알 수
    // 있는 것은 읽지 않는다.
    if quiet.is_err() && zacosh_kernel::domain::permission::runs_by_name(path) {
        return true;
    }
    let Ok(count) = quiet
        .or_else(|_| fs::File::open(path))
        .and_then(|mut file| file.read(&mut head))
    else {
        return false;
    };
    let head = &head[..count];
    head.starts_with(b"\x7fELF") || head.starts_with(b"MZ") || head.starts_with(b"#!")
}

pub(super) fn status(path: &str, look: &Look) -> Status {
    with_mode(path, look, None)
}

fn with_mode(path: &str, look: &Look, open: Option<&fs::File>) -> Status {
    let mut status = status_but_mode(path, look);
    // 권한이 적혀 있으면 내용을 볼 까닭이 없다.
    if status.kind == Kind::Regular
        && status.marked.is_none()
        && runs(path, look.metadata.len(), open)
    {
        status.permissions |= 0o111;
    }
    status
}

/// [`status`]이되, 실행할 수 있는지 파일을 열어 보지 않는다.
fn status_but_mode(path: &str, look: &Look) -> Status {
    let metadata = &look.metadata;
    let kind = if metadata.file_type().is_symlink() {
        Kind::Link
    } else if metadata.is_dir() {
        Kind::Directory
    } else {
        kind_of(look.tag)
    };
    let mut permissions = match kind {
        Kind::Regular | Kind::Pipe => 0o644,
        _ => 0o755,
    };
    if metadata.permissions().readonly() {
        permissions &= !0o222;
    }
    let marks = look
        .marks
        .filter(|_| matches!(kind, Kind::Regular | Kind::Directory));
    if let Some((_, _, mode)) = marks {
        permissions = mode & 0o7777;
        if kind == Kind::Regular && metadata.permissions().readonly() {
            permissions &= !0o222;
        }
    }
    let mut links = look.facts.map_or(1, |facts| u64::from(facts.links));
    if links > 1
        && let Some((volume, index)) = look.identity()
        && !links::is_empty()
    {
        // 링크를 대신해 놓은 하드 링크는 이름으로 치지 않는다.
        links = links.saturating_sub(links::stand_ins(volume, index));
    }
    Status {
        kind,
        permissions,
        size: match kind {
            Kind::Directory => 4096,
            Kind::Pipe | Kind::Socket => 0,
            _ => metadata.len(),
        },
        links,
        inode: look
            .facts
            .map(|facts| facts.index)
            .filter(|index| *index != 0)
            .unwrap_or_else(|| hashed(path)),
        device: look.facts.map_or(2, |facts| device_of(facts.volume)),
        special: 0,
        room: match kind {
            Kind::Directory => 4096,
            Kind::Regular => look.room,
            // 링크의 글은 inode 안에 들어 있고, 나머지는 내용이 없다.
            _ => 0,
        },
        modified: time(metadata.modified()),
        accessed: time(metadata.accessed()),
        changed: look.changed.unwrap_or_else(|| time(metadata.modified())),
        born: metadata.created().ok().map(since_1970),
        marked: marks.map(|(user, group, _)| (user, group)),
    }
}

/// 장부에 링크 자신의 시각이 적혀 있으면 그것으로 답한다.
fn with_times(status: Status, times: Option<links::Times>) -> Status {
    match times {
        Some(times) => Status {
            modified: times.modified,
            accessed: times.accessed,
            changed: times.changed,
            // 예전 장부에는 만들어진 때가 없다.
            born: Some(times.born)
                .filter(|born| *born != (0, 0))
                .or(status.born),
            ..status
        },
        None => status,
    }
}

struct Regular {
    file: fs::File,
    path: String,
    append: bool,
    /// 파일이 적어도 이만큼은 길다. 이 안에 쓰는 것은 구멍을 내지 않는다.
    reached: u64,
    /// 자리를 옮긴 뒤로 아직 쓰지 않았으면 그 자리.
    moved: Option<u64>,
    /// `sync`가 내릴 파일로 적어 두었는가.
    noted: std::cell::RefCell<zacosh_win32::unsynced::Noted>,
    /// 쓸 때마다 디스크까지 내린다 (`O_SYNC`).
    synchronous: bool,
    /// 봉인할 수 있는 파일이다 (`memfd_create`).
    sealable: bool,
    keeper: Kept,
    /// 한 번 알아본 종류.
    kind: Option<Kind>,
    /// 열 때 적혀 있던 주인과 권한. 지워진 파일의 것은 읽지 못하므로 그때 쓴다.
    known: Option<(u32, u32, u32)>,
}

/// 이 열린 파일이 쥔 잠금의 임자. 잠그거나 다른 프로세스에게 넘길 때 만든다.
type Kept = std::cell::RefCell<Option<Keeper>>;

/// 잠금의 임자와, 다른 프로세스에게 넘길 꼴.
fn kept(keeper: &Kept) -> Option<(u64, impl Fn() -> (u64, u64) + '_)> {
    let mut slot = keeper.borrow_mut();
    if slot.is_none() {
        *slot = Keeper::new();
    }
    let owner = slot.as_ref()?.owner();
    Some((owner, move || {
        keeper.borrow().as_ref().map_or((0, 0), Keeper::pass)
    }))
}

impl Regular {
    fn new(file: fs::File, path: String, append: bool) -> Self {
        Self {
            file,
            path,
            append,
            reached: 0,
            moved: None,
            noted: std::cell::RefCell::default(),
            synchronous: false,
            sealable: false,
            keeper: Kept::default(),
            kind: None,
            known: None,
        }
    }

    /// 봉인이 `[from, end)`에 쓰는 것을 막는가. 봉인할 수 있는 파일일 때만 부른다.
    fn check_seals(&self, from: u64, end: u64) -> Result<(), Errno> {
        use crate::domain::seals::{FUTURE_WRITE, GROW, WRITE};
        let seals = File::seals(self).unwrap_or(0);
        let size = self.file.metadata().map_err(errno)?.len();
        if from < end && (seals & (WRITE | FUTURE_WRITE) != 0 || seals & GROW != 0 && end > size) {
            return Err(Errno::EPERM);
        }
        Ok(())
    }

    /// 방금 썼다.
    fn written(&mut self) -> Result<(), Errno> {
        if self.synchronous {
            return File::sync(self);
        }
        self.noted.borrow_mut().write(self.file.as_handle());
        Ok(())
    }

    /// `offset`부터 쓰기 전에: 파일의 끝을 건너뛰어 쓰는 것이면, 건너뛴 자리가 디스크를 차지하지 않게 한다.
    fn leave_hole(&mut self, offset: u64) {
        if offset <= self.reached {
            return;
        }
        if let Ok(metadata) = self.file.metadata() {
            self.reached = metadata.len();
            if offset > self.reached {
                // 그런 것을 모르는 파일 시스템(FAT)에서는 0으로 채워진다.
                let _ = zacosh_win32::io::make_sparse(self.file.as_handle());
            }
        }
    }
}

/// 파일의 끝에 쓰라는 자리. Windows가 끝을 찾아 쓰기까지를 나눌 수 없는 하나로 한다.
const AT_END: u64 = u64::MAX;

/// 한 번에 적는 0의 양.
const ZEROS: usize = 1 << 20;

impl Regular {
    /// 파일의 길이를 `end`로 늘린다. 지금의 끝과 `from` 사이는 구멍으로 남는다.
    fn truncate_to(&mut self, from: u64, end: u64) -> Result<(), Errno> {
        self.reached = 0;
        self.leave_hole(from);
        self.reached = 0;
        self.file
            .set_len(end)
            .map_err(|error| match error.raw_os_error() {
                // ERROR_INVALID_PARAMETER: 이 파일 시스템의 파일이 될 수 있는 크기를 넘는다.
                Some(87) => Errno::EFBIG,
                _ => errno(error),
            })
    }

    /// `from`부터 `end` 앞까지를 빼내고 뒤를 당기거나(`FALLOC_FL_COLLAPSE_RANGE`), 그만큼 비우고 뒤를 민다
    /// (`FALLOC_FL_INSERT_RANGE`). NTFS에는 그런 일이 없으므로 뒤를 옮겨 적는다.
    fn shift(&mut self, insert: bool, from: u64, end: u64, size: u64) -> Result<(), Errno> {
        const BLOCK: u64 = 4096;
        const PART: u64 = 1 << 20;
        // 메모리에 있는 파일(tmpfs)은 커널도 하지 못한다.
        if self.sealable {
            return Err(Errno::EOPNOTSUPP);
        }
        if !from.is_multiple_of(BLOCK) || !end.is_multiple_of(BLOCK) {
            return Err(Errno::EINVAL);
        }
        if if insert { from >= size } else { end >= size } {
            return Err(Errno::EINVAL);
        }
        let gap = end - from;
        // 쓰기만 하려고 연 파일일 수 있다.
        let mut source = self.again(Open {
            read: true,
            ..Open::default()
        })?;
        let mut buffer = vec![0; PART as usize];
        let (first, last) = if insert {
            let longer = size.checked_add(gap).ok_or(Errno::EFBIG)?;
            self.truncate_to(size, longer)?;
            (from, size)
        } else {
            (end, size)
        };
        let parts = (last - first).div_ceil(PART);
        for index in 0..parts {
            // 아직 옮기지 않은 것을 덮지 않게, 밀 때는 뒤에서부터 옮긴다.
            let index = if insert { parts - 1 - index } else { index };
            let at = first + index * PART;
            let count = PART.min(last - at) as usize;
            let mut done = 0;
            while done < count {
                match source.read_at(at + done as u64, &mut buffer[done..count])? {
                    0 => return Err(Errno::EIO),
                    read => done += read,
                }
            }
            let to = if insert { at + gap } else { at - gap };
            if buffer[..count].iter().all(|byte| *byte == 0) {
                self.clear(to, to + count as u64)?;
            } else {
                let mut done = 0;
                while done < count {
                    done += self.write_at(to + done as u64, &buffer[done..count])?;
                }
            }
        }
        if insert {
            self.clear(from, end)
        } else {
            self.truncate_to(size - gap, size - gap)
        }
    }

    /// `from`부터 `end` 앞까지를 0으로 만든다.
    fn clear(&mut self, from: u64, end: u64) -> Result<(), Errno> {
        // 메모리에 붙어 있는 파일처럼 Windows가 해 주지 않으면 0을 적는다.
        zacosh_win32::io::zero(self.file.as_handle(), from, end)
            .or_else(|_| self.write_zeros(from, end))
    }

    /// `from`부터 `end` 앞까지의 구멍에 0을 적어 디스크의 자리를 잡는다.
    fn fill(&mut self, from: u64, end: u64) -> Result<(), Errno> {
        // 이미 적힌 것을 구멍으로 알고 덮으면 안 된다.
        if zacosh_win32::io::settle(self.file.as_handle()).is_err() {
            return Ok(());
        }
        let mut at = from;
        while at < end {
            let Ok(next) = zacosh_win32::io::next_allocated(self.file.as_handle(), at, end) else {
                // 구멍을 모르는 파일 시스템이다.
                return Ok(());
            };
            let (start, stop) = next.unwrap_or((end, end));
            self.write_zeros(at, start)?;
            at = stop;
        }
        Ok(())
    }

    fn write_zeros(&mut self, from: u64, end: u64) -> Result<(), Errno> {
        let zeros = vec![0; ZEROS.min(end.saturating_sub(from) as usize)];
        let mut at = from;
        while at < end {
            let part = zeros.len().min((end - at) as usize);
            at += self.write_at(at, &zeros[..part])? as u64;
        }
        Ok(())
    }
}

/// 읽기와 쓰기의 오류. ERROR_ACCESS_DENIED는 그 일을 할 수 있게 열지 않은 것이다: Linux는 `EBADF`로 답한다.
fn misused(error: io::Error) -> Errno {
    if error.raw_os_error() == Some(5) {
        Errno::EBADF
    } else {
        errno(error)
    }
}

impl File for Regular {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Errno> {
        self.file.read(buffer).map_err(misused)
    }

    fn write(&mut self, bytes: &[u8]) -> Result<usize, Errno> {
        if self.append {
            if self.sealable {
                self.file.seek(SeekFrom::End(0)).map_err(errno)?;
            }
        } else if let Some(at) = self.moved.take() {
            self.leave_hole(at);
        }
        if self.sealable {
            let at = self.file.stream_position().map_err(errno)?;
            self.check_seals(at, at + bytes.len() as u64)?;
        }
        let count = if self.append {
            // 끝을 찾는 것과 쓰는 것이 하나여야, 여러 프로세스가 함께 덧붙여도 서로의 것을 덮지 않는다.
            self.file.seek_write(bytes, AT_END)
        } else {
            self.file.write(bytes)
        }
        .map_err(misused)?;
        self.written()?;
        Ok(count)
    }

    fn seek(&mut self, offset: i64, whence: Whence) -> Result<u64, Errno> {
        let to = match whence {
            Whence::Start => SeekFrom::Start(u64::try_from(offset).map_err(|_| Errno::EINVAL)?),
            Whence::Current => SeekFrom::Current(offset),
            Whence::End => SeekFrom::End(offset),
        };
        let at = self.file.seek(to).map_err(|_| Errno::EINVAL)?;
        self.moved = Some(at);
        Ok(at)
    }

    fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> Result<usize, Errno> {
        // Windows의 위치 지정 읽기는 파일 위치를 옮긴다. Linux처럼 그대로 두려면 되돌려야 한다.
        let before = self.file.stream_position().map_err(errno)?;
        let count = self.file.seek_read(buffer, offset);
        self.file.seek(SeekFrom::Start(before)).map_err(errno)?;
        match count {
            Ok(count) => Ok(count),
            // 파일 끝을 넘어 읽으면 Windows는 오류로 알린다.
            Err(error) if error.raw_os_error() == Some(38) => Ok(0),
            Err(error) => Err(misused(error)),
        }
    }

    fn write_at(&mut self, offset: u64, bytes: &[u8]) -> Result<usize, Errno> {
        if self.sealable {
            self.check_seals(offset, offset.saturating_add(bytes.len() as u64))?;
        }
        self.leave_hole(offset);
        let before = self.file.stream_position().map_err(errno)?;
        let count = self.file.seek_write(bytes, offset);
        self.file.seek(SeekFrom::Start(before)).map_err(errno)?;
        let count = count.map_err(misused)?;
        self.written()?;
        Ok(count)
    }

    fn status(&mut self) -> Result<Status, Errno> {
        let look = Look::of(&self.file).map_err(errno)?;
        Ok(with_mode(&self.path, &look, Some(&self.file)))
    }

    fn status_but_mode(&mut self) -> Result<Status, Errno> {
        let look = Look::of(&self.file).map_err(errno)?;
        Ok(status_but_mode(&self.path, &look))
    }

    fn kind(&mut self) -> Result<Kind, Errno> {
        if let Some(kind) = self.kind {
            return Ok(kind);
        }
        let kind = self.status()?.kind;
        self.kind = Some(kind);
        Ok(kind)
    }

    fn seek_extent(&mut self, offset: i64, hole: bool) -> Result<u64, Errno> {
        let size = self.file.metadata().map_err(errno)?.len();
        let offset = u64::try_from(offset)
            .ok()
            .filter(|offset| *offset < size)
            .ok_or(Errno::ENXIO)?;
        let file = self.file.as_handle();
        let found = zacosh_win32::io::settle(file)
            .and_then(|()| zacosh_win32::io::next_allocated(file, offset, size))
            // 알 수 없으면 통째로 내용이라고 답한다: 적힌 것을 구멍이라고 하면 `cp`가 그것을 빠뜨린다. 구멍을 모르는
            // 파일 시스템, 읽을 권한만 있는 파일이 그렇다.
            .unwrap_or(Some((offset, size)));
        let at = match (hole, found) {
            (false, Some((start, _))) => start,
            (false, None) => return Err(Errno::ENXIO),
            (true, Some((start, end))) if start == offset => end,
            (true, _) => offset,
        };
        self.seek(at as i64, Whence::Start)
    }

    fn allocate(&mut self, how: Allocate, keep: bool, from: u64, end: u64) -> Result<(), Errno> {
        let size = self.file.metadata().map_err(errno)?.len();
        if self.sealable {
            use crate::domain::seals::{FUTURE_WRITE, GROW, WRITE};
            let seals = File::seals(self).unwrap_or(0);
            if how != Allocate::Room && seals & (WRITE | FUTURE_WRITE) != 0
                || !keep && end > size && seals & GROW != 0
            {
                return Err(Errno::EPERM);
            }
        }
        if matches!(how, Allocate::Collapse | Allocate::Insert) {
            return self.shift(how == Allocate::Insert, from, end, size);
        }
        // 파일의 길이 안쪽에 드는 만큼.
        let within = end.min(size);
        if how == Allocate::Hole {
            if from < within {
                // 구멍을 모르는 파일 시스템에서는 비우지 못한다. Linux도 그런 곳에서는 이렇게 답한다.
                zacosh_win32::io::make_sparse(self.file.as_handle())
                    .map_err(|_| Errno::EOPNOTSUPP)?;
                self.clear(from, within)?;
            }
            return Ok(());
        }
        if how == Allocate::Zero && from < within {
            self.clear(from, within)?;
        }
        if end > size {
            if keep {
                zacosh_win32::io::reserve(self.file.as_handle(), end)
                    .map_err(|error| errno(io::Error::from(error)))?;
            } else {
                self.truncate_to(from, end)?;
            }
        }
        self.fill(from, if keep { within } else { end })
    }

    fn set_append(&mut self, on: bool) {
        self.append = on;
    }

    fn sync(&mut self) -> Result<(), Errno> {
        zacosh_win32::io::flush(self.file.as_handle())
            .map(|_| ())
            .map_err(|_| Errno::EIO)
    }

    fn set_synchronous(&mut self) {
        self.synchronous = true;
    }

    fn marks(&self) -> Option<(u32, u32, u32)> {
        match zacosh_win32::attributes::read(self.file.as_handle()) {
            Ok((Some(user), Some(group), Some(mode))) => Some((user, group, mode)),
            // 지워진 파일은 읽지 못하거나, 적힌 것이 없다고 나온다.
            _ => self.known,
        }
    }

    fn recorded(&mut self) -> Result<Option<Recorded>, Errno> {
        let stored = zacosh_win32::attributes::recorded(self.file.as_handle()).map_err(errno)?;
        if let Some((Some(user), Some(group), Some(mode))) = stored {
            self.known = Some((user, group, mode));
        }
        Ok(stored)
    }

    fn on_disk(&self) -> Option<&fs::File> {
        Some(&self.file)
    }

    fn set_marks(&mut self, user: u32, group: u32, mode: u32) -> bool {
        use zacosh_win32::attributes::{WRITE_ACCESS, write};
        write(self.file.as_handle(), user, group, mode).is_ok()
            || zacosh_win32::io::reopen(self.file.as_handle(), WRITE_ACCESS)
                .and_then(|file| write(file.as_handle(), user, group, mode))
                .is_ok()
    }

    fn seals(&self) -> Option<u32> {
        use zacosh_win32::attributes::{READ_ACCESS, read_seals};
        if !self.sealable {
            return None;
        }
        // 쓰기만 하려고 연 것으로는 읽지 못한다.
        read_seals(self.file.as_handle())
            .or_else(|_| {
                zacosh_win32::io::reopen(self.file.as_handle(), READ_ACCESS)
                    .and_then(|file| read_seals(file.as_handle()))
            })
            .ok()
            .flatten()
    }

    fn set_seals(&mut self, seals: u32) -> Result<(), Errno> {
        self.sealable = true;
        zacosh_win32::attributes::write_seals(self.file.as_handle(), seals)
            .map_err(|error| errno(io::Error::from(error)))
    }

    fn mind_seals(&mut self) {
        self.sealable = true;
    }

    fn backing(&self) -> Option<crate::domain::port::Backing> {
        let file = self.file.as_handle();
        self.noted.borrow_mut().write(file);
        let backing = zacosh_win32::guest::Backing::new(file).ok()?;
        Some(Box::new(backing))
    }

    fn identity(&self) -> Option<(u64, u64)> {
        zacosh_win32::io::file_identity(self.file.as_handle()).ok()
    }

    fn lock_owner(&self) -> Option<u64> {
        kept(&self.keeper).map(|(owner, _)| owner)
    }

    fn pass(&self) -> Result<Passed, Errno> {
        let handle = process::inheritable(self.file.as_handle()).map_err(|_| Errno::EBADF)?;
        Ok(Passed::Regular {
            handle: handle.into_raw_handle() as usize as u64,
            path: self.path.clone(),
            append: self.append,
            keeper: kept(&self.keeper).map_or((0, 0), |(_, pass)| pass()),
        })
    }

    fn is_terminal(&self) -> bool {
        false
    }

    fn terminal_size(&self) -> Option<(u16, u16)> {
        None
    }

    fn entries(&mut self) -> Result<Vec<Entry>, Errno> {
        Err(Errno::ENOTDIR)
    }

    fn truncate(&mut self, length: u64) -> Result<(), Errno> {
        if self.sealable {
            use crate::domain::seals::{GROW, SHRINK};
            let seals = File::seals(self).unwrap_or(0);
            let size = self.file.metadata().map_err(errno)?.len();
            if length < size && seals & SHRINK != 0 || length > size && seals & GROW != 0 {
                return Err(Errno::EPERM);
            }
        }
        self.reached = 0;
        self.leave_hole(length);
        self.reached = 0;
        match self.file.set_len(length) {
            // 덧붙이기로만 열린 것(쉘의 `>>`)도 Linux에서는 줄이고 늘릴 수 있다. 0x4000_0000: GENERIC_WRITE.
            Err(error) if self.append && error.raw_os_error() == Some(5) => {
                let file = zacosh_win32::io::reopen(self.file.as_handle(), 0x4000_0000)
                    .map_err(|_| Errno::EACCES)?;
                fs::File::from(file).set_len(length)
            }
            result => result,
        }
        .map_err(errno)
    }

    fn again(&self, options: Open) -> Result<Box<dyn File + Send>, Errno> {
        let access =
            (u32::from(options.read) * 0x8000_0000) | (u32::from(options.write) * 0x4000_0000);
        let file = zacosh_win32::io::reopen(self.file.as_handle(), access)
            .map_err(|error| errno(io::Error::from(error)))?;
        let mut again = Self::new(fs::File::from(file), self.path.clone(), options.append);
        if options.truncate && options.write {
            again.truncate(0)?;
        }
        Ok(Box::new(again))
    }

    fn whereabouts(&self) -> Option<Option<String>> {
        Some(
            zacosh_win32::io::current_path(self.file.as_handle())
                .map(|path| vpath::mounts().to_virtual(&path)),
        )
    }
}

/// Windows 폴더 하나의 목록. 번호는 `stat`이 답하는 것과 같다.
fn entries_of(path: &str) -> Result<Vec<Entry>, Errno> {
    let folder = open_directory(path).map_err(errno)?;
    let own = Look::of(&folder).map_err(errno)?;
    let own = status(path, &own).inode;
    let above = path.trim_end_matches('/');
    let number = |name: &str, index: u64| match index {
        0 => hashed(&format!("{above}/{name}")),
        index => index,
    };
    let mut entries = vec![
        Entry {
            name: ".".to_string(),
            kind: Kind::Directory,
            inode: own,
        },
        Entry {
            name: "..".to_string(),
            kind: Kind::Directory,
            inode: own,
        },
    ];
    let Ok(listed) = zacosh_win32::io::list_with_ids(folder.as_handle()) else {
        // 번호를 함께 주지 못하는 파일 시스템: `stat`과 같은 번호가 나오게 하나씩 연다.
        for entry in fs::read_dir(path).map_err(errno)? {
            let name = entry.map_err(errno)?.file_name();
            let name = name.to_string_lossy();
            let native = format!("{above}/{name}");
            let Ok(look) = Look::at(&native, false) else {
                continue;
            };
            let status = status(&native, &look);
            entries.push(Entry {
                name: vpath::shown_name(&name),
                kind: status.kind,
                inode: status.inode,
            });
        }
        return Ok(entries);
    };
    for entry in listed {
        if entry.name == "." {
            continue;
        }
        if entry.name == ".." {
            entries[1].inode = number("..", entry.index);
            continue;
        }
        entries.push(Entry {
            kind: if entry.tag & 0x2000_0000 != 0 {
                // 다른 이름을 가리키는 재분석 지점: 심볼릭 링크와 정션.
                Kind::Link
            } else if entry.attributes & 0x10 != 0 {
                Kind::Directory
            } else {
                kind_of(entry.tag)
            },
            inode: number(&entry.name, entry.index),
            name: vpath::shown_name(&entry.name),
        });
    }
    Ok(entries)
}

/// 열어 둔 디렉터리. Windows에서는 디렉터리를 파일처럼 열 수 없어서 경로만 쥐고 있는다.
struct Directory {
    path: String,
    keeper: Kept,
}

impl File for Directory {
    fn read(&mut self, _buffer: &mut [u8]) -> Result<usize, Errno> {
        Err(Errno::EISDIR)
    }

    fn write(&mut self, _bytes: &[u8]) -> Result<usize, Errno> {
        Err(Errno::EBADF)
    }

    fn seek(&mut self, _offset: i64, _whence: Whence) -> Result<u64, Errno> {
        Ok(0)
    }

    fn read_at(&mut self, _offset: u64, _buffer: &mut [u8]) -> Result<usize, Errno> {
        Err(Errno::EISDIR)
    }

    fn write_at(&mut self, _offset: u64, _bytes: &[u8]) -> Result<usize, Errno> {
        Err(Errno::EBADF)
    }

    fn status(&mut self) -> Result<Status, Errno> {
        Ok(status(
            &self.path,
            &Look::at(&self.path, true).map_err(errno)?,
        ))
    }

    fn pass(&self) -> Result<Passed, Errno> {
        Ok(Passed::Directory {
            path: self.path.clone(),
            keeper: kept(&self.keeper).map_or((0, 0), |(_, pass)| pass()),
        })
    }

    fn identity(&self) -> Option<(u64, u64)> {
        let folder = open_directory(&self.path).ok()?;
        zacosh_win32::io::file_identity(folder.as_handle()).ok()
    }

    fn lock_owner(&self) -> Option<u64> {
        kept(&self.keeper).map(|(owner, _)| owner)
    }

    fn is_terminal(&self) -> bool {
        false
    }

    fn terminal_size(&self) -> Option<(u16, u16)> {
        None
    }

    fn entries(&mut self) -> Result<Vec<Entry>, Errno> {
        entries_of(&self.path)
    }

    fn sync(&mut self) -> Result<(), Errno> {
        // 그 안에 이름이 생기고 없어진 것까지 디스크로 내린다.
        let folder = open_directory(&self.path).map_err(errno)?;
        zacosh_win32::io::flush(folder.as_handle())
            .map(|_| ())
            .map_err(|_| Errno::EIO)
    }

    fn truncate(&mut self, _length: u64) -> Result<(), Errno> {
        Err(Errno::EISDIR)
    }
}

/// 터미널에 정해 둔 설정과 그때의 콘솔 입력 모드. Linux에서는 이것이 터미널에 남아 다음 프로그램이 본다.
/// Windows의 콘솔은 입력 모드만 기억하므로 나머지는 콘솔마다 파일 하나에 적어 둔다.
static TERMINAL: Mutex<Option<(u32, [u8; 36])>> = Mutex::new(None);

fn terminal_memory() -> std::sync::MutexGuard<'static, Option<(u32, [u8; 36])>> {
    TERMINAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 이 콘솔의 설정을 적어 두는 파일.
fn terminal_file() -> Option<PathBuf> {
    let console = zacosh_win32::console::identity()?;
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join(format!("zacosh\\tty\\{console:x}")))
}

/// 적어 둔 설정. 그 뒤에 콘솔의 입력 모드가 달라졌으면(다른 프로그램이 바꿨거나 다른 콘솔이면) 없다.
fn remembered_terminal() -> Option<[u8; 36]> {
    let mode = zacosh_win32::console::Console::open()
        .ok()?
        .input_mode()
        .ok()?;
    let mut memory = terminal_memory();
    if let Some((known, settings)) = *memory
        && known == mode
    {
        return Some(settings);
    }
    // 적어 둔 것이 없다는 것도 기억한다: 읽을 때마다 파일을 찾지 않는다.
    static MISSED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
    if MISSED.load(std::sync::atomic::Ordering::Relaxed) == u64::from(mode) {
        return None;
    }
    MISSED.store(u64::from(mode), std::sync::atomic::Ordering::Relaxed);
    let bytes = std::fs::read(terminal_file()?).ok()?;
    let (saved, settings) = bytes.split_first_chunk::<4>()?;
    let settings = <[u8; 36]>::try_from(settings).ok()?;
    if u32::from_le_bytes(*saved) != mode {
        return None;
    }
    *memory = Some((mode, settings));
    Some(settings)
}

/// 표준 입력에서 읽어 왔지만 프로그램이 아직 가져가지 않은 바이트들.
///
/// 한 번에 넉넉히 읽어 여기 둔다. 프로그램이 한 바이트씩 읽어도(`ESC [ A`의 `ESC`만) 나머지가 와 있다는
/// 것을 `poll`이 알 수 있어야 하기 때문이다. 표준 라이브러리 안의 버퍼는 들여다볼 수 없다.
static PENDING: Mutex<std::collections::VecDeque<u8>> =
    Mutex::new(std::collections::VecDeque::new());

fn pending() -> std::sync::MutexGuard<'static, std::collections::VecDeque<u8>> {
    PENDING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `/dev/tty`로 읽어 왔지만 프로그램이 아직 가져가지 않은 바이트들. 표준 입력이 터미널이 아닐 때만 쓴다.
static TERMINAL_PENDING: Mutex<std::collections::VecDeque<u8>> =
    Mutex::new(std::collections::VecDeque::new());

/// 이 프로세스의 콘솔 입력 (`CONIN$`). 콘솔이 없으면 `None`이다.
fn console_input() -> Option<&'static fs::File> {
    static INPUT: OnceLock<Option<fs::File>> = OnceLock::new();
    INPUT
        .get_or_init(|| {
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open("CONIN$")
                .ok()
        })
        .as_ref()
}

/// 터미널의 화면. 표준 출력과 오류가 다른 데로 돌려져 있어도 터미널이다.
fn console_output() -> Option<&'static fs::File> {
    static OUTPUT: OnceLock<Option<fs::File>> = OnceLock::new();
    OUTPUT
        .get_or_init(|| {
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open("CONOUT$")
                .ok()
        })
        .as_ref()
}

/// 터미널의 `stat`. 터미널에 이어진 것은 모두 같게 답한다: 프로그램이 그것으로 같은 터미널인지 가린다
/// (`ttyname`).
fn terminal_status() -> Status {
    Status {
        special: device_number(136, 0),
        ..Status::plain(Kind::Character, 0o620, 3, filesystem::TERMINALS)
    }
}

/// 신호가 와서 입출력을 그만두게 한 횟수. 터미널을 기다리는 쪽이 이것으로 깨어난다.
static INTERRUPTIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 신호가 왔다: 터미널의 입력을 기다리는 읽기가 있으면 그만두게 한다.
pub(super) fn reading_interrupted() {
    INTERRUPTIONS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// `termios`의 `c_iflag` 비트: 줄바꿈(LF)을 CR로, CR을 버리기, CR을 줄바꿈으로.
const INLCR: u32 = 0x40;
const IGNCR: u32 = 0x80;
const ICRNL: u32 = 0x100;

/// 콘솔에서 읽은 것을 Linux의 터미널이 주는 꼴로 바꾼다.
///
/// Windows의 콘솔은 Enter를 줄 단위 입력에서는 `\r\n`으로, 글자 단위 입력에서는 `\r`로 준다. Linux의
/// 터미널은 보통(`ICRNL`) Enter를 `\n` 하나로 준다. 바꾸지 않으면 줄을 읽는 프로그램이 줄 끝에 `\r`을
/// 달고 받는다 (`git`이 묻는 이름이 `이름%0D`가 된다).
fn translate_input(chunk: &mut Vec<u8>, flags: u32) {
    if !chunk.iter().any(|byte| matches!(byte, b'\r' | b'\n')) {
        return;
    }
    let mut out = Vec::with_capacity(chunk.len());
    let mut bytes = chunk.iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        match byte {
            // 줄 단위 입력의 줄 끝: 콘솔이 붙인 한 쌍은 Enter 한 번이다.
            b'\r' if bytes.peek() == Some(&b'\n') => {
                bytes.next();
                out.push(b'\n');
            }
            b'\r' if flags & IGNCR != 0 => {}
            b'\r' if flags & ICRNL != 0 => out.push(b'\n'),
            b'\n' if flags & INLCR != 0 => out.push(b'\r'),
            other => out.push(other),
        }
    }
    *chunk = out;
}

/// 루트에 시간대 자료가 있으면, `/etc/localtime`이 가리킬 파일 (`/usr/share/zoneinfo/Asia/Seoul`).
///
/// Linux에서 `/etc/localtime`은 그런 파일로 가는 링크다. 이름을 그 링크에서 읽는 프로그램이 있고(Java,
/// ICU), 진짜 자료에는 옛 규칙과 제대로 된 약어(`CET`)가 들어 있다. 자료가 없으면(`tzdata`를 넣기 전)
/// Windows의 규칙으로 만든 파일을 보여 준다.
fn zone_target() -> Option<String> {
    static TARGET: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    TARGET
        .get_or_init(|| {
            let target = format!("/usr/share/zoneinfo/{}", zacosh_win32::time::zone_id()?);
            fs::metadata(windows(&target))
                .is_ok_and(|metadata| metadata.is_file())
                .then_some(target)
        })
        .clone()
}

/// Windows의 시간대를 담은 시간대 파일 (`/etc/localtime`의 내용).
fn local_zone_file() -> Vec<u8> {
    use zacosh_kernel::domain::calendar::{ZoneTurn, posix_zone, zone_file};
    let rules = zacosh_win32::time::zone_rules();
    let turn = |turn: zacosh_win32::time::Turn| ZoneTurn {
        month: turn.month,
        week: turn.week,
        weekday: turn.weekday,
        seconds: turn.seconds,
    };
    let turns = rules.turns.map(|(start, end)| (turn(start), turn(end)));
    let text = posix_zone(
        &rules.name,
        rules.standard_offset,
        rules.daylight_offset,
        turns,
    );
    zone_file(&text, rules.standard_offset)
}

/// 물려받은 표준 입출력(0, 1, 2)이나 이 프로세스의 터미널 자체(`/dev/tty`, [`CONTROLLING`]).
struct Standard {
    number: u32,
}

/// [`Standard`]의 번호 가운데 터미널 자체를 가리키는 것. 표준 입출력이 다른 데로 돌려져 있어도 터미널이다.
const CONTROLLING: u32 = 3;

impl Standard {
    /// 표준 입력이 아니라 콘솔에서 따로 읽어야 하는가: 터미널인데 표준 입력은 터미널이 아니다 (`ls | less`).
    fn apart(&self) -> bool {
        self.number != 0 && !io::stdin().is_terminal()
    }

    /// 읽을 수 있는가. 터미널에 이어진 것이면 표준 출력과 오류에서도 글쇠를 읽는다: Linux의 터미널은 읽기와 쓰기로 함께
    /// 열려 있어서 `more`와 `vi -`는 표준 오류에서 글쇠를 읽는다.
    fn reads(&self) -> bool {
        match self.number {
            0 | CONTROLLING => true,
            number => {
                self.is_terminal()
                    && (io::stdin().is_terminal()
                        || standard_handle(number).is_some_and(zacosh_win32::console::is_console))
            }
        }
    }

    /// 줄 단위로 읽는 터미널에서 입력의 끝을 알리는 글자 (`VEOF`, 보통 Ctrl+D). 정해 두지 않았으면 `None`이다.
    fn end_mark() -> Option<u8> {
        match *terminal_memory() {
            None => Some(4),
            Some((_, settings)) => {
                (settings[12] & 0x2 != 0 && settings[21] != 0).then_some(settings[21])
            }
        }
    }

    /// 터미널에 보여 준다.
    fn show(&self, bytes: &[u8]) -> io::Result<()> {
        if self.number != 1 && !io::stdout().is_terminal() {
            let console = zacosh_win32::console::Console::open()?;
            return console
                .write(&String::from_utf8_lossy(bytes))
                .map_err(io::Error::from);
        }
        let mut out = io::stdout().lock();
        out.write_all(bytes).and_then(|()| out.flush())
    }

    /// 입력을 한 덩어리 읽어 온다.
    fn take(&self) -> Result<Vec<u8>, Errno> {
        let input = if self.apart() {
            Some(console_input().ok_or(Errno::EIO)?.as_handle())
        } else if io::stdin().is_terminal() {
            standard_handle(0)
        } else {
            None
        };
        // 콘솔은 직접 읽는다. 표준 라이브러리는 그만두게 한 읽기를 스스로 다시 해서 신호를 받아도 깨어나지
        // 않고, Ctrl+Z를 입력의 끝으로 바꿔 버린다. Ctrl+Z와 입력의 끝(Ctrl+D)에서는 Enter를 기다리지 않고 깨어난다.
        if let Some(input) = input {
            let wake = Self::end_mark()
                .filter(|mark| *mark < 0x20)
                .map_or(0, |mark| 1 << mark)
                | 1 << 0x1a;
            // 글쇠가 올 때까지는 읽기를 걸어 두지 않고 기다리기만 한다. 걸어 둔 읽기를 신호 때문에 그만두게
            // 하면 콘솔이 그다음에 친 글쇠 하나를 삼킨다.
            let before = INTERRUPTIONS.load(std::sync::atomic::Ordering::SeqCst);
            while !zacosh_win32::io::readable_now(input) {
                if INTERRUPTIONS.load(std::sync::atomic::Ordering::SeqCst) != before {
                    return Err(Errno::ERESTARTSYS);
                }
                zacosh_win32::console::wait_input(input, 10);
            }
            let mut units = vec![0u16; 2048];
            let count = zacosh_win32::console::read_waking(input, &mut units, wake)
                .map_err(|_| Errno::EIO)?
                // 신호가 깨웠다. 받을 신호가 없으면 다시 읽게 된다.
                .ok_or(Errno::ERESTARTSYS)?;
            return Ok(String::from_utf16_lossy(&units[..count]).into_bytes());
        }
        // 표준 라이브러리의 버퍼(8KB)만큼 큰 곳에 읽으면 그 버퍼에 남는 것이 없다.
        let mut chunk = vec![0u8; 8192];
        let count = io::stdin().lock().read(&mut chunk).map_err(errno)?;
        chunk.truncate(count);
        Ok(chunk)
    }

    fn held(&self) -> std::sync::MutexGuard<'static, std::collections::VecDeque<u8>> {
        if self.apart() {
            TERMINAL_PENDING
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        } else {
            pending()
        }
    }
}

impl File for Standard {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Errno> {
        if !self.reads() {
            return Err(Errno::EBADF);
        }
        if buffer.is_empty() {
            return Ok(0);
        }
        if self.held().is_empty() {
            let chunk = loop {
                let mut chunk = self.take()?;
                // 터미널에서 Ctrl+Z가 왔다. 유닉스의 터미널처럼 다룬다: 신호를 내는 방식이면 그 글자는 버리고
                // 앞쪽의 작업을 멈춘다. 아니면(편집기 등) 그 글쇠를 그대로 준다.
                if !chunk.contains(&0x1a) || !self.is_terminal() {
                    break chunk;
                }
                let signals = (*terminal_memory())
                    .is_none_or(|(_, settings)| settings[12] & 0x1 != 0 && settings[27] != 0);
                if !(signals && terminal_stop()) {
                    break chunk;
                }
                chunk.retain(|byte| *byte != 0x1a);
                if !chunk.is_empty() {
                    break chunk;
                }
                // 멈추라는 신호가 오면 이 읽기는 그만두게 된다. 오지 않으면(무시하는 프로그램) 계속 읽는다.
            };
            let mut chunk = chunk;
            // 입력의 끝: 그때까지 친 것을 Enter 없이 넘긴다. 친 것이 없으면 0바이트가 읽히고, 프로그램은 끝으로 안다.
            let mark = Self::end_mark()
                .filter(|_| self.is_terminal())
                .and_then(|mark| chunk.iter().position(|byte| *byte == mark));
            if let Some(at) = mark {
                chunk.remove(at);
                if at == 0 {
                    self.held().extend(&chunk);
                    return Ok(0);
                }
            }
            if chunk.iter().any(|byte| matches!(byte, b'\r' | b'\n')) && self.is_terminal() {
                // 터미널에 적어 둔 설정을 따른다. 그 뒤에 다른 프로그램이 콘솔의 방식을 바꿔 놓아 맞지 않게
                // 되었으면(편집기가 띄운 Windows 프로그램) 이 프로그램이 마지막으로 알던 설정을 따른다.
                let known = remembered_terminal()
                    .or_else(|| (*terminal_memory()).map(|(_, settings)| settings));
                let flags = known.map_or(ICRNL, |settings| {
                    u32::from_le_bytes([settings[0], settings[1], settings[2], settings[3]])
                });
                translate_input(&mut chunk, flags);
            }
            // 글자 단위로 받으면서 메아리를 켜 둔 터미널(`stty raw`): 콘솔이 해 주지 않으므로 직접 보여 준다.
            if !chunk.is_empty()
                && let Some((_, settings)) = *terminal_memory()
                && settings[12] & 0x2 == 0
                && settings[12] & 0x8 != 0
                && self.is_terminal()
            {
                // 메아리는 터미널로 간다. 표준 출력을 파일로 돌려 두었으면 거기에 섞이면 안 된다.
                if io::stdout().is_terminal() {
                    let _ = self.show(&chunk);
                } else if let Ok(console) = zacosh_win32::console::Console::open() {
                    let _ = console.write(&String::from_utf8_lossy(&chunk));
                }
            }
            self.held().extend(&chunk);
        }
        let mut held = self.held();
        let count = buffer.len().min(held.len());
        for (slot, byte) in buffer.iter_mut().zip(held.drain(..count)) {
            *slot = byte;
        }
        Ok(count)
    }

    fn write(&mut self, bytes: &[u8]) -> Result<usize, Errno> {
        // 표준 라이브러리가 콘솔에는 유니코드로 바꿔 쓴다. 모아 두지 않고 바로 내보낸다.
        let result = match self.number {
            1 | CONTROLLING => self.show(bytes),
            // 터미널은 읽기와 쓰기로 함께 열려 있다.
            0 if self.is_terminal() => self.show(bytes),
            2 => io::stderr().lock().write_all(bytes),
            _ => return Err(Errno::EBADF),
        };
        result.map(|()| bytes.len()).map_err(errno)
    }

    fn seek(&mut self, _offset: i64, _whence: Whence) -> Result<u64, Errno> {
        Err(Errno::ESPIPE)
    }

    fn read_at(&mut self, _offset: u64, _buffer: &mut [u8]) -> Result<usize, Errno> {
        Err(Errno::ESPIPE)
    }

    fn write_at(&mut self, _offset: u64, _bytes: &[u8]) -> Result<usize, Errno> {
        Err(Errno::ESPIPE)
    }

    fn status(&mut self) -> Result<Status, Errno> {
        if self.is_terminal() {
            return Ok(terminal_status());
        }
        Ok(Status::plain(
            Kind::Pipe,
            0o600,
            u64::from(self.number) + 4,
            filesystem::PIPES,
        ))
    }

    fn may_block(&self) -> bool {
        true
    }

    fn ready(&mut self) -> Ready {
        Ready {
            read: if self.apart() {
                self.reads()
                    && (!self.held().is_empty()
                        || console_input()
                            .is_none_or(|input| zacosh_win32::io::readable_now(input.as_handle())))
            } else {
                self.reads()
                    && (!pending().is_empty()
                        || standard_handle(0).is_none_or(zacosh_win32::io::readable_now))
            },
            write: self.number != 0 || self.is_terminal(),
        }
    }

    fn pass(&self) -> Result<Passed, Errno> {
        Ok(Passed::Standard(self.number))
    }

    fn is_terminal(&self) -> bool {
        match self.number {
            0 => io::stdin().is_terminal(),
            1 => io::stdout().is_terminal(),
            CONTROLLING => true,
            _ => io::stderr().is_terminal(),
        }
    }

    fn terminal_size(&self) -> Option<(u16, u16)> {
        let console = zacosh_win32::console::Console::open().ok()?;
        let (columns, rows) = console.size().ok()?;
        Some((rows as u16, columns as u16))
    }

    fn terminal_style(&self) -> Option<(bool, bool, bool)> {
        if !self.is_terminal() {
            return None;
        }
        zacosh_win32::console::Console::open()
            .ok()?
            .input_style()
            .ok()
    }

    fn terminal_settings(&self) -> Option<Vec<u8>> {
        if !self.is_terminal() {
            return None;
        }
        remembered_terminal().map(|settings| settings.to_vec())
    }

    fn remember_terminal_settings(&mut self, settings: &[u8]) {
        let Ok(settings) = <[u8; 36]>::try_from(settings) else {
            return;
        };
        let Some(mode) = zacosh_win32::console::Console::open()
            .ok()
            .and_then(|console| console.input_mode().ok())
        else {
            return;
        };
        *terminal_memory() = Some((mode, settings));
        if let Some(path) = terminal_file() {
            if let Some(folder) = path.parent() {
                let _ = std::fs::create_dir_all(folder);
            }
            let mut bytes = mode.to_le_bytes().to_vec();
            bytes.extend(settings);
            let _ = std::fs::write(path, bytes);
        }
    }

    fn set_terminal_style(&mut self, line: bool, echo: bool, signals: bool) {
        if !self.is_terminal() {
            return;
        }
        let Ok(console) = zacosh_win32::console::Console::open() else {
            return;
        };
        // Linux 프로그램은 터미널이 가상 터미널 순서를 해석한다고 여긴다.
        let _ = console.enable_virtual_terminal();
        // Linux에서처럼 바꾼 설정은 프로그램이 끝나도 남는다 (`stty -echo`). 되돌리는 것은 프로그램의 몫이다.
        let _ = console.set_input_style(line, echo, signals);
    }

    fn entries(&mut self) -> Result<Vec<Entry>, Errno> {
        Err(Errno::ENOTDIR)
    }

    fn truncate(&mut self, _length: u64) -> Result<(), Errno> {
        Err(Errno::EINVAL)
    }
}

/// 번역 계층이 내용을 만들어 보여 주는 읽기 전용 파일.
struct Made {
    bytes: Vec<u8>,
    at: usize,
}

impl File for Made {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Errno> {
        let count = self.read_at(self.at as u64, buffer)?;
        self.at += count;
        Ok(count)
    }

    fn write(&mut self, _bytes: &[u8]) -> Result<usize, Errno> {
        Err(Errno::EBADF)
    }

    fn seek(&mut self, offset: i64, whence: Whence) -> Result<u64, Errno> {
        let base = match whence {
            Whence::Start => 0,
            Whence::Current => self.at as i64,
            Whence::End => self.bytes.len() as i64,
        };
        let to = base.checked_add(offset).filter(|to| *to >= 0);
        self.at = to.ok_or(Errno::EINVAL)? as usize;
        Ok(self.at as u64)
    }

    fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> Result<usize, Errno> {
        let rest = self.bytes.get(offset as usize..).unwrap_or(&[]);
        let count = rest.len().min(buffer.len());
        buffer[..count].copy_from_slice(&rest[..count]);
        Ok(count)
    }

    fn write_at(&mut self, _offset: u64, _bytes: &[u8]) -> Result<usize, Errno> {
        Err(Errno::EBADF)
    }

    fn status(&mut self) -> Result<Status, Errno> {
        Ok(Status {
            size: self.bytes.len() as u64,
            room: self.bytes.len() as u64,
            ..Status::plain(Kind::Regular, 0o444, 3, 2)
        })
    }

    fn is_terminal(&self) -> bool {
        false
    }

    fn pass(&self) -> Result<Passed, Errno> {
        Err(Errno::EBADF)
    }

    fn terminal_size(&self) -> Option<(u16, u16)> {
        None
    }

    fn entries(&mut self) -> Result<Vec<Entry>, Errno> {
        Err(Errno::ENOTDIR)
    }

    fn truncate(&mut self, _length: u64) -> Result<(), Errno> {
        Err(Errno::EINVAL)
    }
}

struct SharedSignal(zacosh_win32::guest::NamedSignal);

impl crate::domain::port::Signal for SharedSignal {
    fn wait(&self, limit: Duration) -> bool {
        self.0.wait(limit)
    }

    fn set(&self) {
        self.0.set();
    }
}

impl Host for WindowsHost {
    fn open(
        &mut self,
        path: &str,
        options: Open,
        _permissions: u32,
    ) -> Result<Box<dyn File + Send>, Errno> {
        // 이 프로세스의 터미널: 표준 입출력을 다른 데로 돌려 두었어도 열린다 (`ls | less`가 키를 여기서 읽는다).
        if path == "/dev/tty" || path == "/dev/pts/0" {
            return match console_input() {
                Some(_) => Ok(Box::new(Standard {
                    number: CONTROLLING,
                })),
                // 터미널 없이 떴다.
                None => Err(Errno::ENXIO),
            };
        }
        let native = windows(path);
        // 거의 모든 경우: 있는 파일을 읽기만 한다. 디렉터리나 없는 이름이면 열리지 않고, 아래에서 가려낸다.
        if options.read
            && !(options.write || options.create || options.truncate || options.directory)
            && let Ok(file) = fs::File::open(&native)
        {
            return Ok(Box::new(Regular::new(file, native, options.append)));
        }
        // POSIX 세마포어와 함께 쓰는 메모리의 파일이 놓이는 곳. Linux에는 언제나 있다.
        if options.write && path.starts_with("/dev/shm/") {
            let _ = fs::create_dir_all(windows("/dev/shm"));
        }
        // 이름 풀이 설정: 가상 루트에 파일이 없으면 Windows의 설정으로 만든 것을 보여 준다.
        if !options.write && fs::symlink_metadata(&native).is_err() {
            // 시간대 자료가 있으면 `/etc/localtime`은 그 파일로 가는 링크다.
            if path == "/etc/localtime"
                && let Some(target) = zone_target()
            {
                return self.open(&target, options, _permissions);
            }
            let bytes = match path {
                "/etc/resolv.conf" => Some(super::sockets::resolver().into_bytes()),
                "/etc/hosts" => Some(b"127.0.0.1 localhost\n::1 localhost\n".to_vec()),
                // 시간대: Windows의 시간대를 시간대 파일로 보여 준다. 없으면 Linux 프로그램은 시각을
                // UTC로 보여 준다 (`tar tv`, `python3`, `git log`).
                "/etc/localtime" => Some(local_zone_file()),
                _ => None,
            };
            if let Some(bytes) = bytes {
                return Ok(Box::new(Made { bytes, at: 0 }));
            }
        }
        match fs::metadata(&native) {
            Ok(metadata) if metadata.is_dir() => {
                if options.write || options.create && options.exclusive {
                    return Err(if options.exclusive {
                        Errno::EEXIST
                    } else {
                        Errno::EISDIR
                    });
                }
                return Ok(Box::new(Directory {
                    path: native,
                    keeper: Kept::default(),
                }));
            }
            Ok(_) if options.directory => return Err(Errno::ENOTDIR),
            _ => {}
        }
        let mut how = fs::OpenOptions::new();
        how.read(options.read)
            .write(options.write)
            .create(options.create && !options.exclusive)
            .create_new(options.create && options.exclusive)
            .truncate(options.truncate && options.write);
        let opened = if options.write && !options.read {
            // 쓰기만 하는 것으로도 적힌 주인을 볼 수 있게 연다. 그럴 권한이 없는 파일이면 쓰기만 한다.
            // 0x4000_0000: GENERIC_WRITE.
            let wide = 0x4000_0000 | zacosh_win32::attributes::READ_ACCESS;
            match how.access_mode(wide).open(&native) {
                Err(error) if error.raw_os_error() == Some(5) => {
                    how.access_mode(0x4000_0000).open(&native)
                }
                opened => opened,
            }
        } else {
            how.open(&native)
        };
        let file = opened.map_err(|error| match error.raw_os_error() {
            // ERROR_CANT_ACCESS_FILE: 유닉스 소켓이 묶인 자리다.
            Some(1920) => Errno::ENXIO,
            _ => errno(error),
        })?;
        if options.create && !links::is_empty() {
            links::settle_links(links::Which::To(path));
        }
        Ok(Box::new(Regular::new(file, native, options.append)))
    }

    fn create(
        &mut self,
        path: &str,
        options: Open,
        birth: Birth,
    ) -> Result<Box<dyn File + Send>, Errno> {
        let native = windows(path);
        if path.starts_with("/dev/shm/") {
            let _ = fs::create_dir_all(windows("/dev/shm"));
        }
        let world = permission::world();
        let new = permission::New::File {
            read: options.read,
            write: options.write,
        };
        let file = match world.place(path, new, birth.owner, birth.mode) {
            // 확장 속성이 없는 파일 시스템: 만든 다음에 적어 본다. 적지 못하면 기본값으로 보일 뿐이다.
            Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                let file = fs::OpenOptions::new()
                    .read(options.read)
                    .write(true)
                    .create_new(true)
                    .open(&native)
                    .map_err(errno)?;
                let _ = world.assign(path, birth.owner.0, birth.owner.1, birth.mode);
                if options.write {
                    file
                } else {
                    drop(file);
                    fs::File::open(&native).map_err(errno)?
                }
            }
            placed => placed.map_err(unmade)?,
        };
        if !links::is_empty() {
            links::settle_links(links::Which::To(path));
        }
        Ok(Box::new(Regular {
            known: Some((birth.owner.0, birth.owner.1, birth.mode)),
            ..Regular::new(file, native, options.append)
        }))
    }

    fn makes_up(&self, path: &str) -> bool {
        matches!(path, "/etc/resolv.conf" | "/etc/hosts" | "/etc/localtime")
    }

    fn booted(&self) -> i64 {
        super::machine::booted()
    }

    fn standard(&mut self, number: u32) -> Stream {
        // 이름만 보고 터미널로 여기는 것보다 먼저 본다.
        if let Some(stream) = standard_handle(number).and_then(terminal_behind) {
            return stream;
        }
        let standard = Standard { number };
        if !standard.is_terminal()
            && let Some(stream) = inherited(number)
        {
            return stream;
        }
        // Linux 프로그램은 터미널이 가상 터미널 순서(색, 커서 옮기기)를 해석한다고 여긴다.
        if number == 1
            && standard.is_terminal()
            && let Ok(console) = zacosh_win32::console::Console::open()
        {
            let _ = console.enable_virtual_terminal();
        }
        // 터미널은 읽기와 쓰기로 함께 열려 있다 (`O_RDWR`).
        let flags = if standard.is_terminal() {
            2
        } else {
            u64::from(number != 0)
        };
        Stream {
            file: Box::new(standard),
            path: String::new(),
            flags,
        }
    }

    fn lent(&mut self, lent: &[Lent]) -> Vec<(u32, Stream)> {
        let marks = lent.iter().map(|one| one.keeper.1);
        let values: Vec<u64> = lent
            .iter()
            .map(|one| one.handle)
            .chain(marks.filter(|mark| *mark != 0))
            .collect();
        let Some(mut handles) = process::adopt_inherited(&values) else {
            return Vec::new();
        };
        let mut marks = handles.split_off(lent.len()).into_iter();
        lent.iter()
            .zip(handles)
            .filter_map(|(one, handle)| {
                let keeper = (one.keeper.1 != 0)
                    .then(|| marks.next())
                    .flatten()
                    .and_then(|mark| Keeper::with(one.keeper.0, mark));
                Some((one.number, lent_stream(handle, one, keeper)?))
            })
            .collect()
    }

    fn launched_in(&mut self) -> Option<Member> {
        // 콘솔이 있으면 그 Windows 쉘은 제 콘솔에서 돈다([`super::conpty`]). 이 프로그램의 터미널도 그 콘솔이다.
        let console = (0..3).filter_map(standard_handle).any(|handle| {
            handle.is_terminal()
                && zacosh_win32::io::handle_kind(handle) == zacosh_win32::io::HandleKind::Character
        });
        launcher().filter(|_| !console).map(|place| Member {
            terminal: place.terminal,
            session: place.session,
            group: place.group,
            ..Member::default()
        })
    }

    fn let_go(&mut self, number: u32) {
        let own = standard_handle(number).is_some_and(|handle| {
            !handle.is_terminal()
                && match zacosh_win32::io::handle_kind(handle) {
                    zacosh_win32::io::HandleKind::Disk => true,
                    // 소켓이면 [`Standard`]가 아직 이 핸들로 읽고 쓴다.
                    zacosh_win32::io::HandleKind::Pipe => {
                        zacosh_win32::io::pipe_number(handle).is_some()
                    }
                    _ => false,
                }
        });
        if own {
            process::drop_standard(number);
        }
    }

    fn status(&mut self, path: &str, follow: bool) -> Result<Status, Errno> {
        if path == "/dev/tty" || path == "/dev/pts/0" {
            return Ok(terminal_status());
        }
        let native = windows(path);
        let look = Look::at(&native, follow);
        // 만들어 보여 주는 시간대 파일: 여는 것과 같은 값으로 답한다. glibc는 시각을 바꿀 때마다 이 파일이
        // 그대로인지 `stat`으로 본다. 없다고 답하면 그때마다 파일을 다시 읽는다.
        if path == "/etc/localtime" && look.is_err() && fs::symlink_metadata(&native).is_err() {
            return match zone_target() {
                Some(target) if follow => self.status(&target, true),
                Some(target) => Ok(Status {
                    kind: Kind::Link,
                    permissions: 0o777,
                    size: target.len() as u64,
                    ..Made {
                        bytes: Vec::new(),
                        at: 0,
                    }
                    .status()?
                }),
                None => Made {
                    bytes: local_zone_file(),
                    at: 0,
                }
                .status(),
            };
        }
        match look {
            // 링크를 대신해 놓아 둔 것이면 링크라고 답한다 (권한이 없어 진짜 링크를 만들지 못한 것). 진짜 디렉터리는
            // 링크를 대신한 것이 아니다.
            Ok(mut look)
                if !follow
                    && (look.metadata.file_type().is_symlink() || !look.metadata.is_dir())
                    && !links::is_empty()
                    && let Some(shown) = links::shown(path, look.identity().or(Some((0, 0)))) =>
            {
                // 이름의 수는 장부가 안다. 놓인 파일의 것은 세지 않는다.
                if let Some(facts) = &mut look.facts {
                    facts.links = 1;
                }
                let found = Status {
                    kind: Kind::Link,
                    permissions: 0o777,
                    size: shown.length,
                    links: shown.names,
                    inode: shown.number,
                    room: 0,
                    ..status(&native, &look)
                };
                self.last_owner = Some((path.to_string(), shown.owner));
                Ok(with_times(found, shown.times))
            }
            // 정션이나 진짜 링크. 크기는 묻는 쪽이 채운다 (링크를 지나갈 때마다 읽지 않는다).
            Ok(look) if look.metadata.file_type().is_symlink() => Ok(Status {
                permissions: 0o777,
                size: 0,
                ..status(&native, &look)
            }),
            Ok(look) => Ok(status(&native, &look)),
            // 아직 없는 곳을 가리키는 링크는 장부에만 있다.
            Err(error)
                if !follow
                    && error.kind() == io::ErrorKind::NotFound
                    && !links::is_empty()
                    && let Some(shown) = links::shown(path, None) =>
            {
                let found = Status {
                    size: shown.length,
                    links: shown.names,
                    ..Status::plain(
                        Kind::Link,
                        0o777,
                        shown.number,
                        shown.volume.map_or(2, device_of),
                    )
                };
                self.last_owner = Some((path.to_string(), shown.owner));
                Ok(with_times(found, shown.times))
            }
            // ERROR_CANT_ACCESS_FILE: 유닉스 소켓이나 FIFO가 있는 자리다. 따라갈 곳이 없으므로 그 자체를 본다.
            Err(error) if error.raw_os_error() == Some(1920) => {
                Ok(status(&native, &Look::at(&native, false).map_err(errno)?))
            }
            Err(error) => Err(errno(error)),
        }
    }

    fn read_link(&mut self, path: &str) -> Result<String, Errno> {
        let native = windows(path);
        if path == "/etc/localtime"
            && fs::symlink_metadata(&native).is_err()
            && let Some(target) = zone_target()
        {
            return Ok(target);
        }
        match fs::read_link(&native) {
            // 정션에는 푼 절대 경로만 들어 있다. 만들 때 적은 글은 장부에 있다.
            Ok(target) => Ok((!links::is_empty())
                .then(|| links::trusted(path))
                .flatten()
                .unwrap_or_else(|| vpath::mounts().to_virtual(&target.to_string_lossy()))),
            Err(_)
                if !links::is_empty()
                    && let Some((target, _)) = links::found(path) =>
            {
                Ok(target)
            }
            // 있지만 링크가 아니다.
            Err(_) if fs::symlink_metadata(&native).is_ok() => Err(Errno::EINVAL),
            Err(error) => Err(errno(error)),
        }
    }

    fn unlink(&mut self, path: &str) -> Result<(), Errno> {
        let native = windows(path);
        match fs::symlink_metadata(&native) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                Err(Errno::EISDIR)
            }
            // 디렉터리로 가는 링크와 정션(그것을 대신한 것)은 디렉터리를 지우듯 지운다. 가리키는 것은 그대로다.
            Ok(metadata) if metadata.file_type().is_symlink_dir() => {
                fs::remove_dir(&native).map_err(errno)?;
                if !links::is_empty() {
                    links::forget(path);
                }
                Ok(())
            }
            Ok(_) => {
                zacosh_win32::io::remove_file(native.as_ref()).map_err(errno)?;
                if !links::is_empty() {
                    links::forget(path);
                }
                Ok(())
            }
            // 장부에만 있는 링크.
            Err(_) if !links::is_empty() && links::found(path).is_some() => {
                links::forget(path);
                Ok(())
            }
            Err(error) => Err(errno(error)),
        }
    }

    fn make_directory(&mut self, path: &str, birth: Option<Birth>) -> Result<(), Errno> {
        let native = windows(path);
        let world = permission::world();
        let placed = birth.map_or_else(
            || Err(io::ErrorKind::Unsupported.into()),
            |birth| {
                world
                    .place(path, permission::New::Directory, birth.owner, birth.mode)
                    .map(drop)
            },
        );
        match placed {
            Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                fs::create_dir(&native).map_err(errno)?;
                if let Some(birth) = birth {
                    let _ = world.assign(path, birth.owner.0, birth.owner.1, birth.mode);
                }
            }
            placed => placed.map_err(unmade)?,
        }
        // 같은 자리에 잇달아 만들 때는 한 번만 살핀다.
        let above = native.rsplit_once('/').map_or("", |(above, _)| above);
        let known = self.distinct.as_ref().is_some_and(|(folder, seen)| {
            folder == above && seen.elapsed() < std::time::Duration::from_secs(1)
        });
        if !known && distinguish_case(path, &native) {
            self.distinct = Some((above.to_string(), std::time::Instant::now()));
        }
        if !links::is_empty() {
            links::settle_links(links::Which::To(path));
        }
        Ok(())
    }

    fn remove_directory(&mut self, path: &str) -> Result<(), Errno> {
        if links::is_empty() {
            return zacosh_win32::io::remove_directory(windows(path).as_ref()).map_err(errno);
        }
        // 장부에만 있는 링크도 그 안에 든 것이다.
        let native = windows(path);
        let here = Look::at(&native, false)
            .ok()
            .and_then(|look| look.facts)
            .map(|facts| facts.index);
        if !links::inside(path, here, |name| {
            let look = Look::at(&format!("{native}/{name}"), false).ok()?;
            Some(look.identity().map_or(0, |(_, index)| index))
        })
        .is_empty()
        {
            return Err(Errno::ENOTEMPTY);
        }
        zacosh_win32::io::remove_directory(native.as_ref()).map_err(errno)?;
        links::forget_inside(path);
        Ok(())
    }

    fn complete(&mut self, path: &str, mut listed: Vec<Entry>) -> Vec<Entry> {
        if let Some(other) = vpath::mounts().overlay(path) {
            // 어느 폴더의 것이 보이는지는 그 이름을 푸는 쪽(`to_windows`)이 정한다.
            let shows = |name: &str, folder: &str| {
                windows(&format!("{path}/{name}"))
                    .rsplit_once('/')
                    .is_some_and(|(above, _)| above == folder)
            };
            let tools = windows(path);
            for entry in &mut listed {
                // 쉘의 도구는 `.exe`를 뗀 이름으로 보인다.
                if let Some(name) = entry.name.strip_suffix(".exe")
                    && windows(&format!("{path}/{name}")) == format!("{tools}/{}", entry.name)
                {
                    entry.name = name.to_string();
                }
            }
            listed.retain(|entry| {
                matches!(entry.name.as_str(), "." | "..") || shows(&entry.name, &tools)
            });
            let others = entries_of(&other).unwrap_or_default();
            listed.extend(others.into_iter().filter(|entry| {
                !matches!(entry.name.as_str(), "." | "..") && shows(&entry.name, &other)
            }));
        }
        if links::is_empty() {
            return listed;
        }
        let places: OnceCell<HashMap<String, usize>> = OnceCell::new();
        let find = |listed: &[Entry], name: &str| {
            places
                .get_or_init(|| {
                    listed
                        .iter()
                        .enumerate()
                        .map(|(at, entry)| (entry.name.clone(), at))
                        .collect()
                })
                .get(name)
                .copied()
        };
        let here = listed
            .iter()
            .take(2)
            .find(|entry| entry.name == ".")
            .map(|entry| entry.inode);
        let links = links::inside(path, here, |name| {
            find(&listed, name).map(|at| listed[at].inode)
        });
        for (name, inode) in links {
            let at = find(&listed, &name);
            let link = Entry {
                kind: Kind::Link,
                inode,
                name,
            };
            match at {
                Some(at) => listed[at] = link,
                None => listed.push(link),
            }
        }
        listed
    }

    fn drop_doubtful_link(&mut self, path: &str) -> bool {
        !links::is_empty() && links::is_doubtful(path) && links::forget(path)
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), Errno> {
        let (source, target) = (windows(from), windows(to));
        // 정션은 디렉터리의 한 가지라, 디렉터리가 아닌 것으로 덮지 못한다. Linux의 링크는 덮인다: 치우고 옮긴다.
        let covered = fs::symlink_metadata(&target)
            .is_ok_and(|found| found.file_type().is_symlink_dir())
            .then(|| (fs::read_link(&target), links::trusted(to), links::kept(to)));
        let carry = || -> io::Result<()> {
            if covered.is_some() {
                fs::remove_dir(&target)?;
            }
            // 읽기 전용 파일도 덮는다. 그래도 되는지는 디렉터리의 권한으로 이미 가렸다.
            let moved = zacosh_win32::io::rename(source.as_ref(), target.as_ref());
            // 옮기지 못했으면 치운 링크를 되돌린다.
            if moved.is_err()
                && let Some((pointed, text, kept)) = &covered
            {
                let text = text.clone().or_else(|| {
                    let pointed = pointed.as_ref().ok()?;
                    Some(vpath::mounts().to_virtual(&pointed.to_string_lossy()))
                });
                if let Some(text) = text {
                    let _ = links::make_link(&text, to, kept.as_ref(), (0, 0));
                }
            }
            moved
        };
        if links::is_empty() {
            return carry().map_err(errno);
        }
        if fs::symlink_metadata(&source).is_err() && links::found(from).is_some() {
            // 장부에만 있는 링크다. 덮이는 것이 있으면 치운다.
            match fs::symlink_metadata(&target) {
                Ok(found) if found.file_type().is_symlink_dir() => fs::remove_dir(&target),
                Ok(_) => zacosh_win32::io::remove_file(target.as_ref()),
                Err(_) => Ok(()),
            }
            .map_err(errno)?;
        } else {
            carry().map_err(errno)?;
        }
        links::renamed(from, to);
        Ok(())
    }

    fn symbolic_link(&mut self, target: &str, link: &str, owner: (u32, u32)) -> Result<(), Errno> {
        links::make_link(target, link, None, owner).map_err(errno)
    }

    fn kind(&mut self, path: &str) -> Result<Kind, Errno> {
        // 디렉터리와, 장부에 없는 보통 파일은 한 번 열어 보면 안다. 나머지(링크, 없는 것)는 상태로 가린다.
        if let Ok(look) = Look::at(&windows(path), false)
            && !look.metadata.file_type().is_symlink()
        {
            if look.metadata.is_dir() {
                return Ok(Kind::Directory);
            }
            if links::is_empty() || links::found(path).is_none() {
                return Ok(kind_of(look.tag));
            }
            return Ok(Kind::Link);
        }
        self.status(path, false).map(|status| status.kind)
    }

    fn is_guarded(&mut self, path: &str) -> bool {
        guarded::refuses_walked(path)
    }

    fn names_guarded(&mut self, target: &str, link: &str) -> bool {
        guarded::names_refused(target, &windows(link))
    }

    fn links_below(&mut self, path: &str) -> Vec<(String, String)> {
        if links::is_empty() {
            return Vec::new();
        }
        links::below(path)
    }

    fn link_owner(&mut self, path: &str) -> Option<(u32, u32)> {
        if let Some((link, owner)) = self.last_owner.take()
            && link == path
        {
            return owner;
        }
        if links::is_empty() {
            return None;
        }
        links::owner_of(path).flatten()
    }

    fn set_link_owner(&mut self, path: &str, owner: (u32, u32)) -> bool {
        !links::is_empty() && links::amend(path, Some(owner), None, None)
    }

    fn make_node(&mut self, path: &str, kind: Kind, birth: Birth) -> Result<(), Errno> {
        fifo::make(path, kind, birth)?;
        if !links::is_empty() {
            links::settle_links(links::Which::To(path));
        }
        Ok(())
    }

    fn open_fifo(
        &mut self,
        path: &str,
        read: bool,
        write: bool,
        needs_reader: bool,
    ) -> Result<Box<dyn File + Send>, Errno> {
        fifo::Named::open(windows(path), read, write, needs_reader)
            .map(|fifo| Box::new(fifo) as Box<dyn File + Send>)
    }

    fn open_pipe(
        &mut self,
        number: u64,
        read: bool,
        write: bool,
    ) -> Result<Box<dyn File + Send>, Errno> {
        Pipe::find(number, read, write).map(|pipe| Box::new(pipe) as Box<dyn File + Send>)
    }

    fn open_master(&mut self, user: u32) -> Result<Box<dyn File + Send>, Errno> {
        let born = self.real_time().0 as u32;
        tty::End::create(user, born).map(|end| Box::new(end) as Box<dyn File + Send>)
    }

    fn open_slave(&mut self, number: u32) -> Result<Box<dyn File + Send>, Errno> {
        tty::End::open(number).map(|end| Box::new(end) as Box<dyn File + Send>)
    }

    fn terminal(&mut self, number: u32) -> Option<Arc<dyn Terminal>> {
        tty::find(number)
    }

    fn terminal_status(&mut self, number: u32) -> Option<Status> {
        let state = tty::find(number)?.state()?;
        Some(tty::status(number, &state))
    }

    fn terminals(&mut self) -> Vec<u32> {
        tty::list()
    }

    fn guard_terminal(&mut self, number: u32, session: u32) {
        tty::guard(number, session);
    }

    fn exchange(&mut self, one: &str, two: &str, aside: &str) -> bool {
        let native = |path: &str| PathBuf::from(windows(path));
        if zacosh_win32::io::exchange(&native(one), &native(two), &native(aside)).is_err() {
            return false;
        }
        if !links::is_empty() {
            links::replace_junctions(&links::swapped(one, two));
            links::settle_links(links::Which::Into(one));
            links::settle_links(links::Which::Into(two));
        }
        true
    }

    fn link_again(&mut self, from: &str, to: &str) -> Result<(), Errno> {
        let like = (!links::is_empty()).then(|| links::kept(from)).flatten();
        // 진짜 심볼릭 링크에는 Windows도 이름을 더 붙인다. 디렉터리로 가는 것은 안 된다.
        if like.is_none()
            && fs::symlink_metadata(windows(from))
                .is_ok_and(|found| found.file_type().is_symlink_file())
        {
            return fs::hard_link(windows(from), windows(to)).map_err(errno);
        }
        let target = self.read_link(from)?;
        links::make_link(&target, to, like.as_ref(), (0, 0)).map_err(errno)
    }

    fn hard_link(&mut self, from: &str, to: &str) -> Result<(), Errno> {
        fs::hard_link(windows(from), windows(to)).map_err(errno)?;
        if !links::is_empty() {
            links::settle_links(links::Which::To(to));
        }
        Ok(())
    }

    fn real_time(&self) -> (i64, u32) {
        time(Ok(SystemTime::now()))
    }

    fn set_times(
        &mut self,
        path: &str,
        accessed: Option<(i64, u32)>,
        modified: Option<(i64, u32)>,
        follow: bool,
    ) -> Result<(), Errno> {
        // 링크를 대신해 놓은 것은 가리키는 파일 자신일 수 있다. 링크의 시각은 장부에 적는다.
        if !follow && !links::is_empty() && links::amend(path, None, accessed, modified) {
            return Ok(());
        }
        let mut times = fs::FileTimes::new();
        if let Some(accessed) = accessed {
            times = times.set_accessed(moment(accessed));
        }
        if let Some(modified) = modified {
            times = times.set_modified(moment(modified));
        }
        // 0x100: 속성을 쓴다. 0x0200_0000: 디렉터리도 연다. 0x0020_0000: 링크 자체를 연다.
        let flags = if follow {
            0x0200_0000
        } else {
            0x0200_0000 | 0x0020_0000
        };
        let file = fs::OpenOptions::new()
            .access_mode(0x100)
            .custom_flags(flags)
            .open(windows(path))
            .map_err(errno)?;
        file.set_times(times).map_err(errno)
    }

    fn shared_signal(&mut self, name: &str) -> Option<Arc<dyn crate::domain::port::Signal>> {
        let signal =
            zacosh_win32::guest::NamedSignal::open_or_create(&format!("Local\\zacosh-{name}"))
                .ok()?;
        Some(Arc::new(SharedSignal(signal)))
    }

    fn parent(&self) -> Option<u32> {
        process::parent_id()
    }

    fn usage(&self) -> (u64, u64) {
        let times = process::own_cpu_times();
        (times.user, times.kernel)
    }

    fn thread_usage(&self) -> (u64, u64) {
        let times = process::thread_cpu_times();
        (times.user, times.kernel)
    }

    fn monotonic(&self) -> (i64, u32) {
        static START: OnceLock<Instant> = OnceLock::new();
        // 0에서 시작하면 "아직 정해지지 않음"으로 읽는 프로그램이 있어 조금 더해 둔다.
        let elapsed = START.get_or_init(Instant::now).elapsed() + Duration::from_secs(1000);
        (elapsed.as_secs() as i64, elapsed.subsec_nanos())
    }

    fn random(&mut self, buffer: &mut [u8]) {
        if !zacosh_win32::random::fill(buffer) {
            // 운영체제의 난수를 쓸 수 없는 일은 없어야 한다. 그래도 0으로 두지는 않는다.
            let mut state = self.real_time().1 as u64 | 1;
            for byte in buffer {
                state = state.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
                *byte = (state >> 56) as u8;
            }
        }
    }

    fn processor(&self) -> u32 {
        zacosh_win32::system::current_processor()
    }

    fn processors(&self) -> u32 {
        std::thread::available_parallelism().map_or(1, |count| count.get() as u32)
    }

    fn host_name(&self) -> String {
        std::env::var("COMPUTERNAME")
            .map_or_else(|_| "localhost".to_string(), |name| name.to_lowercase())
    }

    fn exit(&mut self, status: i32) -> ! {
        let _ = io::stdout().flush();
        super::sockets::linger(std::time::Duration::from_millis(500));
        std::process::exit(status)
    }

    fn pipe(&mut self, owner: u32) -> Result<Ends, Errno> {
        let (reader, writer) = Pipe::pair(owner).map_err(errno)?;
        Ok((Box::new(reader), Box::new(writer)))
    }

    fn adopt(&mut self, passed: &Passed) -> Result<Box<dyn File + Send>, Errno> {
        let own = |handle: u64| process::adopt_handle(handle).ok_or(Errno::EBADF);
        Ok(match passed {
            Passed::Standard(number) => Box::new(Standard { number: *number }),
            Passed::Regular {
                handle,
                path,
                append,
                keeper,
            } => {
                let file = fs::File::from(own(*handle)?);
                Box::new(Regular {
                    keeper: Kept::new(Keeper::adopt(*keeper)),
                    ..Regular::new(file, path.clone(), *append)
                })
            }
            Passed::Pipe { .. } => Box::new(Pipe::adopt(passed)?),
            Passed::Directory { path, keeper } => Box::new(Directory {
                path: path.clone(),
                keeper: Kept::new(Keeper::adopt(*keeper)),
            }),
            Passed::Keeper { .. } => return Err(Errno::EBADF),
            Passed::Fifo { .. } => Box::new(fifo::Named::adopt(passed)?),
            Passed::Terminal { .. } => Box::new(tty::End::adopt(passed)?),
            Passed::Device { .. } | Passed::Made { .. } | Passed::Socket { .. } => {
                return Err(Errno::EBADF);
            }
        })
    }

    fn release(&mut self, passed: &Passed) {
        match passed {
            Passed::Regular { .. }
            | Passed::Directory { .. }
            | Passed::Keeper { .. }
            | Passed::Pipe { .. }
            | Passed::Fifo { .. }
            | Passed::Terminal { .. } => {
                for handle in passed.handles() {
                    drop(process::adopt_handle(handle));
                }
            }
            Passed::Socket { handle, .. } => super::sockets::release(*handle),
            _ => {}
        }
    }

    fn claim(&mut self, sender: u32, passed: &Passed) -> Result<Passed, Errno> {
        let mut taken = Vec::new();
        for handle in passed.handles() {
            match process::take_handle(sender, handle) {
                Ok(handle) => taken.push(handle),
                Err(_) => {
                    for handle in taken {
                        drop(process::adopt_handle(handle));
                    }
                    return Err(Errno::EBADF);
                }
            }
        }
        Ok(passed.with_handles(&taken))
    }

    fn socket(&mut self, domain: u32, kind: u32, protocol: u32) -> Result<Arc<dyn Socket>, Errno> {
        super::sockets::create(domain, kind, protocol)
    }

    fn socket_pair(&mut self, kind: u32) -> Result<crate::domain::port::SocketPair, Errno> {
        super::sockets::pair(kind)
    }

    fn adopt_socket(&mut self, passed: &Passed) -> Result<Arc<dyn Socket>, Errno> {
        super::sockets::adopt(passed)
    }

    fn waiter(&self) -> Option<Arc<dyn Waiter>> {
        Some(Arc::new(super::sockets::WinWaiter))
    }

    fn spawn(&mut self, request: &Spawn<'_>) -> Result<u32, Errno> {
        let own = std::env::current_exe().map_err(errno)?;
        let (application, mut line) = match request.program {
            Program::Translator => (own.clone(), vec![own.to_string_lossy().into_owned()]),
            Program::Windows(path) => {
                let native = windows(path).replace('/', "\\");
                (PathBuf::from(&native), vec![native])
            }
        };
        line.extend(request.arguments.iter().cloned());
        if request.arguments.first().is_some_and(|first| first == FORK) {
            line.push(super::machine::lineage());
        }
        // 이 쉘의 것이 아닌 Windows 프로그램은 가상 경로를 모른다. 쉘이 하듯 인자와 환경 변수에 든 가상 경로를
        // Windows 경로로 바꿔 넘긴다 (`zvim ~/.zshrc`가 `C:\…\.zshrc`를 받는다).
        let mounts = vpath::mounts();
        let foreign = match request.program {
            Program::Translator => false,
            Program::Windows(_) => {
                let native = application.to_string_lossy().replace('\\', "/");
                let in_tools = native.rsplit_once('/').is_some_and(|(folder, _)| {
                    !mounts.tools.is_empty()
                        && folder.eq_ignore_ascii_case(mounts.tools.trim_end_matches('/'))
                });
                !in_tools && application != own
            }
        };
        let asked = |name: &str| match request.environment {
            Some(environment) => environment.iter().any(|(variable, _)| variable == name),
            None => std::env::var_os(name).is_some(),
        };
        let convert = foreign && !asked("MSYS_NO_PATHCONV") && !asked("ZACOSH_NO_PATHCONV");
        if convert {
            line = mounts.arguments_to_windows(&line);
        }
        let command_line = zacosh_win32::command_line::build_command_line(&line);
        let mut environment: Vec<(String, String)> = match request.environment {
            Some(environment) => environment
                .iter()
                .filter(|(name, value)| {
                    !name.is_empty() && !name.contains(['=', '\0']) && !value.contains('\0')
                })
                .cloned()
                .collect(),
            None => std::env::vars_os()
                .map(|(name, value)| {
                    (
                        name.to_string_lossy().into_owned(),
                        value.to_string_lossy().into_owned(),
                    )
                })
                .filter(|(name, _)| !name.is_empty() && !name.starts_with('='))
                .collect(),
        };
        // Linux 프로그램이 부른 Windows 프로그램(zacosh의 도구)에게 누가 불렀는지 알려 준다. `uname`이 이것을
        // 보고 Linux라고 답한다.
        if foreign {
            environment = mounts.environment_to_windows(&environment, convert);
        }
        if matches!(request.program, Program::Windows(_)) {
            environment.retain(|(name, _)| name != "ZACOSH_CALLER");
            environment.push(("ZACOSH_CALLER".to_string(), "linux".to_string()));
        }
        let directory = match request.program {
            // Linux 프로그램은 현재 디렉터리를 따로 넘겨받는다.
            Program::Translator => aside(),
            Program::Windows(_) => PathBuf::from(windows(request.directory)),
        };
        // 글쇠를 스스로 다루겠다고 적어 둔 프로그램은 가상 콘솔에 띄우지 않는다.
        let keeps = environment
            .iter()
            .find(|(name, _)| name == "ZACOSH_NO_PTY")
            .is_some_and(|(_, listed)| {
                zacosh_kernel::domain::terminal::keeps_keys(listed, &application.to_string_lossy())
            });
        // 가상 터미널을 통째로 쓰는 콘솔 프로그램에게는 진짜 콘솔을 준다.
        let bridged = super::conpty::whole(request, &environment)
            .filter(|_| foreign && !keeps && zacosh_win32::pty::wraps(&application));
        // 넘길 핸들을 잠깐 쥔다. 닫는 것은 `release`가 한다.
        let mut extra: Vec<OwnedHandle> = Vec::new();
        for passed in request.inherit {
            extra.extend(passed.handles().into_iter().filter_map(borrow_passed));
        }
        let mut standard_owned: [Option<OwnedHandle>; 3] = [None, None, None];
        let mut null: [Option<fs::File>; 3] = [None, None, None];
        // FIFO를 대신하는 파이프들.
        let mut relayed: [Option<OwnedHandle>; 3] = [None, None, None];
        for (index, passed) in request.standard.iter().enumerate() {
            match passed {
                Some(Passed::Device { kind: 0, .. }) => {
                    null[index] = fs::OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open("NUL")
                        .ok();
                }
                // Linux 프로그램은 파일 표로 받는다. 여기서 옮기기 시작하면 그 프로그램이 읽을 것을 가로챈다.
                Some(Passed::Fifo { .. } | Passed::Terminal { .. })
                    if matches!(request.program, Program::Translator) =>
                {
                    relayed[index] = fs::OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open("NUL")
                        .ok()
                        .map(OwnedHandle::from);
                }
                Some(Passed::Terminal { .. }) if bridged.is_some() => {}
                Some(passed @ (Passed::Fifo { .. } | Passed::Terminal { .. })) => {
                    relayed[index] = fifo::relay(passed, index == 0, foreign);
                }
                Some(passed) => {
                    let handle = match passed {
                        // 두 끝을 다 쥔 파이프면 번호에 맞는 끝.
                        Passed::Pipe { reader, writer, .. } => {
                            let (first, other) = if index == 0 {
                                (*reader, *writer)
                            } else {
                                (*writer, *reader)
                            };
                            Some(if first == 0 { other } else { first })
                        }
                        _ => passed.handles().first().copied(),
                    };
                    standard_owned[index] = handle.and_then(borrow_passed);
                }
                None => {}
            }
        }
        let standard = |index: usize| -> Option<BorrowedHandle<'_>> {
            match request.standard[index] {
                Some(Passed::Standard(CONTROLLING)) if index == 0 => {
                    console_input().map(AsHandle::as_handle)
                }
                Some(Passed::Standard(number)) => standard_handle(*number),
                Some(Passed::Device { .. }) => null[index].as_ref().map(AsHandle::as_handle),
                Some(Passed::Fifo { .. } | Passed::Terminal { .. }) => {
                    relayed[index].as_ref().map(AsHandle::as_handle)
                }
                Some(_) => standard_owned[index].as_ref().map(AsHandle::as_handle),
                None => None,
            }
        };
        let inherit: Vec<BorrowedHandle<'_>> = extra.iter().map(AsHandle::as_handle).collect();
        // 끈을 만들지 못해도(아주 옛 Windows) 자식은 실행한다.
        let tie = request
            .tied
            .then(|| zacosh_win32::job::JobObject::tie().ok())
            .flatten();
        let spawn = SpawnRequest {
            application: &application,
            command_line: &command_line,
            environment: &environment,
            directory: &directory,
            stdin: standard(0),
            stdout: standard(1),
            stderr: standard(2),
            job: tie.as_ref(),
            new_process_group: false,
            inherit: &inherit,
            windowless: false,
            breakaway: false,
        };
        // 터미널을 통째로 쓰는 Windows 프로그램은 가상 콘솔에 띄운다. 글쇠를 이 프로세스가 먼저 받는다.
        let terminal = request.terminal.filter(|_| {
            foreign
                && !keeps
                && (0..3).all(|index| standard(index).is_some_and(|handle| handle.is_terminal()))
                && zacosh_win32::pty::wraps(&application)
        });
        let result = match terminal {
            Some((group, known_as)) => {
                let keyed = Arc::new(Mutex::new(None::<Instant>));
                let suspended = Arc::clone(&keyed);
                let result = zacosh_win32::pty::spawn(
                    &spawn,
                    Box::new(move |_| {
                        *suspended
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                            Some(Instant::now());
                        terminal_stop();
                    }),
                );
                if let Ok(child) = &result {
                    watch_terminal(child.id(), group, known_as, keyed);
                }
                result
            }
            None => bridged
                .and_then(|passed| super::conpty::spawn(passed, &spawn))
                .unwrap_or_else(|| process::spawn(&spawn)),
        };
        self.ties.extend(tie);
        drop(inherit);
        lend(extra);
        lend(standard_owned.into_iter().flatten().collect());
        drop(relayed);
        fifo::claim(result.as_ref().ok().map(|child| child.id()));
        let child = result.map_err(|error| Errno::from_io(&io::Error::from(error)))?;
        let id = child.id();
        self.children.list().push(Arc::new(child));
        Ok(id)
    }

    fn children(&self) -> Arc<dyn Children> {
        Arc::clone(&self.children) as Arc<dyn Children>
    }

    fn read_foreign(
        &mut self,
        process: u32,
        address: u64,
        length: usize,
    ) -> Result<Vec<u8>, Errno> {
        let mut bytes = vec![0; length];
        process::Foreign::open(process)
            .and_then(|foreign| foreign.read(address, &mut bytes))
            .map_err(|_| Errno::EFAULT)?;
        Ok(bytes)
    }

    fn locks(&self, work: &mut dyn FnMut(&mut Vec<Lock>)) -> Result<(), Errno> {
        lock_table::with(work)
    }

    fn is_lock_owner(&self, owner: u64) -> bool {
        lock_table::is_alive(owner)
    }

    fn lock_owner(&mut self) -> Option<u64> {
        if self.keeper.is_none() {
            self.keeper = Keeper::new();
        }
        self.keeper.as_ref().map(Keeper::owner)
    }

    fn pass_lock_owner(&self) -> (u64, u64) {
        self.keeper.as_ref().map_or((0, 0), Keeper::pass)
    }

    fn adopt_lock_owner(&mut self, keeper: (u64, u64)) {
        self.keeper = Keeper::adopt(keeper);
    }

    fn drop_lock_owner(&mut self) {
        self.keeper = None;
    }

    fn sync(&mut self) -> Result<(), Errno> {
        zacosh_win32::unsynced::sync().map_err(|_| Errno::EIO)
    }

    fn courier(&self) -> Arc<dyn Courier> {
        Arc::new(Mailman)
    }

    fn listen(&mut self, inbox: Box<dyn Fn(Outside) + Send + Sync>) {
        let inbox: Arc<dyn Fn(Outside) + Send + Sync> = Arc::from(inbox);
        // 터미널의 Ctrl+C. 처리기를 걸면 Windows가 이 프로세스를 바로 죽이지 않는다.
        if zacosh_win32::signal::install().is_ok() {
            let inbox = Arc::clone(&inbox);
            zacosh_win32::signal::listen(Box::new(move |event| {
                inbox(match event {
                    zacosh_win32::signal::ControlEvent::Interrupt => Outside::Interrupt,
                    zacosh_win32::signal::ControlEvent::Break => Outside::Quit,
                    zacosh_win32::signal::ControlEvent::Close => Outside::HangUp,
                });
            }));
        }
        // 터미널 창의 크기. Windows는 이것을 신호로 알려 주지 않으므로 가끔 들여다본다.
        if let Ok(console) = zacosh_win32::console::Console::open()
            && let Ok(mut size) = console.size()
        {
            let inbox = Arc::clone(&inbox);
            let _ = std::thread::Builder::new()
                .stack_size(64 << 10)
                .spawn(move || {
                    loop {
                        std::thread::sleep(Duration::from_millis(200));
                        let Ok(now) = console.size() else {
                            return;
                        };
                        if now != size {
                            size = now;
                            inbox(Outside::Resize);
                        }
                    }
                });
        }
        // 다른 프로세스가 보내는 신호.
        let Ok(mailbox) =
            zacosh_win32::mailbox::Mailbox::create(&exit_status::signal_box(std::process::id()))
        else {
            return;
        };
        let _ = std::thread::Builder::new()
            .stack_size(64 << 10)
            .spawn(move || {
                zacosh_win32::jobstate::stay_awake();
                let mut failures = 0;
                let mut buffer = [0; zacosh_win32::mailbox::LIMIT];
                // 한두 번의 실패로 귀를 닫지는 않는다. 잇달아 실패하면 우편함이 망가진 것이다.
                while failures < 16 {
                    // 이 프로세스가 멈춰 있을 때도 도는 스레드다. 다른 스레드가 쥐고 있을 수 있는 힙을 쓰지 않는다.
                    let Ok(length) = mailbox.receive_into(&mut buffer) else {
                        failures += 1;
                        continue;
                    };
                    let letter = &buffer[..length];
                    failures = 0;
                    let word = |at: usize| {
                        let word = letter.get(at..at + 4)?.try_into().ok()?;
                        Some(u32::from_le_bytes(word))
                    };
                    if let (Some(signal), Some(sender)) = (word(0), word(4)) {
                        inbox(Outside::Signal {
                            signal,
                            sender,
                            info: Info::decode(&letter[8..]),
                        });
                    }
                }
            });
    }

    fn lives(&mut self, id: u32) -> bool {
        let lives = process::is_running(id);
        super::machine::check(id, lives);
        lives
    }

    fn machine(&mut self) -> Machine {
        (*super::machine::machine()).clone()
    }

    fn mounts(&mut self) -> Vec<Mount> {
        super::machine::mounts()
    }

    fn space(&mut self, path: &str) -> Option<(u64, u64, u64)> {
        let mut real = PathBuf::from(windows(path));
        // 볼륨은 있는 디렉터리로 묻는다.
        while !real.is_dir() {
            if !real.pop() {
                return None;
            }
        }
        zacosh_win32::io::disk_space(&real).ok()
    }

    fn keeps_programs(&self, folder: &str) -> bool {
        program_folders().contains(&folder_key(&windows(folder)))
    }

    fn is_windows_place(&self, path: &str) -> bool {
        let mounts = vpath::mounts();
        let native = folder_key(&windows(path));
        let inside = |place: &str| {
            let place = folder_key(place);
            !place.is_empty()
                && native
                    .strip_prefix(&place)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        vpath::has_drive(&native) && !inside(&mounts.root) && !inside(&mounts.tools)
    }

    fn windows_program(&mut self, path: &str) -> Option<String> {
        let name = path.rsplit('/').next().unwrap_or("");
        if name.is_empty() || name.contains('.') {
            return None;
        }
        let program = format!("{path}.exe");
        let native = windows(&program);
        // Microsoft Store의 자리표시(`python3` 등)는 프로그램이 아니다. 확장자 없는 이름으로는 보이지 않게 해서
        // Linux 쉘이 `PATH`의 다음 폴더에서 진짜를 찾게 한다. `.exe`까지 적으면 그대로 실행된다.
        (fs::metadata(&native).is_ok_and(|found| found.is_file())
            && !zacosh_win32::io::is_store_placeholder(std::path::Path::new(&native)))
        .then_some(program)
    }

    fn peek(&mut self, path: &str, length: usize) -> Result<Vec<u8>, Errno> {
        let native = windows(path);
        if fs::metadata(&native).map_err(errno)?.is_dir() {
            return Err(Errno::EACCES);
        }
        let mut bytes = Vec::new();
        let read = fs::File::open(&native)
            .and_then(|file| file.take(length as u64).read_to_end(&mut bytes));
        match read {
            Ok(_) => Ok(bytes),
            // 앱 실행 별칭(`WindowsApps`의 `python3.exe`, `winget.exe` 등)은 읽을 수 없는 파일이지만 Windows가
            // 실행해 준다. Windows 프로그램이라고 답한다.
            Err(_) if native.to_ascii_lowercase().ends_with(".exe") => Ok(b"MZ".to_vec()),
            Err(error) => Err(errno(error)),
        }
    }
}

#[cfg(test)]
mod hole_tests {
    use super::*;

    #[test]
    fn fresh_data_in_a_hole_is_seen_and_room_can_be_taken_and_given_back() {
        const PART: u64 = 1 << 16;
        let path = std::env::temp_dir().join(format!("zacosh-holes-{}", std::process::id()));
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        let mut file = Regular::new(file, path.to_string_lossy().into_owned(), false);
        // 구멍을 모르는 파일 시스템이면 볼 것이 없다.
        if zacosh_win32::io::make_sparse(file.file.as_handle()).is_ok() {
            file.truncate(16 * PART).unwrap();
            assert_eq!(file.seek_extent(0, false), Err(Errno::ENXIO));
            assert_eq!(file.seek_extent(5, true), Ok(5));
            file.write_at(4 * PART, b"x").unwrap();
            assert_eq!(file.seek_extent(0, false), Ok(4 * PART));
            assert_eq!(file.seek_extent(4 * PART as i64, true), Ok(5 * PART));
            file.allocate(Allocate::Room, false, 3 * PART, 6 * PART)
                .unwrap();
            // NTFS는 파일의 처음과 끝에 자리를 더 잡아 두기도 한다. 잡은 자리가 구멍으로 보이지만 않으면 된다.
            assert!(file.seek_extent(3 * PART as i64, true).unwrap() >= 6 * PART);
            let full = file.status().unwrap().room;
            assert!(full >= 3 * PART);
            let mut byte = [0];
            file.read_at(4 * PART, &mut byte).unwrap();
            assert_eq!(&byte, b"x");
            file.allocate(Allocate::Hole, true, 4 * PART, 5 * PART)
                .unwrap();
            assert_eq!(file.status().unwrap().room, full - PART);
            file.read_at(4 * PART, &mut byte).unwrap();
            assert_eq!(byte, [0]);
            assert_eq!(file.seek_extent(16 * PART as i64, true), Err(Errno::ENXIO));
        }
        drop(file);
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod case_tests {
    use super::*;

    #[test]
    fn names_that_differ_only_in_case_are_different_files() {
        let folder = std::env::temp_dir().join(format!("zacosh-case-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let native = folder.to_string_lossy().replace('\\', "/");
        distinguish_case("/tmp/case", &native);
        fs::write(folder.join("Name"), b"upper").unwrap();
        fs::write(folder.join("name"), b"lower").unwrap();
        let count = fs::read_dir(&folder).unwrap().count();
        // 그 기능이 없는 파일 시스템이면 볼 것이 없다.
        if count == 2 {
            assert_eq!(fs::read(folder.join("Name")).unwrap(), b"upper");
            assert_eq!(fs::read(folder.join("name")).unwrap(), b"lower");
            for name in ["Name", "name"] {
                let file = fs::File::open(folder.join(name)).unwrap();
                let (_, number) = zacosh_win32::io::file_identity(file.as_handle()).unwrap();
                let found = listed_facts(&format!("{native}/{name}")).unwrap();
                assert_eq!(found.index, number);
            }
            // 안에 만드는 디렉터리도 저절로 그렇다.
            let inner = folder.join("inner");
            fs::create_dir(&inner).unwrap();
            fs::write(inner.join("A"), b"1").unwrap();
            fs::write(inner.join("a"), b"2").unwrap();
            assert_eq!(fs::read_dir(&inner).unwrap().count(), 2);
        }
        fs::remove_dir_all(&folder).unwrap();
    }
}

#[cfg(test)]
mod terminal_input_tests {
    use super::{ICRNL, IGNCR, INLCR, translate_input};

    fn turned(text: &[u8], flags: u32) -> Vec<u8> {
        let mut chunk = text.to_vec();
        translate_input(&mut chunk, flags);
        chunk
    }

    #[test]
    fn enter_reaches_a_linux_program_as_a_line_feed() {
        // 줄 단위 입력: 콘솔이 붙인 `\r\n`은 `\n` 하나다.
        assert_eq!(turned(b"jinhyoung\r\n", ICRNL), b"jinhyoung\n");
        assert_eq!(turned(b"a\r\nb\r\n", 0), b"a\nb\n");
        // 글자 단위 입력: Enter는 `\r`로 오고, 설정에 따라 바뀐다.
        assert_eq!(turned(b"\r", ICRNL), b"\n");
        assert_eq!(turned(b"\r", 0), b"\r");
        assert_eq!(turned(b"x\ry", IGNCR | ICRNL), b"xy");
        assert_eq!(turned(b"\n", INLCR), b"\r");
        assert_eq!(turned(b"plain", ICRNL), b"plain");
    }
}

#[cfg(test)]
mod time_tests {
    use super::{moment, time};

    #[test]
    fn times_before_1970_go_and_come_back() {
        for at in [
            (0, 0),
            (-86_400, 0),
            (-1, 999_999_900),
            (-86_400, 100),
            (1_800_000_000, 123_456_700),
            // 1601년의 두 번째 초.
            (-11_644_473_599, 0),
        ] {
            assert_eq!(time(Ok(moment(at))), at);
        }
        // 적을 수 없는 때는 끝으로 당긴다.
        assert_eq!(time(Ok(moment((i64::MIN, 0)))), (-11_644_473_600, 100));
        assert_eq!(time(Ok(moment((i64::MAX, 0)))).0, 910_692_730_085);
    }
}
