//! 와 있지만 아직 받지 않은 신호들의 줄.

/// 실시간 신호의 첫 번호. 이것부터는 같은 신호가 여러 번 오면 온 만큼 쌓인다.
const REAL_TIME: u32 = 32;
/// 잘못을 저질러 나는 신호들(SIGILL, SIGTRAP, SIGBUS, SIGFPE, SIGSEGV, SIGSYS). 다른 것보다 먼저 전한다.
const SYNCHRONOUS: u64 = 1 << 3 | 1 << 4 | 1 << 6 | 1 << 7 | 1 << 10 | 1 << 30;
/// `SI_TIMER`.
const TIMER: i32 = -2;

/// 신호에 딸린 정보 (`siginfo`). 뜻은 신호마다 다르다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Info {
    /// `si_code`: 0은 `kill`, -1은 `sigqueue`, -6은 `tgkill`, -2는 타이머, 양수는 커널이 낸 것.
    pub code: i32,
    /// 16번째 바이트부터의 네 바이트 둘과 여덟 바이트 하나.
    pub first: u32,
    pub second: u32,
    pub third: u64,
}

impl Info {
    /// 다른 프로세스에게 보낼 때의 크기.
    pub const SIZE: usize = 20;

    /// 사용자 `user`의 프로세스 `sender`가 보냈다.
    pub fn sent_by(sender: u32, user: u32) -> Self {
        Self {
            code: 0,
            first: sender,
            second: user,
            third: 0,
        }
    }

    /// 터미널 같은 커널 안의 것이 보냈다 (`SI_KERNEL`).
    pub fn from_kernel() -> Self {
        Self {
            code: 0x80,
            ..Self::default()
        }
    }

    pub fn encode(&self) -> [u8; Self::SIZE] {
        let mut bytes = [0; Self::SIZE];
        bytes[..4].copy_from_slice(&self.code.to_le_bytes());
        bytes[4..8].copy_from_slice(&self.first.to_le_bytes());
        bytes[8..12].copy_from_slice(&self.second.to_le_bytes());
        bytes[12..].copy_from_slice(&self.third.to_le_bytes());
        bytes
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let word = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
        Some(Self {
            code: word(0)? as i32,
            first: word(4)?,
            second: word(8)?,
            third: u64::from(word(12)?) | u64::from(word(16)?) << 32,
        })
    }
}

pub fn bit(signal: u32) -> u64 {
    1 << (signal - 1)
}

/// 프로세스나 스레드 하나에게 온 신호들. 온 차례대로다.
#[derive(Debug, Clone, Default)]
pub struct Queue {
    mask: u64,
    entries: Vec<(u32, Info)>,
}

impl Queue {
    /// 와 있는 신호들 (번호 `n`의 비트는 `n - 1`).
    pub fn mask(&self) -> u64 {
        self.mask
    }

    /// 신호 하나가 왔다. 보통 신호는 이미 와 있으면 먼저 온 것만 남는다.
    pub fn push(&mut self, signal: u32, info: Info) {
        let there = self.mask & bit(signal) != 0;
        if there && signal < REAL_TIME {
            return;
        }
        // 타이머 하나가 보낸 것은 하나만 쌓이고, 그동안 넘친 횟수를 센다.
        if there
            && info.code == TIMER
            && let Some((_, waiting)) = self.entries.iter_mut().find(|(other, waiting)| {
                *other == signal && waiting.code == TIMER && waiting.first == info.first
            })
        {
            waiting.second = waiting.second.saturating_add(info.second).saturating_add(1);
            return;
        }
        self.mask |= bit(signal);
        self.entries.push((signal, info));
    }

    /// `among`에 든 것 하나를 꺼낸다: 잘못으로 난 것이 먼저고, 그다음은 번호가 작은 것이다.
    pub fn take(&mut self, among: u64) -> Option<(u32, Info)> {
        let ready = self.mask & among;
        let first = match ready & SYNCHRONOUS {
            0 => ready,
            urgent => urgent,
        };
        if first == 0 {
            return None;
        }
        let signal = first.trailing_zeros() + 1;
        let at = self
            .entries
            .iter()
            .position(|(other, _)| *other == signal)?;
        let taken = self.entries.remove(at);
        if self.entries.iter().all(|(other, _)| *other != signal) {
            self.mask &= !bit(signal);
        }
        Some(taken)
    }

    /// `gone`에 든 신호들을 버린다.
    pub fn discard(&mut self, gone: u64) {
        if self.mask & gone != 0 {
            self.mask &= !gone;
            self.entries.retain(|(signal, _)| gone & bit(*signal) == 0);
        }
    }

    pub fn list(&self) -> &[(u32, Info)] {
        &self.entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(third: u64) -> Info {
        Info {
            code: -1,
            third,
            ..Info::default()
        }
    }

    #[test]
    fn real_time_signals_queue_and_others_do_not() {
        let mut queue = Queue::default();
        for third in 1..4 {
            queue.push(40, value(third));
            queue.push(10, value(third));
        }
        queue.push(34, value(9));
        queue.push(11, value(8));
        // SIGSEGV가 먼저, 그다음은 작은 번호부터, 같은 번호는 온 차례대로.
        let mut taken = Vec::new();
        while let Some((signal, info)) = queue.take(u64::MAX) {
            taken.push((signal, info.third));
        }
        assert_eq!(
            taken,
            [(11, 8), (10, 1), (34, 9), (40, 1), (40, 2), (40, 3)]
        );
        assert_eq!(queue.mask(), 0);
    }

    #[test]
    fn a_timer_waits_once_and_counts() {
        let mut queue = Queue::default();
        let info = Info {
            code: TIMER,
            first: 3,
            ..Info::default()
        };
        for _ in 0..3 {
            queue.push(40, info);
        }
        assert_eq!(queue.list().len(), 1);
        assert_eq!(queue.take(bit(40)).map(|(_, info)| info.second), Some(2));
    }

    #[test]
    fn information_survives_the_way() {
        let info = Info {
            code: -6,
            first: 7,
            second: 1000,
            third: 0x1234_5678_9abc_def0,
        };
        assert_eq!(Info::decode(&info.encode()), Some(info));
        assert_eq!(Info::decode(&[0; 4]), None);
        let mut queue = Queue::default();
        queue.push(18, info);
        queue.push(20, info);
        queue.discard(bit(20));
        assert_eq!((queue.mask(), queue.list().len()), (bit(18), 1));
    }
}
