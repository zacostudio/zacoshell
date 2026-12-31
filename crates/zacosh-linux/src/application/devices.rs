//! 번역 계층이 만들어 보여 주는 장치 파일: `/dev/null`, `/dev/zero`, `/dev/urandom`.

use crate::domain::errno::Errno;
use crate::domain::port::{Entry, File, Kind, Passed, Ready, Status, Whence};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Device {
    Null,
    Zero,
    /// 씨앗에서 뽑아내는 난수.
    Random(u64),
    /// `eventfd`: 쓰면 더해지고 읽으면 꺼내지는 수. `semaphore`면 하나씩 꺼낸다.
    Counter {
        count: u64,
        semaphore: bool,
        /// 지금까지 쓴 횟수. 가장자리 방식의 `epoll`이 쓸 때마다 새 일로 알린다.
        writes: u64,
    },
}

impl Device {
    /// 장치 파일의 경로면 그 장치. 난수 장치의 씨앗은 `seed`가 준다.
    pub(crate) fn at(path: &str, seed: impl FnOnce() -> u64) -> Option<Self> {
        Some(match path {
            "/dev/null" => Self::Null,
            "/dev/zero" => Self::Zero,
            "/dev/urandom" | "/dev/random" => Self::Random(seed() | 1),
            _ => return None,
        })
    }

    /// 자식에게 넘겼던 장치를 되살린다.
    pub(crate) fn revive(kind: u8, state: u64) -> Option<Self> {
        Some(match kind {
            0 => Self::Null,
            1 => Self::Zero,
            2 => Self::Random(state | 1),
            3 => Self::Counter {
                count: state >> 1,
                semaphore: state & 1 != 0,
                writes: 0,
            },
            _ => return None,
        })
    }

    /// 장치마다 다른 번호를 붙인 상태.
    pub(crate) fn shown(&self) -> Status {
        Status {
            inode: match self {
                Self::Null => 11,
                Self::Zero => 12,
                Self::Random(_) => 13,
                Self::Counter { .. } => 1,
            },
            ..Self::status()
        }
    }

    pub(crate) fn status() -> Status {
        Status {
            kind: Kind::Character,
            permissions: 0o666,
            size: 0,
            links: 1,
            inode: 1,
            device: 5,
            modified: (0, 0),
            accessed: (0, 0),
            changed: (0, 0),
        }
    }
}

impl File for Device {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Errno> {
        match self {
            Self::Null => Ok(0),
            Self::Zero => {
                buffer.fill(0);
                Ok(buffer.len())
            }
            Self::Random(state) => {
                for chunk in buffer.chunks_mut(8) {
                    // splitmix64.
                    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
                    let mut mixed = *state;
                    mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                    mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                    mixed ^= mixed >> 31;
                    chunk.copy_from_slice(&mixed.to_le_bytes()[..chunk.len()]);
                }
                Ok(buffer.len())
            }
            Self::Counter {
                count, semaphore, ..
            } => {
                if buffer.len() < 8 {
                    return Err(Errno::EINVAL);
                }
                if *count == 0 {
                    return Err(Errno::EAGAIN);
                }
                let taken = if *semaphore { 1 } else { *count };
                *count -= taken;
                buffer[..8].copy_from_slice(&taken.to_le_bytes());
                Ok(8)
            }
        }
    }

    fn write(&mut self, bytes: &[u8]) -> Result<usize, Errno> {
        if let Self::Counter { count, writes, .. } = self {
            let added = bytes
                .get(..8)
                .and_then(|bytes| bytes.try_into().ok())
                .map(u64::from_le_bytes)
                .filter(|added| *added != u64::MAX)
                .ok_or(Errno::EINVAL)?;
            // 넘치면 Linux는 읽어 갈 때까지 기다린다. 여기서는 기다리지 않고 알린다.
            *count = count
                .checked_add(added)
                .filter(|count| *count < u64::MAX)
                .ok_or(Errno::EAGAIN)?;
            *writes = writes.wrapping_add(1);
            return Ok(8);
        }
        Ok(bytes.len())
    }

    fn ready(&mut self) -> Ready {
        Ready {
            read: !matches!(self, Self::Counter { count: 0, .. }),
            write: true,
        }
    }

    fn polls(&self) -> bool {
        matches!(self, Self::Counter { .. })
    }

    fn edges(&self) -> u64 {
        match self {
            Self::Counter { writes, .. } => *writes,
            _ => 0,
        }
    }

    fn seek(&mut self, _offset: i64, _whence: Whence) -> Result<u64, Errno> {
        Ok(0)
    }

    fn read_at(&mut self, _offset: u64, buffer: &mut [u8]) -> Result<usize, Errno> {
        self.read(buffer)
    }

    fn write_at(&mut self, _offset: u64, bytes: &[u8]) -> Result<usize, Errno> {
        Ok(bytes.len())
    }

    fn status(&mut self) -> Result<Status, Errno> {
        Ok(self.shown())
    }

    fn pass(&self) -> Result<Passed, Errno> {
        Ok(match self {
            Self::Null => Passed::Device { kind: 0, state: 0 },
            Self::Zero => Passed::Device { kind: 1, state: 0 },
            // 자식은 다른 난수를 보아야 한다.
            Self::Random(state) => Passed::Device {
                kind: 2,
                state: state.rotate_left(17) ^ 0x9e37_79b9_7f4a_7c15,
            },
            // 자식은 그때의 값을 따로 가진다 (프로세스 사이에 나눠 쓰지는 못한다).
            Self::Counter {
                count, semaphore, ..
            } => Passed::Device {
                kind: 3,
                state: count << 1 | u64::from(*semaphore),
            },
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

    fn truncate(&mut self, _length: u64) -> Result<(), Errno> {
        Err(Errno::EINVAL)
    }
}
