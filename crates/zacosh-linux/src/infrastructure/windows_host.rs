//! 손님이 보는 파일과 시계를 Windows의 것으로 댄다. 경로는 쉘과 같은 가상 경로다.

use std::fs;
use std::io::{self, IsTerminal, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, IntoRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use zacosh_kernel::domain::{exit_status, vpath};
use zacosh_win32::process::{self, Child, SpawnRequest};

use super::links;

use crate::domain::errno::Errno;
use crate::domain::port::{
    Children, Courier, Ends, Entry, File, Host, Kind, Machine, Mount, Open, Outside, Passed,
    Program, Ready, Running, Socket, Spawn, Status, Waiter, Whence,
};

#[derive(Default)]
pub struct WindowsHost {
    children: Arc<WindowsChildren>,
    /// 자식을 이 프로세스에 묶어 둔 끈들. 이 프로세스가 끝날 때 함께 닫힌다.
    ties: Vec<zacosh_win32::job::JobObject>,
    /// 프로세스(번호와 시작한 때)마다 알아 둔 주인과 실행 파일의 경로. 한 번만 열어 본다.
    known: std::collections::HashMap<(u32, u64), (u32, Option<String>)>,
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
}

/// 신호를 다른 프로세스의 우편함에 넣는다.
struct Mailman;

impl Courier for Mailman {
    fn signal(&self, target: u32, signal: u32) -> bool {
        let letter = exit_status::signal_letter(signal, std::process::id());
        zacosh_win32::mailbox::post(&exit_status::signal_box(target), &letter).is_ok()
    }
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

/// 이 프로세스의 표준 입출력 핸들. 없으면 `None`이다.
fn standard_handle(number: u32) -> Option<BorrowedHandle<'static>> {
    static STREAMS: OnceLock<(io::Stdin, io::Stdout, io::Stderr)> = OnceLock::new();
    let (input, output, error) = STREAMS.get_or_init(|| (io::stdin(), io::stdout(), io::stderr()));
    let (raw, handle) = match number {
        0 => (input.as_raw_handle(), input.as_handle()),
        1 => (output.as_raw_handle(), output.as_handle()),
        _ => (error.as_raw_handle(), error.as_handle()),
    };
    (!raw.is_null() && raw as isize != -1).then_some(handle)
}

fn windows(path: &str) -> String {
    vpath::mounts().to_windows(path)
}

fn errno(error: io::Error) -> Errno {
    Errno::from_io(&error)
}

fn time(time: io::Result<SystemTime>) -> (i64, u32) {
    time.ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or((0, 0), |since| {
            (since.as_secs() as i64, since.subsec_nanos())
        })
}

/// 경로에서 만든 번호. 같은 파일이면 같은 번호가 나온다(대소문자를 가리지 않는다).
fn inode(path: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in path.bytes() {
        let byte = if byte == b'\\' {
            b'/'
        } else {
            byte.to_ascii_lowercase()
        };
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    hash | 1
}

/// 실행할 수 있는 파일인가. Windows의 파일에는 실행 권한이 없어서 첫머리로 알아본다: Linux 프로그램,
/// Windows 프로그램, `#!`로 시작하는 스크립트. 파일마다 열어 보면 느리므로, 프로그램의 이름일 법한 것만 본다
/// (확장자가 없거나 스크립트·프로그램의 확장자).
fn runs(path: &str, length: u64) -> bool {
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
    let Ok(count) = fs::File::open(path).and_then(|mut file| file.read(&mut head)) else {
        return false;
    };
    let head = &head[..count];
    head.starts_with(b"\x7fELF") || head.starts_with(b"MZ") || head.starts_with(b"#!")
}

fn status(path: &str, metadata: &fs::Metadata) -> Status {
    let kind = if metadata.file_type().is_symlink() {
        Kind::Link
    } else if metadata.is_dir() {
        Kind::Directory
    } else {
        Kind::Regular
    };
    let mut permissions = match kind {
        Kind::Regular => 0o644,
        _ => 0o755,
    };
    if kind == Kind::Regular && runs(path, metadata.len()) {
        permissions |= 0o111;
    }
    if metadata.permissions().readonly() {
        permissions &= !0o222;
    }
    Status {
        kind,
        permissions,
        size: if kind == Kind::Directory {
            4096
        } else {
            metadata.len()
        },
        links: 1,
        inode: inode(path),
        device: 2,
        modified: time(metadata.modified()),
        accessed: time(metadata.accessed()),
        changed: time(metadata.modified()),
    }
}

/// 잠금을 두는 자리의 시작. 파일의 내용은 여기까지 오지 않는다.
const LOCK_BASE: u64 = 1 << 62;

struct Regular {
    file: fs::File,
    path: String,
    append: bool,
}

impl File for Regular {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Errno> {
        self.file.read(buffer).map_err(errno)
    }

    fn write(&mut self, bytes: &[u8]) -> Result<usize, Errno> {
        if self.append {
            self.file.seek(SeekFrom::End(0)).map_err(errno)?;
        }
        self.file.write(bytes).map_err(errno)
    }

    fn seek(&mut self, offset: i64, whence: Whence) -> Result<u64, Errno> {
        let to = match whence {
            Whence::Start => SeekFrom::Start(u64::try_from(offset).map_err(|_| Errno::EINVAL)?),
            Whence::Current => SeekFrom::Current(offset),
            Whence::End => SeekFrom::End(offset),
        };
        self.file.seek(to).map_err(|_| Errno::EINVAL)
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
            Err(error) => Err(errno(error)),
        }
    }

    fn write_at(&mut self, offset: u64, bytes: &[u8]) -> Result<usize, Errno> {
        let before = self.file.stream_position().map_err(errno)?;
        let count = self.file.seek_write(bytes, offset);
        self.file.seek(SeekFrom::Start(before)).map_err(errno)?;
        count.map_err(errno)
    }

    fn status(&mut self) -> Result<Status, Errno> {
        let metadata = self.file.metadata().map_err(errno)?;
        Ok(status(&self.path, &metadata))
    }

    fn identity(&self) -> Option<(u64, u64)> {
        zacosh_win32::io::file_identity(self.file.as_handle()).ok()
    }

    fn lock(&mut self, start: u64, length: u64, exclusive: bool) -> Result<(), Errno> {
        // Windows의 잠금은 그 범위의 읽기와 쓰기까지 막는다. 파일의 내용이 닿지 않는 먼 자리를 잠가서
        // Linux처럼 약속으로만 지키는 잠금이 되게 한다.
        match zacosh_win32::io::lock_range(
            self.file.as_handle(),
            LOCK_BASE + start,
            length,
            exclusive,
        ) {
            Ok(true) => Ok(()),
            Ok(false) => Err(Errno::EAGAIN),
            Err(_) => Err(Errno::EINVAL),
        }
    }

    fn unlock(&mut self, start: u64, length: u64) -> Result<(), Errno> {
        zacosh_win32::io::unlock_range(self.file.as_handle(), LOCK_BASE + start, length)
            .map_err(|_| Errno::EINVAL)
    }

    fn pass(&self) -> Result<Passed, Errno> {
        let handle = process::inheritable(self.file.as_handle()).map_err(|_| Errno::EBADF)?;
        Ok(Passed::Regular {
            handle: handle.into_raw_handle() as usize as u64,
            path: self.path.clone(),
            append: self.append,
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
        self.file.set_len(length).map_err(errno)
    }
}

/// 열어 둔 디렉터리. Windows에서는 디렉터리를 파일처럼 열 수 없어서 경로만 쥐고 있는다.
struct Directory {
    path: String,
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
        let metadata = fs::metadata(&self.path).map_err(errno)?;
        Ok(status(&self.path, &metadata))
    }

    fn pass(&self) -> Result<Passed, Errno> {
        Ok(Passed::Directory {
            path: self.path.clone(),
        })
    }

    fn is_terminal(&self) -> bool {
        false
    }

    fn terminal_size(&self) -> Option<(u16, u16)> {
        None
    }

    fn entries(&mut self) -> Result<Vec<Entry>, Errno> {
        let own = inode(&self.path);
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
        for entry in fs::read_dir(&self.path).map_err(errno)? {
            let entry = entry.map_err(errno)?;
            let kind = match entry.file_type() {
                Ok(kind) if kind.is_symlink() => Kind::Link,
                Ok(kind) if kind.is_dir() => Kind::Directory,
                _ => Kind::Regular,
            };
            entries.push(Entry {
                name: vpath::shown_name(&entry.file_name().to_string_lossy()),
                kind,
                inode: inode(&entry.path().to_string_lossy()),
            });
        }
        Ok(entries)
    }

    fn truncate(&mut self, _length: u64) -> Result<(), Errno> {
        Err(Errno::EISDIR)
    }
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

/// 이 프로그램이 터미널의 입력 방식을 바꾸기 전의 모드.
static INPUT_MODE: OnceLock<u32> = OnceLock::new();

/// 터미널의 입력 방식을 바꿨으면 되돌린다. 프로그램이 끝날 때 부른다.
fn restore_terminal() {
    if let Some(saved) = INPUT_MODE.get()
        && let Ok(console) = zacosh_win32::console::Console::open()
    {
        let _ = console.set_input_mode(*saved);
    }
}

/// 물려받은 표준 입출력.
struct Standard {
    number: u32,
}

impl File for Standard {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Errno> {
        if self.number != 0 {
            return Err(Errno::EBADF);
        }
        if buffer.is_empty() {
            return Ok(0);
        }
        if pending().is_empty() {
            // 표준 라이브러리의 버퍼(8KB)만큼 큰 곳에 읽으면 그 버퍼에 남는 것이 없다.
            let mut chunk = vec![0u8; 8192];
            let count = io::stdin().lock().read(&mut chunk).map_err(errno)?;
            pending().extend(&chunk[..count]);
        }
        let mut held = pending();
        let count = buffer.len().min(held.len());
        for (slot, byte) in buffer.iter_mut().zip(held.drain(..count)) {
            *slot = byte;
        }
        Ok(count)
    }

    fn write(&mut self, bytes: &[u8]) -> Result<usize, Errno> {
        // 표준 라이브러리가 콘솔에는 유니코드로 바꿔 쓴다. 모아 두지 않고 바로 내보낸다.
        let result = match self.number {
            1 => {
                let mut out = io::stdout().lock();
                out.write_all(bytes).and_then(|()| out.flush())
            }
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
        Ok(Status {
            kind: if self.is_terminal() {
                Kind::Character
            } else {
                Kind::Pipe
            },
            permissions: 0o620,
            size: 0,
            links: 1,
            inode: u64::from(self.number) + 3,
            device: 5,
            modified: (0, 0),
            accessed: (0, 0),
            changed: (0, 0),
        })
    }

    fn may_block(&self) -> bool {
        true
    }

    fn ready(&mut self) -> Ready {
        Ready {
            read: self.number == 0
                && (!pending().is_empty()
                    || standard_handle(0).is_none_or(zacosh_win32::io::readable_now)),
            write: self.number != 0,
        }
    }

    fn pass(&self) -> Result<Passed, Errno> {
        Ok(Passed::Standard(self.number))
    }

    fn is_terminal(&self) -> bool {
        match self.number {
            0 => io::stdin().is_terminal(),
            1 => io::stdout().is_terminal(),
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

    fn set_terminal_style(&mut self, line: bool, echo: bool, signals: bool) {
        if !self.is_terminal() {
            return;
        }
        let Ok(console) = zacosh_win32::console::Console::open() else {
            return;
        };
        // Linux 프로그램은 터미널이 가상 터미널 순서를 해석한다고 여긴다.
        let _ = console.enable_virtual_terminal();
        if let Ok(saved) = console.set_input_style(line, echo, signals) {
            // 처음 바꿀 때의 모드를 적어 두었다가 끝날 때 되돌린다.
            INPUT_MODE.get_or_init(|| saved);
        }
    }

    fn entries(&mut self) -> Result<Vec<Entry>, Errno> {
        Err(Errno::ENOTDIR)
    }

    fn truncate(&mut self, _length: u64) -> Result<(), Errno> {
        Err(Errno::EINVAL)
    }
}

/// 파이프의 한쪽.
struct Pipe {
    file: fs::File,
    writer: bool,
}

impl File for Pipe {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Errno> {
        if self.writer {
            return Err(Errno::EBADF);
        }
        match self.file.read(buffer) {
            Ok(count) => Ok(count),
            // 쓰는 쪽이 모두 닫혔다: 끝이다.
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(0),
            Err(error) => Err(errno(error)),
        }
    }

    fn write(&mut self, bytes: &[u8]) -> Result<usize, Errno> {
        if !self.writer {
            return Err(Errno::EBADF);
        }
        match self.file.write(bytes) {
            Ok(count) => Ok(count),
            // 읽는 쪽이 모두 닫혔다 (ERROR_NO_DATA, ERROR_BROKEN_PIPE).
            Err(error)
                if error.kind() == io::ErrorKind::BrokenPipe
                    || matches!(error.raw_os_error(), Some(109 | 232)) =>
            {
                Err(Errno::EPIPE)
            }
            Err(error) => Err(errno(error)),
        }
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
        Ok(Status {
            kind: Kind::Pipe,
            permissions: 0o600,
            size: 0,
            links: 1,
            inode: self.file.as_raw_handle() as usize as u64,
            device: 12,
            modified: (0, 0),
            accessed: (0, 0),
            changed: (0, 0),
        })
    }

    fn ready(&mut self) -> Ready {
        Ready {
            read: !self.writer && zacosh_win32::io::readable_now(self.file.as_handle()),
            write: self.writer,
        }
    }

    fn pass(&self) -> Result<Passed, Errno> {
        let handle = process::inheritable(self.file.as_handle()).map_err(|_| Errno::EBADF)?;
        Ok(Passed::Pipe {
            handle: handle.into_raw_handle() as usize as u64,
            writer: self.writer,
        })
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
            kind: Kind::Regular,
            permissions: 0o444,
            size: self.bytes.len() as u64,
            links: 1,
            inode: 3,
            device: 2,
            modified: (0, 0),
            accessed: (0, 0),
            changed: (0, 0),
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

/// 링크 `link`를 대신할 것을 놓는다: 디렉터리를 가리키면 정션, 파일이면 하드 링크(안 되면 복사본).
fn stand_in(pointed: &std::path::Path, link: &str) -> io::Result<()> {
    if !pointed.is_dir() {
        return fs::hard_link(pointed, link).or_else(|_| fs::copy(pointed, link).map(drop));
    }
    // 정션에는 절대 경로를 적는다.
    let absolute = fs::canonicalize(pointed)?;
    let absolute = absolute.to_string_lossy();
    let absolute = absolute.strip_prefix(r"\\?\").unwrap_or(&absolute);
    fs::create_dir(link)?;
    // 0x0200_0000: 디렉터리를 연다. 0x0020_0000: 링크 자체를 연다.
    let made = fs::OpenOptions::new()
        .write(true)
        .custom_flags(0x0200_0000 | 0x0020_0000)
        .open(link)
        .and_then(|directory| {
            zacosh_win32::io::make_junction(directory.as_handle(), absolute)
                .map_err(io::Error::from)
        });
    if made.is_err() {
        let _ = fs::remove_dir(link);
    }
    made
}

/// 장부에만 있던 링크들 가운데 가리키는 것이 생긴 것에 대신할 것을 놓는다. 링크가 링크를 가리킬 수 있어서
/// 더 놓을 것이 없을 때까지 되풀이한다.
fn settle_links() {
    for _ in 0..8 {
        let mut placed = false;
        for (link, target) in links::all() {
            let native = windows(&link);
            if fs::symlink_metadata(&native).is_ok() {
                continue;
            }
            let pointed = if target.starts_with('/') {
                PathBuf::from(windows(&target))
            } else {
                let base = PathBuf::from(&native);
                base.parent()
                    .map(PathBuf::from)
                    .unwrap_or_default()
                    .join(&target)
            };
            if fs::metadata(&pointed).is_ok() && stand_in(&pointed, &native).is_ok() {
                placed = true;
            }
        }
        if !placed {
            break;
        }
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
        let native = windows(path);
        // POSIX 세마포어와 함께 쓰는 메모리의 파일이 놓이는 곳. Linux에는 언제나 있다.
        if options.write && path.starts_with("/dev/shm/") {
            let _ = fs::create_dir_all(windows("/dev/shm"));
        }
        // 이름 풀이 설정: 가상 루트에 파일이 없으면 Windows의 설정으로 만든 것을 보여 준다.
        if !options.write && fs::symlink_metadata(&native).is_err() {
            let text = match path {
                "/etc/resolv.conf" => Some(super::sockets::resolver()),
                "/etc/hosts" => Some(String::from("127.0.0.1 localhost\n::1 localhost\n")),
                _ => None,
            };
            if let Some(text) = text {
                return Ok(Box::new(Made {
                    bytes: text.into_bytes(),
                    at: 0,
                }));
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
                return Ok(Box::new(Directory { path: native }));
            }
            Ok(_) if options.directory => return Err(Errno::ENOTDIR),
            _ => {}
        }
        let file = fs::OpenOptions::new()
            .read(options.read)
            .write(options.write)
            .create(options.create && !options.exclusive)
            .create_new(options.create && options.exclusive)
            .truncate(options.truncate && options.write)
            .open(&native)
            .map_err(errno)?;
        Ok(Box::new(Regular {
            file,
            path: native,
            append: options.append,
        }))
    }

    fn standard(&mut self, number: u32) -> Box<dyn File + Send> {
        let standard = Standard { number };
        // Linux 프로그램은 터미널이 가상 터미널 순서(색, 커서 옮기기)를 해석한다고 여긴다.
        if number == 1
            && standard.is_terminal()
            && let Ok(console) = zacosh_win32::console::Console::open()
        {
            let _ = console.enable_virtual_terminal();
        }
        Box::new(standard)
    }

    fn status(&mut self, path: &str, follow: bool) -> Result<Status, Errno> {
        let native = windows(path);
        let metadata = if follow {
            fs::metadata(&native)
        } else {
            fs::symlink_metadata(&native)
        };
        match metadata {
            // 링크를 대신해 놓아 둔 파일이면 링크라고 답한다 (권한이 없어 진짜 링크를 만들지 못한 것).
            Ok(metadata)
                if !follow
                    && !metadata.file_type().is_symlink()
                    && !links::is_empty()
                    && let Some(target) = links::target_of(path) =>
            {
                Ok(Status {
                    kind: Kind::Link,
                    permissions: 0o777,
                    size: target.len() as u64,
                    ..status(&native, &metadata)
                })
            }
            Ok(metadata) => Ok(status(&native, &metadata)),
            // 아직 없는 곳을 가리키는 링크는 장부에만 있다.
            Err(error)
                if !follow
                    && error.kind() == io::ErrorKind::NotFound
                    && !links::is_empty()
                    && let Some(target) = links::target_of(path) =>
            {
                Ok(Status {
                    kind: Kind::Link,
                    permissions: 0o777,
                    size: target.len() as u64,
                    links: 1,
                    inode: inode(&native),
                    device: 2,
                    modified: (0, 0),
                    accessed: (0, 0),
                    changed: (0, 0),
                })
            }
            // ERROR_CANT_ACCESS_FILE: 유닉스 소켓이 묶인 자리다. 열 수는 없고 있는 것만 안다.
            Err(error) if error.raw_os_error() == Some(1920) => {
                let metadata = fs::symlink_metadata(&native).map_err(errno)?;
                Ok(Status {
                    kind: Kind::Socket,
                    permissions: 0o755,
                    size: 0,
                    ..status(&native, &metadata)
                })
            }
            Err(error) => Err(errno(error)),
        }
    }

    fn read_link(&mut self, path: &str) -> Result<String, Errno> {
        let native = windows(path);
        match fs::read_link(&native) {
            Ok(target) => Ok(vpath::mounts().to_virtual(&target.to_string_lossy())),
            Err(_) if !links::is_empty() && links::target_of(path).is_some() => {
                links::target_of(path).ok_or(Errno::EINVAL)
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
            // 정션(디렉터리 링크를 대신한 것)은 디렉터리를 지우듯 지운다.
            Ok(metadata) if metadata.is_dir() => {
                fs::remove_dir(&native).map_err(errno)?;
                if !links::is_empty() {
                    links::forget(path);
                }
                Ok(())
            }
            Ok(_) => {
                fs::remove_file(&native).map_err(errno)?;
                if !links::is_empty() {
                    links::forget(path);
                }
                Ok(())
            }
            // 장부에만 있는 링크.
            Err(_) if !links::is_empty() && links::forget(path) => Ok(()),
            Err(error) => Err(errno(error)),
        }
    }

    fn make_directory(&mut self, path: &str, _permissions: u32) -> Result<(), Errno> {
        fs::create_dir(windows(path)).map_err(errno)
    }

    fn remove_directory(&mut self, path: &str) -> Result<(), Errno> {
        fs::remove_dir(windows(path)).map_err(errno)
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), Errno> {
        if links::is_empty() {
            return fs::rename(windows(from), windows(to)).map_err(errno);
        }
        let (source, target) = (windows(from), windows(to));
        let renamed = if fs::symlink_metadata(&source).is_err() && links::target_of(from).is_some()
        {
            // 장부에만 있는 링크다. 덮이는 것이 있으면 치운다.
            let _ = fs::remove_file(&target);
            Ok(())
        } else {
            fs::rename(&source, &target).map_err(errno)
        };
        renamed?;
        links::moved(from, to);
        settle_links();
        Ok(())
    }

    fn symbolic_link(&mut self, target: &str, link: &str) -> Result<(), Errno> {
        /// ERROR_PRIVILEGE_NOT_HELD: 개발자 모드도 관리자 권한도 없다.
        const PRIVILEGE_NOT_HELD: i32 = 1314;
        let native = windows(link);
        if fs::symlink_metadata(&native).is_ok() {
            return Err(Errno::EEXIST);
        }
        // 링크가 가리키는 곳의 Windows 경로. 절대 경로는 가상 경로를 풀고, 상대 경로는 그대로 둔다.
        let (written, pointed) = if target.starts_with('/') {
            let absolute = windows(target);
            (absolute.replace('/', "\\"), PathBuf::from(absolute))
        } else {
            let base = PathBuf::from(&native);
            let base = base.parent().map(PathBuf::from).unwrap_or_default();
            (target.replace('/', "\\"), base.join(target))
        };
        let directory = fs::metadata(&pointed).is_ok_and(|metadata| metadata.is_dir());
        let made = if directory {
            std::os::windows::fs::symlink_dir(&written, &native)
        } else {
            std::os::windows::fs::symlink_file(&written, &native)
        };
        match made {
            // 링크를 만들 권한이 없다. 가리키는 파일이 있으면 같은 파일을 가리키는 하드 링크나
            // 복사본을 대신 둔다 (`rpm`이 패키지의 링크를 놓을 때와 같은 방식이다).
            Err(error) if error.raw_os_error() == Some(PRIVILEGE_NOT_HELD) => {
                // 장부에 적어 둔다: `readlink`와 `lstat`가 링크라고 답하고, 가리키는 것이 아직 없으면
                // 생겼을 때 대신할 것을 놓는다. 장부를 쓸 수 없으면(쉘의 루트가 없다) 전처럼 한다.
                let exists = fs::metadata(&pointed).is_ok();
                if exists {
                    stand_in(&pointed, &native).map_err(errno)?;
                }
                if !links::record(link, target) && !exists {
                    return Err(Errno::EPERM);
                }
                settle_links();
                Ok(())
            }
            result => result.map_err(errno),
        }
    }

    fn hard_link(&mut self, from: &str, to: &str) -> Result<(), Errno> {
        fs::hard_link(windows(from), windows(to)).map_err(errno)?;
        if !links::is_empty() {
            settle_links();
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
        let moment = |(seconds, nanos): (i64, u32)| {
            if seconds >= 0 {
                UNIX_EPOCH + Duration::new(seconds as u64, nanos)
            } else {
                UNIX_EPOCH - Duration::from_secs(seconds.unsigned_abs())
            }
        };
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

    fn processors(&self) -> u32 {
        std::thread::available_parallelism().map_or(1, |count| count.get() as u32)
    }

    fn host_name(&self) -> String {
        std::env::var("COMPUTERNAME")
            .map_or_else(|_| "localhost".to_string(), |name| name.to_lowercase())
    }

    fn exit(&mut self, status: i32) -> ! {
        let _ = io::stdout().flush();
        restore_terminal();
        std::process::exit(status)
    }

    fn pipe(&mut self) -> Result<Ends, Errno> {
        let (reader, writer) = io::pipe().map_err(errno)?;
        Ok((
            Box::new(Pipe {
                file: fs::File::from(OwnedHandle::from(reader)),
                writer: false,
            }),
            Box::new(Pipe {
                file: fs::File::from(OwnedHandle::from(writer)),
                writer: true,
            }),
        ))
    }

    fn adopt(&mut self, passed: &Passed) -> Result<Box<dyn File + Send>, Errno> {
        let own = |handle: u64| process::adopt_handle(handle).ok_or(Errno::EBADF);
        Ok(match passed {
            Passed::Standard(number) => Box::new(Standard { number: *number }),
            Passed::Regular {
                handle,
                path,
                append,
            } => Box::new(Regular {
                file: fs::File::from(own(*handle)?),
                path: path.clone(),
                append: *append,
            }),
            Passed::Pipe { handle, writer } => Box::new(Pipe {
                file: fs::File::from(own(*handle)?),
                writer: *writer,
            }),
            Passed::Directory { path } => Box::new(Directory { path: path.clone() }),
            Passed::Device { .. } | Passed::Made { .. } | Passed::Socket { .. } => {
                return Err(Errno::EBADF);
            }
        })
    }

    fn release(&mut self, passed: &Passed) {
        match passed {
            Passed::Regular { handle, .. } | Passed::Pipe { handle, .. } => {
                drop(process::adopt_handle(*handle));
            }
            Passed::Socket { handle, .. } => super::sockets::release(*handle),
            _ => {}
        }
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
        if matches!(request.program, Program::Windows(_)) {
            environment.retain(|(name, _)| name != "ZACOSH_CALLER");
            environment.push(("ZACOSH_CALLER".to_string(), "linux".to_string()));
        }
        let directory = PathBuf::from(windows(request.directory));
        // 넘길 핸들을 잠깐 쥔다. 닫는 것은 `release`가 한다.
        let value = |passed: &Passed| match passed {
            Passed::Regular { handle, .. }
            | Passed::Pipe { handle, .. }
            | Passed::Socket { handle, .. } => Some(*handle),
            _ => None,
        };
        let mut extra: Vec<OwnedHandle> = Vec::new();
        for passed in request.inherit {
            if let Some(handle) = value(passed).and_then(borrow_passed) {
                extra.push(handle);
            }
        }
        let mut standard_owned: [Option<OwnedHandle>; 3] = [None, None, None];
        let mut null: [Option<fs::File>; 3] = [None, None, None];
        for (index, passed) in request.standard.iter().enumerate() {
            match passed {
                Some(Passed::Device { kind: 0, .. }) => {
                    null[index] = fs::OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open("NUL")
                        .ok();
                }
                Some(passed) => standard_owned[index] = value(passed).and_then(borrow_passed),
                None => {}
            }
        }
        let standard = |index: usize| -> Option<BorrowedHandle<'_>> {
            match request.standard[index] {
                Some(Passed::Standard(number)) => standard_handle(*number),
                Some(Passed::Device { .. }) => null[index].as_ref().map(AsHandle::as_handle),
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
        let result = process::spawn(&SpawnRequest {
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
        });
        self.ties.extend(tie);
        drop(inherit);
        lend(extra);
        lend(standard_owned.into_iter().flatten().collect());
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
        // 다른 프로세스가 보내는 신호.
        let Ok(mailbox) =
            zacosh_win32::mailbox::Mailbox::create(&exit_status::signal_box(std::process::id()))
        else {
            return;
        };
        let _ = std::thread::Builder::new()
            .stack_size(64 << 10)
            .spawn(move || {
                let mut failures = 0;
                // 한두 번의 실패로 귀를 닫지는 않는다. 잇달아 실패하면 우편함이 망가진 것이다.
                while failures < 16 {
                    let Ok(letter) = mailbox.receive() else {
                        failures += 1;
                        continue;
                    };
                    failures = 0;
                    if let Some((signal, sender)) = letter.split_at_checked(4)
                        && let (Ok(signal), Ok(sender)) = (signal.try_into(), sender.try_into())
                    {
                        inbox(Outside::Signal {
                            signal: u32::from_le_bytes(signal),
                            sender: u32::from_le_bytes(sender),
                        });
                    }
                }
            });
    }

    fn machine(&mut self) -> Machine {
        use zacosh_win32::system;
        let memory = system::memory_use();
        let up = system::up_time();
        let (seconds, nanos) = self.real_time();
        // 켜진 때 (1970년부터, 100나노초).
        let boot =
            (seconds as u64 * 10_000_000 + u64::from(nanos) / 100).saturating_sub(up * 10_000);
        let (model, speed) = system::processor_model();
        static OWN: OnceLock<Option<String>> = OnceLock::new();
        let own = OWN.get_or_init(zacosh_win32::privilege::user_sid);
        let all = system::process_use();
        let alive: std::collections::HashSet<(u32, u64)> = all
            .iter()
            .map(|process| (process.id, process.started))
            .collect();
        self.known.retain(|key, _| alive.contains(key));
        let processes = all
            .into_iter()
            // 0번은 쉬는 시간을 세는 자리일 뿐 프로세스가 아니다.
            .filter(|process| process.id != 0)
            .map(|process| {
                let (user, path) = self
                    .known
                    .entry((process.id, process.started))
                    .or_insert_with(|| {
                        let sid = zacosh_win32::privilege::process_user_sid(process.id);
                        let user = if sid.is_some() && sid == *own {
                            zacosh_kernel::domain::account::USER
                        } else {
                            zacosh_kernel::domain::account::ROOT
                        };
                        let path = system::process_detail(process.id)
                            .and_then(|detail| detail.path)
                            .map(|path| vpath::mounts().to_virtual(&path));
                        (user, path)
                    })
                    .clone();
                Running {
                    id: process.id,
                    parent: process.parent,
                    command: path.unwrap_or_else(|| process.name.clone()),
                    name: process.name,
                    threads: process.threads,
                    user,
                    started: process.started.saturating_sub(boot) / 100_000,
                    user_time: process.user / 100_000,
                    kernel_time: process.kernel / 100_000,
                    resident: process.resident,
                    size: process.virtual_size,
                }
            })
            .collect();
        Machine {
            memory_total: memory.total,
            memory_available: memory.available,
            memory_cached: memory.cached.min(memory.available),
            swap_total: memory.swap_total,
            swap_free: memory.swap_total.saturating_sub(memory.swap_used),
            up: up / 10,
            processors: system::processor_times()
                .into_iter()
                .map(|times| {
                    (
                        times.user / 100_000,
                        times.kernel / 100_000,
                        times.idle / 100_000,
                    )
                })
                .collect(),
            model,
            speed,
            processes,
        }
    }

    fn mounts(&mut self) -> Vec<Mount> {
        let device = |path: &str| {
            let real = windows(path);
            match real.as_bytes() {
                [letter, b':', ..] => format!("{}:", (*letter as char).to_ascii_uppercase()),
                _ => "none".to_string(),
            }
        };
        let mut mounts = vec![Mount {
            device: device("/"),
            point: "/".to_string(),
            kind: "ntfs".to_string(),
        }];
        for drive in zacosh_win32::io::logical_drives() {
            let point = vpath::mounts().to_virtual(&format!("{drive}:/"));
            mounts.push(Mount {
                device: format!("{drive}:"),
                point: point.trim_end_matches('/').to_string(),
                kind: "ntfs".to_string(),
            });
        }
        mounts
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

    fn peek(&mut self, path: &str, length: usize) -> Result<Vec<u8>, Errno> {
        let native = windows(path);
        if fs::metadata(&native).map_err(errno)?.is_dir() {
            return Err(Errno::EACCES);
        }
        let mut bytes = Vec::new();
        fs::File::open(&native)
            .map_err(errno)?
            .take(length as u64)
            .read_to_end(&mut bytes)
            .map_err(errno)?;
        Ok(bytes)
    }
}
