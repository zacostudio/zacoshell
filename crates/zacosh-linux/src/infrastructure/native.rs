//! 손님의 메모리를 이 프로세스의 주소 공간에 두고, 손님 코드를 그대로 실행한다.

use std::cell::{Cell, RefCell};
use std::io;
use std::sync::Mutex;

use zacosh_win32::guest::{self, Arena, Registers, Supervisor};

use crate::domain::errno::Errno;
use crate::domain::layout::{Layout, Range};
use crate::domain::port::{self, Access, FileView, Memory, Repair, Sharing, SystemCalls, Thread};

/// 고정 주소 실행 파일이 올라가는 낮은 구역. Linux의 정적 실행 파일은 `0x400000`에서 시작한다.
const LOW_BASE: u64 = 0x40_0000;
const LOW_SIZES: [u64; 3] = [0x3FC0_0000, 0x1000_0000, 0x400_0000];
/// 그 밖의 모든 것이 놓이는 높은 구역.
const HIGH_BASE: u64 = 0x7E00_0000_0000;
const HIGH_SIZES: [u64; 3] = [0x40_0000_0000, 0x10_0000_0000, 0x1_0000_0000];

pub struct NativeMemory {
    /// 읽다가도 붙인 파일을 고쳐 붙일 수 있어야 한다 ([`Memory::repair`]).
    arenas: RefCell<Vec<Arena>>,
}

/// 손님이 쓸 주소 구역을 예약한다. 프로세스가 시작하자마자 불러야 그 자리가 비어 있다.
pub fn reserve() -> io::Result<(NativeMemory, Layout)> {
    let first = |base: u64, sizes: &[u64]| {
        let mut last = None;
        for size in sizes {
            match Arena::reserve(base, *size) {
                Ok(arena) => return Ok(arena),
                Err(error) => last = Some(error),
            }
        }
        Err(last.unwrap_or_else(|| io::ErrorKind::OutOfMemory.into()))
    };
    let high = first(HIGH_BASE, &HIGH_SIZES)?;
    let range = |arena: &Arena| Range {
        start: arena.base(),
        end: arena.base() + arena.size(),
    };
    let mut arenas = Vec::new();
    // 낮은 구역을 잡지 못해도 옮길 수 있는 프로그램은 실행할 수 있다.
    let low = match first(LOW_BASE, &LOW_SIZES) {
        Ok(arena) => {
            let low = range(&arena);
            arenas.push(arena);
            low
        }
        Err(_) => Range { start: 0, end: 0 },
    };
    let layout = Layout::new(low, range(&high));
    arenas.push(high);
    Ok((
        NativeMemory {
            arenas: RefCell::new(arenas),
        },
        layout,
    ))
}

/// 부모와 똑같은 주소 구역을 예약한다 (`fork`의 자식). 낮은 구역이 비어 있으면(`start == end`) 잡지 않는다.
pub fn reserve_exact(low: Range, high: Range) -> io::Result<(NativeMemory, Layout)> {
    let mut arenas = Vec::new();
    if low.start != low.end {
        arenas.push(Arena::reserve(low.start, low.end - low.start)?);
    }
    arenas.push(Arena::reserve(high.start, high.end - high.start)?);
    Ok((
        NativeMemory {
            arenas: RefCell::new(arenas),
        },
        Layout::new(low, high),
    ))
}

impl NativeMemory {
    fn arena(&mut self, address: u64, length: u64) -> Result<&mut Arena, Errno> {
        let end = address.checked_add(length).ok_or(Errno::ENOMEM)?;
        self.arenas
            .get_mut()
            .iter_mut()
            .find(|arena| arena.base() <= address && end <= arena.base() + arena.size())
            .ok_or(Errno::ENOMEM)
    }

    /// `address`부터 `length`바이트를 건드리지 못했다. 고친 것이 있으면 다시 해 볼 만하다.
    fn mend(&self, address: u64, length: usize, write: bool) -> bool {
        let end = address.saturating_add(length as u64);
        self.arenas
            .borrow_mut()
            .iter_mut()
            .any(|arena| arena.repair_range(address, end, write))
    }

    fn arena_at<T>(&self, address: u64, ask: impl FnOnce(&Arena) -> T) -> Option<T> {
        self.arenas
            .borrow()
            .iter()
            .find(|arena| (arena.base()..arena.base() + arena.size()).contains(&address))
            .map(ask)
    }
}

fn native(access: Access) -> guest::Access {
    guest::Access {
        read: access.read,
        write: access.write,
        execute: access.execute,
    }
}

impl Memory for NativeMemory {
    fn map(&mut self, address: u64, length: u64, access: Access) -> Result<(), Errno> {
        self.arena(address, length)?
            .map(address, length, native(access))
            .map_err(|_| Errno::ENOMEM)
    }

    fn unmap(&mut self, address: u64, length: u64) -> Result<(), Errno> {
        self.arena(address, length)?
            .unmap(address, length)
            .map_err(|_| Errno::EINVAL)
    }

    fn protect(&mut self, address: u64, length: u64, access: Access) -> Result<(), Errno> {
        self.arena(address, length)?
            .protect(address, length, native(access))
            .map_err(|_| Errno::ENOMEM)
    }

    fn read(&self, address: u64, buffer: &mut [u8]) -> Result<(), Errno> {
        if guest::read(address, buffer)
            || self.mend(address, buffer.len(), false) && guest::read(address, buffer)
        {
            Ok(())
        } else {
            Err(Errno::EFAULT)
        }
    }

    fn write(&mut self, address: u64, bytes: &[u8]) -> Result<(), Errno> {
        if guest::write(address, bytes)
            || self.mend(address, bytes.len(), true) && guest::write(address, bytes)
        {
            Ok(())
        } else {
            Err(Errno::EFAULT)
        }
    }

    fn intercept(&mut self, sites: &[u64]) -> Result<(), Errno> {
        if guest::register_system_calls(sites) {
            Ok(())
        } else {
            Err(Errno::EFAULT)
        }
    }

    fn gate(&self) -> Option<u64> {
        guest::fast_gate()
    }

    fn intercepted(&self) -> Vec<u64> {
        guest::system_calls()
    }

    fn inherit(
        &mut self,
        source: u32,
        mappings: &[(u64, u64, Access)],
        sites: &[u64],
        sharings: &[Sharing],
    ) -> Result<(), Errno> {
        let foreign = zacosh_win32::process::Foreign::open(source).map_err(|_| Errno::ESRCH)?;
        for (start, end, access) in mappings {
            if *access == Access::NONE {
                continue;
            }
            // 함께 보거나 파일을 붙인 자리는 베끼지 않는다.
            let mut at = *start;
            let shared = sharings
                .iter()
                .filter(|one| one.start < *end && *start < one.end)
                .map(|one| (one.start, one.end))
                .chain(std::iter::once((*end, *end)));
            for (stop, next) in shared {
                if at < stop {
                    let length = stop - at;
                    self.map(at, length, Access::READ_WRITE)?;
                    if !guest::pull(&foreign, at, length) {
                        return Err(Errno::EFAULT);
                    }
                    if *access != Access::READ_WRITE {
                        self.protect(at, length, *access)?;
                    }
                }
                at = at.max(next);
            }
        }
        for arena in self.arenas.get_mut() {
            let (low, high) = (arena.base(), arena.base() + arena.size());
            let ours: Vec<guest::Sharing> = sharings
                .iter()
                .filter(|one| low <= one.start && one.end <= high)
                .map(|one| guest::Sharing {
                    start: one.start,
                    end: one.end,
                    access: native(one.access),
                    offset: one.offset,
                    writable: one.writable,
                    private: one.private,
                    name: one.name.clone(),
                    value: one.value,
                })
                .collect();
            arena.adopt(&foreign, &ours).map_err(|_| Errno::ENOMEM)?;
        }
        guest::adopt_system_calls(sites);
        Ok(())
    }

    fn map_shared(
        &mut self,
        address: u64,
        length: u64,
        access: Access,
        name: &str,
    ) -> Result<(), Errno> {
        self.arena(address, length)?
            .map_section(
                address,
                length,
                &format!("Local\\zacosh-{name}"),
                length,
                0,
                native(access),
            )
            .map_err(|_| Errno::ENOMEM)
    }

    fn map_file(
        &mut self,
        address: u64,
        length: u64,
        access: Access,
        view: FileView,
    ) -> Result<(), Errno> {
        let backing = view
            .backing
            .downcast::<guest::Backing>()
            .map_err(|_| Errno::ENODEV)?;
        self.arena(address, length)?
            .map_file(
                address,
                length,
                guest::FileView {
                    backing: std::sync::Arc::from(backing),
                    offset: view.offset,
                    writable: view.writable,
                    private: view.private,
                },
                native(access),
            )
            .map_err(|error| match Errno::from_io(&error) {
                Errno::EACCES => Errno::EACCES,
                _ => Errno::ENOMEM,
            })
    }

    fn map_again(&mut self, address: u64, to: u64, length: u64) -> Result<bool, Errno> {
        // 두 자리는 언제나 같은 구역이다: 새 자리는 높은 구역에서 고르고, 낮은 구역에는 프로그램만 있다.
        let arena = self.arena(address, zacosh_win32::guest::PAGE)?;
        arena
            .map_again(address, to, length)
            .map_err(|_| Errno::ENOMEM)
    }

    fn sharings(&self) -> Vec<Sharing> {
        self.arenas
            .borrow()
            .iter()
            .flat_map(Arena::sharings)
            .map(|one| Sharing {
                start: one.start,
                end: one.end,
                access: Access {
                    read: one.access.read,
                    write: one.access.write,
                    execute: one.access.execute,
                },
                offset: one.offset,
                writable: one.writable,
                private: one.private,
                name: one.name,
                value: one.value,
            })
            .collect()
    }

    fn shared_key(&self, address: u64) -> Option<String> {
        self.arena_at(address, |arena| arena.key(address))?
    }

    fn is_shared(&self, start: u64, end: u64) -> bool {
        self.arena_at(start, |arena| arena.is_shared(start, end))
            .unwrap_or(false)
    }

    fn is_written(&self, identity: (u64, u64)) -> bool {
        self.arenas
            .borrow()
            .iter()
            .any(|arena| arena.is_written(identity))
    }

    fn is_read_only(&self, start: u64, end: u64) -> bool {
        self.arena_at(start, |arena| arena.is_read_only(start, end))
            .unwrap_or(false)
    }

    fn repair(&mut self, address: u64, write: bool) -> Repair {
        match self
            .arena(address, 1)
            .map(|arena| arena.repair(address, write))
        {
            Ok(guest::Repair::Retry) => Repair::Retry,
            Ok(guest::Repair::Beyond) => Repair::Beyond,
            Ok(guest::Repair::Fault) | Err(_) => Repair::Fault,
        }
    }

    fn flush(&mut self, address: u64, length: u64) -> Result<(), Errno> {
        self.arena(address, length)?
            .flush(address, length)
            .map_err(|_| Errno::EIO)
    }

    fn shed(&mut self, identity: (u64, u64)) -> bool {
        let mut any = false;
        for arena in self.arenas.get_mut() {
            any |= arena.shed(identity);
        }
        any
    }
}

/// 프로그램에게 알려 줄 CPU 기능 비트 (`AT_HWCAP`): `cpuid`의 기본 기능 표.
pub fn hardware() -> u64 {
    u64::from(std::arch::x86_64::__cpuid(1).edx)
}

thread_local! {
    /// 이 스레드의 번호 (Linux의 tid).
    static ID: Cell<u32> = const { Cell::new(0) };
}

struct Bridge {
    calls: Box<dyn SystemCalls>,
}

struct Cpu<'a, 'f>(&'a mut Registers<'f>);

impl Thread for Cpu<'_, '_> {
    fn registers(&self) -> port::Registers {
        let (general, resume) = self.0.snapshot();
        port::Registers {
            general,
            resume,
            fs_base: self.0.fs_base(),
        }
    }

    fn id(&self) -> u32 {
        ID.get()
    }

    fn fs_base(&self) -> u64 {
        self.0.fs_base()
    }

    fn set_fs_base(&mut self, value: u64) {
        self.0.set_fs_base(value);
    }

    fn spawn(&mut self, id: u32, stack: u64, fs_base: Option<u64>) -> Result<(), Errno> {
        self.0
            .spawn(stack, fs_base, Box::new(move || name_thread(id)))
            .map_err(|_| Errno::EAGAIN)
    }

    fn leave(&mut self) {
        let id = ID.get();
        threads().retain(|(guest, _)| *guest != id);
        self.0.leave();
    }

    fn flags(&self) -> u64 {
        self.0.flags()
    }

    fn restore(&mut self, registers: &port::Registers, flags: u64) {
        self.0.restore(registers.general, registers.resume, flags);
    }

    fn vector_state(&self) -> Vec<u8> {
        self.0.vector_state()
    }

    fn set_vector_state(&mut self, state: &[u8]) -> bool {
        self.0.set_vector_state(state)
    }
}

/// 손님 스레드의 번호와 그 Windows 스레드의 번호.
static THREADS: Mutex<Vec<(u32, u32)>> = Mutex::new(Vec::new());

fn threads() -> std::sync::MutexGuard<'static, Vec<(u32, u32)>> {
    THREADS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn windows_thread(id: u32) -> Option<u32> {
    threads()
        .iter()
        .find(|(guest, _)| *guest == id)
        .map(|(_, windows)| *windows)
}

/// 이 스레드가 손님 스레드 `id`를 돌린다고 적는다.
fn name_thread(id: u32) {
    ID.set(id);
    let mut threads = threads();
    threads.retain(|(guest, _)| *guest != id);
    threads.push((id, guest::current_thread()));
}

/// 다른 스레드를 건드리는 방법 (신호를 전할 때 쓴다).
pub struct NativeKicker;

impl port::Kicker for NativeKicker {
    fn cancel_io(&self, thread: u32) {
        super::windows_host::reading_interrupted();
        if let Some(thread) = windows_thread(thread) {
            guest::cancel_io(thread);
        }
    }

    fn interrupt(&self, thread: u32) {
        if let Some(thread) = windows_thread(thread) {
            guest::interrupt(thread);
        }
    }
}

impl Supervisor for Bridge {
    fn system_call(&self, registers: &mut Registers<'_>) {
        let (number, arguments) = (registers.number(), registers.arguments());
        let result = self
            .calls
            .system_call(number, arguments, &mut Cpu(registers));
        registers.set_result(result);
    }

    fn interrupted(&self, registers: &mut Registers<'_>) {
        self.calls.interrupted(&mut Cpu(registers));
    }

    fn fault(&self, registers: &mut Registers<'_>, signal: u32, address: u64, write: bool) -> u32 {
        self.calls
            .fault(signal, address, write, &mut Cpu(registers))
    }
}

/// 올려 둔 프로그램을 `entry`에서 시작한다. 스택 꼭대기는 `stack`이다. 첫 스레드의 번호는 프로그램이 아는 제 번호다
/// ([`SystemCalls::first_thread`]).
///
/// 프로그램이 끝나면 프로세스도 끝난다. 다른 스레드를 남기고 첫 스레드만 끝났으면 `Ok`로 돌아온다.
pub fn run(calls: Box<dyn SystemCalls>, entry: u64, stack: u64, _id: u32) -> io::Result<()> {
    name_thread(calls.first_thread());
    super::windows_host::step_aside();
    guest::enter(entry, stack, Box::new(Bridge { calls }))
}

/// 부모에게서 옮겨 온 프로그램을 `registers`에서 이어 간다 (`fork`의 자식).
pub fn resume(calls: Box<dyn SystemCalls>, registers: port::Registers, _id: u32) -> io::Result<()> {
    name_thread(calls.first_thread());
    guest::resume(
        registers.general,
        registers.resume,
        registers.fs_base,
        Box::new(Bridge { calls }),
    )
}
