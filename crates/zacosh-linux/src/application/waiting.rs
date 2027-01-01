//! 자식 기다리기(`wait4`, `waitid`), 고아가 된 자손 맡기, 쓴 CPU 시간.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use super::kernel::{Kernel, Outcome};
use super::signals::{Info, SIGCHLD, with_kernel};
use crate::domain::errno::Errno;
use crate::domain::port::{Children, Courier};
use zacosh_kernel::domain::exit_status;

const NO_HANG: u64 = 1;
/// `WUNTRACED`, `WSTOPPED`: 멈춘 자식도 알린다.
const STOPPED: u64 = 2;
/// `WEXITED`: 끝난 자식을 알린다. `wait4`는 언제나 알린다.
const EXITED: u64 = 4;
const CONTINUED: u64 = 8;
/// `WNOWAIT`: 알리기만 하고 거두지 않는다.
const KEEP: u64 = 0x100_0000;
/// `__WNOTHREAD`, `__WALL`, `__WCLONE`: 스레드와 자식을 가리지 않으므로 하는 일이 없다.
const FAMILY: u64 = 0xE000_0000;

/// 어느 자식을 기다리는가.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Who {
    Any,
    One(u32),
    Group(u32),
}

/// 자식에게 일어난 일.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    /// 번호와 종료 코드.
    Ended(u32, i32),
    /// 번호와 멈춘 신호.
    Stopped(u32, u32),
    Continued(u32),
}

/// 한 번 살필 때 쓰는 것들.
struct Watch {
    children: Arc<dyn Children>,
    courier: Arc<dyn Courier>,
    who: Who,
    options: u64,
    /// 멈췄다고 이미 알린 자식들.
    told: Vec<u32>,
    /// 다시 돈다고 아직 알리지 않은 자식들. 기다리는 동안에도 늘어난다.
    resumed: Arc<Mutex<Vec<u32>>>,
    /// 끝난 자식이 저절로 사라지면, 그러기 전에 끝나 있던 자식들. 그들만 알린다.
    zombies: Option<Vec<u32>>,
}

fn locked(children: &Mutex<Vec<u32>>) -> MutexGuard<'_, Vec<u32>> {
    children
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Watch {
    fn candidates(&self) -> Vec<u32> {
        match self.who {
            Who::Any => self.children.all(),
            Who::One(id) => {
                if self.children.has(id) {
                    vec![id]
                } else {
                    Vec::new()
                }
            }
            Who::Group(group) => {
                let mut all = self.children.all();
                all.retain(|id| self.courier.group_of(*id) == Some(group));
                all
            }
        }
    }

    /// 알릴 것이 있는가. `stops`면 멈춘 자식도 본다 (자식마다 파일을 하나씩 열어 보므로 비싸다).
    fn look(&self, stops: bool) -> Result<Option<Event>, Errno> {
        let among = self.candidates();
        if among.is_empty() {
            return Err(Errno::ECHILD);
        }
        if self.options & EXITED != 0
            && let Some((id, code)) = match &self.zombies {
                None => self.children.ended(&among),
                Some(zombies) => {
                    let mut among = among.clone();
                    among.retain(|id| zombies.contains(id));
                    self.children.ended(&among)
                }
            }
        {
            return Ok(Some(Event::Ended(id, code)));
        }
        if self.options & CONTINUED != 0
            && let Some(id) = locked(&self.resumed).iter().find(|id| among.contains(id))
        {
            return Ok(Some(Event::Continued(*id)));
        }
        if !stops || self.options & (STOPPED | CONTINUED) == 0 {
            return Ok(None);
        }
        for id in among {
            let stopped = self.courier.stopped_child(id);
            match (self.told.contains(&id), stopped) {
                (false, Some(signal)) if self.options & STOPPED != 0 => {
                    return Ok(Some(Event::Stopped(id, signal)));
                }
                // Linux 프로그램은 다시 돈다고 스스로 알린다 ([`Kernel::note_child`]).
                (true, None)
                    if self.options & CONTINUED != 0 && self.courier.member(id).is_none() =>
                {
                    return Ok(Some(Event::Continued(id)));
                }
                _ => {}
            }
        }
        Ok(None)
    }
}

type Report = Box<dyn FnOnce(&mut Kernel, Option<(Event, (u64, u64))>) -> Outcome + Send>;

impl Kernel {
    /// `wait4`: 끝난 자식을 거둔다.
    pub(crate) fn wait_child(&mut self, id: u64, status: u64, options: u64, usage: u64) -> Outcome {
        let options = options & 0xFFFF_FFFF;
        if options & !(NO_HANG | STOPPED | CONTINUED | FAMILY) != 0 {
            return Err(Errno::EINVAL);
        }
        let who = match id as i32 {
            -1 => Who::Any,
            0 => Who::Group(self.member().group),
            i32::MIN => return Err(Errno::ESRCH),
            group if group < 0 => Who::Group(group.unsigned_abs()),
            id => Who::One(id as u32),
        };
        self.await_children(
            who,
            options | EXITED,
            Box::new(move |kernel, found| {
                let Some((event, spent)) = found else {
                    return Ok(0);
                };
                let (id, word) = match event {
                    // 신호로 죽은 자식은 그 신호로 죽었다고 알리고, 나머지는 종료 코드를 알린다.
                    Event::Ended(id, code) => match kernel.death_of(id, code) {
                        Some(signal) => (id, signal & 0x7f),
                        None => (id, (code as u32 & 0xff) << 8),
                    },
                    Event::Stopped(id, signal) => (id, (signal << 8) | 0x7f),
                    Event::Continued(id) => (id, 0xffff),
                };
                kernel.finish_wait(event, options);
                if status != 0 {
                    kernel.write_bytes(status, &word.to_le_bytes())?;
                }
                kernel.write_usage(usage, spent)?;
                Ok(u64::from(id))
            }),
        )
    }

    /// `waitid`: 무엇을 기다릴지 고르고, 일어난 일을 `siginfo_t`로 받는다.
    pub(crate) fn wait_id(
        &mut self,
        kind: u64,
        id: u64,
        info: u64,
        options: u64,
        usage: u64,
    ) -> Outcome {
        let options = options & 0xFFFF_FFFF;
        if options & !(NO_HANG | STOPPED | EXITED | CONTINUED | KEEP | FAMILY) != 0
            || options & (STOPPED | EXITED | CONTINUED) == 0
        {
            return Err(Errno::EINVAL);
        }
        let number = id as i32;
        let who = match kind {
            0 => Who::Any,
            1 if number > 0 => Who::One(number as u32),
            2 if number > 0 => Who::Group(number as u32),
            2 if number == 0 => Who::Group(self.member().group),
            _ => return Err(Errno::EINVAL),
        };
        self.await_children(
            who,
            options,
            Box::new(move |kernel, found| {
                let mut signal = 0;
                let mut told = Info::default();
                if let Some((event, spent)) = found {
                    signal = SIGCHLD;
                    told = kernel.info_of(event);
                    kernel.finish_wait(event, options);
                    kernel.write_usage(usage, spent)?;
                }
                if info != 0 {
                    // 커널은 이 여섯 칸만 적는다: 신호, 오류(0), 까닭, 번호, 사용자, 상태.
                    let mut bytes = Vec::new();
                    for word in [signal, 0, told.code as u32] {
                        bytes.extend(word.to_le_bytes());
                    }
                    kernel.write_bytes(info, &bytes)?;
                    bytes.clear();
                    for word in [told.first, told.second, told.third as u32] {
                        bytes.extend(word.to_le_bytes());
                    }
                    kernel.write_bytes(info + 16, &bytes)?;
                }
                Ok(0)
            }),
        )
    }

    fn await_children(&mut self, who: Who, options: u64, report: Report) -> Outcome {
        if self.courier.reaps(self.process, None) {
            self.adopt_orphans();
        }
        // 멈췄다고 알린 자식이 다시 돌면, 또 멈출 때 또 알린다.
        let courier = Arc::clone(&self.courier);
        self.resume_children(|child| courier.stopped_child(child).is_none());
        let watch = Watch {
            children: Arc::clone(&self.children),
            courier,
            who,
            options,
            told: self.stops.clone(),
            resumed: Arc::clone(&self.resumed),
            zombies: self.leaves_no_zombies().then(|| self.zombies.clone()),
        };
        let spent = |watch: &Watch, event: Event| {
            let (Event::Ended(id, _) | Event::Stopped(id, _) | Event::Continued(id)) = event;
            // Linux 프로그램이 스스로 적어 둔 것이 맞다: `execve`로 바뀐 뒤의 것까지 들어 있다.
            watch
                .courier
                .usage_of(id)
                .unwrap_or_else(|| watch.children.usage(id))
        };
        let found = watch.look(true)?;
        if found.is_some() || options & NO_HANG != 0 {
            let found = found.map(|event| (event, spent(&watch, event)));
            return report(self, found);
        }
        let wake = Arc::clone(&self.current);
        self.block(Box::new(move || {
            // 자식이 끝나기를 기다리되, 신호가 왔는지 가끔 본다.
            let mut round = 0u32;
            let found = loop {
                // 멈춘 자식은 가끔만 본다. SIGCHLD로도 알리므로, 그것을 받는 쉘은 여기까지 기다리지 않는다.
                round += 1;
                match watch.look(round % 5 == 0) {
                    Ok(None) if wake.kicked() => break Err(Errno::ERESTARTSYS),
                    Ok(None) => {
                        let one = match watch.who {
                            Who::One(id) => Some(id),
                            _ => None,
                        };
                        watch.children.pause(one, Duration::from_millis(10));
                    }
                    found => break found,
                }
            };
            let found = found.map(|event| event.map(|event| (event, spent(&watch, event))));
            Box::new(move |kernel: &mut Kernel| report(kernel, found?))
        }))
    }

    /// 멈춰 있다고 알린 자식들 가운데 `chosen`인 것을 다시 돌린다. 또 멈추면 또 알려야 한다.
    pub(crate) fn resume_children(&mut self, chosen: impl Fn(u32) -> bool) {
        let courier = Arc::clone(&self.courier);
        let mut resumed = locked(&self.resumed);
        for child in self.stops.extract_if(.., |child| chosen(*child)) {
            if courier.member(child).is_none() && !resumed.contains(&child) {
                resumed.push(child);
            }
        }
    }

    /// 자식 `id`가 멈췄거나 다시 돈다고(`runs`) 알려 왔다. 다시 돈 것은 `WCONTINUED`로 기다리는 쪽에 한 번 알리고, 그러기 전에 또
    /// 멈추면 알리지 않는다.
    pub(crate) fn note_child(&mut self, id: u32, runs: bool) {
        let mut resumed = locked(&self.resumed);
        resumed.retain(|child| *child != id);
        if runs && self.children.has(id) {
            resumed.push(id);
            self.stops.retain(|child| *child != id);
        }
    }

    /// 자식을 죽인 신호. 스스로 끝났으면 `None`이다.
    fn death_of(&self, id: u32, code: i32) -> Option<u32> {
        self.killed
            .get(&id)
            .map(|signal| *signal as u32)
            .or_else(|| exit_status::signal_of(code as u32))
    }

    /// `SIGCHLD`와 `waitid`가 알려 주는 것.
    fn info_of(&self, event: Event) -> Info {
        let (code, id, status) = match event {
            Event::Ended(id, status) => match self.death_of(id, status) {
                Some(signal) => (2, id, signal),
                None => (1, id, status as u32 & 0xff),
            },
            Event::Stopped(id, signal) => (5, id, signal),
            Event::Continued(id) => (6, id, 18),
        };
        Info {
            code,
            first: id,
            second: self
                .courier
                .member(id)
                .map_or(self.user, |member| member.user),
            third: u64::from(status),
        }
    }

    /// 알린 일을 적어 둔다. 끝난 자식이면 거둔다.
    fn finish_wait(&mut self, event: Event, options: u64) {
        // Linux에서는 자식이 끝난 것을 알게 될 때 `SIGCHLD`가 이미 와 있다.
        if let Event::Ended(id, _) = event
            && !self.zombies.contains(&id)
            && self.children.has(id)
        {
            self.zombies.push(id);
            let info = self.info_of(event);
            self.raise(SIGCHLD, info, None);
        }
        if options & KEEP != 0 {
            return;
        }
        match event {
            Event::Ended(id, _) => {
                let spent = self
                    .courier
                    .usage_of(id)
                    .unwrap_or_else(|| self.children.usage(id));
                // 다른 스레드가 먼저 거뒀을 수 있다.
                if matches!(self.children.reap(Some(id), false), Ok(Some(_))) {
                    self.spent[1].0 += spent.0;
                    self.spent[1].1 += spent.1;
                }
                self.courier.bury(id);
                self.killed.remove(&id);
                self.stops.retain(|child| *child != id);
                locked(&self.resumed).retain(|child| *child != id);
                self.zombies.retain(|child| *child != id);
                // 끝난 자식이 디렉터리나 권한을 바꿨을 수 있다.
                self.forget_directories();
                zacosh_kernel::domain::permission::forget();
            }
            Event::Stopped(id, _) => {
                self.stops.push(id);
                locked(&self.resumed).retain(|child| *child != id);
            }
            Event::Continued(id) => {
                self.stops.retain(|child| *child != id);
                locked(&self.resumed).retain(|child| *child != id);
            }
        }
    }

    /// 자식 `id`가 끝나면 `SIGCHLD`를 받게 한다.
    pub(crate) fn watch_child(&mut self, id: u32) {
        let (kernel, pump) = (self.this.clone(), Arc::clone(&self.pump));
        self.children.watch(
            id,
            Box::new(move |code| {
                with_kernel(&kernel, &pump, |kernel| {
                    // 기다리던 스레드가 먼저 알리고 거뒀으면 할 일이 없다.
                    if kernel.zombies.contains(&id) || !kernel.children.has(id) {
                        return;
                    }
                    let info = kernel.info_of(Event::Ended(id, code));
                    // `SIGCHLD`를 무시하기로 했거나 `SA_NOCLDWAIT`면 거두지 않아도 사라진다.
                    if kernel.leaves_no_zombies() {
                        let _ = kernel.children.reap(Some(id), false);
                        kernel.courier.bury(id);
                    } else {
                        kernel.zombies.push(id);
                    }
                    kernel.raise(SIGCHLD, info, None);
                });
            }),
        );
    }

    /// `execve` 앞의 프로그램이 띄운 자식들을 이어받는다. 신호를 받을 준비가 된 뒤에 부른다.
    pub(crate) fn adopt_inherited(&mut self) {
        for (id, handle) in std::mem::take(&mut self.inherited) {
            if self.children.adopt(id, handle) {
                self.watch_child(id);
            }
        }
    }

    /// 고아가 되어 이 프로세스에게 맡겨진 자손들을 자식으로 삼는다.
    pub(crate) fn adopt_orphans(&mut self) {
        for (id, handle) in self.courier.take_orphans(self.process) {
            if self.children.adopt(id, handle) {
                self.watch_child(id);
            } else {
                // 끝난 상태를 볼 길이 없다.
                self.courier.bury(id);
            }
        }
    }

    /// 지금의 부모.
    pub(crate) fn parent_now(&mut self) -> u32 {
        if self.parent != 1
            && let Some(parent) = self.courier.parent_of(self.process)
        {
            self.parent = parent;
        }
        self.parent
    }

    /// 부모가 끝나면 [`Kernel::death`]의 신호를 받게 한다.
    pub(crate) fn watch_parent(&mut self) {
        let parent = self.parent_now();
        if self.death == 0 || parent <= 1 {
            return;
        }
        let (kernel, pump) = (self.this.clone(), Arc::clone(&self.pump));
        self.courier.watch(
            parent,
            Box::new(move || {
                with_kernel(&kernel, &pump, |kernel| {
                    // 그사이 새로 지켜보기로 했으면 그쪽이 알린다.
                    if kernel.death != 0 && std::mem::replace(&mut kernel.parent, 0) == parent {
                        let info = Info::sent_by(parent, kernel.user);
                        kernel.raise(kernel.death, info, None);
                    }
                    kernel.watch_parent();
                });
            }),
        );
    }

    /// 이 프로세스가 쓴 CPU 시간 (사용자, 커널). `execve` 앞의 것까지다. 100나노초.
    pub(crate) fn used(&self) -> (u64, u64) {
        let (user, kernel) = self.host.usage();
        (self.spent[0].0 + user, self.spent[0].1 + kernel)
    }

    /// `getrusage`.
    pub(crate) fn resource_usage(&mut self, who: i32, address: u64) -> Outcome {
        let spent = match who {
            0 => self.used(),
            -1 => self.spent[1],
            1 => self.host.thread_usage(),
            _ => return Err(Errno::EINVAL),
        };
        self.write_usage(address, spent)?;
        Ok(0)
    }

    /// `struct rusage`를 적는다. 주소가 0이면 적지 않는다. CPU 시간 말고는 0이다.
    fn write_usage(&mut self, address: u64, (user, kernel): (u64, u64)) -> Result<(), Errno> {
        if address == 0 {
            return Ok(());
        }
        let mut bytes = Vec::new();
        for time in [user, kernel] {
            bytes.extend((time / 10_000_000).to_le_bytes());
            bytes.extend((time % 10_000_000 / 10).to_le_bytes());
        }
        bytes.resize(144, 0);
        self.write_bytes(address, &bytes)
    }
}
