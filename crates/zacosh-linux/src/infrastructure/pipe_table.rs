//! 파이프들에 대해 Windows가 모르는 것을 적어 두는 표: 만든 이, 시각, 누가 어느 끝을 쥐었는가. 모든 프로세스가 한 표를 함께
//! 본다. 파이프마다 메모리를 따로 만들면 파이프 하나를 만드는 데 드는 시간의 3분의 1이 거기에 든다.
//!
//! 번호로 자리를 정하는 해시 표다. 지운 줄은 [`GONE`]으로 남겨, 찾다가 멈추지 않게 한다.

use std::sync::OnceLock;

use zacosh_win32::process;
use zacosh_win32::shared::{Block, Grip, coarse_now};

/// 머리말: 쓴 적이 있는 줄의 수 (지운 것도 센다).
const HEADER: usize = 64;
const ROW: usize = 64;
const ROWS: usize = 8192;
const WORDS: usize = ROW / 8;

const EMPTY: u64 = 0;
const GONE: u64 = u64::MAX;

/// 파이프의 끝.
pub(super) const READ: u32 = 1;
pub(super) const WRITE: u32 = 2;
/// 파이프 자신에 대한 줄.
const ABOUT: u32 = 3;

/// 파이프의 주인, 그룹, 권한.
pub(super) type Marks = (u32, u32, u32);

/// 한 줄. 칸의 뜻은 무엇에 대한 줄이냐에 따라 다르다.
///
/// 끝을 쥔 이: 파이프 번호, 프로세스와 끝, 태어난 때, 핸들, 새로 받은 핸들.
/// 파이프 자신: 파이프 번호, 0과 [`ABOUT`], 읽은 때, 쓴 때, 만든 때, 주인과 그룹, 권한.
type Row = [u64; WORDS];

fn side(row: &Row) -> u32 {
    (row[1] >> 32) as u32
}

fn process_of(row: &Row) -> u32 {
    row[1] as u32
}

/// 누가 쥔 끝.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Holder {
    pub(super) process: u32,
    pub(super) handle: u64,
    at: usize,
}

fn block() -> Option<&'static Block> {
    static BLOCK: OnceLock<Option<Block>> = OnceLock::new();
    BLOCK
        .get_or_init(|| {
            Block::create("pipes", HEADER + ROWS * ROW)
                .ok()
                .map(|(block, _)| block)
        })
        .as_ref()
}

fn own_birth() -> u64 {
    static BORN: OnceLock<u64> = OnceLock::new();
    *BORN.get_or_init(|| process::created(process::own_id()).unwrap_or(0))
}

/// 표를 쥔 것.
pub(super) struct Table(Grip<'static>);

impl Table {
    pub(super) fn hold() -> Option<Self> {
        block()?.hold().ok().map(Self)
    }

    fn get(&self, at: usize) -> Row {
        let mut bytes = [0; ROW];
        self.0.read(HEADER + at * ROW, &mut bytes);
        let mut row = [0; WORDS];
        for (word, bytes) in row.iter_mut().zip(bytes.as_chunks::<8>().0) {
            *word = u64::from_le_bytes(*bytes);
        }
        row
    }

    fn put(&self, at: usize, row: &Row) {
        let mut bytes = [0; ROW];
        for (bytes, word) in bytes.as_chunks_mut::<8>().0.iter_mut().zip(row) {
            *bytes = word.to_le_bytes();
        }
        self.0.write(HEADER + at * ROW, &bytes);
    }

    fn set(&self, at: usize, word: usize, value: u64) {
        self.0
            .write(HEADER + at * ROW + word * 8, &value.to_le_bytes());
    }

    fn used(&self) -> usize {
        let mut count = [0; 8];
        self.0.read(0, &mut count);
        u64::from_le_bytes(count) as usize
    }

    fn set_used(&self, count: usize) {
        self.0.write(0, &(count as u64).to_le_bytes());
    }

    /// 번호 `number`의 줄이 있을 수 있는 자리들을 차례로 본다. `work`가 참이면 거기서 멈춘다. 빈 줄이 나오면 끝이다.
    fn each(&self, number: u64, mut work: impl FnMut(usize, &Row) -> bool) {
        let first = (number.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 51) as usize % ROWS;
        for step in 0..ROWS {
            let at = (first + step) % ROWS;
            let row = self.get(at);
            if row[0] == EMPTY || row[0] == number && work(at, &row) {
                return;
            }
        }
    }

    fn add(&self, row: &Row) {
        if self.used() >= ROWS / 2 {
            self.sweep();
        }
        let first = (row[0].wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 51) as usize % ROWS;
        for step in 0..ROWS {
            let at = (first + step) % ROWS;
            match self.get(at)[0] {
                EMPTY => self.set_used(self.used() + 1),
                GONE => {}
                _ => continue,
            }
            self.put(at, row);
            return;
        }
    }

    fn remove(&self, at: usize) {
        // 다음 줄이 비었으면 이 줄도 비워도 된다: 찾는 이가 여기서 멈춰도 잃는 것이 없다.
        if self.get((at + 1) % ROWS)[0] == EMPTY {
            self.set(at, 0, EMPTY);
            self.set_used(self.used().saturating_sub(1));
        } else {
            self.set(at, 0, GONE);
        }
    }

    /// 갑자기 죽은 프로세스의 줄과, 쥔 이가 없는 파이프의 줄을 치운다.
    fn sweep(&self) {
        let rows: Vec<Row> = (0..ROWS)
            .map(|at| self.get(at))
            .filter(|row| !matches!(row[0], EMPTY | GONE))
            .collect();
        let mut born = std::collections::HashMap::new();
        let mut held = std::collections::HashSet::new();
        let holders: Vec<&Row> = rows
            .iter()
            .filter(|row| {
                side(row) != ABOUT
                    && *born
                        .entry(process_of(row))
                        .or_insert_with(|| process::created(process_of(row)))
                        == Some(row[2])
            })
            .inspect(|row| {
                held.insert(row[0]);
            })
            .collect();
        let about = rows
            .iter()
            .filter(|row| side(row) == ABOUT && held.contains(&row[0]));
        for at in 0..ROWS {
            self.set(at, 0, EMPTY);
        }
        self.set_used(0);
        let kept: Vec<&Row> = about.chain(holders).collect();
        // 산 것만으로 가득하면 더 적지 않는다: 시각과 `/proc`이 덜 맞을 뿐이다.
        for row in kept.into_iter().take(ROWS / 2 - 1) {
            self.add(row);
        }
    }

    /// 파이프를 적는다. `fresh`면 방금 만든 것이다: 그 번호로 남아 있는 것은 옛 파이프의 것이다.
    pub(super) fn describe(&self, number: u64, owner: Option<u32>, fresh: bool) {
        let mut found = false;
        self.each(number, |at, row| {
            if fresh {
                self.set(at, 0, GONE);
                return false;
            }
            found |= side(row) == ABOUT;
            found
        });
        if found {
            return;
        }
        let mut row = [0; WORDS];
        row[0] = number;
        row[1] = u64::from(ABOUT) << 32;
        row[4] = coarse_now();
        if let Some(owner) = owner {
            row[5] = u64::from(owner) | u64::from(owner) << 32;
            row[6] = 0o010_600;
        }
        self.add(&row);
    }

    fn about(&self, number: u64) -> Option<(usize, Row)> {
        let mut found = None;
        self.each(number, |at, row| {
            if side(row) == ABOUT {
                found = Some((at, *row));
            }
            found.is_some()
        });
        found
    }

    /// 읽었거나([`READ`]) 썼다([`WRITE`]).
    pub(super) fn touch(&self, number: u64, side: u32, now: u64) {
        if let Some((at, _)) = self.about(number) {
            self.set(at, 1 + side as usize, now);
        }
    }

    /// 읽은 때와 쓴 때 (1970년부터의 나노초).
    pub(super) fn times(&self, number: u64) -> [u64; 2] {
        self.about(number)
            .map_or([0; 2], |(_, row)| [row[2].max(row[4]), row[3].max(row[4])])
    }

    /// 주인을 알면 주인, 그룹, 권한.
    pub(super) fn marks(&self, number: u64) -> Option<Marks> {
        let (_, row) = self.about(number)?;
        (row[6] != 0).then_some((row[5] as u32, (row[5] >> 32) as u32, row[6] as u32))
    }

    pub(super) fn set_marks(&self, number: u64, (user, group, mode): Marks) -> bool {
        let Some((at, _)) = self.about(number) else {
            return false;
        };
        self.set(at, 5, u64::from(user) | u64::from(group) << 32);
        self.set(at, 6, u64::from(mode & 0o7777 | 0o010_000));
        true
    }

    /// 이 프로세스가 `handle`로 끝 하나를 쥔다.
    pub(super) fn enlist(&self, number: u64, side: u32, handle: u64) {
        let mut row = [0; WORDS];
        row[0] = number;
        row[1] = u64::from(process::own_id()) | u64::from(side) << 32;
        row[2] = own_birth();
        row[3] = handle;
        self.add(&row);
    }

    fn own(&self, number: u64, handle: u64) -> Option<(usize, Row)> {
        let own = process::own_id();
        let mut found = None;
        self.each(number, |at, row| {
            if side(row) != ABOUT && process_of(row) == own && row[3] == handle {
                found = Some((at, *row));
            }
            found.is_some()
        });
        found
    }

    /// 이 프로세스가 `handle`을 놓는다. 다른 프로세스가 넣어 주고 아직 쓰지 않은 핸들이 있으면 돌려준다: 닫아야 한다.
    /// 마지막이면 파이프의 줄도 지운다.
    pub(super) fn leave(&self, number: u64, handle: u64) -> Option<u64> {
        let (at, row) = self.own(number, handle)?;
        self.remove(at);
        let mut held = false;
        self.each(number, |_, row| {
            held = side(row) != ABOUT;
            held
        });
        if !held && let Some((at, _)) = self.about(number) {
            self.remove(at);
        }
        (row[4] != 0).then_some(row[4])
    }

    /// 다른 프로세스가 `handle` 대신 쓰라고 넣어 준 핸들. 가져가면 그 줄은 새 핸들의 것이 된다.
    pub(super) fn switch(&self, number: u64, handle: u64) -> Option<u64> {
        let (at, row) = self.own(number, handle)?;
        if row[4] == 0 {
            return None;
        }
        self.set(at, 3, row[4]);
        self.set(at, 4, 0);
        Some(row[4])
    }

    /// 그 끝을 쥔, 살아 있는 이들.
    pub(super) fn holders(&self, number: u64, wanted: u32) -> Vec<Holder> {
        let mut found = Vec::new();
        self.each(number, |at, row| {
            if side(row) == wanted {
                found.push((
                    row[2],
                    Holder {
                        process: process_of(row),
                        // 새로 받은 것이 있으면 그것이 지금 통하는 것이다.
                        handle: if row[4] == 0 { row[3] } else { row[4] },
                        at,
                    },
                ));
            }
            false
        });
        found
            .into_iter()
            .filter(|(born, holder)| process::created(holder.process) == Some(*born))
            .map(|(_, holder)| holder)
            .collect()
    }

    /// `holder`가 앞으로 쓸 핸들 `handle`(그 프로세스 안에서의 값)을 적는다. 전에 넣어 주고 쓰지 않은 것이 있으면
    /// `false`이고 적지 않는다.
    pub(super) fn replace(&self, holder: Holder, handle: u64) -> bool {
        if self.get(holder.at)[4] != 0 {
            return false;
        }
        self.set(holder.at, 4, handle);
        true
    }
}

/// 표를 쥔 채로 `work`를 한다: 표를 쥔 프로세스가 멈춰 세워지는 일이 없게 한다.
pub(super) fn quietly(work: impl FnOnce()) {
    let _table = Table::hold();
    work();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_come_and_go_with_their_holders() {
        // Windows가 주지 않는 번호다.
        let number = 0xFFFF_0000_0000_0001 ^ u64::from(process::own_id()) << 8;
        let table = Table::hold().unwrap();
        table.describe(number, Some(7), true);
        table.enlist(number, READ, 0x10);
        table.enlist(number, WRITE, 0x20);
        assert_eq!(table.marks(number), Some((7, 7, 0o010_600)));
        assert!(table.set_marks(number, (7, 9, 0o640)));
        assert_eq!(table.marks(number), Some((7, 9, 0o010_640)));
        let writer = table.holders(number, WRITE)[0];
        assert!(table.replace(writer, 0x30) && !table.replace(writer, 0x40));
        assert_eq!(table.switch(number, 0x10), None);
        assert_eq!(table.switch(number, 0x20), Some(0x30));
        assert_eq!(table.leave(number, 0x20), None);
        assert_eq!(table.leave(number, 0x30), None);
        assert!(table.marks(number).is_some());
        table.sweep();
        assert_eq!(table.holders(number, READ).len(), 1);
        assert_eq!(table.leave(number, 0x10), None);
        assert!(table.about(number).is_none());
    }
}
