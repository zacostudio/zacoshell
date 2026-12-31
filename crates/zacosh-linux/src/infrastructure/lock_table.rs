//! 모든 Linux 프로세스의 파일 잠금이 든 표. 함께 보는 메모리에 있다.
//!
//! 잠금은 쥔 쪽의 번호로 적는다. 쥔 쪽(프로세스나 열린 파일)이 살아 있는지는 [`Keeper`]가 알려 준다: 그것을 쥔 핸들이
//! 하나도 없어지면 Windows가 거두므로, 프로세스가 어떻게 죽든 그 잠금은 풀린 것이 된다.

use std::os::windows::io::IntoRawHandle;
use std::sync::OnceLock;

use zacosh_win32::process;
use zacosh_win32::shared::{Block, Presence};

use crate::domain::errno::Errno;
use crate::domain::locks::{Family, Lock};

/// 적을 수 있는 잠금의 수. 다 차면 `ENOLCK`이다.
const MOST: usize = 4096;
const ENTRY: usize = 64;
const SIZE: usize = 8 + MOST * ENTRY;

fn table() -> Option<&'static Block> {
    static TABLE: OnceLock<Option<Block>> = OnceLock::new();
    TABLE
        .get_or_init(|| {
            Block::create("filelocks", SIZE)
                .ok()
                .map(|(block, _)| block)
        })
        .as_ref()
}

fn name(owner: u64) -> String {
    format!("lockowner-{owner:016x}")
}

/// 잠금을 쥔 쪽이 있다는 표시.
#[derive(Debug)]
pub(super) struct Keeper {
    owner: u64,
    presence: Presence,
}

impl Keeper {
    pub(super) fn new() -> Option<Self> {
        // 이 프로세스가 다른 프로세스보다 먼저 끝나도 표가 남아 있으려면, 넘겨받는 쪽도 표를 쥐고 있어야 한다.
        table()?;
        let mut owner = [0; 8];
        zacosh_win32::random::fill(&mut owner).then_some(())?;
        let owner = u64::from_le_bytes(owner) | 1;
        Some(Self {
            owner,
            presence: Presence::new(&name(owner)).ok()?,
        })
    }

    pub(super) fn owner(&self) -> u64 {
        self.owner
    }

    /// 다른 프로세스에게 넘길 (번호, 핸들).
    pub(super) fn pass(&self) -> (u64, u64) {
        process::inheritable(self.presence.handle()).map_or((0, 0), |handle| {
            (self.owner, handle.into_raw_handle() as usize as u64)
        })
    }

    pub(super) fn adopt((owner, handle): (u64, u64)) -> Option<Self> {
        if owner == 0 || handle == 0 {
            return None;
        }
        table()?;
        Some(Self {
            owner,
            presence: Presence::adopt(process::adopt_handle(handle)?),
        })
    }
}

pub(super) fn is_alive(owner: u64) -> bool {
    Presence::exists(&name(owner))
}

fn read(bytes: &[u8]) -> Lock {
    let word = |at: usize| {
        let mut field = [0; 8];
        field.copy_from_slice(&bytes[at * 8..at * 8 + 8]);
        u64::from_le_bytes(field)
    };
    let marks = word(6);
    Lock {
        file: (word(0), word(1)),
        owner: word(2),
        start: word(3),
        end: word(4),
        waits_for: word(5),
        family: match marks >> 32 & 3 {
            0 => Family::Process,
            1 => Family::Open,
            _ => Family::Whole,
        },
        exclusive: marks >> 40 & 1 != 0,
        process: marks as u32,
    }
}

fn write(lock: &Lock, bytes: &mut Vec<u8>) {
    let family = match lock.family {
        Family::Process => 0u64,
        Family::Open => 1,
        Family::Whole => 2,
    };
    let marks = u64::from(lock.process) | family << 32 | u64::from(lock.exclusive) << 40;
    for word in [
        lock.file.0,
        lock.file.1,
        lock.owner,
        lock.start,
        lock.end,
        lock.waits_for,
        marks,
        0,
    ] {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
}

/// 표를 쥐고 `work`를 한다. 바뀌었으면 적는다.
pub(super) fn with(work: &mut dyn FnMut(&mut Vec<Lock>)) -> Result<(), Errno> {
    let grip = table()
        .ok_or(Errno::ENOLCK)?
        .hold()
        .map_err(|_| Errno::ENOLCK)?;
    let mut count = [0; 8];
    grip.read(0, &mut count);
    let count = (u64::from_le_bytes(count) as usize).min(MOST);
    let mut bytes = vec![0; count * ENTRY];
    grip.read(8, &mut bytes);
    let before: Vec<Lock> = bytes
        .as_chunks::<ENTRY>()
        .0
        .iter()
        .map(|one| read(one))
        .collect();
    let mut locks = before.clone();
    work(&mut locks);
    if locks == before {
        return Ok(());
    }
    if locks.len() > MOST / 2 {
        // 쥔 쪽이 없어진 것들을 치운다. 보통은 부딪칠 때만 치운다.
        locks.retain(|lock| is_alive(lock.owner));
    }
    if locks.len() > MOST {
        return Err(Errno::ENOLCK);
    }
    let mut bytes = Vec::with_capacity(locks.len() * ENTRY);
    for lock in &locks {
        write(lock, &mut bytes);
    }
    grip.write(8, &bytes);
    grip.write(0, &(locks.len() as u64).to_le_bytes());
    Ok(())
}

/// `/proc/locks`.
pub(super) fn listed() -> String {
    let mut text = String::new();
    let _ = with(&mut |locks| {
        locks.retain(|lock| is_alive(lock.owner));
        text = crate::domain::locks::listed(locks);
    });
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lock_lives_as_long_as_its_keeper() {
        let keeper = Keeper::new().unwrap();
        let owner = keeper.owner();
        let lock = Lock {
            file: (u64::MAX, owner),
            family: Family::Whole,
            owner,
            exclusive: true,
            start: 3,
            end: 9,
            process: 77,
            waits_for: 0,
        };
        with(&mut |locks| locks.push(lock.clone())).unwrap();
        with(&mut |locks| assert!(locks.contains(&lock))).unwrap();
        assert!(listed().contains(" 77 "));
        let passed = keeper.pass();
        drop(keeper);
        assert!(is_alive(owner));
        drop(Keeper::adopt(passed));
        assert!(!is_alive(owner));
        listed();
        with(&mut |locks| assert!(!locks.contains(&lock))).unwrap();
    }
}
