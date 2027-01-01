//! 쉘과 쉘의 도구가 여는 이름 붙은 파이프(FIFO). 기다리며 읽고 쓴다.
//!
//! 알맹이는 [`crate::fifo`]의 버퍼다. Linux 프로그램도 같은 버퍼를 쓰므로 서로 이어진다. 다른 프로그램에는 Windows의
//! 파이프를 주고 그 사이를 이 프로세스의 스레드가 옮긴다([`Named::give`]).

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsHandle, OwnedHandle};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::fifo::{self, Blocked, CAPACITY, Fifo, Waiter};
use crate::io::{FIFO_TAG, file_identity, pipe_holding, pipe_space, reparse_tag};
use crate::pipe::{Asker, Found};

/// 상대가 갑자기 죽었는지, 그만두라는 요청이 왔는지 다시 보는 사이.
const LIMIT: Duration = Duration::from_millis(20);
/// Windows가 모르는 재분석 지점이라 열지 못했다 (`ERROR_CANT_ACCESS_FILE`). FIFO를 보통 파일로 열면 이 오류다.
pub const CANNOT_ACCESS: i32 = 1920;

/// 연 FIFO.
#[derive(Debug)]
pub struct Named {
    fifo: Mutex<Fifo>,
    waiter: Waiter,
    /// FIFO가 놓인 자리의 파일.
    node: File,
    read: bool,
    write: bool,
    /// 프로그램에 주었다가 돌려받은 바이트. FIFO에 든 것보다 먼저다.
    front: Mutex<VecDeque<u8>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Named {
    /// 연다. 상대를 기다리지는 않는다 ([`Named::meet`]). FIFO의 자리가 아니면 [`CANNOT_ACCESS`]다.
    pub fn open(native: &str, read: bool, write: bool) -> io::Result<Self> {
        // 재분석 지점 자체를 연다 (FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS).
        // 적힌 주인을 읽을 권한이 없으면 자리만 연다.
        let open = |access: u32| {
            OpenOptions::new()
                .access_mode(access)
                .custom_flags(0x0220_0000)
                .open(native)
        };
        let node = open(crate::attributes::READ_ACCESS).or_else(|_| open(0))?;
        if reparse_tag(node.as_handle())? != FIFO_TAG {
            return Err(io::Error::from_raw_os_error(CANNOT_ACCESS));
        }
        let name = fifo::name_of(file_identity(node.as_handle())?);
        let fifo = Fifo::open(&name, read, write, false)?
            .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
        Ok(Self {
            waiter: fifo.waiter()?,
            fifo: Mutex::new(fifo),
            node,
            read,
            write,
            front: Mutex::default(),
        })
    }

    /// FIFO가 놓인 자리의 파일. 바이트는 거기로 오가지 않는다.
    pub fn node(&self) -> &File {
        &self.node
    }

    /// 읽으려고 열었는가와 쓰려고 열었는가.
    pub fn access(&self) -> (bool, bool) {
        (self.read, self.write)
    }

    /// 상대 쪽이 열 때까지 기다린다. `stopped`가 참이 되어 그만두었으면 `false`다.
    pub fn meet(&self, stopped: &dyn Fn() -> bool) -> bool {
        while !lock(&self.fifo).is_met() {
            if stopped() {
                return false;
            }
            self.waiter.wait(self.write, LIMIT);
        }
        true
    }

    /// 읽을 것이 생길 때까지 기다려 읽는다. 쓰는 쪽이 모두 닫혔으면 0, `stopped`가 참이 되어 그만두었으면 `None`이다.
    pub fn read_unless(
        &self,
        buffer: &mut [u8],
        stopped: &dyn Fn() -> bool,
    ) -> io::Result<Option<usize>> {
        loop {
            if let Some(count) = self.read_now(buffer)? {
                return Ok(Some(count));
            }
            if stopped() {
                return Ok(None);
            }
            self.waiter.wait(false, LIMIT);
        }
    }

    /// 기다리지 않고 읽는다. 읽을 것이 없으면 `None`이다.
    fn read_now(&self, buffer: &mut [u8]) -> io::Result<Option<usize>> {
        {
            let mut front = lock(&self.front);
            if !front.is_empty() && !buffer.is_empty() {
                return front.read(buffer).map(Some);
            }
        }
        Ok(lock(&self.fifo).read(buffer)?.ok())
    }

    /// 자리가 날 때까지 기다려 쓴다. 읽는 쪽이 없으면 `BrokenPipe`다.
    pub fn write(&self, bytes: &[u8]) -> io::Result<usize> {
        self.write_unless(bytes, &|| false)
            .map(Option::unwrap_or_default)
    }

    /// [`Named::write`]와 같되, 기다리다가 `stopped`가 참이 되면 그만두고 `None`이다.
    pub fn write_unless(
        &self,
        bytes: &[u8],
        stopped: &dyn Fn() -> bool,
    ) -> io::Result<Option<usize>> {
        loop {
            let written = lock(&self.fifo).write(bytes)?;
            match written {
                Ok(count) => return Ok(Some(count)),
                Err(Blocked::Broken) => return Err(io::ErrorKind::BrokenPipe.into()),
                Err(Blocked::Wait) if stopped() => return Ok(None),
                Err(Blocked::Wait) => self.waiter.wait(true, LIMIT),
            }
        }
    }

    /// 다른 프로그램에 줄, 이 FIFO와 이어진 Windows의 파이프를 만든다. `input`이면 그 프로그램이 읽는 쪽이다.
    ///
    /// 옮기는 스레드는 FIFO의 상대가 닫거나, 쓰는 프로그램이 제 끝을 닫거나, 돌려준 [`Relay`]가 사라지면 끝난다.
    /// 프로그램이 끝나면 [`Relay::finish`]를 부른다.
    pub fn give(self: &Arc<Self>, input: bool) -> io::Result<(OwnedHandle, Relay)> {
        let (reader, writer) = pipe_holding(CAPACITY)?;
        let named = Arc::clone(self);
        let moved = Arc::new(Moved::default());
        let shared = Arc::clone(&moved);
        // 스레드가 끝나면 `alive`가 사라져 `ended`가 안다.
        let (alive, ended) = channel();
        let builder = thread::Builder::new().stack_size(128 << 10);
        let theirs = if input {
            let theirs = reader.try_clone()?;
            builder.spawn(move || {
                let _alive = alive;
                supply(&named, File::from(writer), File::from(reader), &shared);
            })?;
            theirs
        } else {
            builder.spawn(move || {
                let _alive = alive;
                collect(&named, File::from(reader), &shared);
            })?;
            writer
        };
        Ok((
            theirs,
            Relay {
                moved,
                ended,
                input,
            },
        ))
    }

    /// 프로그램이 읽지 않고 남긴 것을 돌려놓는다.
    fn put_back(&self, bytes: &[u8]) {
        let mut front = lock(&self.front);
        for byte in bytes.iter().rev() {
            front.push_front(*byte);
        }
    }
}

/// 옮기는 스레드와 그것을 지켜보는 쪽이 함께 보는 것.
#[derive(Debug, Default)]
struct Moved {
    /// 프로그램이 끝났다: 더 주지 않는다.
    over: AtomicBool,
    /// 받아서 아직 다 쓰지 못한 것이 있다.
    busy: AtomicBool,
    /// 지금까지 옮긴 횟수.
    times: AtomicU64,
}

/// 프로그램에 준 파이프와 FIFO 사이의 옮김.
#[derive(Debug)]
pub struct Relay {
    moved: Arc<Moved>,
    ended: Receiver<()>,
    input: bool,
}

impl Relay {
    /// 그 프로그램이 끝났다. 쓴 것이 FIFO로 다 가거나, 읽지 않고 남긴 것이 돌아올 때까지 기다린다.
    ///
    /// 그 프로그램이 띄운 다른 프로그램이 파이프를 쥐고 있으면 끝을 알 수 없으므로, 옮길 것이 없고 잠시 조용하면
    /// 그만 기다린다. 옮기는 일은 이어진다.
    pub fn finish(&self) {
        const QUIET: Duration = Duration::from_millis(100);
        if self.input {
            self.moved.over.store(true, Ordering::SeqCst);
        }
        let mut times = self.moved.times.load(Ordering::SeqCst);
        while self.ended.recv_timeout(QUIET) == Err(RecvTimeoutError::Timeout) {
            let now = self.moved.times.load(Ordering::SeqCst);
            if !self.input && now == times && !self.moved.busy.load(Ordering::SeqCst) {
                return;
            }
            times = now;
        }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        // 쓰는 쪽은 프로그램들이 모두 닫을 때 스스로 끝난다.
        self.moved.over.store(true, Ordering::SeqCst);
    }
}

/// FIFO에서 읽어 프로그램에 준다.
///
/// 프로그램이 읽으며 기다릴 때, 읽으려는 만큼만 준다. 미리 주면 읽지 않는 프로그램이 삼킨다
/// (`while read 줄; do 프로그램; done < 파이프`). 읽지는 않고 들여다보기만 하는 프로그램에는 조금 기다렸다가 주고, 읽지
/// 않고 끝나면 돌려받는다.
fn supply(named: &Named, mut writer: File, reader: File, moved: &Moved) {
    const PEEKERS: Duration = Duration::from_millis(300);
    let over = || moved.over.load(Ordering::SeqCst);
    let mut buffer = vec![0; CAPACITY];
    let mut asker = Asker::default();
    // 들여다보기만 하는 프로그램에 주어서, 파이프에 아직 읽지 않은 것이 남아 있을 수 있다.
    let mut unread = false;
    let mut idle = Instant::now();
    while !over() {
        if unread {
            if let Found::Data(_) = asker.look(reader.as_handle()) {
                thread::sleep(Duration::from_millis(5));
                continue;
            }
            (unread, idle) = (false, Instant::now());
        }
        // 비어 있는 파이프에서 기다리는 읽기는 읽으려는 만큼 자리를 미리 차지한다.
        let wanted = pipe_space(writer.as_handle())
            .map_or(0, |(all, left)| all.saturating_sub(left) as usize);
        let count = match wanted {
            0 if idle.elapsed() < PEEKERS => {
                // 막 읽고 난 프로그램은 곧 다시 읽는다.
                let soon = idle.elapsed() < Duration::from_millis(10);
                thread::sleep(Duration::from_millis(if soon { 1 } else { 5 }));
                continue;
            }
            0 => fifo::ATOMIC,
            wanted => wanted.min(CAPACITY),
        };
        match named.read_unless(&mut buffer[..count], &over) {
            Ok(Some(count @ 1..)) => {
                if writer.write_all(&buffer[..count]).is_err() {
                    return;
                }
                (unread, idle) = (wanted == 0, Instant::now());
            }
            // 쓰는 쪽이 모두 닫혔다. 파이프를 닫으면 프로그램도 끝을 본다.
            Ok(Some(0)) | Err(_) => return,
            Ok(None) => break,
        }
    }
    // 이쪽이 쥔 읽는 쪽으로, 프로그램이 읽지 않은 것을 돌려받는다.
    drop(writer);
    let mut left = Vec::new();
    let _ = (&reader).read_to_end(&mut left);
    named.put_back(&left);
}

/// 프로그램이 쓴 것을 FIFO에 옮긴다.
fn collect(named: &Named, mut reader: File, moved: &Moved) {
    let mut buffer = vec![0; CAPACITY];
    while let Ok(count @ 1..) = reader.read(&mut buffer) {
        moved.busy.store(true, Ordering::SeqCst);
        let mut rest = &buffer[..count];
        while !rest.is_empty() {
            match named.write(rest) {
                Ok(count) => rest = &rest[count..],
                // 읽는 쪽이 없다. 파이프를 닫으면 프로그램도 그것을 안다.
                Err(_) => return,
            }
        }
        moved.times.fetch_add(1, Ordering::SeqCst);
        moved.busy.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::make_node;

    /// 빈 폴더에 만든 FIFO. 사라질 때 지운다.
    struct Node(std::path::PathBuf);

    impl Node {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("zacosh-named-{name}-{}", std::process::id()));
            let file = File::create_new(&path).unwrap();
            make_node(file.as_handle(), FIFO_TAG).unwrap();
            Self(path)
        }

        fn open(&self, read: bool, write: bool) -> Named {
            Named::open(self.0.to_str().unwrap(), read, write).unwrap()
        }
    }

    impl Drop for Node {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    const NEVER: &dyn Fn() -> bool = &|| false;

    #[test]
    fn an_ordinary_file_is_not_a_fifo() {
        let path = std::env::temp_dir().join(format!("zacosh-named-file-{}", std::process::id()));
        std::fs::write(&path, "x").unwrap();
        let opened = Named::open(path.to_str().unwrap(), true, false);
        assert_eq!(opened.unwrap_err().raw_os_error(), Some(CANNOT_ACCESS));
        std::fs::remove_file(&path).unwrap();
    }

    /// 연 FIFO의 자리에서 적힌 주인을 읽을 수 있어야 연 것을 보고 다시 검사한다.
    #[test]
    fn an_open_fifo_shows_who_owns_it() {
        use crate::attributes::{WRITE_ACCESS, recorded, write};
        let node = Node::new("owner");
        let place = OpenOptions::new()
            .access_mode(WRITE_ACCESS)
            .custom_flags(0x0220_0000)
            .open(&node.0)
            .unwrap();
        write(place.as_handle(), 0, 0, 0o600).unwrap();
        drop(place);
        let opened = node.open(true, true);
        assert_eq!(
            recorded(opened.node().as_handle()).unwrap(),
            Some((Some(0), Some(0), Some(0o600)))
        );
    }

    #[test]
    fn opening_waits_for_the_other_side_and_can_be_given_up() {
        let node = Node::new("meet");
        let reader = node.open(true, false);
        let asked = std::cell::Cell::new(0);
        let twice = || {
            asked.set(asked.get() + 1);
            asked.get() > 2
        };
        assert!(!reader.meet(&twice));
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(30));
                let writer = node.open(false, true);
                assert!(writer.meet(NEVER));
                assert_eq!(writer.write(b"hi").unwrap(), 2);
            });
            assert!(reader.meet(NEVER));
        });
        let mut buffer = [0; 8];
        assert_eq!(reader.read_unless(&mut buffer, NEVER).unwrap(), Some(2));
        assert_eq!(reader.read_unless(&mut buffer, NEVER).unwrap(), Some(0));
        let writer = node.open(false, true);
        assert_eq!(reader.read_unless(&mut buffer, &|| true).unwrap(), None);
        drop(reader);
        assert_eq!(
            writer.write(b"x").unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
    }

    #[test]
    fn a_program_is_given_only_what_it_reads() {
        let node = Node::new("give");
        let reader = Arc::new(node.open(true, false));
        let writer = node.open(false, true);
        writer.write(b"one\ntwo\nthree\n").unwrap();
        // 읽지 않는 프로그램은 아무것도 삼키지 않는다.
        let (theirs, relay) = reader.give(true).unwrap();
        drop(theirs);
        relay.finish();
        let (theirs, relay) = reader.give(true).unwrap();
        let mut theirs = File::from(theirs);
        let mut four = [0; 4];
        theirs.read_exact(&mut four).unwrap();
        assert_eq!(&four, b"one\n");
        drop(theirs);
        relay.finish();
        // 들여다보기만 하다가 끝난 프로그램이 남긴 것은 돌아온다.
        let (theirs, relay) = reader.give(true).unwrap();
        let started = Instant::now();
        while Asker::default().look(theirs.as_handle()) == Found::Empty {
            assert!(started.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(10));
        }
        drop(theirs);
        relay.finish();
        drop(writer);
        let (theirs, relay) = reader.give(true).unwrap();
        let mut rest = String::new();
        File::from(theirs).read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "two\nthree\n");
        relay.finish();
    }

    #[test]
    fn what_a_program_writes_arrives_before_it_is_finished_with() {
        let node = Node::new("collect");
        let reader = node.open(true, false);
        let writer = Arc::new(node.open(false, true));
        let (theirs, relay) = writer.give(false).unwrap();
        File::from(theirs).write_all(b"from a program").unwrap();
        relay.finish();
        let mut buffer = [0; 32];
        assert_eq!(reader.read_unless(&mut buffer, &|| true).unwrap(), Some(14));
        // 다른 프로그램이 아직 파이프를 쥐고 있어도 끝없이 기다리지 않는다.
        let (theirs, relay) = writer.give(false).unwrap();
        relay.finish();
        // 읽는 쪽이 사라지면 프로그램도 안다.
        drop(reader);
        let mut theirs = File::from(theirs);
        let started = Instant::now();
        while theirs.write_all(b"x").is_ok() {
            assert!(started.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(5));
        }
    }
}
