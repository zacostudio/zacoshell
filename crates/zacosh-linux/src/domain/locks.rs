//! 파일에 거는 잠금의 규칙: `fcntl`의 것(프로세스의 것과 열린 파일의 것)과 `flock`.
//!
//! 모든 프로세스의 잠금이 표 하나에 있다. 여기 있는 것은 그 표를 다루는 순수한 규칙이다.

/// 파일의 끝까지 (`l_len`이 0).
pub const TO_THE_END: u64 = 1 << 63;

/// 어느 종류의 잠금인가. `flock`은 나머지 둘과 부딪치지 않는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// `F_SETLK`: 프로세스의 것이다.
    Process,
    /// `F_OFD_SETLK`: 열린 파일의 것이다.
    Open,
    /// `flock`: 열린 파일의 것이고, 언제나 파일 전체다.
    Whole,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lock {
    pub file: (u64, u64),
    pub family: Family,
    /// 쥔 프로세스나 열린 파일의 번호.
    pub owner: u64,
    pub exclusive: bool,
    /// `[start, end)`.
    pub start: u64,
    pub end: u64,
    /// 건 프로세스의 번호. 보여 주기만 한다.
    pub process: u32,
    /// 아직 걸지 못하고 기다리는 것이면 막고 있는 쪽. 쥔 것이면 0이다.
    pub waits_for: u64,
}

impl Lock {
    fn same_holder(&self, other: &Self) -> bool {
        (self.file, self.family, self.owner) == (other.file, other.family, other.owner)
    }

    fn is_held(&self) -> bool {
        self.waits_for == 0
    }

    fn clashes(&self, other: &Self) -> bool {
        self.file == other.file
            && (self.family == Family::Whole) == (other.family == Family::Whole)
            && !self.same_holder(other)
            && (self.exclusive || other.exclusive)
            && self.start < other.end
            && other.start < self.end
    }
}

/// `wanted`를 막는 첫 잠금. 쥔 쪽이 이미 없으면 그 잠금들을 지우고 계속 찾는다.
pub fn conflict(table: &mut Vec<Lock>, wanted: &Lock, alive: &dyn Fn(u64) -> bool) -> Option<Lock> {
    loop {
        let found = table
            .iter()
            .find(|lock| lock.is_held() && lock.clashes(wanted))?
            .clone();
        if alive(found.owner) {
            return Some(found);
        }
        table.retain(|lock| lock.owner != found.owner);
    }
}

/// 쥔 쪽의 `[start, end)`를 `wanted`로 바꾼다. `hold`가 거짓이면 푼다. 겹치거나 맞닿은 같은 종류는 하나로 잇는다.
pub fn place(table: &mut Vec<Lock>, wanted: &Lock, hold: bool) {
    let at = table
        .iter()
        .position(|lock| lock.same_holder(wanted))
        .unwrap_or(table.len());
    let mut own: Vec<Lock> = Vec::new();
    table.retain(|lock| {
        let ours = lock.same_holder(wanted);
        if ours && lock.is_held() {
            own.push(lock.clone());
        }
        !ours
    });
    let mut parts: Vec<Lock> = Vec::new();
    for lock in own {
        for (start, end) in [
            (lock.start, lock.end.min(wanted.start)),
            (lock.start.max(wanted.end), lock.end),
        ] {
            if start < end {
                parts.push(Lock {
                    start,
                    end,
                    ..lock.clone()
                });
            }
        }
    }
    if hold {
        parts.push(Lock {
            waits_for: 0,
            ..wanted.clone()
        });
    }
    parts.sort_by_key(|lock| lock.start);
    let mut joined: Vec<Lock> = Vec::new();
    for lock in parts {
        match joined.last_mut() {
            Some(last) if last.end == lock.start && last.exclusive == lock.exclusive => {
                last.end = lock.end;
            }
            _ => joined.push(lock),
        }
    }
    table.splice(at..at, joined);
}

/// `owner`가 `blocker`를 기다리면 서로 물리는가 (`EDEADLK`).
pub fn is_deadlock(table: &[Lock], owner: u64, blocker: u64) -> bool {
    /// 커널도 이만큼만 따라간다.
    const DEEPEST: usize = 10;
    let mut at = blocker;
    for _ in 0..DEEPEST {
        if at == owner {
            return true;
        }
        match table
            .iter()
            .find(|lock| lock.owner == at && !lock.is_held())
        {
            Some(waiting) => at = waiting.waits_for,
            None => return false,
        }
    }
    false
}

/// `/proc/locks`.
pub fn listed(table: &[Lock]) -> String {
    let mut text = String::new();
    for (number, lock) in table.iter().filter(|lock| lock.is_held()).enumerate() {
        let family = match lock.family {
            Family::Process => "POSIX ",
            Family::Open => "OFDLCK",
            Family::Whole => "FLOCK ",
        };
        let kind = if lock.exclusive { "WRITE" } else { "READ " };
        let process = match lock.family {
            Family::Open => -1,
            _ => i64::from(lock.process),
        };
        let (device, inode) = lock.file;
        let device = device as u32;
        let end = if lock.end >= TO_THE_END {
            "EOF".to_string()
        } else {
            (lock.end - 1).to_string()
        };
        text.push_str(&format!(
            "{}: {family} ADVISORY  {kind} {process} {:02x}:{:02x}:{inode} {} {end}\n",
            number + 1,
            device >> 8 & 0xfff,
            device & 0xff,
            lock.start,
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lock(owner: u64, exclusive: bool, start: u64, end: u64) -> Lock {
        Lock {
            file: (1, 2),
            family: Family::Process,
            owner,
            exclusive,
            start,
            end,
            process: owner as u32,
            waits_for: 0,
        }
    }

    fn spans(table: &[Lock]) -> Vec<(u64, u64, bool)> {
        table
            .iter()
            .map(|lock| (lock.start, lock.end, lock.exclusive))
            .collect()
    }

    #[test]
    fn a_holder_can_split_change_and_join_its_ranges() {
        let mut table = Vec::new();
        place(&mut table, &lock(7, false, 0, 100), true);
        place(&mut table, &lock(7, false, 40, 60), false);
        assert_eq!(spans(&table), [(0, 40, false), (60, 100, false)]);
        place(&mut table, &lock(7, true, 30, 70), true);
        assert_eq!(
            spans(&table),
            [(0, 30, false), (30, 70, true), (70, 100, false)]
        );
        place(&mut table, &lock(7, false, 30, 70), true);
        assert_eq!(spans(&table), [(0, 100, false)]);
    }

    #[test]
    fn only_living_holders_of_the_same_family_are_in_the_way() {
        let mut table = Vec::new();
        place(&mut table, &lock(7, false, 0, 100), true);
        let read = lock(8, false, 5, 6);
        let write = lock(8, true, 5, 6);
        assert_eq!(conflict(&mut table, &read, &|_| true), None);
        assert_eq!(
            conflict(&mut table, &write, &|_| true).map(|lock| lock.owner),
            Some(7)
        );
        let whole = Lock {
            family: Family::Whole,
            ..write.clone()
        };
        assert_eq!(conflict(&mut table, &whole, &|_| true), None);
        assert_eq!(conflict(&mut table, &write, &|_| false), None);
        assert!(table.is_empty());
    }

    #[test]
    fn a_circle_of_waiters_is_a_deadlock() {
        let mut waiting = lock(8, true, 0, 1);
        waiting.waits_for = 7;
        let table = vec![lock(7, true, 0, 1), lock(8, true, 1, 2), waiting];
        assert!(is_deadlock(&table, 7, 8));
        assert!(!is_deadlock(&table, 9, 8));
    }
}
