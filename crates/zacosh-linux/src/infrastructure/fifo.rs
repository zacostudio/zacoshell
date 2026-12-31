//! 이름 붙은 파이프(FIFO). 디스크에는 재분석 지점으로 표시한 빈 파일이 있고, 오가는 바이트는 프로세스들이 함께 보는
//! 버퍼([`Fifo`])에 있다. 버퍼의 이름은 그 파일의 볼륨과 번호로 짓는다: 이름을 바꾸거나 하드 링크로 열어도 같은 것이다.

use std::fs;
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsHandle, BorrowedHandle, IntoRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zacosh_win32::fifo::{Blocked, Fifo, Waiter};
use zacosh_win32::process;

use super::windows_host::{Look, errno, status};
use crate::domain::errno::Errno;
use crate::domain::port::{Entry, File, Kind, Passed, Pause, Ready, Status, Whence};

/// 연 FIFO.
pub(super) struct Named {
    fifo: Fifo,
    /// 그 자리의 Windows 경로와, 상태를 알아보려고 열어 둔 것.
    path: String,
    file: Option<fs::File>,
    read: bool,
    write: bool,
}

/// 재분석 지점 자체를 연다.
fn node(native: &str) -> io::Result<fs::File> {
    fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(0x0220_0000)
        .open(native)
}

impl Named {
    /// 연다. 상대를 기다리지는 않는다 ([`File::is_met`]). `needs_reader`면 읽는 쪽이 없을 때 `ENXIO`다.
    pub(super) fn open(
        native: String,
        read: bool,
        write: bool,
        needs_reader: bool,
    ) -> Result<Self, Errno> {
        let file = node(&native).map_err(errno)?;
        let (volume, index) =
            zacosh_win32::io::file_identity(file.as_handle()).map_err(|_| Errno::EIO)?;
        match Fifo::open(&format!("{volume:x}-{index:x}"), read, write, needs_reader) {
            Ok(Ok(fifo)) => Ok(Self {
                fifo,
                path: native,
                file: Some(file),
                read,
                write,
            }),
            Ok(Err(_)) => Err(Errno::ENXIO),
            Err(error) => Err(errno(error)),
        }
    }

    pub(super) fn adopt(passed: &Passed) -> Result<Self, Errno> {
        let Passed::Fifo {
            section,
            reader,
            writer,
            name,
            path,
        } = passed
        else {
            return Err(Errno::EBADF);
        };
        let own = |handle: u64| {
            (handle != 0)
                .then(|| process::adopt_handle(handle))
                .flatten()
        };
        let fifo = Fifo::adopt(
            name,
            own(*section).ok_or(Errno::EBADF)?,
            own(*reader),
            own(*writer),
        )
        .map_err(errno)?;
        Ok(Self {
            fifo,
            path: path.clone(),
            file: node(path).ok(),
            read: *reader != 0,
            write: *writer != 0,
        })
    }
}

impl File for Named {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Errno> {
        if !self.read {
            return Err(Errno::EBADF);
        }
        self.fifo
            .read(buffer)
            .map_err(errno)?
            .map_err(|_| Errno::EAGAIN)
    }

    fn write(&mut self, bytes: &[u8]) -> Result<usize, Errno> {
        if !self.write {
            return Err(Errno::EBADF);
        }
        self.fifo
            .write(bytes)
            .map_err(errno)?
            .map_err(|blocked| match blocked {
                Blocked::Wait => Errno::EAGAIN,
                Blocked::Broken => Errno::EPIPE,
            })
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
        let file = self.file.as_ref().ok_or(Errno::ENOENT)?;
        Ok(status(&self.path, &Look::of(file).map_err(errno)?))
    }

    fn ready(&mut self) -> Ready {
        let state = self.fifo.state();
        Ready {
            read: self.read && state.data,
            write: self.write && state.room,
        }
    }

    fn hang_up(&mut self) -> u16 {
        /// `POLLERR`, `POLLHUP`.
        const FAILED: u16 = 0x8;
        const HUNG_UP: u16 = 0x10;
        let state = self.fifo.state();
        let mut found = 0;
        if self.read && !state.writers && state.met_writer {
            found |= HUNG_UP;
        }
        if self.write && !state.readers {
            found |= FAILED;
        }
        found
    }

    fn pause(&self) -> Option<Box<dyn Pause>> {
        Some(Box::new(Waiting(self.fifo.waiter().ok()?)))
    }

    fn is_met(&self) -> bool {
        self.fifo.is_met()
    }

    fn pass(&self) -> Result<Passed, Errno> {
        let give = |handle: BorrowedHandle<'_>| {
            process::inheritable(handle)
                .map(|handle| handle.into_raw_handle() as usize as u64)
                .map_err(|_| Errno::EBADF)
        };
        let (section, reader, writer) = self.fifo.handles();
        let mut passed = Passed::Fifo {
            section: give(section)?,
            reader: 0,
            writer: 0,
            name: self.fifo.name().to_string(),
            path: self.path.clone(),
        };
        let ends = (reader.map_or(Ok(0), give), writer.map_or(Ok(0), give));
        if let Passed::Fifo { reader, writer, .. } = &mut passed {
            *reader = ends.0.unwrap_or(0);
            *writer = ends.1.unwrap_or(0);
        }
        if ends.0.is_err() || ends.1.is_err() {
            for handle in passed.handles() {
                drop(process::adopt_handle(handle));
            }
            return Err(Errno::EBADF);
        }
        Ok(passed)
    }

    fn may_block(&self) -> bool {
        true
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

    fn truncate(&mut self, _length: u64) -> Result<(), Errno> {
        Err(Errno::EINVAL)
    }
}

struct Waiting(Waiter);

impl Pause for Waiting {
    fn wait(&self, writing: bool, limit: Duration) {
        self.0.wait(writing, limit);
    }
}

/// FIFO 자리를 만든다. 이름이 이미 있으면 `EEXIST`다.
pub(super) fn make(native: &str, kind: Kind) -> Result<(), Errno> {
    let tag = match kind {
        Kind::Pipe => zacosh_win32::io::FIFO_TAG,
        Kind::Socket => zacosh_win32::io::SOCKET_TAG,
        _ => return Err(Errno::EPERM),
    };
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(native)
        .map_err(errno)?;
    if zacosh_win32::io::make_node(file.as_handle(), tag).is_err() {
        // 재분석 지점이 없는 파일 시스템(FAT)이다.
        drop(file);
        let _ = fs::remove_file(native);
        return Err(Errno::EPERM);
    }
    Ok(())
}

// ---- Windows 프로그램에게 넘기기 ----

/// Windows 프로그램의 표준 입출력에는 Windows의 파이프가 있어야 한다. FIFO와 그 파이프 사이를 이 프로세스의 스레드가
/// 옮겨 준다. 이 프로세스는 그 프로그램이 끝날 때까지 대리인으로 남아 있다.
struct Relay {
    child: u32,
    done: Arc<AtomicBool>,
    /// 받아서 아직 다 쓰지 못한 것이 있다.
    busy: Arc<AtomicBool>,
    /// 프로그램이 쓴 것이 남아 있는지 보는 손잡이.
    source: OwnedHandle,
}

static RELAYS: Mutex<Vec<Relay>> = Mutex::new(Vec::new());

fn relays() -> std::sync::MutexGuard<'static, Vec<Relay>> {
    RELAYS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 아직 어느 프로그램의 것인지 모르는 옮김 (프로그램을 띄우기 전에 만든다).
const UNCLAIMED: u32 = 0;
/// 상대가 갑자기 죽었는지 다시 보는 사이.
const LIMIT: Duration = Duration::from_millis(20);

/// `passed`를 표준 입력(`input`)이나 출력으로 쓸 Windows 파이프를 만들고 옮기기 시작한다. 프로그램에게 줄 쪽을 준다.
pub(super) fn relay(passed: &Passed, input: bool) -> Option<OwnedHandle> {
    let copies = duplicate(passed)?;
    let fifo = Named::adopt(&copies).ok()?.fifo;
    let waiter = fifo.waiter().ok()?;
    let (mut reader, mut writer) = io::pipe().ok()?;
    let mut buffer = vec![0; 1 << 16];
    if input {
        let thread = move || {
            loop {
                match fifo.read(&mut buffer) {
                    Ok(Ok(0)) | Err(_) | Ok(Err(Blocked::Broken)) => return,
                    Ok(Ok(count)) => {
                        if writer.write_all(&buffer[..count]).is_err() {
                            return;
                        }
                    }
                    Ok(Err(Blocked::Wait)) => waiter.wait(false, LIMIT),
                }
            }
        };
        std::thread::Builder::new().spawn(thread).ok()?;
        return Some(OwnedHandle::from(reader));
    }
    let source = reader.as_handle().try_clone_to_owned().ok()?;
    let (done, busy) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let (ended, holding) = (Arc::clone(&done), Arc::clone(&busy));
    let thread = move || {
        'all: loop {
            let count = match reader.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(count) => count,
            };
            holding.store(true, Ordering::Release);
            let mut rest = &buffer[..count];
            while !rest.is_empty() {
                match fifo.write(rest) {
                    Ok(Ok(count)) => rest = &rest[count..],
                    Ok(Err(Blocked::Wait)) => waiter.wait(true, LIMIT),
                    // 읽는 쪽이 없다. 파이프를 닫으면 프로그램도 그것을 안다.
                    Ok(Err(Blocked::Broken)) | Err(_) => break 'all,
                }
            }
            holding.store(false, Ordering::Release);
        }
        drop((reader, fifo));
        ended.store(true, Ordering::Release);
    };
    std::thread::Builder::new().spawn(thread).ok()?;
    relays().push(Relay {
        child: UNCLAIMED,
        done,
        busy,
        source,
    });
    Some(OwnedHandle::from(writer))
}

/// 넘기려고 쥔 핸들들을 한 벌 더 만든다. 받은 것은 부르는 쪽이 놓는다.
fn duplicate(passed: &Passed) -> Option<Passed> {
    let copy = |handle: u64| -> Option<u64> {
        let own = process::adopt_handle(handle)?;
        let copy = own.try_clone().ok();
        // 빌린 것이므로 닫지 않고 돌려놓는다.
        let _ = own.into_raw_handle();
        Some(copy?.into_raw_handle() as usize as u64)
    };
    let mut copies = Vec::new();
    for handle in passed.handles() {
        copies.push(copy(handle)?);
    }
    Some(passed.with_handles(&copies))
}

/// 방금 만든 옮김들은 프로그램 `child`의 것이다. 띄우지 못했으면 `None`을 주어 버린다.
pub(super) fn claim(child: Option<u32>) {
    let mut relays = relays();
    match child {
        Some(child) => {
            for relay in relays.iter_mut().filter(|relay| relay.child == UNCLAIMED) {
                relay.child = child;
            }
        }
        None => relays.retain(|relay| relay.child != UNCLAIMED),
    }
}

/// 프로그램 `child`가 끝났다. 쓴 것이 FIFO로 다 갈 때까지 기다린다. 그 프로그램이 띄운 다른 프로그램이 파이프를 쥐고
/// 있으면 끝을 알 수 없으므로, 남은 것이 없고 잠시 조용하면 그만둔다.
pub(super) fn finish(child: u32) {
    const QUIET: Duration = Duration::from_millis(100);
    let mine: Vec<Relay> = {
        let mut relays = relays();
        let (mine, others) = std::mem::take(&mut *relays)
            .into_iter()
            .partition(|relay| relay.child == child);
        *relays = others;
        mine
    };
    for relay in mine {
        let mut since = Instant::now();
        while !relay.done.load(Ordering::Acquire) {
            if relay.busy.load(Ordering::Acquire)
                || zacosh_win32::io::readable_now(relay.source.as_handle())
            {
                since = Instant::now();
            } else if since.elapsed() > QUIET {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
