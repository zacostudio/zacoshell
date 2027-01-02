//! 프로세스를 다루는 시스템 콜: 파이프, `fork`, `execve`, `wait4`, 그리고 여러 파일을 한꺼번에 기다리기.
//!
//! Linux 프로세스 하나는 Windows 프로세스 하나다. `fork`는 번역기를 하나 더 띄우고 주소 공간과 열린 파일을
//! 그대로 옮긴다. `execve`는 새 프로그램을 자식으로 띄우고, 이 프로세스는 그것이 끝나기를 기다렸다가 같은
//! 상태로 끝난다(부모가 아는 프로세스 번호가 그대로 남도록).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zacosh_kernel::domain::account;

use super::devices::Device;
use super::handover::{Fork, Handover, PassedFile};
use super::signals::Info;
use zacosh_kernel::domain::exit_status;

use super::kernel::{Descriptor, Kernel, Opened, Outcome, Stones};
use super::signals::Woke;
use crate::domain::errno::Errno;
use crate::domain::layout::Layout;
use crate::domain::port::{
    FAILED, File, Host, Member, Memory, Passed, Program, READABLE, Registers, Socket, Spawn,
    Thread, WRITABLE,
};

/// 자식이 부모의 인계 자료를 찾는 데 쓰는 환경 변수: `프로세스:주소:길이`.
pub const STATE_VARIABLE: &str = "ZACOSH_LINUX_STATE";

const STANDARD: [Passed; 3] = [
    Passed::Standard(0),
    Passed::Standard(1),
    Passed::Standard(2),
];

/// `poll`과 `select`가 지켜보는 파일 하나.
pub(crate) struct Watch {
    pub(crate) opened: Option<Arc<Mutex<Opened>>>,
    /// 소켓이면 그 소켓. 열린 파일을 잠그지 않고 묻는다.
    pub(crate) socket: Option<Arc<dyn Socket>>,
    /// 알고 싶은 것 (`POLLIN` 1, `POLLOUT` 4).
    pub(crate) events: u16,
}

/// 지금 되는 일 가운데 알릴 것을 고르는 일 (`epoll`의 가장자리 방식).
pub(crate) type Judge = Box<dyn Fn(&[u16]) -> Vec<u16> + Send>;

const POLL_IN: u16 = 0x1;
const POLL_OUT: u16 = 0x4;
const POLL_INVALID: u16 = 0x20;
/// [`Passed::Device`]의 종류: `signalfd`. 다른 종류는 [`Device`]가 정한다.
pub(crate) const SIGNAL_FILE: u8 = 6;
/// 묻지 않아도 알리는 것들: `POLLERR`, `POLLHUP`.
const POLL_ERROR: u16 = 0x8;
const POLL_HUNG_UP: u16 = 0x10;

fn check(watches: &[Watch]) -> Vec<u16> {
    watches
        .iter()
        .map(|watch| {
            let Some(opened) = &watch.opened else {
                return POLL_INVALID;
            };
            if let Some(socket) = &watch.socket {
                let ready = socket.poll();
                let mut found = ready & FAILED;
                if ready & READABLE != 0 {
                    found |= watch.events & (POLL_IN | 0x40);
                }
                if ready & WRITABLE != 0 {
                    found |= watch.events & (POLL_OUT | 0x100);
                }
                return found;
            }
            // 다른 스레드가 그 파일에서 읽으며 멈춰 있으면 아직 준비되지 않은 것으로 본다.
            let Ok(mut opened) = opened.try_lock() else {
                return 0;
            };
            let ready = opened.file.ready();
            let mut found = opened.file.hang_up();
            if ready.read {
                found |= watch.events & (POLL_IN | 0x40);
            }
            if ready.write {
                found |= watch.events & (POLL_OUT | 0x100);
            }
            found
        })
        .collect()
}

type Reported = Box<dyn FnOnce(&mut Kernel, &[u16]) -> Outcome + Send>;

/// 되살린 파일: 열린 파일과, 소켓이면 그 소켓.
pub(crate) type Adopted = (Arc<Mutex<Opened>>, Option<Arc<dyn Socket>>);

impl Kernel {
    // ---- 파이프 ----

    pub(crate) fn pipe(&mut self, address: u64, flags: u64) -> Outcome {
        const CLOSE_ON_EXEC: u64 = 0x8_0000;
        let (reader, writer) = self.host.pipe(self.user)?;
        let mut numbers = [0u8; 8];
        for (index, (file, access)) in [(reader, 0), (writer, 1)].into_iter().enumerate() {
            let descriptor = Descriptor {
                opened: Arc::new(Mutex::new(Opened {
                    file,
                    path: String::new(),
                    flags: access | (flags & !CLOSE_ON_EXEC),
                    entries: None,
                    entry_at: 0,
                })),
                close_on_exec: flags & CLOSE_ON_EXEC != 0,
                socket: None,
                poller: None,
            };
            let number = self.install(descriptor, 0)? as u32;
            numbers[index * 4..index * 4 + 4].copy_from_slice(&number.to_le_bytes());
        }
        if let Err(errno) = self.write_bytes(address, &numbers) {
            for at in [0, 4] {
                let number = u32::from_le_bytes(numbers[at..at + 4].try_into().unwrap_or([0; 4]));
                self.files[number as usize] = None;
            }
            return Err(errno);
        }
        Ok(0)
    }

    // ---- 여러 파일 기다리기 ----

    /// 지켜보는 것 가운데 하나라도 준비되거나 `limit`이 지날 때까지 기다리고, 결과를 `report`로 알린다.
    pub(crate) fn watch(
        &mut self,
        watches: Vec<Watch>,
        limit: Option<Duration>,
        report: Reported,
    ) -> Outcome {
        self.watch_judged(watches, limit, None, report)
    }

    /// [`Kernel::watch`]와 같되, 되는 일 가운데 `judge`가 고른 것이 있어야 준비된 것으로 친다.
    /// `report`는 고르기 전의 것을 받는다.
    pub(crate) fn watch_judged(
        &mut self,
        watches: Vec<Watch>,
        limit: Option<Duration>,
        judge: Option<Judge>,
        report: Reported,
    ) -> Outcome {
        let any = move |found: &[u16]| match &judge {
            Some(judge) => judge(found).iter().any(|events| *events != 0),
            None => found.iter().any(|events| *events != 0),
        };
        let found = check(&watches);
        if any(&found) || limit == Some(Duration::ZERO) {
            return report(self, &found);
        }
        let deadline = self.deadline(limit);
        let wake = Arc::clone(&self.current);
        // 소켓은 Windows가 알려 줄 때까지 기다린다. 그 밖의 것(파이프, 터미널)은 잠깐씩 쉬며 다시 본다.
        // 이미 되는데도 알리지 않기로 한 일은 기다릴 것에서 뺀다 (아니면 기다림이 바로 끝나 헛돈다).
        let sockets = |watches: &[Watch], found: &[u16]| -> Vec<(u64, u16)> {
            watches
                .iter()
                .zip(found)
                .filter_map(|(watch, found)| {
                    let mut events = 0;
                    if watch.events & (POLL_IN | 0x40) != 0 && found & (POLL_IN | 0x40) == 0 {
                        events |= READABLE;
                    }
                    if watch.events & (POLL_OUT | 0x100) != 0 && found & (POLL_OUT | 0x100) == 0 {
                        events |= WRITABLE;
                    }
                    Some((watch.socket.as_ref()?.token(), events))
                })
                .collect()
        };
        let only_sockets = watches.iter().all(|watch| watch.socket.is_some());
        let waiter = self
            .host
            .waiter()
            .filter(|_| watches.iter().any(|watch| watch.socket.is_some()));
        self.block(Box::new(move || {
            let mut pause = Duration::from_millis(1);
            let mut found = found;
            let kicked = loop {
                let now = Instant::now();
                if deadline.is_some_and(|deadline| deadline <= now) {
                    break false;
                }
                // 잠깐씩 쉬며 다시 본다. 신호가 오면 그만둔다.
                let until = deadline.map_or(now + pause, |deadline| deadline.min(now + pause));
                let kicked = match &waiter {
                    Some(waiter) => {
                        if !wake.kicked() {
                            waiter.wait(
                                &sockets(&watches, &found),
                                until.saturating_duration_since(now),
                            );
                        }
                        wake.kicked()
                    }
                    None => wake.wait(Some(until), || false) == Woke::Kicked,
                };
                found = check(&watches);
                if kicked {
                    break true;
                }
                if any(&found) {
                    break false;
                }
                pause = (pause * 2).min(Duration::from_millis(if only_sockets { 25 } else { 10 }));
            };
            Box::new(move |kernel: &mut Kernel| {
                if kicked && !any(&found) {
                    return Err(Errno::ERESTARTNOHAND);
                }
                report(kernel, &found)
            })
        }))
    }

    fn watched(&self, number: i32, events: u16) -> Watch {
        let descriptor = self.descriptor(number as u64).ok();
        Watch {
            opened: descriptor.map(|descriptor| Arc::clone(&descriptor.opened)),
            socket: descriptor.and_then(|descriptor| descriptor.socket.clone()),
            events,
        }
    }

    /// `poll`과 `ppoll`. `limit`이 없으면 준비될 때까지 기다린다.
    pub(crate) fn poll(&mut self, address: u64, count: u64, limit: Option<Duration>) -> Outcome {
        if count > 1024 {
            return Err(Errno::EINVAL);
        }
        let mut watches = Vec::new();
        // 음수 번호는 건너뛰는 자리다.
        let mut skipped = Vec::new();
        for index in 0..count {
            let entry = self.read_u64(address + index * 8)?;
            let number = entry as u32 as i32;
            skipped.push(number < 0);
            watches.push(if number < 0 {
                Watch {
                    opened: None,
                    socket: None,
                    events: 0,
                }
            } else {
                self.watched(number, (entry >> 32) as u16)
            });
        }
        self.watch(
            watches,
            limit,
            Box::new(move |kernel, found| {
                let mut ready = 0;
                for (index, events) in found.iter().enumerate() {
                    let events = if skipped[index] { 0 } else { *events };
                    if events != 0 {
                        ready += 1;
                    }
                    kernel.write_bytes(address + index as u64 * 8 + 6, &events.to_le_bytes())?;
                }
                // 준비된 것이 없으면 기다리지 않기로 했어도 와 있는 신호가 먼저다.
                if ready == 0 && kernel.has_signal() {
                    return Err(Errno::ERESTARTNOHAND);
                }
                Ok(ready)
            }),
        )
    }

    /// `ppoll`: 기다릴 시간이 `timespec`으로 오고, 기다리는 동안 쓸 가림(`mask`, 주소와 크기)도 온다.
    pub(crate) fn poll_until(
        &mut self,
        address: u64,
        count: u64,
        time: u64,
        mask: (u64, u64),
    ) -> Outcome {
        let limit = if time == 0 {
            None
        } else {
            Some(self.read_duration(time)?)
        };
        self.swap_mask(mask.0, mask.1)?;
        self.poll(address, count, limit)
    }

    /// `select`와 `pselect6`. 집합은 비트 표다. `limit`이 없으면 준비될 때까지 기다린다.
    pub(crate) fn select(
        &mut self,
        count: u64,
        sets: [u64; 3],
        limit: Option<Duration>,
    ) -> Outcome {
        if count > 1024 {
            return Err(Errno::EINVAL);
        }
        let words = (count as usize).div_ceil(64);
        let mut wanted: [Vec<u64>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        for (set, address) in wanted.iter_mut().zip(sets) {
            for word in 0..words {
                set.push(if address == 0 {
                    0
                } else {
                    self.read_u64(address + word as u64 * 8)?
                });
            }
        }
        let has = |set: &[u64], number: usize| set[number / 64] >> (number % 64) & 1 != 0;
        let mut numbers = Vec::new();
        let mut watches = Vec::new();
        for number in 0..count as usize {
            let mut events = 0;
            if has(&wanted[0], number) {
                events |= POLL_IN;
            }
            if has(&wanted[1], number) {
                events |= POLL_OUT;
            }
            if events == 0 {
                continue;
            }
            let watch = self.watched(number as i32, events);
            if watch.opened.is_none() {
                return Err(Errno::EBADF);
            }
            numbers.push(number);
            watches.push(watch);
        }
        // 상대가 없어진 것은 읽을 수 있는 것으로, 오류는 읽고 쓸 수 있는 것으로 알린다. 묻지 않은 쪽은 알리지 않는다.
        let judge = {
            let wanted: Vec<u16> = watches.iter().map(|watch| watch.events).collect();
            move |found: &[u16]| -> Vec<u16> {
                let judged = found.iter().zip(&wanted).map(|(found, wanted)| {
                    let mut events = 0;
                    if found & (POLL_IN | POLL_HUNG_UP | POLL_ERROR) != 0 {
                        events |= POLL_IN;
                    }
                    if found & (POLL_OUT | POLL_ERROR) != 0 {
                        events |= POLL_OUT;
                    }
                    events & wanted
                });
                judged.collect()
            }
        };
        self.watch_judged(
            watches,
            limit,
            Some(Box::new(judge.clone())),
            Box::new(move |kernel, found| {
                let found = judge(found);
                let mut out: [Vec<u64>; 3] = [vec![0; words], vec![0; words], vec![0; words]];
                let mut ready = 0;
                for (number, events) in numbers.iter().zip(&found) {
                    for (set, bit) in [(0, POLL_IN), (1, POLL_OUT)] {
                        if events & bit != 0 {
                            out[set][number / 64] |= 1 << (number % 64);
                            ready += 1;
                        }
                    }
                }
                if ready == 0 && kernel.has_signal() {
                    return Err(Errno::ERESTARTNOHAND);
                }
                for (set, address) in out.iter().zip(sets) {
                    if address != 0 {
                        let bytes: Vec<u8> =
                            set.iter().flat_map(|word| word.to_le_bytes()).collect();
                        kernel.write_bytes(address, &bytes)?;
                    }
                }
                Ok(ready)
            }),
        )
    }

    /// `select`가 받는 `timeval`(초, 마이크로초)이나 `pselect6`이 받는 `timespec`을 읽는다.
    pub(crate) fn select_limit(
        &self,
        address: u64,
        micro: bool,
    ) -> Result<Option<Duration>, Errno> {
        if address == 0 {
            return Ok(None);
        }
        if !micro {
            return self.read_duration(address).map(Some);
        }
        let seconds = self.read_u64(address)? as i64;
        let micros = self.read_u64(address + 8)? as i64;
        if seconds < 0 || !(0..1_000_000).contains(&micros) {
            return Err(Errno::EINVAL);
        }
        Ok(Some(Duration::new(seconds as u64, micros as u32 * 1000)))
    }

    // ---- 자식에게 넘기기 ----

    /// 열린 파일들을 자식에게 넘길 꼴로 만든다. `for_exec`이면 `close_on_exec`인 것은 뺀다.
    fn pass_files(&mut self, for_exec: bool) -> (Vec<(u32, bool, u32)>, Vec<PassedFile>) {
        let mut files = Vec::new();
        let mut opened: Vec<PassedFile> = Vec::new();
        let mut seen: Vec<(*const Mutex<Opened>, Option<u32>)> = Vec::new();
        for (number, descriptor) in self.files.iter().enumerate() {
            let Some(descriptor) = descriptor else {
                continue;
            };
            if for_exec && descriptor.close_on_exec {
                continue;
            }
            let key = Arc::as_ptr(&descriptor.opened);
            let at = match seen.iter().find(|(other, _)| *other == key) {
                Some((_, at)) => *at,
                None => {
                    // 다른 스레드가 그 파일에서 멈춰 있으면 넘기지 못한다.
                    let passed = descriptor.opened.try_lock().ok().and_then(|file| {
                        let passed = file.file.pass().ok()?;
                        Some(PassedFile {
                            passed,
                            path: file.path.clone(),
                            flags: file.flags,
                            entry_at: file.entry_at as u64,
                        })
                    });
                    let at = passed.map(|passed| {
                        opened.push(passed);
                        opened.len() as u32 - 1
                    });
                    seen.push((key, at));
                    at
                }
            };
            if let Some(at) = at {
                files.push((number as u32, descriptor.close_on_exec, at));
            }
        }
        (files, opened)
    }

    fn release(&mut self, passed: &[Passed]) {
        for passed in passed {
            self.host.release(passed);
        }
    }

    /// 다른 프로세스가 넘겨준 파일 하나를 되살린다. 핸들은 이미 이 프로세스의 것이어야 한다.
    pub(crate) fn reopen(&mut self, passed: &PassedFile) -> Option<Adopted> {
        let file: Box<dyn File + Send> = match &passed.passed {
            Passed::Made { path, .. } if passed.flags & super::files::PATH_ONLY != 0 => {
                Box::new(super::files::Place {
                    path: path.clone(),
                    status: self.status_of(path).ok()?,
                })
            }
            Passed::Device {
                kind: SIGNAL_FILE,
                state,
            } => Box::new(super::signalfd::SignalFile::new(*state, self.arrived())),
            Passed::Device { kind, state } => Box::new(Device::revive(*kind, *state)?),
            Passed::Made { path, position } => Box::new(self.open_made(path, *position).ok()?),
            socket @ Passed::Socket { .. } => {
                let socket = self.host.adopt_socket(socket).ok()?;
                socket.sign(self.credentials());
                let opened = super::sockets::opened(&socket, passed.flags);
                return Some((Arc::new(Mutex::new(opened)), Some(socket)));
            }
            other => self.host.adopt(other).ok()?,
        };
        let mut file = file;
        if passed.flags & super::files::SYNCHRONOUS != 0 {
            file.set_synchronous();
        }
        if passed.path.starts_with(super::memfd::PREFIX) {
            file.mind_seals();
        }
        let opened = Opened {
            file,
            path: passed.path.clone(),
            flags: passed.flags,
            entries: None,
            entry_at: passed.entry_at as usize,
        };
        Some((Arc::new(Mutex::new(opened)), None))
    }

    /// 열린 파일 하나를 다른 프로세스에게 넘길 꼴로 만든다. 다른 스레드가 그 파일에서 멈춰 있으면 못 한다.
    pub(crate) fn pass_file(&self, number: u64) -> Result<PassedFile, Errno> {
        let descriptor = self.descriptor(number)?;
        let file = descriptor.opened.try_lock().map_err(|_| Errno::EAGAIN)?;
        Ok(PassedFile {
            passed: file.file.pass()?,
            path: file.path.clone(),
            flags: file.flags,
            entry_at: file.entry_at as u64,
        })
    }

    /// 부모가 넘겨준 파일들로 파일 표를 새로 꾸민다.
    fn adopt_files(&mut self, handover: &Handover) {
        let opened: Vec<Option<Adopted>> = handover
            .opened
            .iter()
            .map(|passed| self.reopen(passed))
            .collect();
        self.files.clear();
        for (number, close_on_exec, at) in &handover.files {
            let Some(Some((opened, socket))) = opened.get(*at as usize) else {
                continue;
            };
            let number = *number as usize;
            if number >= 4096 {
                continue;
            }
            if number >= self.files.len() {
                self.files.resize(number + 1, None);
            }
            self.files[number] = Some(Descriptor {
                opened: Arc::clone(opened),
                close_on_exec: *close_on_exec,
                socket: socket.clone(),
                poller: None,
            });
        }
    }

    /// `execve`로 시작된 프로그램: 앞선 프로그램이 남긴 파일과 신호 설정을 이어받는다.
    /// `state`는 [`STATE_VARIABLE`]의 값이다.
    pub fn inherit(&mut self, state: &str) -> Result<(), Errno> {
        let mut parts = state.split(':').map(str::parse::<u64>);
        let (Some(Ok(process)), Some(Ok(address)), Some(Ok(length))) =
            (parts.next(), parts.next(), parts.next())
        else {
            return Err(Errno::EINVAL);
        };
        let bytes = self
            .host
            .read_foreign(process as u32, address, length as usize)?;
        let handover = Handover::decode(&bytes).ok_or(Errno::EINVAL)?;
        self.adopt_files(&handover);
        self.parent = handover.parent;
        self.group = handover.group;
        self.session = handover.session;
        self.terminal = handover.terminal;
        self.launched = false;
        if handover.known_as != 0 {
            // 프로그램이 바뀌어도 프로세스의 번호는 그대로다. 첫 스레드의 번호도 같다.
            self.known_as = handover.known_as;
            self.process = handover.known_as;
            self.current_thread = self.process;
            self.threads = std::collections::HashMap::from([(self.process, 0)]);
        }
        self.death = handover.death;
        self.spent = handover.spent;
        self.inherited.clone_from(&handover.children);
        self.user = handover.user;
        self.mask = u64::from(handover.mask);
        self.directory.clone_from(&handover.directory);
        self.root.clone_from(&handover.root);
        self.host.adopt_lock_owner(handover.keeper);
        self.locked = handover.locked.iter().copied().collect();
        self.blocked = handover.blocked;
        self.signals.inherit(&handover.pending);
        // 무시하기로 한 신호는 새 프로그램에서도 무시한다. 처리기를 둔 것은 기본 동작으로 돌아간다.
        for (slot, action) in self.actions.iter_mut().zip(&handover.actions) {
            if action[..8] == 1u64.to_le_bytes() {
                *slot = *action;
            }
        }
        Ok(())
    }

    // ---- fork ----

    /// 이 프로세스를 그대로 본뜬 자식을 만든다. `clone`의 인자를 그대로 받는다.
    pub(crate) fn fork(&mut self, a: [u64; 6], thread: &mut dyn Thread) -> Outcome {
        const SET_TLS: u64 = 0x8_0000;
        const PARENT_SET_TID: u64 = 0x10_0000;
        const CHILD_CLEAR_TID: u64 = 0x20_0000;
        const CHILD_SET_TID: u64 = 0x100_0000;
        let [flags, stack, parent_tid, child_tid, tls, _] = a;
        let mut registers = thread.registers();
        // 자식에서 이 시스템 콜의 결과는 0이다.
        registers.general[0] = 0;
        if stack != 0 {
            registers.general[4] = stack;
        }
        if flags & SET_TLS != 0 {
            registers.fs_base = tls;
        }
        let (mut reader, writer) = self.host.pipe(self.user)?;
        let ready = writer.pass()?;
        let Passed::Pipe {
            writer: handle,
            number: ready_number,
            ..
        } = ready
        else {
            return Err(Errno::EAGAIN);
        };
        let me = self.member();
        // 자식에게 주지 않기로 한 메모리는 뺀다 (`MADV_DONTFORK`).
        let mut layout = self.layout.clone();
        let mut shared = self.memory.sharings();
        for (start, end) in self.not_forked.list() {
            layout.remove(start, end);
            shared.retain(|one| one.end <= start || end <= one.start);
        }
        let (files, opened) = self.pass_files(false);
        let handover = Handover {
            parent: self.process,
            group: me.group,
            session: me.session,
            terminal: me.terminal,
            known_as: 0,
            user: self.user,
            mask: self.mask as u32,
            directory: self.directory.clone(),
            root: self.root.clone(),
            children: Vec::new(),
            death: 0,
            spent: Default::default(),
            keeper: (0, 0),
            locked: Vec::new(),
            files,
            opened,
            actions: self.actions.clone(),
            blocked: self.signals_of(thread.id()).mask,
            // 부모에게 와 있는 신호는 자식의 것이 아니다.
            pending: Vec::new(),
            fork: Some(Fork {
                executable: self.executable.clone(),
                heap: self.heap,
                map_ceiling: self.map_ceiling,
                mappings: layout.mappings().collect(),
                shared,
                from_files: self.from_files.list(),
                wiped: self.wiped.list(),
                sites: self.memory.intercepted(),
                stones: self
                    .stones
                    .iter()
                    .map(|pool| (pool.start, pool.end, pool.next))
                    .collect(),
                registers,
                set_tid: if flags & CHILD_SET_TID != 0 {
                    child_tid
                } else {
                    0
                },
                clear_tid: if flags & CHILD_CLEAR_TID != 0 {
                    child_tid
                } else {
                    0
                },
                ready: handle,
                ready_number,
            }),
        };
        // 자식이 다 읽어 갈 때까지(준비됐다고 알릴 때까지) 이 자료가 살아 있어야 한다.
        let bytes = handover.encode();
        let arguments: Vec<String> = std::iter::once("--linux-fork".to_string())
            .chain(
                [
                    u64::from(self.id),
                    bytes.as_ptr() as u64,
                    bytes.len() as u64,
                    self.layout.low.start,
                    self.layout.low.end,
                    self.layout.high.start,
                    self.layout.high.end,
                ]
                .map(|number| number.to_string()),
            )
            .collect();
        let mut inherit: Vec<Passed> = handover
            .opened
            .iter()
            .map(|file| file.passed.clone())
            .collect();
        inherit.push(ready);
        let spawned = self.host.spawn(&Spawn {
            program: Program::Translator,
            arguments: &arguments,
            environment: None,
            directory: &self.directory,
            standard: [Some(&STANDARD[0]), Some(&STANDARD[1]), Some(&STANDARD[2])],
            inherit: &inherit,
            tied: false,
            terminal: None,
        });
        self.release(&inherit);
        drop(writer);
        let id = spawned?;
        // 자식이 메모리를 다 옮기면 한 바이트를 보낸다. 그 전에 죽으면 파이프가 닫힌다.
        let mut byte = [0u8; 1];
        if reader.read(&mut byte) != Ok(1) {
            let _ = self.children.reap(Some(id), true);
            return Err(Errno::ENOMEM);
        }
        drop(bytes);
        self.watch_child(id);
        if flags & PARENT_SET_TID != 0 {
            self.write_bytes(parent_tid, &id.to_le_bytes())?;
        }
        Ok(u64::from(id))
    }

    /// `fork`로 만들어진 자식에서: 부모(`parent`)가 `address`에 남긴 자료대로 모든 것을 되살린다.
    /// 돌려주는 레지스터에서 프로그램을 이어 가면 된다.
    pub fn revive(
        memory: Box<dyn Memory + Send>,
        mut host: Box<dyn Host + Send>,
        layout: Layout,
        process: u32,
        parent: u32,
        address: u64,
        length: usize,
    ) -> Result<(Self, Registers), Errno> {
        let bytes = host.read_foreign(parent, address, length)?;
        let handover = Handover::decode(&bytes).ok_or(Errno::EINVAL)?;
        let Some(fork) = &handover.fork else {
            return Err(Errno::EINVAL);
        };
        let mut kernel = Self::new(memory, host, layout, handover.directory.clone(), process);
        kernel.root.clone_from(&handover.root);
        kernel.adopt_files(&handover);
        kernel.parent = handover.parent;
        kernel.group = handover.group;
        kernel.session = handover.session;
        kernel.terminal = handover.terminal;
        kernel.launched = false;
        kernel.user = handover.user;
        kernel.mask = u64::from(handover.mask);
        kernel.executable.clone_from(&fork.executable);
        kernel.heap = fork.heap;
        kernel.map_ceiling = fork.map_ceiling;
        kernel.blocked = handover.blocked;
        for (slot, action) in kernel.actions.iter_mut().zip(&handover.actions) {
            *slot = *action;
        }
        kernel
            .memory
            .inherit(parent, &fork.mappings, &fork.sites, &fork.shared)?;
        for (start, end, access) in &fork.mappings {
            kernel.layout.insert(*start, *end, *access);
        }
        kernel.from_files = fork.from_files.iter().copied().collect();
        kernel.wiped = fork.wiped.iter().copied().collect();
        for (start, end) in &fork.wiped {
            if let Some(access) = kernel.layout.access_at(*start) {
                kernel.discard(*start, *end, access)?;
            }
        }
        // 징검돌이 뛰어드는 문은 프로세스마다 주소가 다를 수 있다. 이 프로세스의 것으로 고쳐 적는다.
        for (start, end, next) in &fork.stones {
            let gate = kernel.memory.gate().ok_or(Errno::ENOSYS)?;
            kernel.write_bytes(*start, &gate.to_le_bytes())?;
            kernel.stones.push(Stones {
                start: *start,
                end: *end,
                next: *next,
            });
        }
        if fork.set_tid != 0 {
            kernel.write_bytes(fork.set_tid, &process.to_le_bytes())?;
        }
        kernel.threads.insert(process, fork.clear_tid);
        // 다 옮겼다고 부모에게 알릴 파이프. 신호를 받을 준비까지 마친 뒤에([`Kernel::shared`]) 알린다.
        kernel.ready = Some(kernel.host.adopt(&Passed::Pipe {
            reader: 0,
            writer: fork.ready,
            number: fork.ready_number,
        })?);
        Ok((kernel, fork.registers))
    }

    // ---- execve ----

    /// 0으로 끝나는 주소 배열이 가리키는 글들 (`argv`, `envp`).
    fn read_texts(&self, address: u64) -> Result<Vec<String>, Errno> {
        let mut texts = Vec::new();
        if address == 0 {
            return Ok(texts);
        }
        for index in 0..65536u64 {
            let at = self.read_u64(address + index * 8)?;
            if at == 0 {
                return Ok(texts);
            }
            texts.push(self.read_text_long(at)?);
        }
        Err(Errno::E2BIG)
    }

    /// 경로보다 길 수 있는 글 (인자, 환경 변수)을 읽는다.
    pub(super) fn read_text_long(&self, address: u64) -> Result<String, Errno> {
        let mut bytes = Vec::new();
        let mut at = address;
        while bytes.len() < (1 << 21) {
            let room = (4096 - at % 4096) as usize;
            let chunk = self.read_bytes(at, room)?;
            if let Some(end) = chunk.iter().position(|byte| *byte == 0) {
                bytes.extend_from_slice(&chunk[..end]);
                return Ok(String::from_utf8_lossy(&bytes).into_owned());
            }
            bytes.extend_from_slice(&chunk);
            at += room as u64;
        }
        Err(Errno::E2BIG)
    }

    /// `execve`: 이 프로세스의 프로그램을 다른 것으로 바꾼다. 성공하면 돌아오지 않는다.
    /// 프로그램 이름을 `environment`의 `PATH`에서 찾는다. Linux 프로그램이나 스크립트만 고른다.
    fn search(&mut self, name: &str, environment: &[(String, String)]) -> Option<String> {
        if name.contains('/') {
            return self.resolve(-100i64 as u64, name).ok();
        }
        let path = environment
            .iter()
            .find(|(variable, _)| variable == "PATH")
            .map_or("/usr/local/bin:/usr/bin:/bin", |(_, value)| value.as_str());
        path.split(':')
            .filter(|folder| folder.starts_with('/'))
            .find_map(|folder| {
                let inner = format!("{}/{name}", folder.trim_end_matches('/'));
                let candidate = format!("{}{inner}", self.root);
                let real = self.resolve(super::files::HERE, &inner).ok()?;
                let head = self.host.peek(&real, 4).ok()?;
                (head.starts_with(b"\x7fELF") || head.starts_with(b"#!")).then_some(candidate)
            })
    }

    /// 실행할 파일의 경로. 지나갈 수 없거나 실행할 수 없는 것이면 오류다. 프로그램은 제 이름(`comm`)을 불린
    /// 이름에서 얻으므로 링크를 따라간 이름으로 바꾸지 않는다: 바꿔야 찾을 수 있는 것(`/proc/self/exe`)만 바꾼다.
    fn runnable(&mut self, path: &str) -> Result<String, Errno> {
        use zacosh_kernel::domain::permission;
        let (real, status) = match self.existing(super::files::HERE, path) {
            // 그런 파일이 없고 `.exe`를 붙인 것이 있으면 그 Windows 프로그램이다 (`/c/Windows/notepad`). 바뀐 최상위
            // 안에서는 Windows 프로그램을 실행하지 않는다.
            Err(Errno::ENOENT) if self.root.is_empty() => {
                let real = self.resolve(super::files::HERE, path)?;
                let program = self.host.windows_program(&real).ok_or(Errno::ENOENT)?;
                return self.runnable(&program);
            }
            found => found?,
        };
        if status.kind != crate::domain::port::Kind::Regular || super::procfs::covers(&real) {
            return Err(Errno::EACCES);
        }
        // 권한이 적힌 파일이면 실행 권한이 있어야 한다. 적히지 않은 것은 Windows처럼 실행할 수 있다고 본다.
        let who = zacosh_kernel::domain::account::Identity::of(self.user);
        if permission::world().facts(&real).is_some_and(|facts| {
            facts.exact && !permission::permits(&who, &facts, permission::Wish::Execute)
        }) {
            return Err(Errno::EACCES);
        }
        let named = zacosh_kernel::domain::links::normalize(&format!(
            "{}/{path}",
            if path.starts_with('/') {
                &self.root
            } else {
                &self.directory
            }
        ));
        let straight =
            !path.contains("..") && !super::procfs::covers(&named) && !named.starts_with("/dev/");
        Ok(if straight { named } else { real })
    }

    pub(crate) fn execute(&mut self, path: u64, arguments: u64, environment: u64) -> Outcome {
        let path = self.read_text(path)?;
        let mut program = self.runnable(&path)?;
        let mut arguments = self.read_texts(arguments)?;
        let mut environment: Vec<(String, String)> = self
            .read_texts(environment)?
            .iter()
            .filter_map(|entry| entry.split_once('='))
            .filter(|(name, _)| *name != STATE_VARIABLE)
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        // 누구로 도는가는 프로그램이 환경을 어떻게 꾸미든 그대로 이어진다.
        account::mark(&mut environment, self.user);
        // 무시하기로 한 신호도 이어진다. Linux 프로그램은 인계 자료로 받고, 쉘과 쉘의 도구는 이 변수로 받는다.
        zacosh_kernel::domain::exit_status::mark_ignored(&mut environment, self.ignored_signals());
        zacosh_kernel::domain::permission::mark_mask(&mut environment, self.mask as u32);
        if arguments.is_empty() {
            arguments.push(path.clone());
        }
        // `#!`로 시작하는 파일은 거기 적힌 해석기가 실행한다.
        let mut linux = false;
        for depth in 0.. {
            let real = self.real_path(program.clone());
            let head = self.host.peek(&real, 256)?;
            if head.starts_with(b"\x7fELF") {
                linux = true;
                break;
            }
            if head.starts_with(b"MZ") {
                // Windows 프로그램은 바뀐 최상위를 모른다. 거기 가두지 못하므로 실행하지 않는다.
                if !self.root.is_empty() {
                    return Err(Errno::ENOEXEC);
                }
                break;
            }
            if !head.starts_with(b"#!") || depth == 4 {
                return Err(if depth == 4 {
                    Errno::ELOOP
                } else {
                    Errno::ENOEXEC
                });
            }
            let line = String::from_utf8_lossy(&head[2..]).into_owned();
            let line = line.lines().next().unwrap_or_default().trim();
            let (interpreter, argument) = match line.split_once([' ', '\t']) {
                Some((interpreter, argument)) => (interpreter, argument.trim()),
                None => (line, ""),
            };
            if interpreter.is_empty() {
                return Err(Errno::ENOEXEC);
            }
            // `#!/usr/bin/env 이름`: 이름을 손님의 PATH에서 찾는다. `env`는 Windows 프로그램(쉘의 도구)이라
            // 맡기면 Windows 쪽의 같은 이름을 먼저 잡을 수 있다.
            let mut words = argument.split_whitespace();
            if interpreter.rsplit('/').next() == Some("env")
                && let Some(name) = words.next()
                && !name.starts_with('-')
                && !name.contains('=')
                && let Some(found) = self.search(name, &environment)
            {
                let mut replaced = vec![name.to_string()];
                replaced.extend(words.map(str::to_string));
                replaced.push(self.shown(program.clone()));
                replaced.extend(arguments.drain(..).skip(1));
                arguments = replaced;
                program = found;
                continue;
            }
            let mut replaced = vec![interpreter.to_string()];
            if !argument.is_empty() {
                replaced.push(argument.to_string());
            }
            replaced.push(self.shown(program.clone()));
            replaced.extend(arguments.drain(..).skip(1));
            arguments = replaced;
            program = self.runnable(interpreter)?;
        }
        let me = self.member();
        let (blocked, waiting) = {
            let thread = self.current_thread;
            (self.signals_of(thread).mask, self.waiting_signals(thread))
        };
        // `execve`로 닫히는 파일의 잠금은 풀린다.
        if !self.locked.is_empty() {
            let closing: Vec<_> = self
                .files
                .iter()
                .flatten()
                .filter(|descriptor| descriptor.close_on_exec)
                .map(|descriptor| Arc::clone(&descriptor.opened))
                .collect();
            for opened in closing {
                self.drop_locks(&opened);
            }
        }
        let (files, opened) = self.pass_files(true);
        let mut passed: Vec<Passed> = opened.iter().map(|file| file.passed.clone()).collect();
        let keeper = if linux {
            self.host.pass_lock_owner()
        } else {
            (0, 0)
        };
        if keeper.1 != 0 {
            passed.push(Passed::Keeper { handle: keeper.1 });
        }
        let children = if linux {
            self.children.pass()
        } else {
            Vec::new()
        };
        passed.extend(
            children
                .iter()
                .map(|(_, handle)| Passed::Keeper { handle: *handle }),
        );
        let standard = |number: u32| {
            files
                .iter()
                .find(|(other, _, _)| *other == number)
                .and_then(|(_, _, at)| passed.get(*at as usize))
        };
        // Linux 프로그램에게는 파일 표를 통째로 넘긴다. 이 자료는 이 프로세스가 끝날 때까지 남아 있는다.
        let bytes = Handover {
            parent: self.parent,
            group: me.group,
            session: me.session,
            terminal: me.terminal,
            known_as: self.known_as,
            user: self.user,
            mask: self.mask as u32,
            directory: self.directory.clone(),
            root: self.root.clone(),
            children,
            death: self.death,
            spent: [self.used(), self.spent[1]],
            keeper,
            locked: self.locked.iter().copied().collect(),
            files: files.clone(),
            opened,
            actions: self.actions.clone(),
            blocked,
            pending: waiting.clone(),
            fork: None,
        }
        .encode();
        let spawned = if linux {
            environment.push((
                STATE_VARIABLE.to_string(),
                format!("{}:{}:{}", self.id, bytes.as_ptr() as u64, bytes.len()),
            ));
            let mut line = vec![
                "--linux-exec-as".to_string(),
                arguments[0].clone(),
                program.clone(),
            ];
            line.extend(arguments.iter().skip(1).cloned());
            self.host.spawn(&Spawn {
                program: Program::Translator,
                arguments: &line,
                environment: Some(&environment),
                directory: &self.directory,
                standard: [standard(0), standard(1), standard(2)],
                inherit: &passed,
                tied: true,
                terminal: None,
            })
        } else {
            // 터미널의 앞쪽 작업이고 표준 입출력이 모두 이 프로세스의 것(터미널인지는 띄우는 쪽이 본다)일 때.
            let whole = (0..3).all(|number| matches!(standard(number), Some(Passed::Standard(_))));
            let front = self
                .courier
                .foreground()
                .is_some_and(|front| front.0 == me.group);
            self.host.spawn(&Spawn {
                program: Program::Windows(&program),
                arguments: &arguments[1..],
                environment: Some(&environment),
                directory: &self.directory,
                standard: [standard(0), standard(1), standard(2)],
                inherit: &[],
                tied: true,
                terminal: (whole && front).then_some((me.group, self.known_as)),
            })
        };
        self.release(&passed);
        let id = spawned?;
        // 여기서부터 이 프로세스는 새 프로그램의 대리인이다: 쥐고 있던 것을 놓고, 끝나기를 기다렸다가 같은 상태로 끝난다.
        // 그동안 받는 신호는 새 프로그램에게 넘긴다.
        self.become_proxy(id, linux);
        if !linux {
            // Windows 프로그램은 와 있던 신호를 물려받지 못한다. 대신 넘긴다.
            for (signal, info) in &waiting {
                if blocked & 1 << (signal - 1) == 0 {
                    self.pump.forward(id, *signal, Some(*info));
                }
            }
        }
        self.files.clear();
        if linux {
            self.host.drop_lock_owner();
        }
        for number in 0..3 {
            self.host.let_go(number);
        }
        if self.threads.len() == 1 {
            let mappings: Vec<(u64, u64)> = self
                .layout
                .mappings()
                .map(|(start, end, _)| (start, end))
                .collect();
            for (start, end) in mappings {
                let _ = self.memory.unmap(start, end - start);
            }
        }
        let status = match self.children.reap(Some(id), true) {
            Ok(Some((_, status))) => status,
            _ => 127,
        };
        drop(bytes);
        self.leave(status)
    }

    // ---- 자식 기다리기와 신호 보내기 ----

    /// `kill`: 프로세스에게 신호를 보낸다. 0 이하의 번호는 프로세스 그룹인데, 그룹을 따로 두지 않으므로
    /// 자기 자신과 자식들에게 보낸다.
    pub(crate) fn kill_process(&mut self, target: u64, signal: u64) -> Outcome {
        self.kill_process_with(target as i32, signal, self.own_info())
    }

    pub(crate) fn kill_process_with(&mut self, target: i32, signal: u64, info: Info) -> Outcome {
        if signal > 64 {
            return Err(Errno::EINVAL);
        }
        let signal = signal as u32;
        if target == self.process as i32 {
            self.raise(signal, info, None);
            return Ok(0);
        }
        if target == -1 {
            // 보낼 수 있는 모두에게. 부른 프로세스 자신은 뺀다. 커널처럼, 보낼 수 없는 것만 있었으면 실패가 아니다.
            let (me, mut found) = (self.member(), false);
            for other in self.courier.members() {
                if other.known_as != self.process {
                    found = true;
                    if me.may_signal(&other, signal) {
                        let _ = self.send(other.known_as, signal, &info);
                    }
                }
            }
            return if found { Ok(0) } else { Err(Errno::ESRCH) };
        }
        if target <= 0 {
            let group = if target == 0 {
                self.member().group
            } else {
                target.unsigned_abs()
            };
            let me = self.member();
            return self.kill_group(group, signal, info, Some(&me));
        }
        // 남의 프로세스에게는 보내지 못한다. 같은 세션이면 다시 돌리는 신호는 보낼 수 있다.
        match self.courier.member(target as u32) {
            Some(other) if !self.member().may_signal(&other, signal) => return Err(Errno::EPERM),
            Some(_) => {}
            None => self
                .courier
                .may_reach(&self.member(), target as u32, signal)?,
        }
        self.send(target as u32, signal, &info)
    }

    /// 프로세스 그룹에 신호를 보낸다: 명부에서 그 그룹에 든 모두에게. 프로그램이 보내는 것이면 `sender`가 보낼 수 있는 것에게만
    /// 가고, 커널이 내는 것이면 `None`이다.
    pub(crate) fn kill_group(
        &mut self,
        group: u32,
        signal: u32,
        info: Info,
        sender: Option<&Member>,
    ) -> Outcome {
        const SIGCONT: u32 = 18;
        if signal == SIGCONT {
            let courier = Arc::clone(&self.courier);
            self.resume_children(|child| {
                courier.group_of(child) == Some(group)
                    && sender.is_none_or(|sender| {
                        courier
                            .member(child)
                            .is_none_or(|child| sender.may_signal(&child, signal))
                    })
            });
        }
        let reached = self
            .courier
            .signal_group(group, signal, &info, self.process, sender);
        if self.member().group == group {
            self.raise(signal, info, None);
            return Ok(0);
        }
        reached.map(|()| 0)
    }

    /// 다른 프로세스에게 신호를 보낸다. Linux 프로그램이면 그 프로그램이 받고, Windows 프로그램인 자식이면
    /// 죽이는 신호일 때 끝낸다(그 신호로 죽은 것으로 적어 둔다).
    fn send(&mut self, id: u32, signal: u32, info: &Info) -> Outcome {
        const SIGKILL: u32 = 9;
        const SIGCONT: u32 = 18;
        if signal == SIGCONT {
            self.resume_children(|child| child == id);
        }
        // Linux 프로그램이면 멈춰 있어도 받는다.
        if self.courier.deliver(id, signal, info) {
            return Ok(0);
        }
        // 멈춘 프로세스는 편지를 읽지 못한다. 다시 돌리는 신호와 죽이는 신호는 먼저 깨운다.
        let stopped = matches!(signal, SIGCONT | SIGKILL) && self.courier.stopped(id).is_some();
        if signal == SIGCONT || stopped {
            self.courier.resume(id);
        }
        // Linux 프로그램은 다시 돈다고 스스로 알린다. 그러지 못하는 자식(Windows 프로그램)은 대신 알린다.
        if signal == SIGCONT
            && stopped
            && self.children.has(id)
            && self.courier.member(id).is_none()
        {
            let told = Info {
                code: 6,
                first: id,
                second: self.user,
                third: u64::from(SIGCONT),
            };
            self.raise(super::signals::SIGCHLD, told, None);
        }
        if self.courier.send(id, signal, info) {
            return Ok(0);
        }
        if !self.children.has(id) {
            return if signal == 0 && self.courier.is_shell(id) {
                Ok(0)
            } else {
                Err(Errno::ESRCH)
            };
        }
        // 신호를 받지 못하는 자식(Windows 프로그램)은 밖에서 멈춘다.
        if (19..=22).contains(&signal) {
            self.courier.stop(id, id, signal);
            self.raise(
                super::signals::SIGCHLD,
                Info {
                    code: 5,
                    first: id,
                    second: self.user,
                    third: u64::from(signal),
                },
                None,
            );
            return Ok(0);
        }
        // 0은 있는지만 묻는다. SIGCHLD, SIGCONT, SIGURG, SIGWINCH와 멈추는 신호는 하는 일이 없다.
        if matches!(signal, 0 | 17 | 18 | 23 | 28) {
            return Ok(0);
        }
        self.children
            .kill(id, exit_status::signaled(signal) as i32)?;
        self.killed.insert(id, u64::from(signal));
        Ok(0)
    }
}
