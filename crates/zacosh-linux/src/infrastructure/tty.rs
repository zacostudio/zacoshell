//! 가상 터미널(`/dev/ptmx`, `/dev/pts/번호`). Windows의 콘솔과는 상관없이, 두 버퍼와 설정을 함께 보는 메모리에 두고
//! 줄 규율([`Line`])을 그 위에서 돌린다.
//!
//! 주인 쪽과 프로그램 쪽이 있는지는 FIFO처럼 이름 붙인 표시가 있는지로 안다. 프로세스가 어떻게 죽어도 틀리지 않는다.

use std::os::windows::io::IntoRawHandle;
use std::sync::Arc;
use std::time::Duration;

use zacosh_win32::process;
use zacosh_win32::shared::{Bell, Block, Grip, Presence};

use super::roster;
use super::windows_host::errno;
use crate::domain::errno::Errno;
use crate::domain::port::{
    Entry, File, Kind, Open, Passed, Pause, Ready, Status, Terminal, Whence, device_number,
    filesystem,
};
use crate::domain::signals::Info;
use crate::domain::terminal::{CAPACITY, Line, Settings, State, Store};

/// 상태 뒤에 입력 칸들, 그 뒤에 출력 바이트들이 있다.
const CELLS: usize = 256;
const OUT: usize = CELLS + CAPACITY * 2;
const SIZE: usize = OUT + CAPACITY;
/// 만들 수 있는 번호의 끝. 0은 이 쉘이 도는 Windows 콘솔의 이름이다.
const MOST: u32 = 4096;
/// 번호를 훑을 때 이만큼 잇달아 없으면 그만 본다.
const GAP: u32 = 64;

/// 울리는 종: 읽을 입력, 입력할 자리, 읽을 출력, 출력할 자리.
const TYPED: usize = 0;
const TYPE_ROOM: usize = 1;
const PRINTED: usize = 2;
const PRINT_ROOM: usize = 3;

struct Cells<'a, 'b>(&'a Grip<'b>);

impl Store for Cells<'_, '_> {
    fn cell(&self, at: usize) -> u16 {
        let mut bytes = [0; 2];
        self.0.read(CELLS + at * 2, &mut bytes);
        u16::from_le_bytes(bytes)
    }

    fn set_cell(&mut self, at: usize, value: u16) {
        self.0.write(CELLS + at * 2, &value.to_le_bytes());
    }

    fn take_out(&self, at: usize, buffer: &mut [u8]) {
        self.0.read(OUT + at, buffer);
    }

    fn put_out(&mut self, at: usize, bytes: &[u8]) {
        self.0.write(OUT + at, bytes);
    }
}

/// 이 프로세스가 보고 있는 터미널 하나.
pub(super) struct Shared {
    number: u32,
    block: Block,
    bells: [Bell; 4],
}

fn name(number: u32) -> String {
    format!("tty-{number}")
}

/// 주인 쪽이나 프로그램 쪽이 있다는 표시의 이름.
fn end_name(number: u32, master: bool) -> String {
    format!("tty-{number}-{}", if master { "p" } else { "t" })
}

impl Shared {
    fn over(number: u32, block: Block) -> Result<Self, Errno> {
        let bell = |index: usize| Bell::new(&format!("tty-{number}-{index}")).map_err(errno);
        Ok(Self {
            number,
            block,
            bells: [bell(0)?, bell(1)?, bell(2)?, bell(3)?],
        })
    }

    pub(super) fn existing(number: u32) -> Option<Self> {
        if number == 0 || number > MOST {
            return None;
        }
        Self::over(number, Block::existing(&name(number), SIZE)?).ok()
    }

    /// 터미널을 쥐고 일한다. 주인이 떠난 것을 처음 본 쪽이 세션에 알린다.
    fn work<T>(&self, work: impl FnOnce(&mut Line<'_>) -> T) -> Result<T, Errno> {
        let (result, before, after, lost) = {
            let grip = self.block.hold().map_err(errno)?;
            let mut bytes = [0; State::SIZE];
            grip.read(0, &mut bytes);
            let mut state = State::decode(&bytes).ok_or(Errno::EIO)?;
            let before = state;
            let lost = !state.hung_up && !Presence::exists(&end_name(self.number, true));
            state.hung_up |= lost;
            let result = work(&mut Line {
                state: &mut state,
                store: &mut Cells(&grip),
            });
            if state != before {
                grip.write(0, &state.encode());
            }
            (result, before, state, lost)
        };
        if before != after || lost {
            for bell in &self.bells {
                bell.ring();
            }
        }
        if lost && before.session != 0 {
            // 세션의 우두머리가 SIGHUP을 받는다. 멈춰 있어도 받게 깨운다.
            roster::forget_terminal(before.session, self.number);
            roster::signal(before.session, 1, &Info::from_kernel());
            roster::signal(before.session, 18, &Info::from_kernel());
        }
        Ok(result)
    }

    fn has_program(&self) -> bool {
        Presence::exists(&end_name(self.number, false))
    }

    /// 터미널을 쥔 채로 `work`를 한다 ([`roster::quietly`]).
    pub(super) fn quietly(&self, work: impl FnOnce()) {
        let _grip = self.block.hold().ok();
        work();
    }

    pub(super) fn state(&self) -> Option<State> {
        self.work(|line| *line.state).ok()
    }

    pub(super) fn set(&self, settings: Settings) {
        let _ = self.work(|line| line.set(settings));
    }

    /// 읽지 않은 것을 돌려놓는다.
    pub(super) fn put_back(&self, bytes: &[u8]) {
        let _ = self.work(|line| line.put_back(bytes));
    }
}

/// 연 터미널의 한쪽.
pub(super) struct End {
    shared: Arc<Shared>,
    /// 이것이 살아 있는 동안 이쪽이 있는 것이다. 버릴 때만 비운다.
    presence: Option<Presence>,
    master: bool,
}

impl End {
    /// 새 터미널을 만들고 그 주인 쪽을 연다.
    pub(super) fn create(user: u32, born: u32) -> Result<Self, Errno> {
        for number in 1..MOST {
            let (block, fresh) = Block::create(&name(number), SIZE).map_err(errno)?;
            if !fresh {
                continue;
            }
            let shared = Shared::over(number, block)?;
            let presence = {
                let grip = shared.block.hold().map_err(errno)?;
                let presence = Presence::new(&end_name(number, true)).map_err(errno)?;
                let mut state = State::default();
                state.locked = true;
                (state.user, state.owner_group, state.mode) = (user, 5, 0o620);
                state.born = born;
                grip.write(0, &state.encode());
                presence
            };
            return Ok(Self {
                shared: Arc::new(shared),
                presence: Some(presence),
                master: true,
            });
        }
        Err(Errno::ENOSPC)
    }

    /// 프로그램 쪽을 연다. 주인이 떠났거나 아직 잠겨 있으면 `EIO`다.
    pub(super) fn open(number: u32) -> Result<Self, Errno> {
        let shared = Shared::existing(number).ok_or(Errno::ENOENT)?;
        let presence = shared.work(|line| {
            if line.state.hung_up || line.state.locked {
                return Err(Errno::EIO);
            }
            if line.state.exclusive {
                return Err(Errno::EBUSY);
            }
            line.state.opens = line.state.opens.wrapping_add(1).max(1);
            Presence::new(&end_name(number, false)).map_err(errno)
        })??;
        Ok(Self {
            shared: Arc::new(shared),
            presence: Some(presence),
            master: false,
        })
    }

    pub(super) fn adopt(passed: &Passed) -> Result<Self, Errno> {
        let Passed::Terminal {
            section,
            end,
            number,
            master,
        } = passed
        else {
            return Err(Errno::EBADF);
        };
        let own = |handle: u64| process::adopt_handle(handle).ok_or(Errno::EBADF);
        let (section, end) = (own(*section)?, own(*end)?);
        let block = Block::adopt(&name(*number), section, SIZE).map_err(errno)?;
        Ok(Self {
            shared: Arc::new(Shared::over(*number, block)?),
            presence: Some(Presence::adopt(end)),
            master: *master,
        })
    }

    pub(super) fn shared(&self) -> Arc<Shared> {
        Arc::clone(&self.shared)
    }

    /// 프로그램 쪽을 연 것이 있었는데 이제 없다.
    fn is_abandoned(&self, state: &State) -> bool {
        state.opens != 0 && !self.shared.has_program()
    }
}

impl Drop for End {
    fn drop(&mut self) {
        // 있는지 보는 쪽이 뮤텍스를 쥐고 보므로, 떠나는 것도 쥐고 한다. 주인이 떠났으면 다음 `work`가 알아채 세션에 알린다.
        {
            let _grip = self.shared.block.hold().ok();
            self.presence = None;
        }
        let _ = self.shared.work(|_| ());
        for bell in &self.shared.bells {
            bell.ring();
        }
    }
}

impl File for End {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Errno> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let master = self.master;
        self.shared.work(|line| {
            if master {
                return match line.take_output(buffer) {
                    Some(count) => Ok(count),
                    None if self.is_abandoned(line.state) => Err(Errno::EIO),
                    None => Err(Errno::EAGAIN),
                };
            }
            if line.state.hung_up {
                return Ok(0);
            }
            line.read(buffer).ok_or(Errno::EAGAIN)
        })?
    }

    fn write(&mut self, bytes: &[u8]) -> Result<usize, Errno> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let master = self.master;
        let (count, signals, group) = self.shared.work(|line| {
            if master {
                let (count, signals) = line.receive(bytes);
                return Ok((count, signals, line.state.group));
            }
            if line.state.hung_up {
                return Err(Errno::EIO);
            }
            Ok((line.write(bytes), Vec::new(), 0))
        })??;
        for signal in signals {
            let _ = roster::signal_group(group, signal, &Info::from_kernel(), 0, None);
        }
        if count == 0 {
            return Err(Errno::EAGAIN);
        }
        Ok(count)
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
        if self.master {
            return Ok(master_status());
        }
        let state = self.shared.state().ok_or(Errno::EIO)?;
        Ok(status(self.shared.number, &state))
    }

    fn ready(&mut self) -> Ready {
        let master = self.master;
        self.shared
            .work(|line| {
                if master {
                    Ready {
                        // 프로그램 쪽이 닫힌 것은 [`File::hang_up`]이 알린다.
                        read: line.has_output(),
                        write: line.can_receive(),
                    }
                } else {
                    Ready {
                        read: line.state.hung_up || line.is_ready(),
                        write: line.state.hung_up || line.has_room(),
                    }
                }
            })
            .unwrap_or(Ready {
                read: true,
                write: true,
            })
    }

    fn hang_up(&mut self) -> u16 {
        /// `POLLERR`, `POLLHUP`.
        const FAILED: u16 = 0x8;
        const HUNG_UP: u16 = 0x10;
        let master = self.master;
        self.shared
            .work(|line| {
                if master {
                    u16::from(self.is_abandoned(line.state)) * HUNG_UP
                } else {
                    u16::from(line.state.hung_up) * (HUNG_UP | FAILED)
                }
            })
            .unwrap_or(HUNG_UP)
    }

    fn pause(&self) -> Option<Box<dyn Pause>> {
        let bell = |index: usize| self.shared.bells[index].try_clone().ok();
        let (read, write) = if self.master {
            (PRINTED, TYPE_ROOM)
        } else {
            (TYPED, PRINT_ROOM)
        };
        Some(Box::new(Waiting {
            read: bell(read)?,
            write: bell(write)?,
        }))
    }

    fn edges(&self) -> u64 {
        self.shared.state().map_or(0, |state| {
            u64::from(if self.master { state.sent } else { state.fed })
        })
    }

    fn may_block(&self) -> bool {
        true
    }

    fn pass(&self) -> Result<Passed, Errno> {
        let give = |handle| {
            process::inheritable(handle)
                .map(|handle| handle.into_raw_handle() as usize as u64)
                .map_err(|_| Errno::EBADF)
        };
        let presence = self.presence.as_ref().ok_or(Errno::EBADF)?;
        let section = give(self.shared.block.section())?;
        let end = give(presence.handle()).inspect_err(|_| {
            drop(process::adopt_handle(section));
        })?;
        Ok(Passed::Terminal {
            section,
            end,
            number: self.shared.number,
            master: self.master,
        })
    }

    fn terminal(&self) -> Option<Arc<dyn Terminal>> {
        Some(Arc::new(View {
            shared: self.shared(),
            master: self.master,
        }))
    }

    fn is_terminal(&self) -> bool {
        true
    }

    fn terminal_size(&self) -> Option<(u16, u16)> {
        self.shared
            .state()
            .map(|state| (state.size[0], state.size[1]))
    }

    fn entries(&mut self) -> Result<Vec<Entry>, Errno> {
        Err(Errno::ENOTDIR)
    }

    fn truncate(&mut self, _length: u64) -> Result<(), Errno> {
        Err(Errno::EINVAL)
    }

    fn again(&self, _options: Open) -> Result<Box<dyn File + Send>, Errno> {
        End::open(self.shared.number).map(|end| Box::new(end) as Box<dyn File + Send>)
    }
}

struct Waiting {
    read: Bell,
    write: Bell,
}

impl Pause for Waiting {
    fn wait(&self, writing: bool, limit: Duration) {
        if writing { &self.write } else { &self.read }.wait(limit);
    }
}

/// 터미널의 설정과 앞쪽 작업을 다루는 손잡이. 쪽이 있다는 표시는 쥐지 않는다.
struct View {
    shared: Arc<Shared>,
    master: bool,
}

impl Terminal for View {
    fn number(&self) -> u32 {
        self.shared.number
    }

    fn is_master(&self) -> bool {
        self.master
    }

    fn state(&self) -> Option<State> {
        self.shared.state()
    }

    fn change(&self, work: &mut dyn FnMut(&mut Line<'_>)) -> Result<(), Errno> {
        self.shared.work(|line| work(line))
    }
}

/// 번호로 찾은 터미널. 없으면 `None`이다.
pub(super) fn find(number: u32) -> Option<Arc<dyn Terminal>> {
    let shared = Shared::existing(number)?;
    shared.state().filter(|state| !state.hung_up)?;
    Some(Arc::new(View {
        shared: Arc::new(shared),
        master: false,
    }))
}

/// 지금 있는 터미널들의 번호.
pub(super) fn list() -> Vec<u32> {
    let mut found = Vec::new();
    let mut missing = 0;
    for number in 1..MOST {
        if find(number).is_some() {
            found.push(number);
            missing = 0;
        } else {
            missing += 1;
            if missing >= GAP {
                break;
            }
        }
    }
    found
}

/// 세션의 우두머리가 제 터미널의 주인이 살아 있는지 지켜본다. 주인이 갑자기 죽으면 알려 주는 이가 없다.
pub(super) fn guard(number: u32, session: u32) {
    let Some(shared) = Shared::existing(number) else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name("terminal guard".to_string())
        .stack_size(64 << 10)
        .spawn(move || {
            while shared
                .state()
                .is_some_and(|state| !state.hung_up && state.session == session)
            {
                std::thread::sleep(Duration::from_millis(200));
            }
        });
}

/// `/dev/ptmx`.
pub(super) fn master_status() -> Status {
    Status {
        special: device_number(5, 2),
        ..Status::plain(Kind::Character, 0o666, 21, filesystem::DEVICES)
    }
}

/// `/dev/pts/번호`.
pub(super) fn status(number: u32, state: &State) -> Status {
    Status {
        special: device_number(136 + u64::from(number >> 8), u64::from(number & 0xff)),
        ..Status::plain(
            Kind::Character,
            state.mode,
            u64::from(number) + 3,
            filesystem::TERMINALS,
        )
    }
    .at((i64::from(state.born), 0))
}
