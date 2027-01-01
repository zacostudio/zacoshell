//! `Stream`과 `Streams` 포트의 구현: Windows 핸들로 열린 파일, 파이프, 콘솔.

use std::any::Any;
use std::collections::VecDeque;
use std::fs::{File, FileTimes, OpenOptions};
use std::io::{self, IsTerminal, Read, Write};
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::{AsHandle, BorrowedHandle, OwnedHandle};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use zacosh_kernel::domain::descriptor::Opened;
use zacosh_kernel::domain::devices;
use zacosh_kernel::domain::links;
use zacosh_kernel::domain::permission::{Judge, Stored};
use zacosh_kernel::domain::vpath;
use zacosh_win32::attributes::{self, Purpose};
use zacosh_win32::named::{CANNOT_ACCESS, Named, Relay};
use zacosh_win32::shared::LockOwner;

use crate::domain::port::{Descriptor, OpenMode, Stream, Streams};

/// 쉘 프로세스가 물려받은 콘솔의 어느 쪽인가.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Console {
    Input,
    Output,
    Error,
}

/// Windows 핸들 하나를 가진 스트림.
pub struct Win32Stream {
    /// 자식 프로세스에 넘길 핸들. 파일과 파이프는 여기로 읽고 쓴다.
    file: File,
    /// 콘솔이면 읽고 쓰기는 표준 라이브러리의 표준 스트림을 거친다.
    /// 콘솔은 UTF-16으로 읽고 써야 한글 같은 글자가 깨지지 않는데, 그 변환을 표준 라이브러리가 해 준다.
    console: Option<Console>,
    /// `/dev/full`이다: 쓰면 언제나 자리가 없다.
    full: bool,
    /// 이름 붙은 파이프다. `file`은 그것이 놓인 자리일 뿐이고, 읽고 쓰는 것은 이것이다.
    named: Option<Arc<Named>>,
    /// 이 열린 파일에 건 `flock` 잠금의 임자. 프로그램에 넘길 때 만들고, 이 스트림이 닫힐 때 잠금도 풀린다.
    owner: OnceLock<Option<LockOwner>>,
}

/// 콘솔에서 읽어 두고 아직 주지 않은 입력. 콘솔 입력은 프로세스에 하나라서 스트림들이 함께 쓴다.
struct ConsoleInput {
    /// UTF-8로 바꾼 바이트들.
    bytes: VecDeque<u8>,
    /// 버퍼 끝에서 잘린 대리 쌍의 앞쪽.
    high: Option<u16>,
}

static CONSOLE_INPUT: Mutex<ConsoleInput> = Mutex::new(ConsoleInput {
    bytes: VecDeque::new(),
    high: None,
});

/// 콘솔에서 Ctrl+Z로 시작하는 줄은 입력의 끝이다.
const CONTROL_Z: u16 = 0x1A;
/// Ctrl+D. 친 것이 없으면 입력의 끝이고, 있으면 Enter 없이 그때까지 친 것을 넘긴다.
const CONTROL_D: u16 = 0x04;

impl Win32Stream {
    /// 콘솔에서 읽는다. 기다리는 중에 Ctrl+C가 눌려 읽지 못했으면 `None`이다.
    ///
    /// 콘솔은 UTF-16으로 읽어야 한글 같은 글자가 깨지지 않는다. 줄 끝의 CRLF는 LF로 바꾼다.
    fn read_console(&self, buffer: &mut [u8]) -> io::Result<Option<usize>> {
        let mut input = CONSOLE_INPUT.lock().expect("잠금이 오염되지 않는다");
        if input.bytes.is_empty() && !buffer.is_empty() {
            let mut units = [0u16; 4096];
            let Some(count) = zacosh_win32::console::read_line(self.file.as_handle(), &mut units)
                .map_err(io::Error::from)?
            else {
                return Ok(None);
            };
            let mut text: Vec<u16> = input.high.take().into_iter().collect();
            if units[..count].first() == Some(&CONTROL_Z) {
                return Ok(Some(0));
            }
            text.extend_from_slice(&units[..count]);
            if text.last() == Some(&CONTROL_D) {
                text.pop();
                if text.is_empty() {
                    return Ok(Some(0));
                }
            }
            if text
                .last()
                .is_some_and(|unit| (0xD800..0xDC00).contains(unit))
            {
                input.high = text.pop();
            }
            let text = String::from_utf16_lossy(&text).replace("\r\n", "\n");
            input.bytes.extend(text.as_bytes());
        }
        let count = buffer.len().min(input.bytes.len());
        for (slot, byte) in buffer.iter_mut().zip(input.bytes.drain(..count)) {
            *slot = byte;
        }
        Ok(Some(count))
    }

    fn new(file: File) -> Self {
        Self {
            file,
            console: None,
            full: false,
            named: None,
            owner: OnceLock::new(),
        }
    }

    pub fn from_file(file: File) -> Descriptor {
        Arc::new(Self::new(file))
    }

    /// 띄운 쪽이 물려준 파일. `owner`는 함께 온 잠금의 임자다.
    pub fn handed(file: File, owner: Option<LockOwner>) -> Descriptor {
        let stream = Self::new(file);
        if owner.is_some() {
            let _ = stream.owner.set(owner);
        }
        Arc::new(stream)
    }

    fn from_named(named: Named) -> io::Result<Descriptor> {
        let node = named.node().try_clone()?;
        Ok(Arc::new(Self {
            named: Some(Arc::new(named)),
            ..Self::new(node)
        }))
    }

    /// `/dev/full`에 쓰는 쪽. Windows에는 이런 장치가 없다. 핸들만 물려받는 다른 프로그램도 쓰지 못하게, 읽는 쪽을 닫은
    /// 파이프를 쥐어 준다.
    fn full() -> io::Result<Descriptor> {
        let (_, writer) = io::pipe()?;
        Ok(Arc::new(Self {
            full: true,
            ..Self::new(File::from(OwnedHandle::from(writer)))
        }))
    }

    /// 콘솔이면 입력 쪽인지(`true`) 출력 쪽인지(`false`). 콘솔이 아니면 `None`이다.
    pub fn console_side(&self) -> Option<bool> {
        self.console
            .as_ref()
            .map(|console| matches!(console, Console::Input))
    }

    /// 자식 프로세스에 물려줄 핸들. `input`이면 자식이 거기서 읽는다.
    pub fn lend(&self, input: bool) -> io::Result<Lending<'_>> {
        match &self.named {
            None => Ok(Lending::Same(self.file.as_handle())),
            Some(named) => {
                let (handle, relay) = named.give(input)?;
                Ok(Lending::Relayed(handle, relay))
            }
        }
    }

    /// 이름 붙은 파이프인가.
    pub fn is_named(&self) -> bool {
        self.named.is_some()
    }

    /// 이 핸들로 읽을 수 있는가와 쓸 수 있는가.
    pub fn access(&self) -> (bool, bool) {
        if let Some(named) = &self.named {
            return named.access();
        }
        // FILE_READ_DATA, FILE_WRITE_DATA, FILE_APPEND_DATA.
        let access = zacosh_win32::io::access_of(self.file.as_handle()).unwrap_or(0);
        (access & 1 != 0, access & 6 != 0)
    }

    /// 이 열린 파일의 잠금의 임자. 디스크의 파일이 아니면 잠글 일이 없다.
    pub fn lock_owner(&self) -> Option<&LockOwner> {
        let own = || {
            let disk = zacosh_win32::io::handle_kind(self.file.as_handle())
                == zacosh_win32::io::HandleKind::Disk;
            (disk && self.named.is_none())
                .then(|| LockOwner::new().ok())
                .flatten()
        };
        self.owner.get_or_init(own).as_ref()
    }

    /// Linux의 파이프만큼 담는다. 그만큼까지는 읽는 쪽이 아직 읽지 않아도 쓰기가 바로 끝난다.
    pub fn pipe() -> io::Result<(Descriptor, Descriptor)> {
        const CAPACITY: usize = 65_536;
        let (reader, writer) = zacosh_win32::io::pipe_holding(CAPACITY)?;
        Ok((
            Self::from_file(File::from(reader)),
            Self::from_file(File::from(writer)),
        ))
    }
}

/// 자식에게 물려주려고 내놓은 것.
pub enum Lending<'a> {
    /// 스트림의 핸들 그대로.
    Same(BorrowedHandle<'a>),
    /// 이름 붙은 파이프와 이어진 Windows의 파이프와, 그 사이의 옮김.
    Relayed(OwnedHandle, Relay),
}

impl Lending<'_> {
    pub fn handle(&self) -> BorrowedHandle<'_> {
        match self {
            Self::Same(handle) => *handle,
            Self::Relayed(handle, _) => handle.as_handle(),
        }
    }

    pub fn relay(self) -> Option<Relay> {
        match self {
            Self::Same(_) => None,
            Self::Relayed(_, relay) => Some(relay),
        }
    }
}

/// 쉘 프로세스의 표준 입력, 표준 출력, 표준 오류.
///
/// 표준 핸들이 없는 프로세스(창 없는 부모가 띄운 경우 등)에서는 그 자리를 `NUL` 장치로 채운다.
pub fn standard_streams() -> io::Result<[Descriptor; 3]> {
    fn stream<T: AsHandle + IsTerminal>(standard: &T, console: Console) -> io::Result<Descriptor> {
        match standard.as_handle().try_clone_to_owned() {
            Ok(handle) => Ok(Arc::new(Win32Stream {
                console: standard.is_terminal().then_some(console),
                ..Win32Stream::new(File::from(handle))
            })),
            Err(_) => Ok(Win32Stream::from_file(
                OpenOptions::new().read(true).write(true).open("NUL")?,
            )),
        }
    }
    Ok([
        stream(&io::stdin(), Console::Input)?,
        stream(&io::stdout(), Console::Output)?,
        stream(&io::stderr(), Console::Error)?,
    ])
}

impl Stream for Win32Stream {
    fn read(&self, buffer: &mut [u8]) -> io::Result<usize> {
        if let Some(named) = &self.named {
            return named
                .read_unless(buffer, &|| false)
                .map(Option::unwrap_or_default);
        }
        match self.console {
            Some(Console::Input) => loop {
                // Ctrl+C로 끊긴 읽기는 다시 한다. 그만둘지는 `read_unless`를 쓰는 쪽이 정한다.
                if let Some(count) = self.read_console(buffer)? {
                    return Ok(count);
                }
            },
            _ => (&self.file).read(buffer),
        }
    }

    fn read_unless(
        &self,
        buffer: &mut [u8],
        stopped: &dyn Fn() -> bool,
    ) -> io::Result<Option<usize>> {
        if let Some(named) = &self.named {
            return named.read_unless(buffer, stopped);
        }
        if self.console != Some(Console::Input) {
            return self.read(buffer).map(Some);
        }
        loop {
            if stopped() {
                return Ok(None);
            }
            if let Some(count) = self.read_console(buffer)? {
                return Ok(Some(count));
            }
            // Ctrl+C로 읽기가 끊겼다. 신호는 다른 스레드가 적으므로 조금 기다려 본다.
            let waited = Instant::now();
            while !stopped() && waited.elapsed() < Duration::from_millis(200) {
                thread::sleep(Duration::from_millis(5));
            }
        }
    }

    fn write(&self, bytes: &[u8]) -> io::Result<usize> {
        if self.full && !bytes.is_empty() {
            return Err(io::ErrorKind::StorageFull.into());
        }
        if let Some(named) = &self.named {
            return named.write(bytes);
        }
        // 콘솔에는 한 번에 다 쓰고 바로 내보낸다. 자식 프로세스의 출력과 순서가 뒤섞이지 않아야 한다.
        match self.console {
            Some(Console::Output) => {
                let mut output = io::stdout().lock();
                output.write_all(bytes)?;
                output.flush()?;
                Ok(bytes.len())
            }
            Some(Console::Error) => {
                let mut output = io::stderr().lock();
                output.write_all(bytes)?;
                output.flush()?;
                Ok(bytes.len())
            }
            _ => (&self.file).write(bytes),
        }
    }

    fn is_terminal(&self) -> bool {
        self.console.is_some() || (self.named.is_none() && self.file.is_terminal())
    }

    fn meet(&self, stopped: &dyn Fn() -> bool) -> bool {
        self.named.as_ref().is_none_or(|named| named.meet(stopped))
    }

    fn heeds_stop(&self) -> bool {
        self.named.is_some() || self.is_terminal()
    }

    fn opened(&self) -> Opened {
        use zacosh_win32::io::{HandleKind, current_path, handle_kind, pipe_number};
        if self.full {
            return Opened::Device(devices::FULL);
        }
        if self.is_terminal() {
            return Opened::Device(devices::OWN_TERMINAL);
        }
        let handle = self.file.as_handle();
        match handle_kind(handle) {
            HandleKind::Disk => match current_path(handle) {
                Some(path) => Opened::File(vpath::mounts().to_virtual(&path)),
                None => Opened::Nameless(self.file_size().unwrap_or(0)),
            },
            HandleKind::Character => Opened::Device("/dev/null"),
            _ => Opened::Pipe(pipe_number(handle).unwrap_or(0)),
        }
    }

    fn file_size(&self) -> Option<u64> {
        if self.named.is_some() {
            return None;
        }
        let metadata = self.file.metadata().ok()?;
        // 파이프도 파일이라고 답하지만, 만든 때가 없다.
        (metadata.is_file() && metadata.creation_time() != 0).then_some(metadata.len())
    }

    fn set_times(
        &self,
        accessed: Option<SystemTime>,
        modified: Option<SystemTime>,
    ) -> io::Result<()> {
        if self.file.metadata().is_err() {
            return Ok(());
        }
        let mut times = FileTimes::new();
        if let Some(accessed) = accessed {
            times = times.set_accessed(accessed);
        }
        if let Some(modified) = modified {
            times = times.set_modified(modified);
        }
        self.file.set_times(times)
    }

    fn read_before(&self, buffer: &mut [u8], deadline: Instant) -> io::Result<Option<usize>> {
        if let Some(named) = &self.named {
            return named.read_unless(buffer, &|| Instant::now() >= deadline);
        }
        // 읽기는 다른 스레드에 맡기고, 제때 오지 않으면 그 스레드의 읽기를 그만두게 한다.
        let file = match self.console {
            Some(Console::Input) => None,
            _ => Some(self.file.try_clone()?),
        };
        let length = buffer.len();
        let (sender, receiver) = mpsc::channel();
        let worker = thread::spawn(move || {
            let mut bytes = vec![0u8; length];
            let read = match &file {
                None => Err(io::Error::other("콘솔은 글자 단위로 기다려 읽는다")),
                Some(file) => (&*file).read(&mut bytes),
            };
            let _ = sender.send(read.map(|count| {
                bytes.truncate(count);
                bytes
            }));
        });
        let wait = deadline.saturating_duration_since(Instant::now());
        let received = match receiver.recv_timeout(wait) {
            Ok(received) => Some(received),
            Err(_) => loop {
                // 읽기에 들어가기 전일 수도 있으니 끝날 때까지 거듭 그만두게 한다.
                zacosh_win32::io::cancel_synchronous(worker.as_handle());
                match receiver.recv_timeout(Duration::from_millis(5)) {
                    // 마침 그 사이에 읽은 것이 있으면 버리지 않는다.
                    Ok(Ok(bytes)) if !bytes.is_empty() => break Some(Ok(bytes)),
                    Ok(_) | Err(mpsc::RecvTimeoutError::Disconnected) => break None,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
            },
        };
        match received {
            None => Ok(None),
            Some(result) => {
                let bytes = result?;
                buffer[..bytes.len()].copy_from_slice(&bytes);
                Ok(Some(bytes.len()))
            }
        }
    }

    fn read_character(&self, timeout: Duration) -> Option<io::Result<Option<char>>> {
        (self.console == Some(Console::Input)).then(|| {
            zacosh_win32::console::read_character(self.file.as_handle(), timeout)
                .map_err(io::Error::from)
        })
    }

    fn adjust_input(&self, echo: bool, line: bool) -> Option<u32> {
        zacosh_win32::console::adjust_input(self.file.as_handle(), echo, line).ok()
    }

    fn restore_input(&self, saved: u32) {
        let _ = zacosh_win32::console::restore_input(self.file.as_handle(), saved);
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Win32Streams;

impl Streams for Win32Streams {
    fn rebind_standard(&self, fd: u32, stream: Option<&Descriptor>) {
        // 콘솔은 그대로 둔다. 콘솔에 쓰는 스트림들이 표준 핸들을 거쳐 쓰고, 콘솔은 쥐고 있어도 누가 기다리지
        // 않는다.
        let terminal = match fd {
            0 => io::stdin().is_terminal(),
            1 => io::stdout().is_terminal(),
            _ => io::stderr().is_terminal(),
        };
        if terminal {
            return;
        }
        let handle = stream
            .and_then(|stream| stream.as_any().downcast_ref::<Win32Stream>())
            .filter(|stream| stream.console.is_none() && stream.named.is_none())
            .and_then(|stream| stream.file.try_clone().ok())
            .or_else(|| OpenOptions::new().read(true).write(true).open("NUL").ok())
            .map(OwnedHandle::from);
        if let Some(handle) = handle {
            let _ = zacosh_win32::privilege::replace_standard(fd as usize, handle);
        }
    }

    fn open(&self, path: &str, mode: OpenMode) -> io::Result<Descriptor> {
        open(path, mode, None)
    }

    fn open_judged(&self, path: &str, mode: OpenMode, judge: Judge<'_>) -> io::Result<Descriptor> {
        open(path, mode, Some(judge))
    }

    fn pipe(&self) -> io::Result<(Descriptor, Descriptor)> {
        Win32Stream::pipe()
    }
}

/// `judge`가 있으면 있는 파일만, 그것이 된다고 한 것만 연다.
fn open(path: &str, mode: OpenMode, judge: Option<Judge<'_>>) -> io::Result<Descriptor> {
    let path = &*zacosh_kernel::domain::raw_bytes::shown(path);
    if path == devices::FULL && mode != OpenMode::Read {
        return Win32Stream::full();
    }
    if devices::is_endless(path) {
        return endless(devices::is_random(path));
    }
    // 만들어 보여 주는 파일(`/proc/meminfo`). 읽기만 한다.
    let outside;
    let path = if zacosh_kernel::domain::procfs::covers(path) {
        match zacosh_kernel::domain::procfs::shown_through(path) {
            None => return Err(io::ErrorKind::NotFound.into()),
            Some(Err(target)) => {
                outside = target;
                outside.as_str()
            }
            Some(Ok(_)) if mode != OpenMode::Read => {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            Some(Ok(zacosh_kernel::domain::procfs::Node::Text(text))) => {
                return made(text.into_bytes());
            }
            Some(Ok(_)) => return Err(io::ErrorKind::IsADirectory.into()),
        }
    } else {
        path
    };
    // 쉘이 주는 경로는 가상 경로다.
    let path = links::followed(path)?;
    let native = zacosh_kernel::domain::vpath::mounts().to_windows(&path);
    let mut options = OpenOptions::new();
    match mode {
        OpenMode::Read => options.read(true),
        OpenMode::Truncate => options.write(true).create(true).truncate(true),
        OpenMode::Append => options.append(true).create(true),
        OpenMode::ReadWrite => options.read(true).write(true).create(true),
    };
    let opened = match judge {
        Some(judge) => {
            let purpose = match mode {
                OpenMode::Read => Purpose::Read,
                OpenMode::Truncate => Purpose::Truncate,
                OpenMode::Append => Purpose::Append,
                OpenMode::ReadWrite => Purpose::ReadWrite,
            };
            attributes::open_judged(native.as_ref(), purpose, &|stored, file| {
                judge(as_stored(stored), Some(file))
            })
        }
        None => options.open(&native),
    };
    let file = match opened {
        Ok(file) => file,
        Err(error) if error.raw_os_error() == Some(CANNOT_ACCESS) => {
            let (read, write) = match mode {
                OpenMode::Read => (true, false),
                OpenMode::Truncate | OpenMode::Append => (false, true),
                OpenMode::ReadWrite => (true, true),
            };
            let named = Named::open(&native, read, write)?;
            if let Some(judge) = judge
                && let Some(stored) = attributes::recorded(named.node().as_handle())?
            {
                judge(as_stored(stored), Some(named.node()))?;
            }
            return Win32Stream::from_named(named);
        }
        Err(error) => return Err(error),
    };
    if mode != OpenMode::Read {
        // 방금 만든 것을 가리키던 링크가 있으면 대신할 것을 놓는다.
        links::settle_new(&path);
    }
    Ok(Win32Stream::from_file(file))
}

/// 파일에서 읽은 것을 커널이 아는 꼴로.
pub(super) fn as_stored((user, group, mode): attributes::Stored) -> Stored {
    Stored { user, group, mode }
}

/// 끝없이 나오는 장치(`/dev/zero`, `/dev/urandom`)를 읽는 쪽.
///
/// Windows에는 이런 장치가 없다. 파이프를 만들고 스레드가 채운다. 읽는 쪽이 모두 닫히면 쓰기가
/// 실패하고 스레드가 끝난다.
/// 내용이 정해진 파일을 읽는 쪽. 파이프로 흘려보낸다.
fn made(bytes: Vec<u8>) -> io::Result<Descriptor> {
    let (reader, writer) = Win32Stream::pipe()?;
    std::thread::Builder::new()
        .name("made".to_string())
        .spawn(move || {
            let _ = crate::domain::port::write_all(&*writer, &bytes);
        })?;
    Ok(reader)
}

fn endless(random: bool) -> io::Result<Descriptor> {
    let (reader, writer) = Win32Stream::pipe()?;
    std::thread::Builder::new()
        .name("device".to_string())
        .spawn(move || {
            let mut block = vec![0u8; 64 * 1024];
            loop {
                if random && !zacosh_win32::random::fill(&mut block) {
                    break;
                }
                if crate::domain::port::write_all(&*writer, &block).is_err() {
                    break;
                }
            }
        })?;
    Ok(reader)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::port::{read_to_end, write_all};

    #[test]
    fn endless_devices_give_as_much_as_is_read() {
        use crate::domain::port::{OpenMode, Streams};
        let zero = Win32Streams.open("/dev/zero", OpenMode::Read).unwrap();
        let mut buffer = [1u8; 100];
        assert_eq!(zero.read(&mut buffer).unwrap(), 100);
        assert_eq!(buffer, [0u8; 100]);
        let random = Win32Streams.open("/dev/urandom", OpenMode::Read).unwrap();
        let (mut a, mut b) = ([0u8; 32], [0u8; 32]);
        random.read(&mut a).unwrap();
        random.read(&mut b).unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn a_pipe_carries_bytes_and_ends_when_the_writer_is_dropped() {
        let (reader, writer) = Win32Stream::pipe().unwrap();
        write_all(&*writer, "한글 bytes".as_bytes()).unwrap();
        drop(writer);
        assert_eq!(read_to_end(&*reader).unwrap(), "한글 bytes".as_bytes());
    }

    #[test]
    fn files_open_in_each_mode() {
        let path = std::env::temp_dir().join(format!("zacosh-stream-test-{}", std::process::id()));
        let path = path.to_string_lossy().replace('\\', "/");
        let streams = Win32Streams;
        write_all(&*streams.open(&path, OpenMode::Truncate).unwrap(), b"one\n").unwrap();
        write_all(&*streams.open(&path, OpenMode::Append).unwrap(), b"two\n").unwrap();
        let read = read_to_end(&*streams.open(&path, OpenMode::Read).unwrap()).unwrap();
        assert_eq!(read, b"one\ntwo\n");
        write_all(&*streams.open(&path, OpenMode::Truncate).unwrap(), b"x").unwrap();
        let read = read_to_end(&*streams.open(&path, OpenMode::ReadWrite).unwrap()).unwrap();
        assert_eq!(read, b"x");
        std::fs::remove_file(&path).unwrap();
        assert!(streams.open(&path, OpenMode::Read).is_err());
        // 장치 이름
        let null = streams.open("NUL", OpenMode::Truncate).unwrap();
        write_all(&*null, b"discarded").unwrap();
        assert_eq!(
            read_to_end(&*streams.open("NUL", OpenMode::Read).unwrap()).unwrap(),
            b""
        );
    }
}
