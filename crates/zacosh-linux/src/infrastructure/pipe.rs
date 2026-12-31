//! 이름 없는 파이프. 바이트는 Windows의 파이프에 있고, Windows가 모르는 것(시각, 누가 어느 끝을 쥐었는지)은 함께 보는
//! 메모리에 적는다. 쥔 이를 적어 두어서 `/proc/PID/fd/번호`로 다른 프로세스가 쥔 끝까지 다시 열 수 있다.

use std::fs;
use std::io::{self, Read, Write};
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, IntoRawHandle, OwnedHandle};

use zacosh_win32::pipe::{self as win, Asker, Found};
use zacosh_win32::process;
use zacosh_win32::shared::{Block, Grip, coarse_now};

use super::windows_host::errno;
use crate::domain::errno::Errno;
use crate::domain::port::{
    Entry, File, Kind, Open, Passed, Ready, Status, Stream, Whence, filesystem,
};

/// 시각 셋: 읽은 때, 쓴 때, 만든 때 (1970년부터의 나노초). 읽거나 쓴 적이 없으면 0이다.
const TIMES: usize = 24;
/// 끝을 쥔 이들: 프로세스, 어느 끝(1 읽기, 2 쓰기, 0 빈 줄), 태어난 때, 핸들.
const ROW: usize = 24;
const ROWS: usize = 128;
const SIZE: usize = TIMES + ROW * ROWS;
fn word(bytes: &[u8], at: usize) -> u64 {
    let mut word = [0; 8];
    word.copy_from_slice(&bytes[at..at + 8]);
    u64::from_le_bytes(word)
}

/// 파이프 하나에 대해 적어 둔 것.
struct Record {
    block: Block,
    /// 이 프로세스가 마지막으로 적은 읽은 때와 쓴 때.
    told: [u64; 2],
}

impl Record {
    fn of(number: u64) -> Option<Self> {
        let (block, fresh) = Block::create(&format!("pipe-{number:x}"), SIZE).ok()?;
        if fresh {
            block.hold().ok()?.write(16, &coarse_now().to_le_bytes());
        }
        Some(Self {
            block,
            told: [0; 2],
        })
    }

    /// 읽었거나(0) 썼다(1).
    fn touch(&mut self, what: usize) {
        let now = coarse_now();
        if now == self.told[what] {
            return;
        }
        self.told[what] = now;
        if let Ok(grip) = self.block.hold() {
            grip.write(what * 8, &now.to_le_bytes());
        }
    }

    /// 읽은 때와 쓴 때.
    fn times(&self) -> [(i64, u32); 2] {
        let mut bytes = [0; TIMES];
        if let Ok(grip) = self.block.hold() {
            grip.read(0, &mut bytes);
        }
        let made = word(&bytes, 16);
        [word(&bytes, 0), word(&bytes, 8)].map(|time| {
            let time = time.max(made);
            ((time / 1_000_000_000) as i64, (time % 1_000_000_000) as u32)
        })
    }

    fn row(process: u32, side: u32, born: u64, handle: u64) -> [u8; ROW] {
        let mut row = [0; ROW];
        row[..4].copy_from_slice(&process.to_le_bytes());
        row[4..8].copy_from_slice(&side.to_le_bytes());
        row[8..16].copy_from_slice(&born.to_le_bytes());
        row[16..].copy_from_slice(&handle.to_le_bytes());
        row
    }

    /// 줄마다 `work`를 하고, 참이면 거기서 멈춘다.
    fn each(grip: &Grip<'_>, mut work: impl FnMut(usize, &[u8; ROW]) -> bool) {
        for index in 0..ROWS {
            let at = TIMES + index * ROW;
            let mut row = [0; ROW];
            grip.read(at, &mut row);
            if work(at, &row) {
                return;
            }
        }
    }

    fn enlist(&self, side: u32, file: &fs::File) {
        let own = std::process::id();
        let new = Self::row(
            own,
            side,
            process::created(own).unwrap_or(0),
            file.as_raw_handle() as usize as u64,
        );
        let Ok(grip) = self.block.hold() else {
            return;
        };
        let mut place = None;
        Self::each(&grip, |at, row| {
            let free = word(row, 0) >> 32 == 0;
            if free {
                place = Some(at);
            }
            free
        });
        // 다 찼으면 갑자기 죽은 프로세스의 줄을 쓴다.
        if place.is_none() {
            Self::each(&grip, |at, row| {
                let dead = process::created(word(row, 0) as u32) != Some(word(row, 8));
                if dead {
                    place = Some(at);
                }
                dead
            });
        }
        if let Some(at) = place {
            grip.write(at, &new);
        }
    }

    fn leave(&self, file: &fs::File) {
        let (own, handle) = (std::process::id(), file.as_raw_handle() as usize as u64);
        let Ok(grip) = self.block.hold() else {
            return;
        };
        Self::each(&grip, |at, row| {
            let mine =
                word(row, 0) as u32 == own && word(row, 0) >> 32 != 0 && word(row, 16) == handle;
            if mine {
                grip.write(at, &[0; ROW]);
            }
            mine
        });
    }

    /// 어느 프로세스든 쥐고 있는 끝(1 읽기, 2 쓰기)의 복제본.
    fn borrow(&self, side: u32) -> Option<fs::File> {
        let mut rows = Vec::new();
        Self::each(&self.block.hold().ok()?, |_, row| {
            if word(row, 0) >> 32 == u64::from(side) {
                rows.push(*row);
            }
            false
        });
        rows.iter().find_map(|row| {
            let owner = word(row, 0) as u32;
            if process::created(owner) != Some(word(row, 8)) {
                return None;
            }
            let copy = win::borrow_from(owner, word(row, 16)).ok()?;
            // 그사이 닫히고 다른 것이 그 값을 쓰게 되었을 수 있다.
            let access = win::access(copy.as_handle());
            (if side == 1 { access.0 } else { access.1 }).then(|| fs::File::from(copy))
        })
    }
}

/// 연 파이프. 한쪽만 쥐는 것이 보통이고, `/proc`으로 읽고 쓰려고 다시 열면 둘 다 쥔다.
pub(super) struct Pipe {
    reader: Option<fs::File>,
    writer: Option<fs::File>,
    /// 번호. 두 끝이 같고 어느 프로세스에서 보아도 같다.
    number: u64,
    record: Option<Record>,
    asker: Asker,
    /// 쓰는 쪽에 묻는 이.
    other: Asker,
}

impl Pipe {
    fn new(reader: Option<fs::File>, writer: Option<fs::File>, number: u64) -> Self {
        let record = Record::of(number);
        if let Some(record) = &record {
            for (side, file) in [(1, &reader), (2, &writer)] {
                if let Some(file) = file {
                    record.enlist(side, file);
                }
            }
        }
        Self {
            reader,
            writer,
            number,
            record,
            asker: Asker::default(),
            other: Asker::default(),
        }
    }

    /// 새 파이프의 읽는 쪽과 쓰는 쪽.
    pub(super) fn pair() -> io::Result<(Self, Self)> {
        let (reader, writer) = io::pipe()?;
        let (reader, writer) = (OwnedHandle::from(reader), OwnedHandle::from(writer));
        let number =
            zacosh_win32::io::pipe_number(reader.as_handle()).ok_or(io::ErrorKind::Other)?;
        Ok((
            Self::new(Some(reader.into()), None, number),
            Self::new(None, Some(writer.into()), number),
        ))
    }

    /// 쉘에게서 물려받은 표준 입출력 `number`.
    pub(super) fn inherited(handle: BorrowedHandle<'_>, number: u32) -> Option<Stream> {
        let (reads, writes) = win::access(handle);
        // 두 쪽으로 다 쓸 수 있는 파이프면 번호가 정한다.
        let writer = if reads && writes { number != 0 } else { writes };
        let own = fs::File::from(handle.try_clone_to_owned().ok()?);
        // 다른 프로세스가 읽으며 기다리고 있으면 번호를 알 수 없다. 그때는 이 프로세스에서만 통하는 것을 쓴다.
        let id = win::number(handle).unwrap_or(handle.as_raw_handle() as usize as u64);
        let (reader, own) = if writer {
            (None, Some(own))
        } else {
            (Some(own), None)
        };
        Some(Stream {
            file: Box::new(Self::new(reader, own, id)),
            path: String::new(),
            flags: u64::from(writer),
        })
    }

    pub(super) fn adopt(passed: &Passed) -> Result<Self, Errno> {
        let Passed::Pipe {
            reader,
            writer,
            number,
        } = passed
        else {
            return Err(Errno::EBADF);
        };
        let own = |handle: u64| match handle {
            0 => Ok(None),
            _ => process::adopt_handle(handle)
                .map(|handle| Some(fs::File::from(handle)))
                .ok_or(Errno::EBADF),
        };
        Ok(Self::new(own(*reader)?, own(*writer)?, *number))
    }

    /// 번호로 찾은 파이프를 연다. 그 끝을 쥔 이가 아무도 없으면 `ENXIO`다: Windows의 파이프는 한쪽이 모두 닫히면 그쪽을 다시 열
    /// 수 없다.
    pub(super) fn find(number: u64, read: bool, write: bool) -> Result<Self, Errno> {
        let record = Record::of(number).ok_or(Errno::ENXIO)?;
        let end = |wanted: bool, side| {
            wanted
                .then(|| record.borrow(side).ok_or(Errno::ENXIO))
                .transpose()
        };
        let (reader, writer) = (end(read, 1)?, end(write, 2)?);
        Ok(Self::new(reader, writer, number))
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        // 핸들이 닫히기 전에 줄을 지운다. 그 값은 곧 다른 것이 쓸 수 있다.
        if let Some(record) = &self.record {
            for file in [&self.reader, &self.writer].into_iter().flatten() {
                record.leave(file);
            }
        }
    }
}

impl File for Pipe {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Errno> {
        let reader = self.reader.as_mut().ok_or(Errno::EBADF)?;
        match reader.read(buffer) {
            Ok(count) => {
                if count > 0
                    && let Some(record) = &mut self.record
                {
                    record.touch(0);
                }
                Ok(count)
            }
            // 쓰는 쪽이 모두 닫혔다: 끝이다.
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(0),
            Err(error) => Err(errno(error)),
        }
    }

    fn write(&mut self, bytes: &[u8]) -> Result<usize, Errno> {
        let writer = self.writer.as_mut().ok_or(Errno::EBADF)?;
        match writer.write(bytes) {
            Ok(count) => {
                if count > 0
                    && let Some(record) = &mut self.record
                {
                    record.touch(1);
                }
                Ok(count)
            }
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
        let [accessed, modified] = self.record.as_ref().map_or([(0, 0); 2], Record::times);
        Ok(Status {
            accessed,
            ..Status::plain(Kind::Pipe, 0o600, self.number, filesystem::PIPES).at(modified)
        })
    }

    fn again(&self, options: Open) -> Result<Box<dyn File + Send>, Errno> {
        Self::find(self.number, options.read, options.write)
            .map(|pipe| Box::new(pipe) as Box<dyn File + Send>)
    }

    fn ready(&mut self) -> Ready {
        Ready {
            read: self
                .reader
                .as_ref()
                .is_some_and(|reader| self.asker.look(reader.as_handle()) == Found::Data),
            write: self.writer.is_some(),
        }
    }

    fn hang_up(&mut self) -> u16 {
        /// `POLLERR`, `POLLHUP`.
        const FAILED: u16 = 0x8;
        const HUNG_UP: u16 = 0x10;
        let closed = self
            .reader
            .as_ref()
            .is_some_and(|reader| self.asker.look(reader.as_handle()) == Found::Closed);
        let broken = self
            .writer
            .as_ref()
            .is_some_and(|writer| self.other.is_broken(writer.as_handle()));
        (u16::from(closed) * HUNG_UP) | (u16::from(broken) * FAILED)
    }

    fn pass(&self) -> Result<Passed, Errno> {
        let give = |file: &Option<fs::File>| match file {
            None => Ok(0),
            Some(file) => process::inheritable(file.as_handle())
                .map(|handle| handle.into_raw_handle() as usize as u64)
                .map_err(|_| Errno::EBADF),
        };
        let reader = give(&self.reader)?;
        let writer = give(&self.writer).inspect_err(|_| {
            drop(process::adopt_handle(reader));
        })?;
        Ok(Passed::Pipe {
            reader,
            writer,
            number: self.number,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn open(read: bool, write: bool) -> Open {
        Open {
            read,
            write,
            ..Open::default()
        }
    }

    #[test]
    fn either_end_opens_both_while_somebody_holds_them() {
        let (reader, mut writer) = Pipe::pair().unwrap();
        let mut both = reader.again(open(true, true)).unwrap();
        writer.write(b"a").unwrap();
        both.write(b"b").unwrap();
        let mut buffer = [0; 8];
        assert_eq!(both.read(&mut buffer), Ok(2));
        assert_eq!(&buffer[..2], b"ab");
        drop((both, reader));
        assert_eq!(writer.again(open(true, false)).err(), Some(Errno::ENXIO));
        assert_eq!(writer.write(b"c"), Err(Errno::EPIPE));
    }

    #[test]
    fn times_move_when_bytes_do() {
        let (mut reader, mut writer) = Pipe::pair().unwrap();
        let made = reader.status().unwrap();
        assert_eq!(made.accessed, made.modified);
        std::thread::sleep(std::time::Duration::from_millis(40));
        writer.write(b"a").unwrap();
        let written = reader.status().unwrap();
        assert!(written.modified > made.modified && written.accessed == made.accessed);
        assert_eq!(written.changed, written.modified);
        std::thread::sleep(std::time::Duration::from_millis(40));
        reader.read(&mut [0]).unwrap();
        let read = writer.status().unwrap();
        assert!(read.accessed > written.modified && read.modified == written.modified);
        drop(writer);
        assert_eq!(reader.hang_up(), 0x10);
        assert!(!reader.ready().read);
    }
}
