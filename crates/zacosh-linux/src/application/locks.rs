//! 파일 잠금: `fcntl`의 `F_SETLK`과 `F_OFD_SETLK`, `flock`. 규칙은 [`crate::domain::locks`]에 있다.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::kernel::{Kernel, Opened, Outcome};
use super::signals::Woke;
use crate::domain::errno::Errno;
use crate::domain::locks::{self, Family, Lock, TO_THE_END};
use crate::domain::port::Whence;

/// 잠금이 풀리기를 기다릴 때 다시 해 보는 사이. 처음에는 짧게, 갈수록 길게 쉰다.
const FIRST_PAUSE: Duration = Duration::from_millis(1);
const LONGEST_PAUSE: Duration = Duration::from_millis(20);
/// `l_type`.
const READ: u16 = 0;
const WRITE: u16 = 1;
const UNLOCK: u16 = 2;

fn lock_file(opened: &Mutex<Opened>) -> std::sync::MutexGuard<'_, Opened> {
    opened
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 하려는 일.
enum Attempt {
    Done,
    Blocked,
    Deadlock,
}

impl Kernel {
    /// 손님의 `struct flock`을 읽는다: (종류, 시작, 끝, 프로세스 번호). 끝은 그 바이트를 포함하지 않는다.
    fn read_lock(
        &mut self,
        opened: &Arc<Mutex<Opened>>,
        address: u64,
    ) -> Result<(u16, u64, u64, i32), Errno> {
        let bytes = self.read_bytes(address, 32)?;
        let kind = u16::from_le_bytes([bytes[0], bytes[1]]);
        let whence = u16::from_le_bytes([bytes[2], bytes[3]]);
        let number = |at: usize| {
            let mut field = [0; 8];
            field.copy_from_slice(&bytes[at..at + 8]);
            i64::from_le_bytes(field)
        };
        let (offset, length) = (number(8), number(16));
        let base = {
            let mut opened = lock_file(opened);
            match whence {
                0 => 0,
                1 => opened.file.seek(0, Whence::Current)? as i64,
                2 => opened.file.status()?.size as i64,
                _ => return Err(Errno::EINVAL),
            }
        };
        let start = base.checked_add(offset).ok_or(Errno::EOVERFLOW)?;
        if start < 0 {
            return Err(Errno::EINVAL);
        }
        let (start, end) = match length {
            0 => (start as u64, TO_THE_END),
            length if length > 0 => {
                // 마지막 바이트의 자리가 넘치면 안 된다.
                start.checked_add(length - 1).ok_or(Errno::EOVERFLOW)?;
                (start as u64, start as u64 + length as u64)
            }
            length => {
                let low = start.checked_add(length).filter(|low| *low >= 0);
                (low.ok_or(Errno::EINVAL)? as u64, start as u64)
            }
        };
        Ok((
            kind,
            start,
            end,
            i32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]),
        ))
    }

    /// 이 잠금을 쥘 쪽. 잠글 수 없는 것(파이프, 장치)이면 `None`이다: 다툴 상대가 없다.
    fn claimant(&mut self, opened: &Arc<Mutex<Opened>>, family: Family) -> Option<Lock> {
        let (file, open) = {
            let opened = lock_file(opened);
            let open = if family == Family::Process {
                None
            } else {
                Some(opened.file.lock_owner()?)
            };
            (opened.file.identity()?, open)
        };
        let owner = match open {
            Some(owner) => owner,
            None => self.host.lock_owner()?,
        };
        Some(Lock {
            file,
            family,
            owner,
            exclusive: false,
            start: 0,
            end: TO_THE_END,
            process: self.known_as,
            waits_for: 0,
        })
    }

    /// `F_GETLK`, `F_OFD_GETLK`: 그 잠금을 막는 것을 알려 준다. 없으면 종류를 `F_UNLCK`으로 고쳐 준다.
    pub(crate) fn test_lock(
        &mut self,
        opened: &Arc<Mutex<Opened>>,
        address: u64,
        family: Family,
    ) -> Outcome {
        let (kind, start, end, process) = self.read_lock(opened, address)?;
        if kind > WRITE || family == Family::Open && process != 0 {
            return Err(Errno::EINVAL);
        }
        let mut found = None;
        if let Some(claimant) = self.claimant(opened, family) {
            let wanted = Lock {
                exclusive: kind == WRITE,
                start,
                end,
                ..claimant
            };
            let host = &self.host;
            host.locks(&mut |table| {
                found = locks::conflict(table, &wanted, &|owner| host.is_lock_owner(owner));
            })?;
        }
        let Some(found) = found else {
            self.write_bytes(address, &UNLOCK.to_le_bytes())?;
            return Ok(0);
        };
        let mut bytes = vec![0; 28];
        bytes[..2].copy_from_slice(&u16::from(found.exclusive).to_le_bytes());
        bytes[8..16].copy_from_slice(&found.start.to_le_bytes());
        let length = if found.end >= TO_THE_END {
            0
        } else {
            found.end - found.start
        };
        bytes[16..24].copy_from_slice(&length.to_le_bytes());
        // 열린 파일의 것은 어느 프로세스의 것도 아니다.
        let holder = if found.family == Family::Open {
            -1
        } else {
            found.process as i32
        };
        bytes[24..].copy_from_slice(&holder.to_le_bytes());
        self.write_bytes(address, &bytes)?;
        Ok(0)
    }

    /// `F_SETLK`, `F_SETLKW`와 그 `F_OFD_` 짝: 범위를 잠그거나(읽기, 쓰기) 푼다.
    pub(crate) fn record_lock(
        &mut self,
        opened: &Arc<Mutex<Opened>>,
        address: u64,
        family: Family,
        waits: bool,
    ) -> Outcome {
        let (kind, start, end, process) = self.read_lock(opened, address)?;
        if kind > UNLOCK || family == Family::Open && process != 0 {
            return Err(Errno::EINVAL);
        }
        // 읽기로 잠그려면 읽을 수 있게, 쓰기로 잠그려면 쓸 수 있게 열었어야 한다.
        let mode = lock_file(opened).flags & 3;
        if kind == READ && mode == 1 || kind == WRITE && mode == 0 {
            return Err(Errno::EBADF);
        }
        let Some(claimant) = self.claimant(opened, family) else {
            return Ok(0);
        };
        if family == Family::Process {
            self.locked.insert(claimant.file);
        }
        let wanted = Lock {
            exclusive: kind == WRITE,
            start,
            end,
            ..claimant
        };
        self.acquire(wanted, kind != UNLOCK, waits, FIRST_PAUSE)
    }

    /// 표에 적는다. 막는 것이 있고 `waits`면 풀리기를 기다렸다가 다시 한다.
    fn acquire(&mut self, wanted: Lock, hold: bool, waits: bool, pause: Duration) -> Outcome {
        let mut attempt = Attempt::Done;
        let host = &self.host;
        host.locks(&mut |table| {
            // 기다리던 표시는 지운다. 아직도 막혀 있으면 다시 적는다.
            table.retain(|lock| lock.owner != wanted.owner || lock.waits_for == 0);
            let blocker = hold
                .then(|| locks::conflict(table, &wanted, &|owner| host.is_lock_owner(owner)))
                .flatten();
            attempt = match blocker {
                None => {
                    locks::place(table, &wanted, hold);
                    Attempt::Done
                }
                Some(_) if !waits => Attempt::Blocked,
                // 서로 물리는 것은 프로세스의 잠금만 알아본다.
                Some(blocker)
                    if wanted.family == Family::Process
                        && locks::is_deadlock(table, wanted.owner, blocker.owner) =>
                {
                    Attempt::Deadlock
                }
                Some(blocker) => {
                    if wanted.family == Family::Process {
                        table.push(Lock {
                            waits_for: blocker.owner,
                            ..wanted.clone()
                        });
                    }
                    Attempt::Blocked
                }
            };
        })?;
        match attempt {
            Attempt::Done => return Ok(0),
            Attempt::Deadlock => return Err(Errno::EDEADLK),
            Attempt::Blocked if !waits => return Err(Errno::EAGAIN),
            Attempt::Blocked => {}
        }
        let deadline = self.deadline(Some(pause));
        let wake = Arc::clone(&self.current);
        self.block(Box::new(move || {
            let woke = wake.wait(deadline, || false);
            Box::new(move |kernel: &mut Kernel| match woke {
                Woke::Kicked => {
                    let _ = kernel.host.locks(&mut |table| {
                        table.retain(|lock| lock.owner != wanted.owner || lock.waits_for == 0);
                    });
                    Err(Errno::ERESTARTSYS)
                }
                _ => kernel.acquire(wanted, true, true, (pause * 2).min(LONGEST_PAUSE)),
            })
        }))
    }

    /// 닫는 파일에 이 프로세스가 걸어 둔 잠금을 모두 푼다 (POSIX의 규칙: 그 파일을 가리키는 번호를 어느 것이든
    /// 닫으면 풀린다).
    pub(crate) fn drop_locks(&mut self, opened: &Arc<Mutex<Opened>>) {
        let Some(file) = opened.try_lock().ok().and_then(|file| file.file.identity()) else {
            return;
        };
        if !self.locked.remove(&file) {
            return;
        }
        let Some(owner) = self.host.lock_owner() else {
            return;
        };
        let _ = self.host.locks(&mut |table| {
            table.retain(|lock| (lock.file, lock.owner) != (file, owner));
        });
    }

    /// `flock`: 열린 파일을 통째로 잠근다. `fcntl`의 잠금과는 따로 논다.
    pub(crate) fn flock(&mut self, number: u64, operation: u64) -> Outcome {
        const NON_BLOCKING_LOCK: u64 = 4;
        let (hold, exclusive) = match operation & 0xFFFF_FFFF & !NON_BLOCKING_LOCK {
            1 => (true, false),
            2 => (true, true),
            8 => (false, false),
            _ => return Err(Errno::EINVAL),
        };
        let opened = self.opened(number)?;
        let Some(claimant) = self.claimant(&opened, Family::Whole) else {
            return Ok(0);
        };
        let wanted = Lock {
            exclusive,
            ..claimant
        };
        // 종류를 바꾸는 것은 풀고 다시 거는 것이다: 걸지 못하면 있던 것도 없어진다.
        self.host.locks(&mut |table| {
            let same = table.iter().any(|lock| {
                (lock.file, lock.owner, lock.family) == (wanted.file, wanted.owner, Family::Whole)
                    && lock.exclusive == exclusive
            });
            if !(hold && same) {
                locks::place(table, &wanted, false);
            }
        })?;
        self.acquire(
            wanted,
            hold,
            operation & NON_BLOCKING_LOCK == 0,
            FIRST_PAUSE,
        )
    }
}
