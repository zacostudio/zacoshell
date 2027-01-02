//! 이름 없는 파이프. 바이트는 Windows의 파이프에 있고, Windows가 모르는 것(시각, 누가 어느 끝을 쥐었는지)은 함께 보는
//! 표([`super::pipe_table`])에 적는다. 쥔 이를 적어 두어서 `/proc/PID/fd/번호`로 다른 프로세스가 쥔 끝까지 다시 열 수 있다.

use std::fs;
use std::io::{self, Read, Write};
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, IntoRawHandle};

use zacosh_win32::pipe::{self as win, Asker, Found};
use zacosh_win32::process;
use zacosh_win32::shared::{Turn, coarse_now};

use super::pipe_table::{READ, Table, WRITE};
use super::windows_host::errno;
use crate::domain::errno::Errno;
use crate::domain::port::{
    Entry, File, Kind, Open, Passed, Ready, Status, Stream, Whence, filesystem,
};

/// Linux의 파이프가 담는 양.
const CAPACITY: usize = 64 << 10;
/// 이만큼까지는 나뉘지 않고 한꺼번에 쓴다 (`PIPE_BUF`). 빈자리가 이보다 적으면 찬 것으로 친다.
const ATOMIC: u32 = 4096;
/// 기다리지 않고 읽는 이들이 서로의 차례를 기다리는 시간. 읽는 것은 아주 짧으므로 보통은 바로 온다.
const TURN: std::time::Duration = std::time::Duration::from_millis(100);

fn value(file: &fs::File) -> u64 {
    file.as_raw_handle() as usize as u64
}

/// 연 파이프. 한쪽만 쥐는 것이 보통이고, `/proc`으로 읽고 쓰려고 다시 열면 둘 다 쥔다.
pub(super) struct Pipe {
    reader: Option<fs::File>,
    writer: Option<fs::File>,
    /// 번호. 두 끝이 같고 어느 프로세스에서 보아도 같다.
    number: u64,
    /// 이 프로세스가 마지막으로 적은 읽은 때와 쓴 때.
    told: [u64; 2],
    asker: Asker,
    /// 쓰는 쪽에 묻는 이.
    other: Asker,
    /// 기다리지 않고 읽는 이들의 차례. 그렇게 읽을 때 만든다.
    turn: Option<Turn>,
}

impl Pipe {
    /// `owner`는 이 파이프를 처음 적을 때의 주인이다.
    fn new(
        reader: Option<fs::File>,
        writer: Option<fs::File>,
        number: u64,
        owner: Option<u32>,
    ) -> Self {
        let pipe = Self::unlisted(reader, writer, number);
        if let Some(table) = Table::hold() {
            table.describe(number, owner, false);
            pipe.enlist(&table);
        }
        pipe
    }

    fn unlisted(reader: Option<fs::File>, writer: Option<fs::File>, number: u64) -> Self {
        Self {
            reader,
            writer,
            number,
            told: [0; 2],
            asker: Asker::default(),
            other: Asker::default(),
            turn: None,
        }
    }

    fn enlist(&self, table: &Table) {
        for (side, file) in [(READ, &self.reader), (WRITE, &self.writer)] {
            if let Some(file) = file {
                table.enlist(self.number, side, value(file));
            }
        }
    }

    /// 읽었거나([`READ`]) 썼다([`WRITE`]).
    fn touch(&mut self, side: u32) {
        let (now, told) = (coarse_now(), &mut self.told[side as usize - 1]);
        if now != *told {
            *told = now;
            if let Some(table) = Table::hold() {
                table.touch(self.number, side, now);
            }
        }
    }

    /// 다른 쪽이 모두 닫힌 뒤에 누가 그쪽을 다시 열었으면, 그이가 넣어 준 핸들로 갈아탄다. 갈아탔으면 `true`다.
    fn switch(&mut self, side: u32) -> bool {
        let file = if side == READ {
            &mut self.reader
        } else {
            &mut self.writer
        };
        let Some(old) = file else {
            return false;
        };
        let new = Table::hold()
            .and_then(|table| table.switch(self.number, value(old)))
            .and_then(process::adopt_handle);
        let Some(new) = new else {
            return false;
        };
        *old = fs::File::from(new);
        true
    }

    /// 지금 쓸 수 있는 바이트 수. 읽는 쪽이 어떤지 알 길이 없으면 `None`이다.
    fn room(&mut self) -> Option<u32> {
        let writer = self.writer.as_ref()?.as_handle();
        let Some((all, left)) = self.other.space(writer) else {
            return Some(0);
        };
        if left >= ATOMIC.min(all) {
            return Some(left);
        }
        // 찼거나, 읽는 쪽이 기다리며 자리를 미리 차지하고 있다. 읽는 쪽 하나를 빌려 정말로 남은 것을 본다.
        let reader = Self::end(&Table::hold()?, self.number, READ)?;
        match Asker::default().look(reader.as_handle()) {
            Found::Data(count) => Some(all.saturating_sub(count)),
            Found::Empty => Some(all),
            _ => None,
        }
    }

    fn look(&mut self) -> Option<Found> {
        let found = self.asker.look(self.reader.as_ref()?.as_handle());
        if found == Found::Closed && self.switch(READ) {
            return Some(self.asker.look(self.reader.as_ref()?.as_handle()));
        }
        Some(found)
    }

    /// 새 파이프의 읽는 쪽과 쓰는 쪽.
    pub(super) fn pair(owner: u32) -> io::Result<(Self, Self)> {
        let (reader, writer) = zacosh_win32::io::pipe_holding(CAPACITY)?;
        let number =
            zacosh_win32::io::pipe_number(reader.as_handle()).ok_or(io::ErrorKind::Other)?;
        let reader = Self::unlisted(Some(reader.into()), None, number);
        let writer = Self::unlisted(None, Some(writer.into()), number);
        if let Some(table) = Table::hold() {
            table.describe(number, Some(owner), true);
            reader.enlist(&table);
            writer.enlist(&table);
        }
        Ok((reader, writer))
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
            file: Box::new(Self::new(reader, own, id, None)),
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
        Ok(Self::new(own(*reader)?, own(*writer)?, *number, None))
    }

    /// 쥔 이가 있는 끝을 베낀다.
    fn end(table: &Table, number: u64, side: u32) -> Option<fs::File> {
        table.holders(number, side).into_iter().find_map(|holder| {
            let copy = win::borrow_from(holder.process, holder.handle).ok()?;
            // 그사이 닫히고 다른 것이 그 값을 쓰게 되었을 수 있다.
            let access = win::access(copy.as_handle());
            (if side == READ { access.0 } else { access.1 }).then(|| fs::File::from(copy))
        })
    }

    /// 번호로 찾은 파이프를 연다. 쥔 이가 있는 끝은 그 핸들을 베낀다. Windows의 파이프는 한쪽이 모두 닫히면 그쪽을 다시 열 수
    /// 없으므로, 아무도 쥐지 않은 끝을 열면 파이프를 새로 만들어 다른 쪽을 쥔 이들에게 새 핸들을 넣어 준다. 그들은 옛 파이프가
    /// 끊긴 것을 볼 때 갈아탄다([`Pipe::switch`]).
    pub(super) fn find(number: u64, read: bool, write: bool) -> Result<Self, Errno> {
        let table = Table::hold().ok_or(Errno::ENXIO)?;
        let end = |side: u32| Self::end(&table, number, side);
        let (mut reader, mut writer) = (
            if read { end(READ) } else { None },
            if write { end(WRITE) } else { None },
        );
        if read && reader.is_none() || write && writer.is_none() {
            let missing = if write && writer.is_none() {
                WRITE
            } else {
                READ
            };
            let (new_reader, new_writer) =
                zacosh_win32::io::pipe_holding(CAPACITY).map_err(|error| errno(error.into()))?;
            let (ours, theirs) = if missing == WRITE {
                (new_writer, new_reader)
            } else {
                (new_reader, new_writer)
            };
            let mut any = false;
            for holder in table.holders(number, READ + WRITE - missing) {
                let Ok(handle) = win::give_to(holder.process, theirs.as_handle()) else {
                    continue;
                };
                any |= table.replace(holder, handle);
            }
            if !any {
                // 양쪽 다 쥔 이가 없으면 없어진 파이프다.
                return Err(Errno::ENXIO);
            }
            let (ours, theirs) = (Some(ours.into()), Some(theirs.into()));
            if missing == WRITE {
                writer = ours;
                if read {
                    reader = theirs;
                }
            } else {
                reader = ours;
                if write {
                    writer = theirs;
                }
            }
        }
        let pipe = Self::unlisted(reader, writer, number);
        table.describe(number, None, false);
        pipe.enlist(&table);
        Ok(pipe)
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        // 핸들이 닫히기 전에 줄을 지운다. 그 값은 곧 다른 것이 쓸 수 있다.
        let Some(table) = Table::hold() else {
            return;
        };
        for file in [&self.reader, &self.writer].into_iter().flatten() {
            if let Some(unused) = table.leave(self.number, value(file)) {
                drop(process::adopt_handle(unused));
            }
        }
    }
}

impl File for Pipe {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Errno> {
        loop {
            let reader = self.reader.as_mut().ok_or(Errno::EBADF)?;
            // 쓰는 쪽이 모두 닫혔으면 0이거나 오류다.
            let count = match reader.read(buffer) {
                Err(error) if error.kind() != io::ErrorKind::BrokenPipe => {
                    return Err(errno(error));
                }
                count => count.unwrap_or(0),
            };
            if count == 0 && !buffer.is_empty() && self.switch(READ) {
                continue;
            }
            if count > 0 {
                self.touch(READ);
            }
            return Ok(count);
        }
    }

    /// Windows에는 한 번만 기다리지 않는 읽기가 없어서, 먼저 묻고 읽는다. 여러 프로세스가 한 바이트씩 나눠 갖는 파이프(GNU make의
    /// 작업 표)에서는 그사이 남이 가져가면 다음 것이 올 때까지 멈추므로, 묻고 읽는 동안 차례를 쥔다.
    fn read_now(&mut self, buffer: &mut [u8]) -> Result<usize, Errno> {
        let turn = match self.turn.take() {
            Some(turn) => turn,
            None => match Turn::new(&format!("pipe-turn-{:x}", self.number)) {
                Ok(turn) => turn,
                Err(_) => return self.read(buffer),
            },
        };
        let result = match turn.take(TURN) {
            Some(_taken) if self.look() != Some(Found::Empty) => self.read(buffer),
            _ => Err(Errno::EAGAIN),
        };
        self.turn = Some(turn);
        result
    }

    fn write(&mut self, bytes: &[u8]) -> Result<usize, Errno> {
        loop {
            let writer = self.writer.as_mut().ok_or(Errno::EBADF)?;
            return match writer.write(bytes) {
                Ok(count) => {
                    if count > 0 {
                        self.touch(WRITE);
                    }
                    Ok(count)
                }
                // 읽는 쪽이 모두 닫혔다 (ERROR_NO_DATA, ERROR_BROKEN_PIPE).
                Err(error)
                    if error.kind() == io::ErrorKind::BrokenPipe
                        || matches!(error.raw_os_error(), Some(109 | 232)) =>
                {
                    if self.switch(WRITE) {
                        continue;
                    }
                    Err(Errno::EPIPE)
                }
                Err(error) => Err(errno(error)),
            };
        }
    }

    fn write_now(&mut self, bytes: &[u8]) -> Result<usize, Errno> {
        let length = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
        let fits = match self.room() {
            None => length,
            Some(room) if length <= room => length,
            // 작은 것은 나누지 않고, 큰 것은 쪽 단위로 들어가는 만큼만 쓴다.
            Some(room) if length > ATOMIC && room >= ATOMIC => room / ATOMIC * ATOMIC,
            Some(_) => return Err(Errno::EAGAIN),
        };
        self.write(&bytes[..fits as usize])
    }

    fn capacity(&mut self) -> Option<u32> {
        let end = self.writer.as_ref().or(self.reader.as_ref())?;
        let known = Asker::default().space(end.as_handle());
        Some(known.map_or(CAPACITY as u32, |(all, _)| all))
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
        let [accessed, modified] = Table::hold()
            .map_or([0; 2], |table| table.times(self.number))
            .map(|time| ((time / 1_000_000_000) as i64, (time % 1_000_000_000) as u32));
        Ok(Status {
            accessed,
            ..Status::plain(Kind::Pipe, 0o600, self.number, filesystem::PIPES).at(modified)
        })
    }

    fn marks(&self) -> Option<(u32, u32, u32)> {
        Table::hold()?.marks(self.number)
    }

    fn set_marks(&mut self, user: u32, group: u32, mode: u32) -> bool {
        Table::hold().is_some_and(|table| table.set_marks(self.number, (user, group, mode)))
    }

    fn again(&self, options: Open) -> Result<Box<dyn File + Send>, Errno> {
        Self::find(self.number, options.read, options.write)
            .map(|pipe| Box::new(pipe) as Box<dyn File + Send>)
    }

    fn unread(&mut self) -> Result<u32, Errno> {
        let found = match &self.reader {
            Some(_) => self.look(),
            // 쓰는 쪽은 읽는 쪽 하나를 잠깐 빌려 묻는다.
            None => Self::end(&Table::hold().ok_or(Errno::ENOTTY)?, self.number, READ)
                .map(|reader| Asker::default().look(reader.as_handle())),
        };
        Ok(match found {
            Some(Found::Data(count)) => count,
            _ => 0,
        })
    }

    fn ready(&mut self) -> Ready {
        Ready {
            read: matches!(self.look(), Some(Found::Data(_))),
            write: self.writer.is_some()
                && (self.room().is_none_or(|room| room >= ATOMIC) || self.hang_up() != 0),
        }
    }

    fn hang_up(&mut self) -> u16 {
        /// `POLLERR`, `POLLHUP`.
        const FAILED: u16 = 0x8;
        const HUNG_UP: u16 = 0x10;
        let closed = self.look() == Some(Found::Closed);
        let broken = |pipe: &mut Self| {
            pipe.writer
                .as_ref()
                .is_some_and(|writer| pipe.other.is_broken(writer.as_handle()))
        };
        let broken = broken(self) && !(self.switch(WRITE) && !broken(self));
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
        let (reader, mut writer) = Pipe::pair(1000).unwrap();
        let mut both = reader.again(open(true, true)).unwrap();
        writer.write(b"a").unwrap();
        both.write(b"b").unwrap();
        let mut buffer = [0; 8];
        assert_eq!(both.read(&mut buffer), Ok(2));
        assert_eq!(&buffer[..2], b"ab");
        drop((both, reader));
        assert_eq!(writer.write(b"c"), Err(Errno::EPIPE));
        // 아무도 쥐지 않은 끝도 다시 열린다.
        let mut again = writer.again(open(true, false)).unwrap();
        assert_eq!(writer.hang_up(), 0);
        assert_eq!(writer.write(b"d"), Ok(1));
        assert_eq!(again.read(&mut buffer), Ok(1));
        let mut third = writer.again(open(true, false)).unwrap();
        drop(writer);
        assert_eq!(third.read(&mut buffer), Ok(0));
        let mut writer = third.again(open(false, true)).unwrap();
        assert_eq!(writer.write(b"e"), Ok(1));
        assert_eq!(buffer[0], b'd');
        assert!(again.ready().read);
        assert_eq!((third.read(&mut buffer), buffer[0]), (Ok(1), b'e'));
        drop(writer);
        assert_eq!(again.read(&mut buffer), Ok(0));
    }

    #[test]
    fn of_many_who_read_without_waiting_one_gets_the_byte() {
        use std::sync::{Arc, Barrier, mpsc};
        const READERS: usize = 4;
        const ROUNDS: usize = 200;
        let (reader, mut writer) = Pipe::pair(1000).unwrap();
        let start = Arc::new(Barrier::new(READERS + 1));
        let (sender, results) = mpsc::channel();
        for _ in 0..READERS {
            let (start, sender) = (Arc::clone(&start), sender.clone());
            let mut reader = reader.again(open(true, false)).unwrap();
            std::thread::spawn(move || {
                for _ in 0..ROUNDS {
                    start.wait();
                    // 시스템 콜처럼, 읽을 것이 있는지 먼저 본다.
                    let found = if reader.ready().read {
                        reader.read_now(&mut [0])
                    } else {
                        Err(Errno::EAGAIN)
                    };
                    sender.send(found).unwrap();
                }
            });
        }
        for round in 0..ROUNDS {
            writer.write(b"+").unwrap();
            start.wait();
            let found: Vec<_> = (0..READERS)
                .map(|_| {
                    results
                        .recv_timeout(std::time::Duration::from_secs(5))
                        .unwrap_or_else(|_| panic!("round {round}: a read waits"))
                })
                .collect();
            let got = found.iter().filter(|found| **found == Ok(1)).count();
            let none = Err(Errno::EAGAIN);
            assert_eq!(
                got + found.iter().filter(|found| **found == none).count(),
                READERS
            );
            assert!(got <= 1);
            if got == 0 {
                // 서로 묻느라 아무도 못 가져갔으면 남아 있다.
                assert_eq!(
                    writer.again(open(true, false)).unwrap().read_now(&mut [0]),
                    Ok(1)
                );
            }
        }
    }

    #[test]
    fn a_pipe_belongs_to_who_made_it() {
        let (reader, mut writer) = Pipe::pair(12).unwrap();
        assert_eq!(reader.marks(), Some((12, 12, 0o010_600)));
        assert!(writer.set_marks(12, 13, 0o640));
        assert_eq!(reader.marks(), Some((12, 13, 0o010_640)));
    }

    #[test]
    fn times_move_when_bytes_do() {
        let (mut reader, mut writer) = Pipe::pair(1000).unwrap();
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
