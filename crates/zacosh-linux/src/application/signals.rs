//! 신호: 프로그램이 정해 둔 처리기를 부르고, 타이머와 자식의 죽음과 터미널의 Ctrl+C를 신호로 바꾼다.
//!
//! 신호는 두 곳에서 전한다. 시스템 콜을 마치고 손님 코드로 돌아가기 직전([`Kernel::settle`])과, 손님 코드를
//! 돌던 스레드를 멈춰 세웠을 때([`Kernel::settle_stopped`])다. 전한다는 것은 손님의 스택에 Linux 커널과
//! 같은 꼴의 틀(`rt_sigframe`)을 쓰고 레지스터를 처리기의 첫머리로 돌려놓는 일이다. 처리기가 끝나면
//! `rt_sigreturn`이 그 틀에서 레지스터를 되돌린다.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use zacosh_kernel::domain::{account, exit_status};

use super::kernel::{Kernel, Outcome};
use crate::domain::errno::Errno;
use crate::domain::port::{
    ASKED, CONSOLE, Children, Courier, Outside, Registers, Repair, Rest, SHED, Thread,
};
pub(crate) use crate::domain::signals::Info;
use crate::domain::signals::{Queue, bit};

pub(crate) const SIGHUP: u32 = 1;
pub(crate) const SIGINT: u32 = 2;
pub(crate) const SIGQUIT: u32 = 3;
pub(crate) const SIGKILL: u32 = 9;
pub(crate) const SIGSEGV: u32 = 11;
pub(crate) const SIGPIPE: u32 = 13;
pub(crate) const SIGALRM: u32 = 14;
pub(crate) const SIGCHLD: u32 = 17;
pub(crate) const SIGWINCH: u32 = 28;
const SIGCONT: u32 = 18;
const SIGSTOP: u32 = 19;

/// `sigaction`의 표시들.
const ON_STACK: u64 = 0x0800_0000;
const RESTART: u64 = 0x1000_0000;
const NO_DEFER: u64 = 0x4000_0000;
const RESET_HANDLER: u64 = 0x8000_0000;

/// 처리기 자리의 특별한 값.
const DEFAULT: u64 = 0;
const IGNORE: u64 = 1;

/// 레지스터 열여섯 가운데의 자리.
const RAX: usize = 0;
const RDX: usize = 2;
const RSP: usize = 4;
const RSI: usize = 6;
const RDI: usize = 7;
const R11: usize = 11;

/// `ucontext`의 크기와 그 안의 자리들.
const CONTEXT_SIZE: u64 = 304;
const CONTEXT_REGISTERS: usize = 40;
const CONTEXT_VECTORS: usize = 224;
const CONTEXT_MASK: usize = 296;
const INFO_SIZE: u64 = 128;
/// `ucontext`에 레지스터가 적힌 순서: r8 … r15, rdi, rsi, rbp, rbx, rdx, rax, rcx, rsp.
const CONTEXT_ORDER: [usize; 16] = [8, 9, 10, 11, 12, 13, 14, 15, 7, 6, 5, 3, 2, 0, 1, 4];

/// 막을 수 없는 신호: SIGKILL과 SIGSTOP.
const UNMASKABLE: u64 = 1 << (SIGKILL - 1) | 1 << (SIGSTOP - 1);

/// 기본 동작이 "무시"인 신호.
fn ignored_by_default(signal: u32) -> bool {
    matches!(signal, 17 | 18 | 23 | 28)
}

/// 기본 동작이 "멈춤"인 신호: SIGSTOP, SIGTSTP, SIGTTIN, SIGTTOU.
fn stops_by_default(signal: u32) -> bool {
    (19..=22).contains(&signal)
}

/// `siginfo_t`의 바이트들.
trait Bytes {
    fn bytes(&self, signal: u32) -> [u8; INFO_SIZE as usize];
}

impl Bytes for Info {
    fn bytes(&self, signal: u32) -> [u8; INFO_SIZE as usize] {
        let mut bytes = [0; INFO_SIZE as usize];
        bytes[..4].copy_from_slice(&signal.to_le_bytes());
        bytes[8..12].copy_from_slice(&self.code.to_le_bytes());
        bytes[16..20].copy_from_slice(&self.first.to_le_bytes());
        bytes[20..24].copy_from_slice(&self.second.to_le_bytes());
        bytes[24..32].copy_from_slice(&self.third.to_le_bytes());
        bytes
    }
}

/// 스레드마다의 신호 상태.
#[derive(Debug, Default)]
pub(crate) struct ThreadSignals {
    /// 막아 둔 신호들.
    pub(crate) mask: u64,
    /// 이 스레드에게 온 신호들.
    queue: Queue,
    /// 시스템 콜이 잠깐 바꿔 둔 가림(`sigsuspend`, `ppoll`)의 본래 값.
    restore_mask: Option<u64>,
    /// `sigtimedwait`로 기다리는 신호들.
    waiting: u64,
    /// 처리기가 쓸 따로 잡은 스택: 바닥과 크기. 크기가 0이면 없다.
    stack: (u64, u64),
    /// 방금의 시스템 콜을 다시 하는 중이다. 기다릴 시간은 처음에 정한 것을 쓴다.
    restarting: bool,
    deadline: Option<Instant>,
}

struct Timer {
    id: i32,
    signal: u32,
    value: u64,
    /// 이 스레드에게만 보낸다 (`SIGEV_THREAD_ID`).
    thread: Option<u32>,
    /// 알리지 않는다 (`SIGEV_NONE`).
    silent: bool,
    /// 시각을 재는 시계 (0은 벽시계).
    clock: u64,
    next: Option<Instant>,
    interval: Duration,
    overrun: u32,
}

#[derive(Default)]
pub(crate) struct Signals {
    /// 프로세스에게 온 신호들.
    queue: Queue,
    /// `signalfd`가 보는, 와 있는 신호들.
    arrived: Arc<super::signalfd::Arrived>,
    pub(crate) threads: HashMap<u32, ThreadSignals>,
    timers: Vec<Timer>,
    next_timer: i32,
    /// 그만둔 시스템 콜을 다시 하게 하는 코드 조각의 주소.
    restart: Option<u64>,
}

impl Signals {
    /// `execve` 앞의 프로그램에 와 있던 신호들을 이어받는다.
    pub(crate) fn inherit(&mut self, pending: &[(u32, Info)]) {
        for (signal, info) in pending {
            self.queue.push(*signal, *info);
        }
    }
}

/// 스레드 하나를 깨우는 손잡이. 오래 기다리는 시스템 콜은 이것으로 기다리고, 신호가 오면 이것으로 깨운다.
pub(crate) struct Wake {
    state: Mutex<WakeState>,
    changed: Condvar,
}

#[derive(Default)]
struct WakeState {
    kicked: bool,
    /// 지금 멈춰 있을 수 있는 입출력을 하는 중이다.
    io: bool,
}

/// [`Wake::wait`]가 끝난 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Woke {
    Done,
    Kicked,
    TimedOut,
}

impl Wake {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(WakeState::default()),
            changed: Condvar::new(),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, WakeState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 신호가 왔다고 알린다. 입출력에 멈춰 있으면 `cancel`로 그만두게 한다.
    pub(crate) fn kick(&self, cancel: impl FnOnce()) {
        let mut state = self.state();
        state.kicked = true;
        if state.io {
            cancel();
        }
        self.changed.notify_all();
    }

    /// 기다리는 조건이 바뀌었을 수 있다고 알린다.
    pub(crate) fn notify(&self) {
        let _state = self.state();
        self.changed.notify_all();
    }

    fn clear(&self) {
        self.state().kicked = false;
    }

    pub(crate) fn kicked(&self) -> bool {
        self.state().kicked
    }

    /// `done`이 참이 되거나, 신호가 오거나, `deadline`이 될 때까지 기다린다.
    /// `done`을 바꾸는 쪽은 바꾼 뒤에 [`Wake::notify`]를 불러야 한다.
    pub(crate) fn wait(&self, deadline: Option<Instant>, done: impl Fn() -> bool) -> Woke {
        let mut state = self.state();
        loop {
            if done() {
                return Woke::Done;
            }
            if state.kicked {
                return Woke::Kicked;
            }
            state = match deadline {
                None => self
                    .changed
                    .wait(state)
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
                Some(deadline) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Woke::TimedOut;
                    }
                    self.changed
                        .wait_timeout(state, left)
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .0
                }
            };
        }
    }

    /// 멈춰 있을 수 있는 입출력 `work`를 한다. 그동안 신호가 오면 그 입출력을 그만두게 한다.
    /// 시작하기 전에 이미 신호가 와 있으면 하지 않고 `None`이다.
    pub(crate) fn io<T>(&self, work: impl FnOnce() -> T) -> Option<T> {
        {
            let mut state = self.state();
            if state.kicked {
                return None;
            }
            state.io = true;
        }
        let result = work();
        // 깨우는 쪽이 그만두게 하는 동안에는 이 잠금을 쥐고 있다. 그래서 여기를 지난 뒤의 다른 입출력은 건드리지 못한다.
        self.state().io = false;
        Some(result)
    }
}

/// 신호를 살피는 스레드를 깨우는 손잡이와, 이 프로세스가 대리인일 때 대신 돌고 있는 프로세스.
pub(crate) struct Pump {
    state: Mutex<bool>,
    changed: Condvar,
    /// `execve` 뒤에 새 프로그램을 돌리는 프로세스의 번호. 0이면 대리인이 아니다.
    pub(crate) proxy: AtomicU32,
    /// 대리인이 신호를 넘길 때 쓰는 것들. 대리인이 되면 커널을 영영 잡고 있으므로 미리 꺼내 둔다.
    forwarders: Mutex<Option<Forwarders>>,
    letters: Mutex<Letters>,
}

/// 신호를 넘기는 길, 자식들, 부모가 이 프로세스를 아는 번호, 부모, 새 프로그램에 물려준 무시하는 신호들, 새 프로그램이
/// Linux의 것인가.
type Forwarders = (Arc<dyn Courier>, Arc<dyn Children>, u32, u32, u64, bool);

/// 밖에서 온 편지들. 커널을 쥔 쪽이 하던 일을 마치면 차례로 본다 ([`Kernel::open_letters`]).
#[derive(Default)]
struct Letters {
    left: VecDeque<Outside>,
    /// 이 프로세스가 멈춰 있는 동안: 깨우는 길.
    rest: Option<Arc<dyn Rest>>,
}

/// 멈춘 프로세스가 듣는 신호인가: 다시 돌리는 것과 죽이는 것.
fn wakes(event: &Outside) -> bool {
    matches!(
        event,
        Outside::Signal {
            signal: SIGCONT | SIGKILL,
            ..
        }
    )
}

impl Pump {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(false),
            changed: Condvar::new(),
            proxy: AtomicU32::new(0),
            forwarders: Mutex::new(None),
            letters: Mutex::new(Letters::default()),
        }
    }

    /// 대리인이 받은 신호를 `target`에게 넘긴다. 그 프로세스가 신호를 받지 못하는 것(Windows 프로그램)이고
    /// 죽이는 신호였으면 끝낸다.
    pub(crate) fn forward(&self, target: u32, signal: u32, info: Option<Info>) {
        let forwarders = self
            .forwarders
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let Some((courier, children, known_as, parent, ignored, linux)) = forwarders else {
            return;
        };
        if match &info {
            Some(info) => courier.send(target, signal, info),
            None => courier.signal(target, signal),
        } {
            return;
        }
        if signal == 0 {
            // 멈춰 있는 동안 온 신호를 보라는 알림인데 받을 이가 없다. 대신 꺼내 하나씩 전한다.
            for (signal, info) in courier.take_pending(known_as) {
                self.forward(target, signal, info);
            }
            return;
        }
        // 받을 곳이 없다: 신호를 받지 못하는 프로그램(Windows 프로그램)이거나, 갓 떠서 아직 받을 채비를 못
        // 한 프로그램이다. 물려준 대로 무시하는 신호면 어느 쪽이든 버리는 것이 옳다. Windows 프로그램은
        // 스스로 무시하지 못하니 여기서 대신 무시하고, 갓 뜬 프로그램은 그 순간 무시하고 있다.
        let number = signal & !(exit_status::TO_GROUP | exit_status::JOINED_GROUP);
        if number < 64 && ignored & (1u64 << number) != 0 {
            return;
        }
        if signal & exit_status::TO_GROUP == 0 && signal & (exit_status::JOINED_GROUP | ASKED) != 0
        {
            return;
        }
        // 받지 못하는 프로그램(Windows 프로그램)이다. 그룹에 보낸 신호도 이 프로그램이 받을 것이다.
        let signal = signal & !exit_status::TO_GROUP;
        // 갓 뜬 Linux 프로그램이면 명부에 남겨 둔다. 명부에 오르며 꺼내 가고, 그사이 이미 올랐으면 알림을 받고 꺼낸다.
        if linux && signal != SIGKILL {
            courier.leave(known_as, signal, &info.unwrap_or_default());
            let _ = courier.signal(target, 0);
            return;
        }
        if stops_by_default(signal) {
            // 작업 제어를 하는 쉘이 있을 때만 멈춘다. 없으면 다시 돌릴 이가 없다.
            if signal == SIGSTOP || courier.may_stop(known_as) {
                courier.stop(target, known_as, signal);
                let _ = courier.signal(parent, SIGCHLD);
            }
        } else if signal != 0 && !ignored_by_default(signal) {
            let _ = children.kill(target, exit_status::signaled(signal) as i32);
        }
    }

    fn letters(&self) -> std::sync::MutexGuard<'_, Letters> {
        self.letters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 편지 `event`를 남겨 둔다. 이 프로세스가 멈춰 있고 깨우는 편지면 깨운다. 멈춰 있으면 `true`다.
    fn leave_letter(&self, event: Outside) -> bool {
        let mut letters = self.letters();
        // 깨우는 것이 먼저다: 남겨 둘 자리를 늘리려면 힙이 있어야 하는데, 멈춘 스레드가 쥐고 있을 수 있다.
        if let Some(rest) = &letters.rest
            && wakes(&event)
        {
            rest.wake();
        }
        letters.left.push_back(event);
        letters.rest.is_some()
    }

    /// 멈추기 시작한다. 멈추라는 신호를 꺼낸 뒤에 벌써 온 깨우는 편지가 있으면 자지 않는다.
    fn begin_rest(&self, rest: &Arc<dyn Rest>) {
        let mut letters = self.letters();
        // 멈춘 동안에는 힙을 쓰지 않게 자리를 미리 잡는다.
        letters.left.reserve(64);
        if letters.left.iter().any(wakes) {
            rest.wake();
        }
        letters.rest = Some(Arc::clone(rest));
    }

    fn end_rest(&self) {
        self.letters().rest = None;
    }

    /// 대리인이 된 이 프로세스에 남은 편지들을 `target`에게 넘긴다.
    fn pass_on(&self, target: u32) {
        loop {
            let next = self.letters().left.pop_front();
            match next {
                Some(Outside::Signal { signal, info, .. }) => self.forward(target, signal, info),
                Some(_) => {}
                None => return,
            }
        }
    }

    /// 살필 것이 생겼다.
    pub(crate) fn notify(&self) {
        *self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = true;
        self.changed.notify_one();
    }

    /// [`Pump::notify`]와 같되 자물쇠를 기다리지 않는다. 남이 쥐고 있어 알리지 못했으면 `false`다.
    fn try_notify(&self) -> bool {
        match self.state.try_lock() {
            Ok(mut pending) => *pending = true,
            Err(std::sync::TryLockError::Poisoned(poisoned)) => *poisoned.into_inner() = true,
            Err(std::sync::TryLockError::WouldBlock) => return false,
        }
        self.changed.notify_one();
        true
    }

    fn wait(&self, limit: Option<Duration>) {
        let mut pending = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !*pending {
            pending = match limit {
                None => self
                    .changed
                    .wait(pending)
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
                Some(limit) => {
                    self.changed
                        .wait_timeout(pending, limit)
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .0
                }
            };
        }
        *pending = false;
    }
}

/// 커널을 한 번 잡아 보고 `work`를 한다. 남이 쥐고 있으면 `work`를 돌려준다.
fn try_kernel<W: FnOnce(&mut Kernel)>(kernel: &Mutex<Kernel>, work: W) -> Option<W> {
    match kernel.try_lock() {
        Ok(mut guard) => work(&mut guard),
        Err(std::sync::TryLockError::Poisoned(poisoned)) => work(&mut poisoned.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => return Some(work),
    }
    None
}

/// 커널을 잡으려다 못 잡았을 때 다시 해 보기까지.
const RETRY: Duration = Duration::from_micros(200);

/// 커널을 잡고 `work`를 한다. 이 프로세스가 대리인이 되었으면(커널은 영영 잡혀 있다) 하지 않고 그 프로세스의 번호를 돌려준다.
pub(super) fn with_kernel(
    kernel: &Weak<Mutex<Kernel>>,
    pump: &Pump,
    mut work: impl FnOnce(&mut Kernel),
) -> Option<u32> {
    let kernel = kernel.upgrade()?;
    loop {
        let proxy = pump.proxy.load(Ordering::SeqCst);
        if proxy != 0 {
            return Some(proxy);
        }
        work = try_kernel(&kernel, work)?;
        std::thread::sleep(RETRY);
    }
}

/// 타이머를 울리고, 신호를 받아야 할 스레드를 깨우는 스레드. 프로세스마다 하나다.
pub(crate) fn pump(kernel: Weak<Mutex<Kernel>>, pump: Arc<Pump>) {
    loop {
        let mut limit = None;
        let proxy = with_kernel(&kernel, &pump, |kernel| {
            kernel.open_letters();
            let now = Instant::now();
            kernel.fire_timers(now);
            limit = if kernel.kick_threads() {
                // 아직 받지 못한 스레드가 있다. 곧 다시 본다.
                Some(Duration::from_millis(2))
            } else {
                kernel
                    .signals
                    .timers
                    .iter()
                    .filter_map(|timer| timer.next)
                    .min()
                    .map(|next| next.saturating_duration_since(now))
            };
        });
        if let Some(target) = proxy {
            pump.pass_on(target);
            return;
        }
        if kernel.strong_count() == 0 {
            return;
        }
        pump.wait(limit);
    }
}

/// 프로세스 밖에서 온 일을 받는 함수를 만든다.
///
/// 편지를 받는 스레드는 커널을 오래 기다리지 않는다. 커널을 쥔 쪽이 다른 프로세스에게 편지를 넣고 있고 그 프로세스도 이쪽에 넣고
/// 있으면, 서로 상대가 받기를 기다리게 된다. 바로 잡지 못하면 남겨 두고, [`pump`]의 스레드가 커널을 잡는 대로 본다.
pub(crate) fn inbox(kernel: Weak<Mutex<Kernel>>, pump: Arc<Pump>) -> impl Fn(Outside) {
    /// 바로 잡아 보는 횟수.
    const TRIES: u32 = 4;
    move |event| {
        if !matches!(event, Outside::Signal { .. }) {
            // 터미널의 일. 대리인이면 새 프로그램을 돌리는 프로세스도 직접 받으므로 넘기지 않는다.
            let _ = with_kernel(&kernel, &pump, |kernel| kernel.outside(event));
            return;
        }
        let Some(kernel) = kernel.upgrade() else {
            return;
        };
        if pump.leave_letter(event) {
            return;
        }
        for _ in 0..TRIES {
            if pump.proxy.load(Ordering::SeqCst) != 0 || pump.letters().rest.is_some() {
                break;
            }
            if try_kernel(&kernel, Kernel::open_letters).is_none() {
                return;
            }
            std::thread::sleep(RETRY);
        }
        // 멈추면서 재운 스레드가 자물쇠를 쥐고 있을 수 있으므로 기다리지 않는다. 멈췄으면 깨면서 편지를 본다.
        while !pump.try_notify() {
            if pump.letters().rest.is_some() {
                return;
            }
            std::thread::sleep(RETRY);
        }
        // 대리인이 되면 `pump`의 스레드가 끝난다. 끝난 뒤에 남긴 것은 여기서 넘긴다.
        let target = pump.proxy.load(Ordering::SeqCst);
        if target != 0 {
            pump.pass_on(target);
        }
    }
}

impl Kernel {
    /// 스레드 `thread`가 받을 수 있는, 와 있지만 아직 받지 않은 신호들.
    pub(crate) fn waiting_signals(&mut self, thread: u32) -> Vec<(u32, Info)> {
        let mut waiting = self.signals_of(thread).queue.list().to_vec();
        waiting.extend(self.signals.queue.list());
        waiting
    }

    /// 이 프로세스는 이제 `child`의 대리인이다: 받는 신호를 그 프로세스에게 넘긴다.
    pub(crate) fn become_proxy(&mut self, child: u32, linux: bool) {
        *self
            .pump
            .forwarders
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((
            Arc::clone(&self.courier),
            Arc::clone(&self.children),
            self.known_as,
            self.parent,
            self.ignored_signals(),
            linux,
        ));
        self.pump.proxy.store(child, Ordering::SeqCst);
        self.pump.notify();
    }

    pub(crate) fn signals_of(&mut self, thread: u32) -> &mut ThreadSignals {
        let mask = self.blocked;
        self.signals
            .threads
            .entry(thread)
            .or_insert_with(|| ThreadSignals {
                mask,
                ..ThreadSignals::default()
            })
    }

    /// 새 스레드 `thread`는 만든 스레드의 가림을 물려받는다.
    pub(crate) fn inherit_mask(&mut self, thread: u32, from: u32) {
        let mask = self.signals_of(from).mask;
        self.signals.threads.insert(
            thread,
            ThreadSignals {
                mask,
                ..ThreadSignals::default()
            },
        );
    }

    pub(crate) fn arrived(&self) -> Arc<super::signalfd::Arrived> {
        Arc::clone(&self.signals.arrived)
    }

    /// 와 있는 신호가 달라졌다. `signalfd`를 기다리는 쪽이 본다.
    fn show_pending(&self) {
        self.signals.arrived.show(
            self.signals.queue.mask(),
            self.signals
                .threads
                .iter()
                .map(|(thread, state)| (*thread, state.queue.mask())),
        );
    }

    pub(crate) fn forget_thread(&mut self, thread: u32) {
        self.signals.threads.remove(&thread);
        self.wakes.remove(&thread);
    }

    fn handler_of(&self, signal: u32) -> (u64, u64, u64, u64) {
        let action = &self.actions[signal as usize];
        let word = |at: usize| u64::from_le_bytes(action[at..at + 8].try_into().unwrap_or([0; 8]));
        (word(0), word(8), word(16), word(24))
    }

    /// 끝난 자식을 거두지 않아도 사라지게 했는가.
    pub(super) fn leaves_no_zombies(&self) -> bool {
        const NO_CHILD_WAIT: u64 = 2;
        let (handler, flags, ..) = self.handler_of(SIGCHLD);
        handler == IGNORE || flags & NO_CHILD_WAIT != 0
    }

    /// 신호를 낸다. `thread`가 있으면 그 스레드에게, 없으면 프로세스에게 온 것이다.
    pub(crate) fn raise(&mut self, signal: u32, info: Info, thread: Option<u32>) {
        if signal == 0 || signal > 64 {
            return;
        }
        // 다시 돌리는 신호와 멈추는 신호는 서로 와 있던 상대를 지운다.
        let opposite = match signal {
            SIGCONT => 0b1111 << (SIGSTOP - 1),
            _ if stops_by_default(signal) => bit(SIGCONT),
            _ => 0,
        };
        // 멈추라는 것이 와 있었으면 멈췄다가 다시 돈 것으로 친다. 그렇게 알리지 않으면 `WCONTINUED`로 기다리는 부모가 깨지 않는다.
        if signal == SIGCONT && self.signals.queue.mask() & bit(SIGSTOP) != 0 {
            self.tell_resumed();
        }
        self.signals.queue.discard(opposite);
        for state in self.signals.threads.values_mut() {
            state.queue.discard(opposite);
        }
        let (handler, flags, ..) = self.handler_of(signal);
        if signal == SIGCHLD && matches!(info.code, 5 | 6) {
            self.note_child(info.first, info.code == 6);
        }
        // `SA_NOCLDSTOP`: 자식이 멈추거나 다시 도는 것은 알리지 않는다.
        if signal == SIGCHLD && flags & 1 != 0 && matches!(info.code, 5 | 6) {
            return;
        }
        // SIGSTOP은 잡지도 무시하지도 못한다.
        let handler = if signal == SIGSTOP { DEFAULT } else { handler };
        if handler == IGNORE || (handler == DEFAULT && ignored_by_default(signal)) {
            // 무시하는 신호는 버린다. 막아 두었거나 `sigwait`로 기다리는 스레드가 있을 때만 남겨 둔다.
            let wanted = |state: &ThreadSignals| (state.mask | state.waiting) & bit(signal) != 0;
            let kept = match thread {
                Some(thread) => self.signals.threads.get(&thread).is_some_and(wanted),
                None => {
                    self.signals
                        .threads
                        .values()
                        .any(|state| state.waiting & bit(signal) != 0)
                        || (!self.signals.threads.is_empty()
                            && self.threads.keys().all(|thread| {
                                self.signals
                                    .threads
                                    .get(thread)
                                    .map_or(self.blocked, |state| state.mask)
                                    & bit(signal)
                                    != 0
                            }))
                }
            };
            if !kept {
                return;
            }
        }
        match thread {
            Some(thread) => self.signals_of(thread).queue.push(signal, info),
            None => self.signals.queue.push(signal, info),
        }
        self.signals.arrived.count.fetch_add(1, Ordering::SeqCst);
        self.show_pending();
        self.pump.notify();
    }

    /// 이 스레드가 지금 받을 수 있는 신호 하나를 꺼낸다. `among`에 든 것만 본다.
    pub(crate) fn take(&mut self, thread: u32, among: u64) -> Option<(u32, Info)> {
        // 이 스레드에게 온 것이 프로세스에게 온 것보다 먼저다.
        let taken = self
            .signals_of(thread)
            .queue
            .take(among)
            .or_else(|| self.signals.queue.take(among))?;
        self.show_pending();
        Some(taken)
    }

    /// 신호 `signal`의 기본 동작으로 프로세스가 멈춘다. 누가 `SIGCONT`로 다시 돌리면 돌아온다.
    ///
    /// 터미널이 내는 멈춤(SIGTSTP, SIGTTIN, SIGTTOU)은 작업 제어를 하는 쉘이 있을 때만 듣는다. 없으면 다시
    /// 돌릴 이가 없다 (유닉스에서 고아가 된 프로세스 그룹이 멈추지 않는 것과 같다).
    fn stop(&mut self, signal: u32) {
        if signal != SIGSTOP && !self.courier.may_stop(self.process) {
            return;
        }
        let files = self.open_list();
        let Some(rest) = self.courier.prepare_stop(self.known_as) else {
            return;
        };
        self.pump.begin_rest(&rest);
        self.courier
            .stop_self(&*rest, self.known_as, signal, self.parent, &files);
        self.pump.end_rest();
        self.tell_resumed();
        // 멈춘 동안 온 신호를 지금 받아야, 하던 일을 다시 하기 전에 그 신호가 먼저 듣는다.
        self.receive_left();
        self.open_letters();
    }

    /// 다시 돈다고 부모에게 알린다.
    fn tell_resumed(&self) {
        let info = Info {
            code: 6,
            first: self.process,
            second: self.user,
            third: u64::from(SIGCONT),
        };
        self.courier.send(self.parent, SIGCHLD, &info);
    }

    /// 남아 있는 편지들을 온 차례대로 본다.
    fn open_letters(&mut self) {
        loop {
            let next = self.pump.letters().left.pop_front();
            match next {
                Some(event) => self.outside(event),
                None => return,
            }
        }
    }

    /// 명부에 남겨진 신호들을 받는다: 멈춰 있거나 `execve`로 프로세스가 바뀌는 사이에 온 것이다.
    pub(crate) fn receive_left(&mut self) {
        for (signal, info) in self.courier.take_pending(self.process) {
            self.raise(signal, info.unwrap_or_default(), None);
        }
    }

    /// 신호 `signal`로 프로세스가 죽는다.
    pub(crate) fn die(&mut self, signal: u32) -> ! {
        self.leave(exit_status::signaled(signal) as i32)
    }

    /// 기다릴 시간의 끝. 그만뒀다가 다시 하는 시스템 콜이면 처음에 정한 것을 그대로 쓴다.
    pub(crate) fn deadline(&mut self, limit: Option<Duration>) -> Option<Instant> {
        let thread = self.current_thread;
        let state = self.signals_of(thread);
        if !state.restarting {
            state.deadline = limit.map(|limit| Instant::now() + limit);
        }
        state.deadline
    }

    /// 시스템 콜을 마무리한다: 받을 신호가 있으면 전한다. 돌려주는 값은 `rax`에 들어갈 값이고,
    /// `None`이면 이 시스템 콜을 처음부터 다시 해야 한다.
    pub(crate) fn settle(
        &mut self,
        number: u64,
        outcome: Outcome,
        thread: &mut dyn Thread,
    ) -> Option<u64> {
        let id = thread.id();
        let interrupted = match outcome {
            Err(Errno::ERESTARTSYS) => Some(true),
            Err(Errno::ERESTARTNOHAND) => Some(false),
            _ => None,
        };
        let value = match outcome {
            Ok(value) => value,
            Err(errno) => errno.as_result(),
        };
        if self.signals.queue.mask() == 0
            && interrupted.is_none()
            && self
                .signals
                .threads
                .get(&id)
                .is_none_or(|state| state.queue.mask() == 0 && state.restore_mask.is_none())
        {
            // 흔한 경우: 살필 것이 없다.
            if let Some(state) = self.signals.threads.get_mut(&id) {
                state.restarting = false;
            }
            return Some(value);
        }
        // 신호로 끝난 것이 아니면 잠깐 바꿔 둔 가림부터 되돌린다. 그동안만 풀려 있던 신호는 막힌 채로 남는다.
        if interrupted.is_none() {
            let state = self.signals_of(id);
            if let Some(mask) = state.restore_mask.take() {
                state.mask = mask;
            }
        }
        let mut saved = thread.registers();
        let flags = thread.flags();
        loop {
            let mask = self.signals_of(id).mask;
            let Some((signal, info)) = self.take(id, !mask) else {
                break;
            };
            let (handler, action_flags, ..) = self.handler_of(signal);
            if handler == IGNORE || (handler == DEFAULT && ignored_by_default(signal)) {
                continue;
            }
            if (handler == DEFAULT || signal == SIGSTOP) && stops_by_default(signal) {
                self.stop(signal);
                continue;
            }
            if handler == DEFAULT {
                self.die(signal);
            }
            // 처리기를 부른다. 그만둔 시스템 콜은 처리기가 끝난 뒤에 다시 하거나 `EINTR`로 끝난다.
            let restart = interrupted == Some(true) && action_flags & RESTART != 0;
            let stub = if restart { self.restart_stub() } else { None };
            match stub {
                Some(stub) => {
                    // 처리기에서 돌아오면 그 코드 조각이 같은 시스템 콜을 다시 한다. 시스템 콜이 본래
                    // 망가뜨리는 `r11`에 돌아갈 주소를 실어 둔다.
                    saved.general[RAX] = number;
                    saved.general[R11] = saved.resume;
                    saved.resume = stub;
                }
                None => {
                    saved.general[RAX] = if interrupted.is_some() {
                        Errno::EINTR.as_result()
                    } else {
                        value
                    };
                }
            }
            self.push_frame(thread, signal, info, &saved, flags);
            self.signals_of(id).restarting = false;
            return Some(0);
        }
        // 처리기를 부르지 않았다.
        let state = self.signals_of(id);
        if let Some(mask) = state.restore_mask.take() {
            state.mask = mask;
        }
        if let Some(wake) = self.wakes.get(&id) {
            wake.clear();
        }
        let state = self.signals_of(id);
        if interrupted.is_some() {
            state.restarting = true;
            None
        } else {
            state.restarting = false;
            Some(value)
        }
    }

    /// 손님 코드를 돌다가 멈춰 선 스레드에게 받을 신호가 있으면 전한다.
    pub(crate) fn settle_stopped(&mut self, thread: &mut dyn Thread) {
        let id = thread.id();
        let saved = thread.registers();
        let flags = thread.flags();
        loop {
            let mask = self.signals_of(id).mask;
            let Some((signal, info)) = self.take(id, !mask) else {
                break;
            };
            let (handler, ..) = self.handler_of(signal);
            if handler == IGNORE || (handler == DEFAULT && ignored_by_default(signal)) {
                continue;
            }
            if (handler == DEFAULT || signal == SIGSTOP) && stops_by_default(signal) {
                self.stop(signal);
                continue;
            }
            if handler == DEFAULT {
                self.die(signal);
            }
            self.push_frame(thread, signal, info, &saved, flags);
            return;
        }
        if let Some(wake) = self.wakes.get(&id) {
            wake.clear();
        }
    }

    /// 손님 코드가 저지른 잘못(`SIGSEGV` 등)을 처리기에게 넘긴다. 처리기가 없거나 막혀 있으면 `false`다.
    pub(crate) fn fault(
        &mut self,
        signal: u32,
        address: u64,
        write: bool,
        thread: &mut dyn Thread,
    ) -> u32 {
        const SIGBUS: u32 = 7;
        const SIGSEGV: u32 = 11;
        // 메모리의 잘못이면 `si_code`는 자리가 없는 것(1)과 권한이 없는 것(2)을 가린다. 파일의 끝을 넘은 것은 2다.
        let (signal, code) = match signal {
            SIGSEGV | SIGBUS => match self.memory.repair(address, write) {
                // 하던 명령을 다시 한다.
                Repair::Retry => return 0,
                Repair::Beyond => (SIGBUS, 2),
                Repair::Fault if self.layout.access_at(address).is_some() => (SIGSEGV, 2),
                Repair::Fault => (signal, 1),
            },
            _ => (signal, 1),
        };
        let id = thread.id();
        let (handler, ..) = self.handler_of(signal);
        if handler == DEFAULT || handler == IGNORE || self.signals_of(id).mask & bit(signal) != 0 {
            return signal;
        }
        let info = Info {
            code,
            first: address as u32,
            second: (address >> 32) as u32,
            third: 0,
        };
        let saved = thread.registers();
        let flags = thread.flags();
        self.push_frame(thread, signal, info, &saved, flags);
        0
    }

    /// 그만둔 시스템 콜을 다시 하게 하는 코드 조각: 시스템 콜을 받는 문으로 뛰는 명령 하나.
    fn restart_stub(&mut self) -> Option<u64> {
        if self.signals.restart.is_none() {
            let anchor = self
                .stones
                .first()
                .map_or(self.layout.high.start, |pool| pool.start);
            let (at, cell) = self.stone_space(anchor, anchor + 1, 8)?;
            // jmp [rip + 거리].
            let distance = i32::try_from(cell.wrapping_sub(at + 6) as i64).ok()?;
            let mut code = vec![0xFF, 0x25];
            code.extend(distance.to_le_bytes());
            self.memory.write(at, &code).ok()?;
            self.signals.restart = Some(at);
        }
        self.signals.restart
    }

    /// 손님의 스택에 신호의 틀을 쓰고 레지스터를 처리기의 첫머리로 돌린다. `saved`는 처리기가 끝난 뒤에
    /// 되돌릴 레지스터다. 스택에 쓸 수 없으면 프로세스는 `SIGSEGV`로 죽는다.
    fn push_frame(
        &mut self,
        thread: &mut dyn Thread,
        signal: u32,
        info: Info,
        saved: &Registers,
        flags: u64,
    ) {
        let id = thread.id();
        let (handler, action_flags, restorer, action_mask) = self.handler_of(signal);
        let state = self.signals_of(id);
        let (stack, stack_size) = state.stack;
        let on_stack = stack_size != 0 && (stack..stack + stack_size).contains(&saved.general[RSP]);
        // 처리기가 끝나면 되돌릴 가림. 시스템 콜이 잠깐 바꿔 둔 것이 있으면 그 전의 값이다.
        let old_mask = state.restore_mask.take().unwrap_or(state.mask);
        let mut top = if action_flags & ON_STACK != 0 && stack_size != 0 && !on_stack {
            stack + stack_size
        } else {
            // 스택 꼭대기 아래 128바이트는 함수가 쓰고 있을 수 있다 (레드 존).
            saved.general[RSP].wrapping_sub(128)
        };
        // 벡터 레지스터. Linux 커널처럼 `xsave` 꼴 그대로, 뒤에 표시를 붙여 둔다.
        let mut vectors = thread.vector_state();
        let size = vectors.len();
        if size >= 576 {
            let features: [u8; 8] = vectors[512..520].try_into().unwrap_or([0; 8]);
            vectors[464..468].copy_from_slice(&0x4650_5853u32.to_le_bytes());
            vectors[468..472].copy_from_slice(&(size as u32 + 4).to_le_bytes());
            vectors[472..480].copy_from_slice(&features);
            vectors[480..484].copy_from_slice(&(size as u32).to_le_bytes());
        }
        vectors.extend(0x4650_5845u32.to_le_bytes());
        top = top.wrapping_sub(vectors.len() as u64) & !63;
        let vectors_at = top;
        // 틀: 돌아갈 주소, `ucontext`, `siginfo`. 처리기는 막 불린 함수처럼 스택이 맞춰진 채로 시작한다.
        top = (top.wrapping_sub(8 + CONTEXT_SIZE + INFO_SIZE) & !15).wrapping_sub(8);
        let (context_at, info_at) = (top + 8, top + 8 + CONTEXT_SIZE);
        let mut context = [0u8; CONTEXT_SIZE as usize];
        let mut put = |at: usize, value: u64| {
            context[at..at + 8].copy_from_slice(&value.to_le_bytes());
        };
        // uc_flags: 벡터 상태가 `xsave` 꼴로 들어 있다.
        put(0, 1);
        put(16, stack);
        put(
            24,
            if stack_size == 0 {
                2
            } else {
                u64::from(on_stack)
            },
        );
        put(32, stack_size);
        for (slot, register) in CONTEXT_ORDER.iter().enumerate() {
            put(CONTEXT_REGISTERS + slot * 8, saved.general[*register]);
        }
        put(CONTEXT_REGISTERS + 16 * 8, saved.resume);
        put(CONTEXT_REGISTERS + 17 * 8, flags);
        // cs, gs, fs, ss: 64비트 사용자 코드의 값.
        put(CONTEXT_REGISTERS + 18 * 8, 0x002b_0000_0000_0033);
        put(CONTEXT_VECTORS, vectors_at);
        put(CONTEXT_MASK, old_mask);
        let written = self
            .memory
            .write(vectors_at, &vectors)
            .and_then(|()| self.memory.write(top, &restorer.to_le_bytes()))
            .and_then(|()| self.memory.write(context_at, &context))
            .and_then(|()| self.memory.write(info_at, &info.bytes(signal)));
        if written.is_err() {
            self.die(SIGSEGV);
        }
        let mut entered = *saved;
        entered.general[RAX] = 0;
        entered.general[RDI] = u64::from(signal);
        entered.general[RSI] = info_at;
        entered.general[RDX] = context_at;
        entered.general[RSP] = top;
        entered.resume = handler;
        // 처리기는 방향 플래그가 꺼진 채로 시작한다.
        thread.restore(&entered, flags & !0x400);
        let state = self.signals_of(id);
        state.mask |= action_mask & !UNMASKABLE;
        if action_flags & NO_DEFER == 0 {
            state.mask |= bit(signal);
        }
        if action_flags & RESET_HANDLER != 0 {
            self.actions[signal as usize] = [0; 32];
        }
    }

    /// `rt_sigreturn`: 처리기가 끝났다. 틀에 적어 둔 대로 되돌린다.
    pub(crate) fn signal_return(&mut self, thread: &mut dyn Thread) -> Outcome {
        let id = thread.id();
        let mut registers = thread.registers();
        // 처리기가 `ret`으로 돌아갈 주소를 꺼냈으므로 스택 꼭대기가 `ucontext`다.
        let context_at = registers.general[RSP];
        let context = match self.read_bytes(context_at, CONTEXT_SIZE as usize) {
            Ok(context) => context,
            Err(_) => self.die(SIGSEGV),
        };
        let word = |at: usize| u64::from_le_bytes(context[at..at + 8].try_into().unwrap_or([0; 8]));
        for (slot, register) in CONTEXT_ORDER.iter().enumerate() {
            registers.general[*register] = word(CONTEXT_REGISTERS + slot * 8);
        }
        registers.resume = word(CONTEXT_REGISTERS + 16 * 8);
        let flags = word(CONTEXT_REGISTERS + 17 * 8);
        let vectors_at = word(CONTEXT_VECTORS);
        if vectors_at != 0
            && let Ok(head) = self.read_bytes(vectors_at, 512)
        {
            // 커널이 붙여 둔 표시가 있으면 그 크기만큼, 없으면 옛 꼴(512바이트)과 빈 머리로 본다.
            let marked = head[464..468] == 0x4650_5853u32.to_le_bytes();
            let size = if marked {
                u32::from_le_bytes(head[480..484].try_into().unwrap_or([0; 4])) as usize
            } else {
                512
            };
            if let Ok(mut state) = self.read_bytes(vectors_at, size.clamp(512, 1 << 16)) {
                if state.len() < 576 {
                    state.resize(576, 0);
                    // 머리: x87과 SSE의 상태가 들어 있다.
                    state[512] = 3;
                }
                state[464..512].fill(0);
                thread.set_vector_state(&state);
            }
        }
        thread.restore(&registers, flags);
        self.signals_of(id).mask = word(CONTEXT_MASK) & !UNMASKABLE;
        Ok(registers.general[RAX])
    }

    // ---- 시스템 콜 ----

    /// `rt_sigaction`.
    pub(crate) fn signal_action(&mut self, signal: u64, new: u64, old: u64) -> Outcome {
        let slot = signal as usize;
        // SIGKILL(9)과 SIGSTOP(19)은 바꿀 수 없다.
        if slot == 0 || slot >= self.actions.len() || (new != 0 && matches!(slot, 9 | 19)) {
            return Err(Errno::EINVAL);
        }
        let before = self.actions[slot];
        if new != 0 {
            let mut action = [0; 32];
            self.memory.read(new, &mut action)?;
            self.actions[slot] = action;
            // 무시하기로 하면 와 있던 것도 버린다.
            let (handler, ..) = self.handler_of(signal as u32);
            if handler == IGNORE || (handler == DEFAULT && ignored_by_default(signal as u32)) {
                let gone = bit(signal as u32);
                self.signals.queue.discard(gone);
                for state in self.signals.threads.values_mut() {
                    state.queue.discard(gone);
                }
                self.show_pending();
            }
        }
        if old != 0 {
            self.write_bytes(old, &before)?;
        }
        Ok(0)
    }

    /// `rt_sigprocmask`: 이 스레드가 막아 둘 신호들.
    pub(crate) fn signal_mask(&mut self, how: u64, new: u64, old: u64) -> Outcome {
        let thread = self.current_thread;
        let before = self.signals_of(thread).mask;
        if new != 0 {
            let set = self.read_u64(new)?;
            let mask = match how {
                0 => before | set,
                1 => before & !set,
                2 => set,
                _ => return Err(Errno::EINVAL),
            };
            self.signals_of(thread).mask = mask & !UNMASKABLE;
        }
        if old != 0 {
            self.write_bytes(old, &before.to_le_bytes())?;
        }
        Ok(0)
    }

    /// 부른 스레드가 지금 받을 수 있는 신호가 와 있는가.
    pub(crate) fn has_signal(&mut self) -> bool {
        let process = self.signals.queue.mask();
        let state = self.signals_of(self.current_thread);
        (state.queue.mask() | process) & !state.mask != 0
    }

    /// 시스템 콜이 도는 동안만 가림을 바꾼다 (`ppoll`, `pselect6`, `epoll_pwait`, `sigsuspend`). `size`는 가림의 크기다.
    pub(crate) fn swap_mask(&mut self, address: u64, size: u64) -> Result<(), Errno> {
        if address == 0 {
            return Ok(());
        }
        if size != 8 {
            return Err(Errno::EINVAL);
        }
        let mask = self.read_u64(address)? & !UNMASKABLE;
        let thread = self.current_thread;
        let state = self.signals_of(thread);
        // 다시 하는 중이면 본래 값은 이미 적혀 있다.
        if state.restore_mask.is_none() {
            state.restore_mask = Some(state.mask);
        }
        state.mask = mask;
        // 막혀 있던 사이에 온 신호는 다시 알려 주는 이가 없다. 여기서 깨워 두어야 기다림이 바로 끝난다.
        if self.has_signal() {
            self.current.kick(|| {});
        }
        Ok(())
    }

    /// `pause`와 `rt_sigsuspend`: 처리기가 불릴 때까지 기다린다.
    pub(crate) fn suspend(&mut self, mask: u64, size: u64) -> Outcome {
        self.swap_mask(mask, size)?;
        let wake = Arc::clone(&self.current);
        self.block(Box::new(move || {
            wake.wait(None, || false);
            Box::new(|_| Err(Errno::ERESTARTNOHAND))
        }))
    }

    /// `rt_sigtimedwait`: `set`에 든 신호 하나가 올 때까지 기다려 꺼낸다.
    pub(crate) fn signal_wait(&mut self, set: u64, info: u64, limit: u64) -> Outcome {
        let set = self.read_u64(set)? & !UNMASKABLE;
        let thread = self.current_thread;
        if let Some((signal, found)) = self.take(thread, set) {
            self.signals_of(thread).waiting = 0;
            if info != 0 {
                self.write_bytes(info, &found.bytes(signal))?;
            }
            return Ok(u64::from(signal));
        }
        let limit = if limit == 0 {
            None
        } else {
            Some(self.read_duration(limit)?)
        };
        if limit == Some(Duration::ZERO) {
            return Err(Errno::EAGAIN);
        }
        let deadline = self.deadline(limit);
        self.signals_of(thread).waiting = set;
        let wake = Arc::clone(&self.current);
        self.block(Box::new(move || {
            let woke = wake.wait(deadline, || false);
            Box::new(move |kernel: &mut Kernel| {
                kernel.signals_of(thread).waiting = 0;
                Err(if woke == Woke::TimedOut {
                    Errno::EAGAIN
                } else {
                    Errno::ERESTARTNOHAND
                })
            })
        }))
    }

    /// `rt_sigpending`.
    pub(crate) fn signal_pending(&mut self, address: u64) -> Outcome {
        let thread = self.current_thread;
        let process = self.signals.queue.mask();
        let state = self.signals_of(thread);
        let pending = (state.queue.mask() | process) & state.mask;
        self.write_bytes(address, &pending.to_le_bytes())?;
        Ok(0)
    }

    /// `sigaltstack`: 처리기가 쓸 스택을 따로 정한다.
    pub(crate) fn alternate_stack(&mut self, new: u64, old: u64, stack_pointer: u64) -> Outcome {
        const DISABLE: u32 = 2;
        let thread = self.current_thread;
        let (base, size) = self.signals_of(thread).stack;
        let on_stack = size != 0 && (base..base + size).contains(&stack_pointer);
        if old != 0 {
            let mut bytes = [0; 24];
            bytes[..8].copy_from_slice(&base.to_le_bytes());
            let flags = if size == 0 {
                DISABLE
            } else {
                u32::from(on_stack)
            };
            bytes[8..12].copy_from_slice(&flags.to_le_bytes());
            bytes[16..].copy_from_slice(&size.to_le_bytes());
            self.write_bytes(old, &bytes)?;
        }
        if new != 0 {
            if on_stack {
                return Err(Errno::EPERM);
            }
            let base = self.read_u64(new)?;
            let flags = self.read_u32(new + 8)?;
            let size = self.read_u64(new + 16)?;
            self.signals_of(thread).stack = if flags & DISABLE != 0 {
                (0, 0)
            } else if size < 2048 {
                return Err(Errno::ENOMEM);
            } else {
                (base, size)
            };
        }
        Ok(0)
    }

    /// 이 프로세스의 스레드 하나에게 신호를 보낸다 (`tkill`, `tgkill`).
    /// 다른 프로세스의 첫 스레드면 그 프로세스에게 보낸다. `group`은 스레드가 든 프로세스다.
    pub(crate) fn kill_thread(&mut self, group: Option<u64>, thread: u64, signal: u64) -> Outcome {
        let info = Info {
            code: -6,
            ..self.own_info()
        };
        self.kill_thread_with(group, thread, signal, info)
    }

    /// 이 프로세스가 보내는 신호에 딸리는 정보.
    pub(crate) fn own_info(&self) -> Info {
        Info::sent_by(self.process, self.user)
    }

    /// `rt_sigqueueinfo`, `rt_tgsigqueueinfo`: 값을 딸려 보낸다. `thread`가 있으면 그 스레드에게 보낸다.
    pub(crate) fn queue_signal(
        &mut self,
        target: u64,
        thread: Option<u64>,
        signal: u64,
        address: u64,
    ) -> Outcome {
        let mut word = [0; 4];
        self.memory.read(address + 8, &mut word)?;
        let code = i32::from_le_bytes(word);
        let info = Info {
            code,
            first: self.read_u32(address + 16)?,
            second: self.read_u32(address + 20)?,
            third: self.read_u64(address + 24)?,
        };
        // 커널이나 `kill`이 낸 것인 척은 자기에게만 할 수 있다.
        if (code >= 0 || code == -6) && target as i32 != self.process as i32 {
            return Err(Errno::EPERM);
        }
        match thread {
            Some(thread) => self.kill_thread_with(Some(target), thread, signal, info),
            None if target as i32 <= 0 => Err(Errno::ESRCH),
            None => self.kill_process_with(target as i32, signal, info),
        }
    }

    fn kill_thread_with(
        &mut self,
        group: Option<u64>,
        thread: u64,
        signal: u64,
        info: Info,
    ) -> Outcome {
        if signal > 64 {
            return Err(Errno::EINVAL);
        }
        if thread as i32 <= 0 || group.is_some_and(|group| group as i32 <= 0) {
            return Err(Errno::EINVAL);
        }
        let thread = thread as u32;
        if !self.threads.contains_key(&thread) {
            let first = group.is_none_or(|group| group as u32 == thread)
                && self.courier.member(thread).is_some();
            return if first {
                self.kill_process_with(thread as i32, signal, info)
            } else {
                Err(Errno::ESRCH)
            };
        }
        if group.is_some_and(|group| group as u32 != self.process) {
            return Err(Errno::ESRCH);
        }
        self.raise(signal as u32, info, Some(thread));
        Ok(0)
    }

    // ---- 타이머 ----

    fn timer(&mut self, id: i32) -> Option<&mut Timer> {
        self.signals.timers.iter_mut().find(|timer| timer.id == id)
    }

    /// 타이머를 건다. 남아 있던 시간과 되풀이 간격을 돌려준다.
    fn arm(
        &mut self,
        id: i32,
        after: Duration,
        interval: Duration,
    ) -> Option<(Duration, Duration)> {
        let now = Instant::now();
        let timer = self.timer(id)?;
        let before = (
            timer
                .next
                .map_or(Duration::ZERO, |next| next.saturating_duration_since(now)),
            timer.interval,
        );
        timer.next = (!after.is_zero()).then(|| now + after);
        timer.interval = interval;
        timer.overrun = 0;
        self.pump.notify();
        Some(before)
    }

    /// `setitimer`가 쓰는 타이머. 없으면 만든다.
    fn interval_timer(&mut self, which: u64) -> Result<i32, Errno> {
        let (id, signal) = match which {
            0 => (-1, SIGALRM),
            1 => (-2, 26),
            2 => (-3, 27),
            _ => return Err(Errno::EINVAL),
        };
        if self.timer(id).is_none() {
            self.signals.timers.push(Timer {
                id,
                signal,
                value: 0,
                thread: None,
                silent: false,
                clock: 1,
                next: None,
                interval: Duration::ZERO,
                overrun: 0,
            });
        }
        Ok(id)
    }

    /// `alarm`: 몇 초 뒤에 `SIGALRM`을 받는다. 앞서 걸어 둔 것의 남은 초를 돌려준다.
    pub(crate) fn alarm(&mut self, seconds: u64) -> Outcome {
        let id = self.interval_timer(0)?;
        let (left, _) = self
            .arm(id, Duration::from_secs(seconds), Duration::ZERO)
            .unwrap_or_default();
        Ok(left.as_secs() + u64::from(left.subsec_nanos() > 0))
    }

    fn write_interval(
        &mut self,
        address: u64,
        (left, interval): (Duration, Duration),
        micro: bool,
    ) -> Result<(), Errno> {
        let mut bytes = Vec::with_capacity(32);
        for time in [interval, left] {
            bytes.extend(time.as_secs().to_le_bytes());
            let fraction = if micro {
                u64::from(time.subsec_micros())
            } else {
                u64::from(time.subsec_nanos())
            };
            bytes.extend(fraction.to_le_bytes());
        }
        self.write_bytes(address, &bytes)
    }

    /// (되풀이 간격, 첫 시간)을 읽는다. `micro`면 `timeval` 꼴이다.
    fn read_interval(&self, address: u64, micro: bool) -> Result<(Duration, Duration), Errno> {
        let mut times = [Duration::ZERO; 2];
        for (index, time) in times.iter_mut().enumerate() {
            let at = address + index as u64 * 16;
            let seconds = self.read_u64(at)? as i64;
            let fraction = self.read_u64(at + 8)? as i64;
            let unit = if micro { 1_000 } else { 1 };
            if seconds < 0 || !(0..1_000_000_000 / unit).contains(&fraction) {
                return Err(Errno::EINVAL);
            }
            *time = Duration::new(seconds as u64, (fraction * unit) as u32);
        }
        Ok((times[0], times[1]))
    }

    /// `setitimer`.
    pub(crate) fn set_interval_timer(&mut self, which: u64, new: u64, old: u64) -> Outcome {
        let id = self.interval_timer(which)?;
        let (interval, after) = if new == 0 {
            (Duration::ZERO, Duration::ZERO)
        } else {
            self.read_interval(new, true)?
        };
        let before = self.arm(id, after, interval).unwrap_or_default();
        if old != 0 {
            self.write_interval(old, before, true)?;
        }
        Ok(0)
    }

    /// `getitimer`.
    pub(crate) fn get_interval_timer(&mut self, which: u64, address: u64) -> Outcome {
        let id = self.interval_timer(which)?;
        let left = self.left(id).ok_or(Errno::EINVAL)?;
        self.write_interval(address, left, true)?;
        Ok(0)
    }

    fn left(&mut self, id: i32) -> Option<(Duration, Duration)> {
        let now = Instant::now();
        let timer = self.timer(id)?;
        Some((
            timer
                .next
                .map_or(Duration::ZERO, |next| next.saturating_duration_since(now)),
            timer.interval,
        ))
    }

    /// `timer_create`.
    pub(crate) fn timer_create(&mut self, clock: u64, event: u64, out: u64) -> Outcome {
        const NONE: u32 = 1;
        const THREAD_ID: u32 = 4;
        let id = self.signals.next_timer;
        let mut timer = Timer {
            id,
            signal: SIGALRM,
            value: id as u64,
            thread: None,
            silent: false,
            clock,
            next: None,
            interval: Duration::ZERO,
            overrun: 0,
        };
        if event != 0 {
            timer.value = self.read_u64(event)?;
            timer.signal = self.read_u32(event + 8)?;
            let notify = self.read_u32(event + 12)?;
            timer.silent = notify == NONE;
            if notify == THREAD_ID {
                timer.thread = Some(self.read_u32(event + 16)?);
            }
            if !timer.silent && !(1..=64).contains(&timer.signal) {
                return Err(Errno::EINVAL);
            }
        }
        self.write_bytes(out, &id.to_le_bytes())?;
        self.signals.next_timer += 1;
        self.signals.timers.push(timer);
        Ok(0)
    }

    /// `timer_settime`.
    pub(crate) fn timer_set(&mut self, id: u64, flags: u64, new: u64, old: u64) -> Outcome {
        let id = id as i32;
        let (interval, mut after) = self.read_interval(new, false)?;
        let clock = self.timer(id).ok_or(Errno::EINVAL)?.clock;
        // `TIMER_ABSTIME`: 그 시계로 잰 시각이다.
        if flags & 1 != 0 && !after.is_zero() {
            let (seconds, nanos) = if clock == 0 {
                self.host.real_time()
            } else {
                self.host.monotonic()
            };
            let now = Duration::new(seconds.max(0) as u64, nanos);
            after = after.saturating_sub(now).max(Duration::from_nanos(1));
        }
        let before = self.arm(id, after, interval).ok_or(Errno::EINVAL)?;
        if old != 0 {
            self.write_interval(old, before, false)?;
        }
        Ok(0)
    }

    /// `timer_gettime`.
    pub(crate) fn timer_get(&mut self, id: u64, address: u64) -> Outcome {
        let left = self.left(id as i32).ok_or(Errno::EINVAL)?;
        self.write_interval(address, left, false)?;
        Ok(0)
    }

    /// `timer_getoverrun`.
    pub(crate) fn timer_overrun(&mut self, id: u64) -> Outcome {
        self.timer(id as i32)
            .map(|timer| u64::from(timer.overrun))
            .ok_or(Errno::EINVAL)
    }

    /// `timer_delete`.
    pub(crate) fn timer_delete(&mut self, id: u64) -> Outcome {
        let id = id as i32;
        let before = self.signals.timers.len();
        self.signals.timers.retain(|timer| timer.id != id || id < 0);
        if self.signals.timers.len() == before {
            return Err(Errno::EINVAL);
        }
        Ok(0)
    }

    /// 시간이 된 타이머들의 신호를 낸다.
    fn fire_timers(&mut self, now: Instant) {
        let mut due = Vec::new();
        for timer in &mut self.signals.timers {
            let Some(next) = timer.next.filter(|next| *next <= now) else {
                continue;
            };
            timer.overrun = 0;
            timer.next = if timer.interval.is_zero() {
                None
            } else {
                // 놓친 차례는 세기만 한다.
                let mut next = next + timer.interval;
                while next <= now {
                    next += timer.interval;
                    timer.overrun = timer.overrun.saturating_add(1);
                }
                Some(next)
            };
            if !timer.silent {
                let info = Info {
                    code: if timer.id < 0 { 0x80 } else { -2 },
                    first: timer.id.max(0) as u32,
                    second: timer.overrun,
                    third: timer.value,
                };
                due.push((timer.signal, info, timer.thread));
            }
        }
        for (signal, info, thread) in due {
            self.raise(signal, info, thread);
        }
    }

    /// 받을 신호가 있는 스레드들을 깨운다. 그런 스레드가 있었으면 `true`다.
    fn kick_threads(&mut self) -> bool {
        let mut process = self.signals.queue.mask();
        // 프로세스에게 온 신호는 첫 스레드가 먼저 받는다.
        let mut threads: Vec<u32> = self.threads.keys().copied().collect();
        threads.sort_by_key(|thread| *thread != self.process);
        let mut any = false;
        for thread in threads {
            let state = self.signals_of(thread);
            let ready = (state.queue.mask() | process) & !state.mask;
            let waited = (state.queue.mask() | process) & state.waiting;
            if ready | waited == 0 {
                continue;
            }
            // 기본 동작이 "죽는다"인 신호는 그 스레드가 무엇을 하고 있든 바로 프로세스를 끝낸다.
            let mut left = ready;
            while left != 0 {
                let signal = left.trailing_zeros() + 1;
                left &= left - 1;
                let (handler, ..) = self.handler_of(signal);
                // 기본 동작이 "멈춘다"인 신호는 여기서 듣지 않는다. 스레드를 깨워 하던 일(터미널 읽기 등)을
                // 그만두게 한 뒤에 그 스레드가 멈춘다. 읽기를 걸어 둔 채로 멈추면 그 읽기가 다음에 친 글쇠를
                // 가져가 버린다.
                if (handler == DEFAULT || signal == SIGSTOP) && stops_by_default(signal) {
                    continue;
                }
                if handler == DEFAULT && !ignored_by_default(signal) {
                    self.die(signal);
                }
            }
            process &= !(ready | waited);
            any = true;
            let kicker = self.kicker.clone();
            if let Some(wake) = self.wakes.get(&thread) {
                wake.kick(|| {
                    if let Some(kicker) = &kicker {
                        kicker.cancel_io(thread);
                    }
                });
            }
            if let Some(kicker) = &kicker {
                kicker.interrupt(thread);
            }
        }
        any
    }

    /// 프로세스 밖에서 온 일.
    fn outside(&mut self, event: Outside) {
        match event {
            Outside::Signal {
                signal,
                sender,
                info,
            } => {
                // 터미널이 낸 신호를 이 쉘의 작업(프로세스 그룹 `sender`)에 전해 달라는 부탁이다.
                // 자식이 프로세스 그룹을 옮겼다는 알림은 명부가 대신한다.
                if signal & exit_status::TO_GROUP == 0 && signal & exit_status::JOINED_GROUP != 0 {
                    return;
                }
                if signal & exit_status::TO_GROUP == 0 && signal & ASKED != 0 {
                    let question = signal & !ASKED;
                    if question & SHED != 0 {
                        let question = question & !SHED;
                        if let Some(identity) = self.courier.shed_question(sender, question) {
                            self.memory.shed(identity);
                            self.courier.answer(sender, question, &[]);
                        }
                    } else {
                        self.tell_files(sender, question);
                    }
                    return;
                }
                if signal & exit_status::TO_GROUP != 0 {
                    let _ = self.kill_group(
                        sender,
                        signal & !exit_status::TO_GROUP,
                        Info::from_kernel(),
                        None,
                    );
                    return;
                }
                if signal == 0 {
                    // 명부에 남겨진 신호가 있으면 받으라는 알림. 이미 꺼냈으면 아무 일도 없다.
                    self.receive_left();
                    self.adopt_orphans();
                    return;
                }
                if signal == SIGKILL {
                    self.die(SIGKILL);
                }
                let info = info.unwrap_or_else(|| match self.courier.member(sender) {
                    // 보낸 이의 번호는 `execve`를 지나도 바뀌지 않는, 프로그램이 아는 번호다.
                    Some(member) => Info::sent_by(member.known_as, member.user),
                    None => Info::sent_by(sender, account::USER),
                });
                self.raise(signal, info, None);
            }
            // Windows는 콘솔에 붙은 프로세스 모두에게 알린다. 콘솔이 제어 터미널이 아니면 이 프로세스의 일이 아니다.
            Outside::Interrupt | Outside::Quit | Outside::Resize
                if self.member().terminal != CONSOLE => {}
            Outside::Interrupt => self.raise(SIGINT, Info::from_kernel(), None),
            Outside::Quit => self.raise(SIGQUIT, Info::from_kernel(), None),
            Outside::HangUp => self.raise(SIGHUP, Info::from_kernel(), None),
            Outside::Resize => self.raise(SIGWINCH, Info::from_kernel(), None),
        }
    }
}
