//! 파이프에 멈추지 않고 묻기, 다른 프로세스가 쥔 끝을 얻기.
//!
//! 상속한 파이프 핸들은 부모의 것과 같은 파일 객체를 가리킨다. 겹친 입출력을 쓰지 않는 파일 객체에는 한 번에 한 가지 일만 할 수
//! 있어서, 다른 프로세스가 거기서 읽으며 기다리는 동안에는 "읽을 것이 있는가"를 묻는 것까지 함께 멈춘다. 여기서는 그럴 수 있는
//! 핸들이면 다른 스레드에게 묻게 하고, 답이 제때 오지 않으면 누가 읽으며 기다리는 것(곧, 비어 있는 것)으로 본다.

use std::io;
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::ptr;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE};
use windows_sys::Win32::System::Pipes::PeekNamedPipe;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess, PROCESS_DUP_HANDLE};

use crate::error::Win32Error;

// SAFETY: ntdll이 내보내는 함수의 선언이다. 인자의 뜻은 Windows 드라이버 문서(ZwQueryObject)와 같다.
#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryObject(
        handle: HANDLE,
        class: i32,
        information: *mut core::ffi::c_void,
        length: u32,
        needed: *mut u32,
    ) -> i32;
}

/// 이보다 늦으면 다른 프로세스가 그 파이프에서 읽으며 기다리는 것이다. 보통은 0.1밀리초도 걸리지 않는다.
const LIMIT: Duration = Duration::from_millis(20);

/// 핸들로 할 수 있는 일과, 같은 파일 객체를 가리키는 핸들의 수(모든 프로세스에서). 파일 객체를 건드리지 않아 멈추지 않는다.
fn object(handle: BorrowedHandle<'_>) -> Option<(u32, u32)> {
    // `OBJECT_BASIC_INFORMATION`: 속성, 허락된 일, 핸들의 수, …
    let mut found = [0u32; 14];
    // SAFETY: 살아 있는 핸들이고 `found`는 말한 크기만큼 쓸 수 있다. 필요한 크기는 묻지 않는다.
    let status = unsafe {
        NtQueryObject(
            handle.as_raw_handle(),
            0,
            found.as_mut_ptr().cast(),
            size_of_val(&found) as u32,
            ptr::null_mut(),
        )
    };
    (status >= 0).then_some((found[1], found[2]))
}

/// 그 핸들로 읽을 수 있는가와 쓸 수 있는가.
pub fn access(handle: BorrowedHandle<'_>) -> (bool, bool) {
    object(handle).map_or((false, false), |(access, _)| {
        (access & 1 != 0, access & 2 != 0)
    })
}

/// 파이프에 물은 것의 답.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    /// 읽을 것이 없다.
    Empty,
    /// 읽을 것이 이만큼 있다.
    Data(u32),
    /// 다른 쪽이 모두 닫혔고 읽을 것도 없다.
    Closed,
    /// 담을 수 있는 양과 남은 자리.
    Space(u32, u32),
}

fn look(reader: BorrowedHandle<'_>) -> Found {
    let mut available = 0;
    // SAFETY: 살아 있는 핸들이다. 읽을 버퍼 없이 들어 있는 양만 묻는다.
    let ok = unsafe {
        PeekNamedPipe(
            reader.as_raw_handle(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            &mut available,
            ptr::null_mut(),
        )
    };
    match (ok, available) {
        (0, _) => Found::Closed,
        (_, 0) => Found::Empty,
        (_, count) => Found::Data(count),
    }
}

type Work = Box<dyn FnOnce() + Send>;

/// 쉬고 있는 스레드들.
static IDLE: Mutex<Vec<Sender<Work>>> = Mutex::new(Vec::new());

/// 다른 스레드에서 `work`를 한다. 스레드는 다시 쓴다.
fn elsewhere(work: Work) {
    let idle = || IDLE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut work = work;
    let taken = idle().pop();
    if let Some(worker) = taken {
        match worker.send(work) {
            Ok(()) => {
                return;
            }
            Err(back) => work = back.0,
        }
    }
    let (sender, receiver) = channel::<Work>();
    let own = sender.clone();
    let spawned = std::thread::Builder::new()
        .stack_size(64 << 10)
        .spawn(move || {
            while let Ok(work) = receiver.recv() {
                work();
                IDLE.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(own.clone());
            }
        });
    if spawned.is_ok() {
        let _ = sender.send(work);
    }
}

/// 파이프 하나에 묻는 이. 답이 늦은 물음을 기억해 두고, 그 답이 올 때까지 다시 묻지 않는다.
#[derive(Default)]
pub struct Asker {
    late: Option<Receiver<Found>>,
}

impl Asker {
    /// 읽는 쪽 `reader`에 읽을 것이 있는가.
    pub fn look(&mut self, reader: BorrowedHandle<'_>) -> Found {
        self.ask(reader, look)
    }

    /// 쓰는 쪽 `writer`에서 보아, 읽는 쪽이 모두 닫혔는가.
    pub fn is_broken(&mut self, writer: BorrowedHandle<'_>) -> bool {
        self.ask(writer, |writer| {
            if crate::io::other_side_closed(writer) {
                Found::Closed
            } else {
                Found::Empty
            }
        }) == Found::Closed
    }

    /// 쓰는 쪽 `writer`에서 보아, 담을 수 있는 양과 남은 자리([`crate::io::pipe_space`]). 다른 스레드가 자리를 기다리며
    /// 쓰고 있어 답이 없으면 `None`이다.
    pub fn space(&mut self, writer: BorrowedHandle<'_>) -> Option<(u32, u32)> {
        match self.ask(writer, |writer| match crate::io::pipe_space(writer) {
            Some((all, left)) => Found::Space(all, left),
            None => Found::Closed,
        }) {
            Found::Space(all, left) => Some((all, left)),
            _ => None,
        }
    }

    fn ask(&mut self, reader: BorrowedHandle<'_>, look: fn(BorrowedHandle<'_>) -> Found) -> Found {
        if let Some(late) = &self.late {
            match late.try_recv() {
                Err(TryRecvError::Empty) => return Found::Empty,
                _ => self.late = None,
            }
        }
        if object(reader).is_none_or(|(_, handles)| handles < 2) {
            return look(reader);
        }
        let Ok(copy) = reader.try_clone_to_owned() else {
            return look(reader);
        };
        let (sender, receiver) = channel();
        elsewhere(Box::new(move || {
            let found = look(copy.as_handle());
            drop(copy);
            let _ = sender.send(found);
        }));
        match receiver.recv_timeout(LIMIT) {
            Ok(found) => found,
            Err(_) => {
                self.late = Some(receiver);
                Found::Empty
            }
        }
    }
}

/// 파이프의 번호([`crate::io::pipe_number`]). 다른 프로세스가 읽으며 기다리고 있어 알 수 없으면 `None`이다.
pub fn number(pipe: BorrowedHandle<'_>) -> Option<u64> {
    if object(pipe).is_none_or(|(_, handles)| handles < 2) {
        return crate::io::pipe_number(pipe);
    }
    let copy = pipe.try_clone_to_owned().ok()?;
    let (sender, receiver) = channel();
    elsewhere(Box::new(move || {
        let _ = sender.send(crate::io::pipe_number(copy.as_handle()));
    }));
    receiver.recv_timeout(LIMIT).ok().flatten()
}

/// 프로세스 `owner`가 쥔 핸들 `value`의 복제본. 그쪽의 것은 그대로 둔다.
pub fn borrow_from(owner: u32, value: u64) -> io::Result<OwnedHandle> {
    // SAFETY: 접근 권한과 번호만 주는 호출이다. 실패하면 널이다.
    let process = unsafe { OpenProcess(PROCESS_DUP_HANDLE, 0, owner) };
    if process.is_null() {
        return Err(Win32Error::last().into());
    }
    // SAFETY: 방금 연, 이 값만이 가리키는 핸들이다.
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    let mut copy: HANDLE = ptr::null_mut();
    // SAFETY: 두 프로세스 핸들은 살아 있고 `copy`는 쓸 수 있는 변수다. `value`가 그쪽의 핸들이 아니면 실패한다.
    let ok = unsafe {
        DuplicateHandle(
            process.as_raw_handle(),
            value as usize as HANDLE,
            GetCurrentProcess(),
            &mut copy,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    };
    if ok == 0 {
        return Err(Win32Error::last().into());
    }
    // SAFETY: 방금 만든, 이 값만이 가리키는 핸들이다.
    Ok(unsafe { OwnedHandle::from_raw_handle(copy) })
}

/// 이 프로세스의 핸들 `handle`을 프로세스 `heir`에도 넣어 준다. 그 프로세스 안에서의 값을 돌려준다.
pub fn give_to(heir: u32, handle: BorrowedHandle<'_>) -> io::Result<u64> {
    // SAFETY: 접근 권한과 번호만 주는 호출이다. 실패하면 널이다.
    let process = unsafe { OpenProcess(PROCESS_DUP_HANDLE, 0, heir) };
    if process.is_null() {
        return Err(Win32Error::last().into());
    }
    // SAFETY: 방금 연, 이 값만이 가리키는 핸들이다.
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    let mut copy: HANDLE = ptr::null_mut();
    // SAFETY: 두 프로세스 핸들과 베낄 핸들은 살아 있고 `copy`는 쓸 수 있는 변수다.
    let ok = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            handle.as_raw_handle(),
            process.as_raw_handle(),
            &mut copy,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    };
    if ok == 0 {
        return Err(Win32Error::last().into());
    }
    Ok(copy as usize as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::time::Instant;

    #[test]
    fn a_question_does_not_wait_for_a_reader() {
        let (reader, mut writer) = io::pipe().unwrap();
        let mut asker = Asker::default();
        assert_eq!(asker.look(reader.as_handle()), Found::Empty);
        let mut other = reader.try_clone().unwrap();
        let thread = std::thread::spawn(move || {
            let mut byte = [0];
            other.read_exact(&mut byte).unwrap();
            other
        });
        std::thread::sleep(Duration::from_millis(50));
        let start = Instant::now();
        assert_eq!(asker.look(reader.as_handle()), Found::Empty);
        assert_eq!(asker.look(reader.as_handle()), Found::Empty);
        assert_eq!(number(reader.as_handle()), None);
        assert!(start.elapsed() < Duration::from_secs(1));
        writer.write_all(b"ab").unwrap();
        drop(thread.join().unwrap());
        while !matches!(asker.look(reader.as_handle()), Found::Data(_)) {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(number(reader.as_handle()).is_some());
        drop(writer);
        assert_eq!(asker.look(reader.as_handle()), Found::Data(1));
        (&reader).read_exact(&mut [0]).unwrap();
        assert_eq!(asker.look(reader.as_handle()), Found::Closed);
        let (reader, writer) = io::pipe().unwrap();
        assert!(!Asker::default().is_broken(writer.as_handle()));
        drop(reader);
        assert!(Asker::default().is_broken(writer.as_handle()));
    }

    #[test]
    fn an_end_is_borrowed_by_its_value() {
        let (reader, mut writer) = io::pipe().unwrap();
        let value = reader.as_raw_handle() as usize as u64;
        let copy = borrow_from(std::process::id(), value).unwrap();
        assert_eq!(access(copy.as_handle()), (true, false));
        assert!(access(writer.as_handle()).1);
        writer.write_all(b"x").unwrap();
        let mut byte = [0];
        std::fs::File::from(copy).read_exact(&mut byte).unwrap();
        assert_eq!(&byte, b"x");
        assert!(borrow_from(std::process::id(), 0xFFFF_0004).is_err());
    }
}
