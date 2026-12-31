//! 가상 터미널과 작업 제어: `/dev/ptmx`, `/dev/pts/번호`, `/dev/tty`, `/dev/console`, 세션과 프로세스 그룹.
//!
//! 이 쉘이 도는 Windows 콘솔은 `/dev/pts/0`이고 [`crate::domain::port::File`]의 다른 길로 다룬다. 여기서는 번역 계층이 만든
//! 터미널(1번부터)을 다룬다.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zacosh_kernel::domain::account;

use super::files::{CHUNK, FIFO_WAIT, NON_BLOCKING};
use super::kernel::{Kernel, Opened, Outcome};
use super::signals::{Info, SIGHUP, SIGWINCH};
use crate::domain::errno::Errno;
use crate::domain::port::{
    CONSOLE, File, Kind, Member, Status, Terminal, device_number, filesystem,
};
use crate::domain::terminal::{Settings, State};

const SIGCONT: u32 = 18;
const SIGTTIN: u32 = 21;
const SIGTTOU: u32 = 22;
/// 터미널 장치의 그룹 (`tty`).
const GROUP: u32 = 5;

/// 이름이 가리키는 터미널.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Named {
    /// 열 때마다 새 터미널이 생긴다.
    Master,
    Slave(u32),
    /// 이 프로세스의 제어 터미널.
    Own,
    Console,
}

/// 한 번의 읽기를 언제 끝내는가.
struct Patience {
    /// 이만큼 모이면 끝낸다.
    least: usize,
    /// 첫 글자를 기다리는 시간과, 그 뒤로 글자 사이에 기다리는 시간.
    first: Option<Duration>,
    between: Option<Duration>,
}

impl Patience {
    fn of(terminal: &dyn Terminal, length: usize) -> Self {
        let plain = Self {
            least: 1,
            first: None,
            between: None,
        };
        let Some(state) = terminal.state().filter(|_| !terminal.is_master()) else {
            return plain;
        };
        if state.settings.is_canonical() {
            return plain;
        }
        let (least, time) = state.settings.patience();
        let time = (time > 0).then(|| Duration::from_millis(u64::from(time) * 100));
        if least == 0 {
            Self {
                least: 0,
                first: Some(time.unwrap_or(Duration::ZERO)),
                between: None,
            }
        } else {
            Self {
                least: least.min(length),
                first: None,
                between: time,
            }
        }
    }
}

/// 한 번 읽어 본다. 이 읽기를 끝내도 되면 `Ok(true)`다.
fn attempt(
    opened: &Mutex<Opened>,
    terminal: &dyn Terminal,
    buffer: &mut [u8],
    done: &mut usize,
) -> Result<bool, Errno> {
    let patience = Patience::of(terminal, buffer.len());
    let lines = terminal.is_master()
        || terminal
            .state()
            .is_none_or(|state| state.hung_up || state.settings.is_canonical());
    let result = opened
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .file
        .read(&mut buffer[*done..]);
    match result {
        Ok(count) => {
            *done += count;
            Ok(lines || *done >= patience.least.max(1) || *done == buffer.len())
        }
        Err(Errno::EAGAIN) => Ok(*done > 0 && *done >= patience.least),
        Err(_) if *done > 0 => Ok(true),
        Err(errno) => Err(errno),
    }
}

impl Kernel {
    // ---- 이름 ----

    /// 경로가 번역 계층의 터미널을 가리키는가.
    pub(crate) fn terminal_named(&self, path: &str) -> Option<Named> {
        match path.strip_prefix("/dev/")? {
            "ptmx" | "pts/ptmx" => Some(Named::Master),
            "console" => Some(Named::Console),
            "tty" if self.member().terminal != CONSOLE => Some(Named::Own),
            rest => {
                let number = rest.strip_prefix("pts/")?;
                let parsed: u32 = number.parse().ok()?;
                (parsed != 0 && parsed.to_string() == number).then_some(Named::Slave(parsed))
            }
        }
    }

    /// 그 이름의 상태.
    pub(crate) fn terminal_status(&mut self, path: &str) -> Option<Result<Status, Errno>> {
        let device = |major, minor, permissions, inode, place| {
            Status {
                special: device_number(major, minor),
                ..Status::plain(Kind::Character, permissions, inode, place)
            }
            .at(super::mounts::booted())
        };
        Some(Ok(match self.terminal_named(path)? {
            Named::Master if path == "/dev/ptmx" => device(5, 2, 0o666, 21, filesystem::DEVICES),
            Named::Master => device(5, 2, 0, 2, filesystem::TERMINALS),
            Named::Console => device(5, 1, 0o620, 22, filesystem::DEVICES),
            Named::Own => device(5, 0, 0o666, 20, filesystem::DEVICES),
            Named::Slave(number) => {
                return Some(self.host.terminal_status(number).ok_or(Errno::ENOENT));
            }
        }))
    }

    /// 터미널 장치의 주인과 그룹.
    pub(crate) fn terminal_owner(&mut self, path: &str) -> Option<(u32, u32)> {
        Some(match self.terminal_named(path)? {
            Named::Master if path != "/dev/ptmx" => (account::ROOT, account::ROOT),
            Named::Slave(number) => {
                let state = self.host.terminal(number)?.state()?;
                (state.user, state.owner_group)
            }
            _ => (account::ROOT, GROUP),
        })
    }

    /// 장치 파일의 주인, 그룹, 권한을 바꾼다. 번역 계층의 터미널이 아니면 `false`다. 해도 되는지는 부르는 쪽이 본다.
    pub(crate) fn mark_terminal(
        &mut self,
        path: &str,
        user: Option<u32>,
        group: Option<u32>,
        mode: Option<u32>,
    ) -> bool {
        match self.terminal_named(path) {
            Some(Named::Slave(number)) => {
                if let Some(terminal) = self.host.terminal(number) {
                    let _ = terminal.change(&mut |line| {
                        let state = &mut *line.state;
                        state.user = user.unwrap_or(state.user);
                        state.owner_group = group.unwrap_or(state.owner_group);
                        state.mode = mode.unwrap_or(state.mode);
                    });
                }
                true
            }
            // 나머지는 언제나 같은 모습이다.
            Some(_) => true,
            None => false,
        }
    }

    /// 장치 파일의 권한이 `wanted`(읽기 4, 쓰기 2)를 허락하는가.
    pub(crate) fn may_use_terminal(&mut self, path: &str, wanted: u32) -> Result<(), Errno> {
        if self.user == account::ROOT {
            return Ok(());
        }
        let status = self.terminal_status(path).ok_or(Errno::ENOENT)??;
        let (user, group) = self.terminal_owner(path).ok_or(Errno::ENOENT)?;
        let who = self.who();
        let shift = if user == who.user {
            6
        } else if group == who.group || who.groups.contains(&group) {
            3
        } else {
            0
        };
        if status.permissions >> shift & wanted == wanted {
            Ok(())
        } else {
            Err(Errno::EACCES)
        }
    }

    // ---- 열기 ----

    pub(crate) fn open_terminal(&mut self, named: Named, path: String, flags: u64) -> Outcome {
        const NO_CONTROLLING: u64 = 0x100;
        let wanted = match flags & 3 {
            0 => 4,
            1 => 2,
            _ => 6,
        };
        self.may_use_terminal(&path, wanted)?;
        let file = match named {
            Named::Master => self.host.open_master(self.user)?,
            Named::Slave(number) => self.host.open_slave(number)?,
            Named::Own => match self.member().terminal {
                0 => return Err(Errno::ENXIO),
                number => self.host.open_slave(number)?,
            },
            Named::Console => {
                let options = crate::domain::port::Open {
                    read: true,
                    write: true,
                    ..Default::default()
                };
                self.host.open(super::procfs::TERMINAL, options, 0)?
            }
        };
        if let Named::Slave(number) = named
            && flags & NO_CONTROLLING == 0
        {
            // 제어 터미널이 없는 세션의 우두머리가 처음 연 터미널이 제어 터미널이 된다.
            let me = self.member();
            if me.leads() && me.terminal == 0 {
                let _ = self.take_terminal(number, false);
            }
        }
        self.install_opened(file, path, flags)
    }

    /// `TIOCGPTPEER`: 주인 쪽에서 프로그램 쪽을 경로 없이 연다.
    fn open_peer(&mut self, number: u32, flags: u64) -> Outcome {
        let file = self.host.open_slave(number)?;
        self.install_opened(file, format!("/dev/pts/{number}"), flags)
    }

    // ---- 세션과 그룹 ----

    /// 명부에 적힌 이 프로세스. 부모가 그룹을 옮겼을 수 있으므로 물을 때마다 본다.
    pub(crate) fn member(&self) -> Member {
        self.courier.member(self.process).unwrap_or(Member {
            process: self.id,
            known_as: self.known_as,
            parent: self.parent,
            group: self.group,
            session: self.session,
            terminal: self.terminal,
            user: self.user,
        })
    }

    /// 명부에 이름을 올린다. 프로그램이 돌기 직전에 한 번 부른다.
    pub(crate) fn enroll(&mut self) {
        if self.launched {
            self.parent = self.host.parent().unwrap_or(1);
        }
        // 가상 터미널 안의 Windows 쉘이 띄웠다: 그 쉘을 띄운 Linux 프로그램의 세션에 든다.
        if self.launched
            && let Some(place) = self.host.launched_in()
        {
            self.launched = false;
            (self.group, self.session, self.terminal) =
                (place.group, place.session, place.terminal);
        }
        let me = self.courier.join(Member {
            process: self.id,
            known_as: self.known_as,
            parent: self.parent,
            group: self.group,
            session: self.session,
            terminal: self.terminal,
            user: self.user,
        });
        (self.group, self.session, self.terminal) = (me.group, me.session, me.terminal);
        if me.leads() && me.has_pseudo() {
            self.host.guard_terminal(me.terminal, me.session);
        }
        self.receive_left();
    }

    fn revise(&mut self, id: u32, mut work: impl FnMut(&mut Member)) {
        self.courier.change(id, &mut work);
        let me = self.member();
        (self.group, self.session, self.terminal) = (me.group, me.session, me.terminal);
    }

    /// `setpgid`.
    pub(crate) fn set_group(&mut self, who: u32, group: u32) -> Outcome {
        if group as i32 as i64 != i64::from(group) {
            return Err(Errno::EINVAL);
        }
        let me = self.member();
        let own = who == 0 || who == self.process || who == self.known_as;
        let target = if own {
            me
        } else {
            let target = self
                .courier
                .member(who)
                .filter(|member| self.children.has(member.known_as))
                .ok_or(Errno::ESRCH)?;
            if target.session != me.session {
                return Err(Errno::EPERM);
            }
            // 이미 다른 프로그램이 되었다.
            if target.process != target.known_as {
                return Err(Errno::EACCES);
            }
            target
        };
        if target.leads() {
            // 세션의 우두머리는 옮기지 못한다. 쉘이 바로 띄운 것은 우두머리인지 알 수 없어 받아 준다.
            if !(own && self.launched) {
                return Err(Errno::EPERM);
            }
        }
        let group = match (group, own) {
            (0, true) => self.process,
            (0, false) => who,
            (group, _) => group,
        };
        if group != target.process
            && group != target.known_as
            && self.courier.session_of(group) != Some(target.session)
        {
            return Err(Errno::EPERM);
        }
        self.revise(target.process, |member| member.group = group);
        Ok(0)
    }

    /// `setsid`: 새 세션과 새 그룹의 우두머리가 된다. 제어 터미널은 없다.
    pub(crate) fn new_session(&mut self) -> Outcome {
        let me = self.member();
        if me.group == self.process && !self.launched {
            return Err(Errno::EPERM);
        }
        self.launched = false;
        let process = self.process;
        self.revise(process, |member| {
            (member.group, member.session, member.terminal) = (process, process, 0);
        });
        Ok(u64::from(process))
    }

    /// `getpgid`와 `getsid`.
    pub(crate) fn group_or_session(&self, who: u32, session: bool) -> Outcome {
        let member = if who == 0 {
            self.member()
        } else {
            match self.courier.member(who) {
                Some(member) => member,
                // 쉘 같은 Windows 프로그램이다. 저마다 제 그룹이라고 본다.
                None if !self.courier.is_stranger(who) && self.courier.signal(who, 0) => {
                    return Ok(u64::from(who));
                }
                None => return Err(Errno::ESRCH),
            }
        };
        Ok(u64::from(if session {
            member.session
        } else {
            member.group
        }))
    }

    /// 터미널 `number`를 이 세션의 제어 터미널로 삼는다 (`TIOCSCTTY`).
    fn take_terminal(&mut self, number: u32, steal: bool) -> Outcome {
        let me = self.member();
        let terminal = self.host.terminal(number).ok_or(Errno::EIO)?;
        let state = terminal.state().ok_or(Errno::EIO)?;
        if me.leads() && me.terminal == number && state.session == me.session {
            return Ok(0);
        }
        if !me.leads() || me.terminal != 0 && me.terminal != CONSOLE {
            return Err(Errno::EPERM);
        }
        let taken = state.session != 0 && self.courier.member(state.session).is_some();
        if taken && !(steal && self.user == account::ROOT) {
            return Err(Errno::EPERM);
        }
        if taken {
            self.courier.forget_terminal(state.session, number);
        }
        terminal.change(&mut |line| {
            line.state.session = me.session;
            line.state.group = me.group;
        })?;
        self.revise(self.process, |member| member.terminal = number);
        self.host.guard_terminal(number, me.session);
        Ok(0)
    }

    /// 제어 터미널을 놓는다. 세션의 우두머리면 앞쪽 작업에 SIGHUP을 보내고 세션 전체가 놓는다.
    fn drop_terminal(&mut self, me: &Member, leaving: bool) {
        if !me.has_pseudo() {
            return;
        }
        if !me.leads() {
            self.revise(me.process, |member| member.terminal = 0);
            return;
        }
        let mut front = 0;
        if let Some(terminal) = self.host.terminal(me.terminal) {
            let _ = terminal.change(&mut |line| {
                if line.state.session == me.session {
                    front = line.state.group;
                    (line.state.session, line.state.group) = (0, 0);
                }
            });
        }
        self.courier.forget_terminal(me.session, me.terminal);
        if front != 0 {
            let _ =
                self.courier
                    .signal_group(front, SIGHUP, &Info::from_kernel(), me.process, None);
            if !leaving {
                let _ = self.courier.signal_group(
                    front,
                    SIGCONT,
                    &Info::from_kernel(),
                    me.process,
                    None,
                );
            }
        }
    }

    /// 프로세스가 끝난다: 제어 터미널을 놓고 명부에서 물러난다.
    pub(crate) fn depart(&mut self) {
        // `execve`로 자리를 물려준 뒤면 명부의 줄은 새 프로그램의 것이다.
        let Some(me) = self
            .courier
            .member(self.process)
            .filter(|me| me.process == self.id)
        else {
            return;
        };
        // 자식들을 거둘 조상이 있으면, 끝난 상태를 볼 수 있게 핸들을 건네 둔다.
        if !self.children.all().is_empty()
            && let Some(heir) = self.courier.heir_of(self.id)
        {
            let handles = self.children.bequeath(heir);
            self.courier.leave_handles(&handles);
        }
        let (own, reaped) = (self.used(), self.spent[1]);
        self.courier
            .depart(self.id, (own.0 + reaped.0, own.1 + reaped.1));
        if me.leads() {
            self.drop_terminal(&me, true);
        }
    }

    /// 뒤에서 도는 작업이 제 터미널을 읽거나(`SIGTTIN`) 바꾸려 하면(`SIGTTOU`) 그 작업을 멈춘다.
    fn check_front(&mut self, terminal: &dyn Terminal, signal: u32) -> Result<(), Errno> {
        if terminal.is_master() {
            return Ok(());
        }
        let me = self.member();
        if me.terminal != terminal.number() {
            return Ok(());
        }
        let front = terminal.state().map_or(0, |state| state.group);
        if front == 0 || front == me.group {
            return Ok(());
        }
        let thread = self.current_thread;
        let deaf = self.signals_of(thread).mask & 1 << (signal - 1) != 0
            || self.ignored_signals() & 1 << signal != 0;
        if deaf {
            return if signal == SIGTTIN {
                Err(Errno::EIO)
            } else {
                Ok(())
            };
        }
        if !self.courier.may_stop(self.process) {
            return Err(Errno::EIO);
        }
        let _ = self.kill_group(me.group, signal, Info::from_kernel(), None);
        Err(Errno::ERESTARTSYS)
    }

    /// 터미널에 쓰기 전에: `TOSTOP`이면 뒤에서 도는 작업은 쓰지 못한다.
    pub(crate) fn check_writer(&mut self, opened: &Arc<Mutex<Opened>>) -> Result<(), Errno> {
        let Some(terminal) = terminal_in(opened) else {
            return Ok(());
        };
        if !terminal.is_master()
            && terminal
                .state()
                .is_some_and(|state| state.settings.stops_writers())
        {
            return self.check_front(&*terminal, SIGTTOU);
        }
        Ok(())
    }

    // ---- 읽기 ----

    pub(crate) fn read_terminal(
        &mut self,
        opened: Arc<Mutex<Opened>>,
        terminal: Arc<dyn Terminal>,
        address: u64,
        length: u64,
    ) -> Outcome {
        self.check_front(&*terminal, SIGTTIN)?;
        let mut buffer = vec![0; (length as usize).min(CHUNK)];
        if buffer.is_empty() {
            return Ok(0);
        }
        let mut done = 0;
        let patience = Patience::of(&*terminal, buffer.len());
        let complete = attempt(&opened, &*terminal, &mut buffer, &mut done)?;
        let waits = {
            let opened = opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            opened.flags & NON_BLOCKING == 0
        };
        if complete || patience.first == Some(Duration::ZERO) || !waits {
            if !complete && done == 0 && patience.first != Some(Duration::ZERO) {
                return Err(Errno::EAGAIN);
            }
            self.write_bytes(address, &buffer[..done])?;
            return Ok(done as u64);
        }
        let wake = Arc::clone(&self.current);
        let end = patience.first.map(|first| Instant::now() + first);
        self.block(Box::new(move || {
            let pause = opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .file
                .pause();
            let mut since = Instant::now();
            let result = loop {
                if wake.kicked() {
                    break if done > 0 {
                        Ok(())
                    } else {
                        Err(Errno::ERESTARTSYS)
                    };
                }
                let now = Instant::now();
                let late = match Patience::of(&*terminal, buffer.len()).between {
                    Some(between) => done > 0 && now >= since + between,
                    None => done == 0 && end.is_some_and(|end| now >= end),
                };
                if late {
                    break Ok(());
                }
                match &pause {
                    Some(pause) => pause.wait(false, FIFO_WAIT),
                    None => std::thread::sleep(FIFO_WAIT),
                }
                let before = done;
                match attempt(&opened, &*terminal, &mut buffer, &mut done) {
                    Ok(true) => break Ok(()),
                    Ok(false) => {}
                    Err(errno) => break Err(errno),
                }
                if done != before {
                    since = Instant::now();
                }
            };
            Box::new(move |kernel: &mut Kernel| {
                result?;
                kernel.write_bytes(address, &buffer[..done])?;
                Ok(done as u64)
            })
        }))
    }

    // ---- ioctl ----

    pub(crate) fn control_terminal(
        &mut self,
        terminal: Arc<dyn Terminal>,
        request: u64,
        address: u64,
    ) -> Outcome {
        let master = terminal.is_master();
        let state = terminal.state().ok_or(Errno::EIO)?;
        if !master && state.hung_up {
            return Err(if request == 0x5410 {
                Errno::ENOTTY
            } else {
                Errno::EIO
            });
        }
        let me = self.member();
        let own = me.terminal == terminal.number();
        match request {
            // TCGETS, TCGETS2
            0x5401 => self.write_bytes(address, &state.settings.0[..36])?,
            0x802C_542A => self.write_bytes(address, &state.settings.0)?,
            // TCSETS, TCSETSW, TCSETSF와 그 `2`판. 출력은 주인이 바로 받으므로 다 나가기를 기다릴 것이 없다.
            0x5402..=0x5404 | 0x402C_542B..=0x402C_542D => {
                self.check_front(&*terminal, SIGTTOU)?;
                let length = if request < 0x6000 { 36 } else { 44 };
                let bytes = self.read_bytes(address, length)?;
                let mut settings = state.settings;
                settings.0[..length].copy_from_slice(&bytes);
                let flushes = matches!(request, 0x5404 | 0x402C_542D);
                self.apply(&*terminal, settings, flushes)?;
            }
            // TCSBRK, TCSBRKP: 가상 터미널에는 끊음 신호가 없다.
            0x5409 | 0x5425 => self.check_front(&*terminal, SIGTTOU)?,
            // TCXONC: 출력을 멈추거나 흐르게 하고, 상대에게 멈춤 글자를 보낸다.
            0x540A => {
                self.check_front(&*terminal, SIGTTOU)?;
                match address {
                    0 | 1 => terminal.change(&mut |line| line.set_flowing(address == 1))?,
                    2 | 3 => {}
                    _ => return Err(Errno::EINVAL),
                }
            }
            // TCFLSH. 주인 쪽이 받은 것은 프로그램의 출력이고, 주인이 보낸 것은 이미 닿아 있어 버릴 것이 없다.
            0x540B => {
                self.check_front(&*terminal, SIGTTOU)?;
                if address > 2 {
                    return Err(Errno::EINVAL);
                }
                terminal.change(&mut |line| match (master, address) {
                    (true, 1) => {}
                    (true, _) => line.discard_output(),
                    (false, 0) => line.flush_input(),
                    (false, 1) => line.flush_output(),
                    (false, _) => {
                        line.flush_input();
                        line.flush_output();
                    }
                })?;
            }
            // TIOCEXCL, TIOCNXCL
            0x540C | 0x540D => {
                terminal.change(&mut |line| line.state.exclusive = request == 0x540C)?;
            }
            // TIOCSCTTY
            0x540E => {
                if master {
                    return Err(Errno::EIO);
                }
                return self.take_terminal(terminal.number(), address == 1);
            }
            // TIOCGPGRP
            0x540F => {
                if !master && !own {
                    return Err(Errno::ENOTTY);
                }
                self.write_bytes(address, &state.group.to_le_bytes())?;
            }
            // TIOCSPGRP
            0x5410 => {
                self.check_front(&*terminal, SIGTTOU)?;
                if !own || state.session != me.session {
                    return Err(Errno::ENOTTY);
                }
                let group = self.read_u32(address)?;
                if group as i32 <= 0 {
                    return Err(Errno::EINVAL);
                }
                match self.courier.session_of(group) {
                    None => return Err(Errno::ESRCH),
                    Some(session) if session != me.session => return Err(Errno::EPERM),
                    Some(_) => terminal.change(&mut |line| line.state.group = group)?,
                }
            }
            // TIOCOUTQ: Linux의 가상 터미널도 언제나 0이라고 답한다.
            0x5411 => self.write_bytes(address, &0u32.to_le_bytes())?,
            // TIOCSTI: 친 것처럼 한 글자를 넣는다.
            0x5412 => {
                if !own && self.user != account::ROOT {
                    return Err(Errno::EPERM);
                }
                let byte = self.read_bytes(address, 1)?;
                let mut signals = Vec::new();
                terminal.change(&mut |line| signals = line.receive(&byte).1)?;
                for signal in signals {
                    self.signal_front(&*terminal, signal);
                }
            }
            // TIOCGWINSZ
            0x5413 => {
                let bytes: Vec<u8> = state
                    .size
                    .iter()
                    .flat_map(|side| side.to_le_bytes())
                    .collect();
                self.write_bytes(address, &bytes)?;
            }
            // TIOCSWINSZ
            0x5414 => {
                let bytes = self.read_bytes(address, 8)?;
                let size = std::array::from_fn(|at| {
                    u16::from_le_bytes([bytes[at * 2], bytes[at * 2 + 1]])
                });
                if size != state.size {
                    terminal.change(&mut |line| line.state.size = size)?;
                    self.signal_front(&*terminal, SIGWINCH);
                }
            }
            // FIONREAD
            0x541B => {
                let mut count = 0;
                terminal.change(&mut |line| {
                    count = if master {
                        line.output_pending()
                    } else {
                        line.input_pending()
                    };
                })?;
                self.write_bytes(address, &(count as u32).to_le_bytes())?;
            }
            // TIOCPKT, TIOCGPKT
            0x5420 if master => {
                let on = self.read_u32(address)? != 0;
                terminal.change(&mut |line| {
                    if on && !line.state.packet {
                        line.state.events = 0;
                    }
                    line.state.packet = on;
                })?;
            }
            0x8004_5438 if master => {
                self.write_bytes(address, &u32::from(state.packet).to_le_bytes())?;
            }
            // TIOCNOTTY
            0x5422 => {
                if !own {
                    return Err(Errno::ENOTTY);
                }
                self.drop_terminal(&me, false);
            }
            // TIOCGETD: 줄 규율은 하나(`N_TTY`)뿐이다.
            0x5424 => self.write_bytes(address, &0u32.to_le_bytes())?,
            0x5423 => {
                if self.read_u32(address)? != 0 {
                    return Err(Errno::EINVAL);
                }
            }
            // TIOCGSID
            0x5429 => {
                if !master && !own || state.session == 0 {
                    return Err(Errno::ENOTTY);
                }
                self.write_bytes(address, &state.session.to_le_bytes())?;
            }
            // TIOCGPTN, TIOCSPTLCK, TIOCGPTLCK, TIOCGPTPEER
            0x8004_5430 if master => {
                self.write_bytes(address, &terminal.number().to_le_bytes())?;
            }
            0x4004_5431 if master => {
                let locked = self.read_u32(address)? != 0;
                terminal.change(&mut |line| line.state.locked = locked)?;
            }
            0x8004_5439 if master => {
                self.write_bytes(address, &u32::from(state.locked).to_le_bytes())?;
            }
            0x5441 if master => return self.open_peer(terminal.number(), address),
            // TIOCSIG: 주인이 앞쪽 작업에 신호를 보낸다.
            0x4004_5436 if master => {
                if !matches!(address, 2 | 3 | 20) {
                    return Err(Errno::EINVAL);
                }
                self.signal_front(&*terminal, address as u32);
            }
            // TIOCGDEV
            0x8004_5432 => {
                let device = if master {
                    device_number(5, 2)
                } else {
                    device_number(136, u64::from(terminal.number()))
                };
                self.write_bytes(address, &(device as u32).to_le_bytes())?;
            }
            _ => return Err(Errno::ENOTTY),
        }
        Ok(0)
    }

    fn apply(
        &mut self,
        terminal: &dyn Terminal,
        settings: Settings,
        flushes: bool,
    ) -> Result<(), Errno> {
        terminal.change(&mut |line| {
            if flushes {
                line.flush_input();
            }
            line.set(settings);
        })
    }

    /// 터미널의 앞쪽 작업에 신호를 보낸다.
    fn signal_front(&mut self, terminal: &dyn Terminal, signal: u32) {
        let front = terminal.state().map_or(0, |state: State| state.group);
        if front == 0 {
            return;
        }
        let _ = self
            .courier
            .signal_group(front, signal, &Info::from_kernel(), self.process, None);
        if self.member().group == front {
            self.raise(signal, Info::from_kernel(), None);
        }
    }
}

/// 열린 파일이 번역 계층의 터미널이면 그 손잡이. 다른 스레드가 거기서 멈춰 있어도 답한다(읽는 쪽은 잠깐씩만 쥔다).
pub(crate) fn terminal_in(opened: &Arc<Mutex<Opened>>) -> Option<Arc<dyn Terminal>> {
    opened
        .try_lock()
        .ok()
        .and_then(|opened| File::terminal(&*opened.file))
}
