//! 이름 붙은 파이프(FIFO)의 알맹이: 여러 프로세스가 함께 보는 고리 버퍼.
//!
//! Windows의 파이프는 쓰는 쪽이 모두 닫히면 그것으로 끝이고, 이름 붙은 파이프는 한 쌍씩 따로 이어진다. Linux의
//! FIFO는 읽는 쪽 여럿과 쓰는 쪽 여럿이 버퍼 하나를 나눠 쓰고, 쓰는 쪽이 다시 나타나면 이어서 읽는다. 그래서 버퍼를
//! 이름 붙인 섹션에 두고 직접 다룬다.
//!
//! 읽는 쪽과 쓰는 쪽이 있는지는 수를 세지 않고 이름 붙인 이벤트(`…-r`, `…-w`)가 있는지로 안다. 프로세스가 어떻게
//! 죽든 Windows가 핸들을 닫아 주므로 틀리는 일이 없다. 있는지 보려면 그 이벤트를 잠깐 열어야 하므로, 뮤텍스를 쥐고
//! 있을 때만 본다: 그러지 않으면 보는 쪽끼리 서로를 읽는 쪽이나 쓰는 쪽으로 잘못 안다.
//!
//! 섹션의 값은 다른 프로세스가 쓴 것이므로 믿지 않는다: 자리와 길이는 쓸 때마다 다시 확인한다.

use std::io;
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    INVALID_HANDLE_VALUE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    UnmapViewOfFile,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateMutexW, INFINITE, OpenEventW, ReleaseMutex, SYNCHRONIZATION_SYNCHRONIZE,
    SetEvent, WaitForSingleObject,
};

use crate::error::Win32Error;

/// 이름 붙은 파이프의 이름: 파이프 파일이 누구인지([`crate::io::file_identity`])로 정한다. 어느 이름으로 열어도 같은 파이프다.
///
/// Linux 프로그램과 쉘, 쉘의 도구가 모두 이것으로 이름을 짓는다.
pub fn name_of((volume, index): (u64, u64)) -> String {
    format!("{volume:x}-{index:x}")
}

/// 담을 수 있는 바이트의 수 (Linux의 기본값).
pub const CAPACITY: usize = 65_536;
/// 이만큼까지는 한 번에 통째로 쓴다 (`PIPE_BUF`).
pub const ATOMIC: usize = 4096;
/// 머리말: 읽을 자리, 든 양, 읽는 쪽으로 연 횟수, 쓰는 쪽으로 연 횟수 (네 바이트씩).
const HEADER: usize = 16;
const HEAD: usize = 0;
const LENGTH: usize = 1;
const READER_OPENS: usize = 2;
const WRITER_OPENS: usize = 3;

/// 지금 할 수 없는 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    /// 읽을 것이나 쓸 자리가 생길 때까지 기다려야 한다.
    Wait,
    /// 읽는 쪽이 없다.
    Broken,
}

/// 지금 되는 일.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct State {
    /// 읽을 것이 몇 바이트 있는가.
    pub data: usize,
    /// 한 덩어리([`ATOMIC`])를 쓸 자리가 있다.
    pub room: bool,
    pub readers: bool,
    pub writers: bool,
    /// 이것을 연 뒤로 쓰는 쪽이 있었던 적이 있다.
    pub met_writer: bool,
}

/// FIFO를 연 것 하나.
#[derive(Debug)]
pub struct Fifo {
    name: String,
    section: OwnedHandle,
    view: *mut u8,
    mutex: OwnedHandle,
    /// 읽을 것이 생기면, 자리가 나면 오르는 이벤트. 한 번에 하나만 깨우므로 깨어난 쪽이 다음 쪽을 깨운다.
    filled: OwnedHandle,
    drained: OwnedHandle,
    /// 이 핸들이 열려 있는 동안 읽는 쪽(쓰는 쪽)이 있는 것이다.
    reader: Option<OwnedHandle>,
    writer: Option<OwnedHandle>,
    /// 열 때 본, 상대 쪽으로 연 횟수.
    met: u32,
    /// 열 때 상대가 있었다.
    partnered: bool,
}

// SAFETY: 보이는 메모리는 프로세스들이 함께 쓰는 것이고, 모든 접근은 이름 붙인 뮤텍스를 쥐고 한다. 나머지는 핸들이다.
unsafe impl Send for Fifo {}

pub(crate) fn wide(name: &str) -> Vec<u16> {
    name.encode_utf16()
        .filter(|unit| *unit != 0)
        .chain(std::iter::once(0))
        .collect()
}

pub(crate) fn owned(handle: windows_sys::Win32::Foundation::HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() {
        return Err(Win32Error::last().into());
    }
    // SAFETY: 부르는 쪽이 방금 만들거나 연, 우리만 가진 핸들이다.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// `reset`이 거짓이면 한 번에 하나만 깨우고 저절로 내려가는 이벤트다.
pub(crate) fn event(name: &str, manual: bool) -> io::Result<OwnedHandle> {
    let name = wide(name);
    // SAFETY: 이름은 0으로 끝나는 UTF-16이고 부르는 동안 살아 있다. 보안 속성은 기본값(상속하지 않음)이다.
    owned(unsafe { CreateEventW(std::ptr::null(), i32::from(manual), 0, name.as_ptr()) })
}

/// 그런 이름의 이벤트를 누가 쥐고 있는가. 뮤텍스를 쥐고 불러야 한다.
pub(crate) fn held(name: &str) -> bool {
    let name = wide(name);
    // SAFETY: 이름은 0으로 끝나는 UTF-16이고 부르는 동안 살아 있다.
    owned(unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr()) }).is_ok()
}

/// 뮤텍스를 쥐고 있는 동안. 사라질 때 푼다. 그동안 이 프로세스는 멈춰 세워지지 않는다: 풀고 나서야 `Busy`가 버려진다.
pub(crate) struct Held<'a>(&'a OwnedHandle, crate::shared::Busy);

impl Drop for Held<'_> {
    fn drop(&mut self) {
        // SAFETY: 살아 있는 뮤텍스 핸들이고, 이 값은 만든 스레드에서만 산다(스레드 사이로 옮기지 않는다).
        unsafe {
            ReleaseMutex(self.0.as_raw_handle());
        }
    }
}

pub(crate) fn hold(mutex: &OwnedHandle) -> io::Result<Held<'_>> {
    hold_within(mutex, INFINITE)?.ok_or_else(|| io::ErrorKind::TimedOut.into())
}

/// `limit`밀리초 안에 쥐지 못하면 `None`이다.
pub(crate) fn hold_within(mutex: &OwnedHandle, limit: u32) -> io::Result<Option<Held<'_>>> {
    let busy = crate::shared::busy();
    // SAFETY: 살아 있는 뮤텍스 핸들이다. 쥔 프로세스가 죽었으면 `WAIT_ABANDONED`로 넘겨받는다: 든 값은 쓸 때마다
    // 확인하므로 그대로 이어 쓴다.
    match unsafe { WaitForSingleObject(mutex.as_raw_handle(), limit) } {
        WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Some(Held(mutex, busy))),
        WAIT_TIMEOUT => Ok(None),
        _ => Err(Win32Error::last().into()),
    }
}

pub(crate) fn set(event: &OwnedHandle) {
    // SAFETY: 살아 있는 이벤트 핸들이다.
    unsafe {
        SetEvent(event.as_raw_handle());
    }
}

impl Fifo {
    /// `name`은 그 FIFO에만 있는 이름이다 (볼륨과 파일 번호). `reader`와 `writer`는 이쪽이 이미 쥔 핸들이다: 부모에게서
    /// 물려받은 것이면 그것을, 새로 여는 것이면 `None`을 준다.
    fn attach(
        name: &str,
        reader: Option<OwnedHandle>,
        writer: Option<OwnedHandle>,
    ) -> io::Result<Self> {
        let path = |tag: &str| format!("Local\\zacosh-fifo-{name}-{tag}");
        let mutex = wide(&path("m"));
        // SAFETY: 이름은 0으로 끝나는 UTF-16이고 부르는 동안 살아 있다. 처음부터 쥐지는 않는다.
        let mutex = owned(unsafe { CreateMutexW(std::ptr::null(), 0, mutex.as_ptr()) })?;
        let section = wide(&path("s"));
        // SAFETY: 이름은 위와 같다. 파일 핸들 자리의 값은 "쪽 파일로 받친다"는 뜻의 약속된 값이다. 새 섹션은 0으로
        // 채워져 있다: 빈 FIFO다.
        let section = owned(unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                std::ptr::null(),
                0x04,
                0,
                (HEADER + CAPACITY) as u32,
                section.as_ptr(),
            )
        })?;
        let (filled, drained) = (event(&path("f"), false)?, event(&path("d"), false)?);
        // SAFETY: 방금 얻은 섹션이다. 이 이름의 섹션은 모두 같은 크기로 만들고, 더 작은 것이면 붙이기가 실패한다.
        let view = unsafe {
            MapViewOfFile(
                section.as_raw_handle(),
                FILE_MAP_ALL_ACCESS,
                0,
                0,
                HEADER + CAPACITY,
            )
        };
        if view.Value.is_null() {
            return Err(Win32Error::last().into());
        }
        Ok(Self {
            name: name.to_string(),
            section,
            view: view.Value.cast(),
            mutex,
            filled,
            drained,
            reader,
            writer,
            met: 0,
            partnered: true,
        })
    }

    /// 연다. 기다리지 않는다: 상대가 올 때까지 기다려야 하는지는 [`Fifo::is_met`]로 본다. `needs_reader`면 읽는 쪽이
    /// 없을 때 [`Blocked::Broken`]이다 (`O_WRONLY | O_NONBLOCK`).
    pub fn open(
        name: &str,
        read: bool,
        write: bool,
        needs_reader: bool,
    ) -> io::Result<Result<Self, Blocked>> {
        let mut fifo = Self::attach(name, None, None)?;
        let path = |tag: &str| format!("Local\\zacosh-fifo-{name}-{tag}");
        {
            let held_now = hold(&fifo.mutex)?;
            let (readers, writers) = (held(&path("r")), held(&path("w")));
            if needs_reader && !readers {
                return Ok(Err(Blocked::Broken));
            }
            let add = |index: usize| fifo.word(index).fetch_add(1, Ordering::Relaxed);
            let mut kept = (None, None);
            if read {
                kept.0 = Some(event(&path("r"), true)?);
                add(READER_OPENS);
            }
            if write {
                kept.1 = Some(event(&path("w"), true)?);
                add(WRITER_OPENS);
            }
            let (met, partnered) = if read {
                (fifo.word(WRITER_OPENS).load(Ordering::Relaxed), writers)
            } else {
                (fifo.word(READER_OPENS).load(Ordering::Relaxed), readers)
            };
            drop(held_now);
            (fifo.reader, fifo.writer) = kept;
            fifo.met = met;
            fifo.partnered = partnered || read && write;
        }
        set(&fifo.filled);
        set(&fifo.drained);
        Ok(Ok(fifo))
    }

    /// 부모가 물려준 핸들로 다시 붙인다. `section`은 버퍼가 그사이에 사라지지 않게 쥐고 온 것이다.
    pub fn adopt(
        name: &str,
        section: OwnedHandle,
        reader: Option<OwnedHandle>,
        writer: Option<OwnedHandle>,
    ) -> io::Result<Self> {
        let fifo = Self::attach(name, reader, writer)?;
        drop(section);
        Ok(fifo)
    }

    /// 자식에게 넘길 것들: (버퍼, 읽는 쪽, 쓰는 쪽).
    pub fn handles(
        &self,
    ) -> (
        BorrowedHandle<'_>,
        Option<BorrowedHandle<'_>>,
        Option<BorrowedHandle<'_>>,
    ) {
        (
            self.section.as_handle(),
            self.reader.as_ref().map(AsHandle::as_handle),
            self.writer.as_ref().map(AsHandle::as_handle),
        )
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    fn word(&self, index: usize) -> &AtomicU32 {
        debug_assert!(index < HEADER / 4);
        // SAFETY: 보이는 메모리는 머리말보다 크고 쪽 경계에 맞아 있다. 이 값이 사는 동안 붙어 있다. 여러 프로세스가
        // 함께 쓰므로 원자적으로만 읽고 쓴다.
        unsafe { &*self.view.add(index * 4).cast::<AtomicU32>() }
    }

    /// (읽을 자리, 든 양). 망가진 값이면 비운다. 뮤텍스를 쥐고 불러야 한다.
    fn bounds(&self) -> (usize, usize) {
        let head = self.word(HEAD).load(Ordering::Relaxed) as usize;
        let length = self.word(LENGTH).load(Ordering::Relaxed) as usize;
        if head >= CAPACITY || length > CAPACITY {
            self.word(HEAD).store(0, Ordering::Relaxed);
            self.word(LENGTH).store(0, Ordering::Relaxed);
            return (0, 0);
        }
        (head, length)
    }

    fn exists(&self, tag: &str) -> bool {
        held(&format!("Local\\zacosh-fifo-{}-{tag}", self.name))
    }

    /// 여는 일이 끝났는가: 열 때 상대가 있었거나, 그 뒤로 누가 상대 쪽으로 열었다(벌써 닫았어도 된다).
    pub fn is_met(&self) -> bool {
        let opens = if self.reader.is_some() {
            WRITER_OPENS
        } else {
            READER_OPENS
        };
        self.partnered || self.word(opens).load(Ordering::Relaxed) != self.met
    }

    pub fn state(&self) -> State {
        let Ok(_held) = hold(&self.mutex) else {
            return State::default();
        };
        let (_, length) = self.bounds();
        let writers = self.writer.is_some() || self.exists("w");
        State {
            data: length,
            room: CAPACITY - length >= ATOMIC,
            readers: self.reader.is_some() || self.exists("r"),
            writers,
            met_writer: writers || self.is_met(),
        }
    }

    /// 읽는다. 기다리지 않는다. 쓰는 쪽이 없고 든 것도 없으면 0이다.
    pub fn read(&self, buffer: &mut [u8]) -> io::Result<Result<usize, Blocked>> {
        if buffer.is_empty() {
            return Ok(Ok(0));
        }
        let _held = hold(&self.mutex)?;
        let (head, length) = self.bounds();
        if length == 0 {
            if self.writer.is_some() || self.exists("w") {
                return Ok(Err(Blocked::Wait));
            }
            // 함께 기다리던 다른 쪽도 끝을 보게 한다.
            set(&self.filled);
            return Ok(Ok(0));
        }
        let count = length.min(buffer.len());
        let first = count.min(CAPACITY - head);
        // SAFETY: `head < CAPACITY`, `count <= CAPACITY`를 확인했고 고리의 끝에서 둘로 나눴으므로 두 조각 모두 자료 칸
        // 안이다. `buffer`는 `count`바이트 이상이다. 뮤텍스를 쥐고 있다.
        unsafe {
            let data = self.view.add(HEADER);
            std::ptr::copy_nonoverlapping(data.add(head), buffer.as_mut_ptr(), first);
            std::ptr::copy_nonoverlapping(data, buffer.as_mut_ptr().add(first), count - first);
        }
        self.word(HEAD)
            .store(((head + count) % CAPACITY) as u32, Ordering::Relaxed);
        self.word(LENGTH)
            .store((length - count) as u32, Ordering::Relaxed);
        set(&self.drained);
        if length > count {
            set(&self.filled);
        }
        Ok(Ok(count))
    }

    /// 쓴다. 기다리지 않는다. [`ATOMIC`]까지는 통째로만 쓰고, 그보다 길면 들어가는 만큼 쓴다.
    pub fn write(&self, bytes: &[u8]) -> io::Result<Result<usize, Blocked>> {
        let _held = hold(&self.mutex)?;
        if self.reader.is_none() && !self.exists("r") {
            set(&self.drained);
            return Ok(Err(Blocked::Broken));
        }
        let (head, length) = self.bounds();
        let room = CAPACITY - length;
        if room == 0 || bytes.len() <= ATOMIC && room < bytes.len() {
            return Ok(Err(Blocked::Wait));
        }
        let count = room.min(bytes.len());
        let tail = (head + length) % CAPACITY;
        let first = count.min(CAPACITY - tail);
        // SAFETY: `tail < CAPACITY`, `count <= CAPACITY - length`이고 고리의 끝에서 둘로 나눴으므로 두 조각 모두 빈 자료
        // 칸 안이다. `bytes`는 `count`바이트 이상이다. 뮤텍스를 쥐고 있다.
        unsafe {
            let data = self.view.add(HEADER);
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.add(tail), first);
            std::ptr::copy_nonoverlapping(bytes.as_ptr().add(first), data, count - first);
        }
        self.word(LENGTH)
            .store((length + count) as u32, Ordering::Relaxed);
        set(&self.filled);
        if room - count >= ATOMIC {
            set(&self.drained);
        }
        Ok(Ok(count))
    }

    /// 기다리는 손잡이. FIFO를 잠그지 않고 기다릴 수 있게 따로 준다.
    pub fn waiter(&self) -> io::Result<Waiter> {
        Ok(Waiter {
            filled: self.filled.try_clone()?,
            drained: self.drained.try_clone()?,
        })
    }
}

impl Drop for Fifo {
    fn drop(&mut self) {
        // 먼저 떠난 뒤에 깨운다: 깨어난 쪽이 이쪽이 없는 것을 보아야 한다. 뮤텍스를 쥐고 닫아야 그사이에 있는지 보던
        // 쪽이 깨울 신호를 놓치지 않는다.
        {
            let _held = hold(&self.mutex);
            self.reader = None;
            self.writer = None;
        }
        set(&self.filled);
        set(&self.drained);
        // SAFETY: `attach`에서 붙인 주소이고 한 번만 뗀다.
        unsafe {
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.view.cast(),
            });
        }
    }
}

/// FIFO에 일이 생기기를 기다리는 손잡이.
#[derive(Debug)]
pub struct Waiter {
    filled: OwnedHandle,
    drained: OwnedHandle,
}

impl Waiter {
    /// 자리가 나거나(`room`) 읽을 것이 생겼을 수 있을 때까지, 길어도 `limit`만큼 기다린다. 상대가 갑자기 죽으면 알려
    /// 주는 이가 없으므로 `limit`은 짧아야 한다.
    pub fn wait(&self, room: bool, limit: Duration) {
        let event = if room { &self.drained } else { &self.filled };
        // SAFETY: 살아 있는 이벤트 핸들이다.
        unsafe {
            WaitForSingleObject(
                event.as_raw_handle(),
                limit.as_millis().clamp(1, 1000) as u32,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(tag: &str) -> String {
        format!("test-{}-{tag}", std::process::id())
    }

    fn open(name: &str, read: bool, write: bool) -> Fifo {
        Fifo::open(name, read, write, false).unwrap().unwrap()
    }

    #[test]
    fn a_writer_without_a_reader_is_refused_when_asked() {
        let name = name("alone");
        assert_eq!(
            Fifo::open(&name, false, true, true).unwrap().unwrap_err(),
            Blocked::Broken
        );
        let reader = open(&name, true, false);
        assert!(!reader.is_met() && !reader.state().met_writer);
        let writer = Fifo::open(&name, false, true, true).unwrap().unwrap();
        assert!(reader.is_met() && writer.is_met());
        drop(writer);
        // 벌써 닫았어도 만난 것이다.
        assert!(reader.is_met() && !reader.state().writers && reader.state().met_writer);
    }

    #[test]
    fn bytes_wait_for_a_reader_and_the_end_comes_with_the_last_writer() {
        let name = name("order");
        let reader = open(&name, true, false);
        let (one, two) = (open(&name, false, true), open(&name, false, true));
        let mut buffer = [0; 16];
        assert_eq!(reader.read(&mut buffer).unwrap(), Err(Blocked::Wait));
        assert_eq!(one.write(b"one").unwrap(), Ok(3));
        assert_eq!(two.write(b"two").unwrap(), Ok(3));
        drop(one);
        assert_eq!(reader.read(&mut buffer[..4]).unwrap(), Ok(4));
        assert_eq!(reader.read(&mut buffer[4..]).unwrap(), Ok(2));
        assert_eq!(&buffer[..6], b"onetwo");
        assert_eq!(reader.read(&mut buffer).unwrap(), Err(Blocked::Wait));
        drop(two);
        assert_eq!(reader.read(&mut buffer).unwrap(), Ok(0));
        // 쓰는 쪽이 다시 오면 이어서 읽는다.
        let again = open(&name, false, true);
        assert_eq!(again.write(b"x").unwrap(), Ok(1));
        assert_eq!(reader.read(&mut buffer).unwrap(), Ok(1));
        drop(reader);
        assert_eq!(again.write(b"x").unwrap(), Err(Blocked::Broken));
    }

    #[test]
    fn short_writes_are_whole_and_the_ring_goes_round() {
        let name = name("ring");
        let (reader, writer) = (open(&name, true, false), open(&name, false, true));
        let block: Vec<u8> = (0..CAPACITY - 100).map(|index| index as u8).collect();
        assert_eq!(writer.write(&block).unwrap(), Ok(block.len()));
        assert_eq!(writer.write(&[1; 101]).unwrap(), Err(Blocked::Wait));
        assert!(!writer.state().room);
        // 긴 것은 들어가는 만큼만.
        assert_eq!(writer.write(&[7; ATOMIC + 1]).unwrap(), Ok(100));
        assert_eq!(writer.write(&[1]).unwrap(), Err(Blocked::Wait));
        let mut out = vec![0; CAPACITY];
        assert_eq!(reader.read(&mut out[..1000]).unwrap(), Ok(1000));
        assert_eq!(writer.write(&[9; 900]).unwrap(), Ok(900));
        assert_eq!(reader.read(&mut out[1000..]).unwrap(), Ok(CAPACITY - 1000));
        assert_eq!(out[..block.len()], block[..]);
        assert_eq!(out[block.len()..], [7; 100]);
        assert_eq!(reader.read(&mut out).unwrap(), Ok(900));
        assert!(out[..900].iter().all(|byte| *byte == 9));
    }

    #[test]
    fn what_was_written_stays_while_anyone_holds_the_fifo() {
        let name = name("stay");
        let writer = open(&name, true, true);
        assert!(writer.is_met());
        assert_eq!(writer.write(b"kept").unwrap(), Ok(4));
        let (section, reader, ends) = writer.handles();
        let copy = |handle: BorrowedHandle<'_>| handle.try_clone_to_owned().unwrap();
        let child = Fifo::adopt(&name, copy(section), reader.map(copy), ends.map(copy)).unwrap();
        drop(writer);
        let mut buffer = [0; 8];
        assert_eq!(child.read(&mut buffer).unwrap(), Ok(4));
        assert_eq!(child.read(&mut buffer).unwrap(), Err(Blocked::Wait));
        drop(child);
        // 모두 닫으면 버퍼도 사라진다.
        assert_eq!(open(&name, true, false).state().data, 0);
    }

    #[test]
    fn broken_numbers_empty_the_fifo() {
        let name = name("broken");
        let fifo = open(&name, true, true);
        fifo.write(b"abc").unwrap().unwrap();
        fifo.word(HEAD).store(u32::MAX, Ordering::Relaxed);
        assert_eq!(fifo.read(&mut [0; 8]).unwrap(), Err(Blocked::Wait));
        fifo.word(LENGTH).store(u32::MAX, Ordering::Relaxed);
        assert_eq!(fifo.write(b"d").unwrap(), Ok(1));
        assert_eq!(fifo.read(&mut [0; 8]).unwrap(), Ok(1));
    }

    #[test]
    fn a_waiter_wakes_when_something_is_written() {
        let name = name("wake");
        let (reader, writer) = (open(&name, true, false), open(&name, false, true));
        let waiter = reader.waiter().unwrap();
        waiter.wait(false, Duration::from_millis(1));
        waiter.wait(false, Duration::from_millis(1));
        let started = std::time::Instant::now();
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            writer.write(b"x").unwrap().unwrap();
            writer
        });
        waiter.wait(false, Duration::from_millis(1000));
        assert!(started.elapsed() < Duration::from_millis(700));
        drop(thread.join().unwrap());
    }
}
