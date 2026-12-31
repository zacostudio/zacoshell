//! `signalfd`: 막아 둔 신호를 파일처럼 읽는다.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::devices::Device;
use super::files::NON_BLOCKING;
use super::kernel::{Descriptor, Kernel, Opened, Outcome};
use super::process::Watch;
use super::signals::Info;
use crate::domain::errno::Errno;
use crate::domain::port::{Entry, File, Passed, Ready, Status, Whence};

/// `signalfd_siginfo`의 크기.
const RECORD: usize = 128;
const CLOSE_ON_EXEC: u64 = 0x8_0000;

/// 와 있는 신호들과, 지금까지 온 횟수. 기다리는 쪽이 커널을 쥐지 않고 본다.
#[derive(Debug, Default)]
pub(crate) struct Arrived {
    /// 프로세스에게 온 것.
    process: AtomicU64,
    /// 스레드 하나에게 온 것. 그 스레드만 읽을 수 있다. 없는 스레드는 적지 않는다.
    threads: Mutex<Vec<(u32, u64)>>,
    pub(crate) count: AtomicU64,
}

thread_local! {
    /// 이 Windows 스레드가 돌리는 손님 스레드.
    static CALLER: Cell<u32> = const { Cell::new(0) };
}

/// 손님 스레드 `thread`가 커널에 들어왔다.
pub(crate) fn enter(thread: u32) {
    CALLER.set(thread);
}

impl Arrived {
    pub(crate) fn show(&self, process: u64, threads: impl Iterator<Item = (u32, u64)>) {
        self.process.store(process, Ordering::SeqCst);
        let mut shown = self.threads();
        shown.clear();
        shown.extend(threads.filter(|(_, pending)| *pending != 0));
    }

    fn threads(&self) -> std::sync::MutexGuard<'_, Vec<(u32, u64)>> {
        self.threads
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 부른 스레드가 읽을 수 있는 신호들.
    fn pending(&self) -> u64 {
        let own = CALLER.get();
        self.process.load(Ordering::SeqCst)
            | self
                .threads()
                .iter()
                .find(|(thread, _)| *thread == own)
                .map_or(0, |(_, pending)| *pending)
    }
}

pub(crate) struct SignalFile {
    /// 이 파일로 읽는 신호들. 같은 파일에 `signalfd`를 다시 부르면 바뀐다.
    mask: Arc<AtomicU64>,
    arrived: Arc<Arrived>,
}

impl SignalFile {
    pub(crate) fn new(mask: u64, arrived: Arc<Arrived>) -> Self {
        Self {
            mask: Arc::new(AtomicU64::new(mask)),
            arrived,
        }
    }
}

impl File for SignalFile {
    fn signals(&self) -> Option<Arc<AtomicU64>> {
        Some(Arc::clone(&self.mask))
    }

    fn read(&mut self, _buffer: &mut [u8]) -> Result<usize, Errno> {
        // 읽기는 신호를 꺼낼 수 있는 [`Kernel::read_signals`]가 한다.
        Err(Errno::EAGAIN)
    }

    fn write(&mut self, _bytes: &[u8]) -> Result<usize, Errno> {
        Err(Errno::EINVAL)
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

    fn ready(&mut self) -> Ready {
        Ready {
            read: self.arrived.pending() & self.mask.load(Ordering::SeqCst) != 0,
            write: false,
        }
    }

    fn polls(&self) -> bool {
        true
    }

    fn edges(&self) -> u64 {
        self.arrived.count.load(Ordering::SeqCst)
    }

    fn status(&mut self) -> Result<Status, Errno> {
        Ok(Device::anonymous())
    }

    fn pass(&self) -> Result<Passed, Errno> {
        Ok(Passed::Device {
            kind: super::process::SIGNAL_FILE,
            state: self.mask.load(Ordering::SeqCst),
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

/// `signalfd_siginfo` 하나.
fn record(signal: u32, info: &Info) -> [u8; RECORD] {
    const SIGCHLD: u32 = 17;
    /// `SI_TIMER`, `SI_QUEUE`.
    const TIMER: i32 = -2;
    const QUEUE: i32 = -1;
    let mut bytes = [0; RECORD];
    let mut put = |at: usize, value: u32| bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    put(0, signal);
    put(8, info.code as u32);
    if info.code == TIMER {
        // 타이머의 번호와 넘친 횟수.
        put(24, info.first);
        put(32, info.second);
    } else {
        put(12, info.first);
        put(16, info.second);
    }
    if signal == SIGCHLD {
        put(40, info.third as u32);
    } else if matches!(info.code, TIMER | QUEUE) {
        put(44, info.third as u32);
        bytes[48..56].copy_from_slice(&info.third.to_le_bytes());
    }
    bytes
}

impl Kernel {
    /// `signalfd`와 `signalfd4`.
    pub(crate) fn signal_file(&mut self, number: u64, mask: u64, size: u64, flags: u64) -> Outcome {
        if size != 8 || flags & !(NON_BLOCKING | CLOSE_ON_EXEC) != 0 {
            return Err(Errno::EINVAL);
        }
        // SIGKILL과 SIGSTOP은 말없이 뺀다.
        let mask = self.read_u64(mask)? & !(1 << 8 | 1 << 18);
        if number as i32 != -1 {
            let opened = self.opened(number)?;
            let held = opened
                .try_lock()
                .ok()
                .and_then(|opened| opened.file.signals())
                .ok_or(Errno::EINVAL)?;
            held.store(mask, Ordering::SeqCst);
            return Ok(number);
        }
        let descriptor = Descriptor {
            opened: Arc::new(Mutex::new(Opened {
                file: Box::new(SignalFile::new(mask, self.arrived())),
                path: String::new(),
                flags: 2 | flags & NON_BLOCKING,
                entries: None,
                entry_at: 0,
            })),
            close_on_exec: flags & CLOSE_ON_EXEC != 0,
            socket: None,
            poller: None,
        };
        self.install(descriptor, 0)
    }

    /// `signalfd`에서 읽는다: 와 있는 신호를 자리가 되는 만큼 꺼낸다.
    pub(crate) fn read_signals(
        &mut self,
        opened: &Arc<Mutex<Opened>>,
        mask: &AtomicU64,
        address: u64,
        length: u64,
    ) -> Outcome {
        let room = length as usize / RECORD;
        if room == 0 {
            return Err(Errno::EINVAL);
        }
        let thread = self.current_thread;
        let mask = mask.load(Ordering::SeqCst);
        let mut bytes = Vec::new();
        while bytes.len() < room * RECORD
            && let Some((signal, info)) = self.take(thread, mask)
        {
            bytes.extend(record(signal, &info));
        }
        if !bytes.is_empty() {
            self.write_bytes(address, &bytes)?;
            return Ok(bytes.len() as u64);
        }
        let waits = opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .flags
            & NON_BLOCKING
            == 0;
        if !waits {
            return Err(Errno::EAGAIN);
        }
        self.watch(
            vec![Watch {
                opened: Some(Arc::clone(opened)),
                socket: None,
                events: 1,
            }],
            None,
            Box::new(|_, _| Err(Errno::ERESTARTSYS)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_has_the_fields_of_its_kind() {
        let child = record(
            17,
            &Info {
                code: 1,
                first: 77,
                second: 1000,
                third: 3,
            },
        );
        let word = |bytes: &[u8], at: usize| {
            u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        assert_eq!(
            [0, 8, 12, 16, 40].map(|at| word(&child, at)),
            [17, 1, 77, 1000, 3]
        );
        let timer = record(
            14,
            &Info {
                code: -2,
                first: 5,
                second: 2,
                third: 9,
            },
        );
        assert_eq!(
            [12, 24, 32, 44, 48].map(|at| word(&timer, at)),
            [0, 5, 2, 9, 9]
        );
    }
}
