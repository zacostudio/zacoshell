//! `epoll`과 `eventfd`.
//!
//! `epoll`은 지켜볼 파일의 목록이고, 기다리는 일은 `poll`과 같은 길로 한다.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use super::devices::Device;
use super::kernel::{Descriptor, Kernel, Opened, Outcome};
use super::process::Watch;
use crate::domain::errno::Errno;
use crate::domain::port::{Entry, File, Kind, Passed, Ready, Socket, Status, Whence};

const NON_BLOCKING: u64 = 0x800;
const CLOSE_ON_EXEC: u64 = 0x8_0000;
/// `EPOLLIN | EPOLLPRI | EPOLLOUT | EPOLLERR | EPOLLHUP | EPOLLRDNORM | EPOLLWRNORM`.
const LEVELS: u32 = 0x1 | 0x2 | 0x4 | 0x8 | 0x10 | 0x40 | 0x100;
const EDGE: u32 = 1 << 31;
const ONE_SHOT: u32 = 1 << 30;

/// 지켜보는 파일 하나.
struct Interest {
    number: u32,
    opened: Weak<Mutex<Opened>>,
    socket: Option<Arc<dyn Socket>>,
    events: u32,
    data: u64,
    /// 가장자리 방식(`EPOLLET`)에서, 이미 알린 일.
    told: u16,
    /// 한 번만 알리는 방식(`EPOLLONESHOT`)에서, 알리고 난 뒤다.
    spent: bool,
    /// 가장자리 방식에서, 마지막으로 알릴 때의 [`File::edges`].
    edges: u64,
}

#[derive(Default)]
pub(crate) struct Poller {
    entries: Vec<Interest>,
}

/// 소켓에서 "당장은 안 된다"를 본 일들. 가장자리 방식은 그 뒤에 다시 되는 것을 새 일로 알린다.
pub(crate) type Drained = Arc<Mutex<HashMap<u64, u16>>>;

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 파일 번호 표에 들어가는 `epoll`의 모습.
struct PollerFile;

impl File for PollerFile {
    fn read(&mut self, _buffer: &mut [u8]) -> Result<usize, Errno> {
        Err(Errno::EINVAL)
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

    fn status(&mut self) -> Result<Status, Errno> {
        Ok(Status {
            permissions: 0o600,
            ..Device::status()
        })
    }

    fn is_terminal(&self) -> bool {
        false
    }

    fn ready(&mut self) -> Ready {
        Ready {
            read: false,
            write: false,
        }
    }

    fn pass(&self) -> Result<Passed, Errno> {
        Err(Errno::EBADF)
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

impl Poller {
    /// 닫힌 파일을 목록에서 뺀다.
    fn sweep(&mut self) {
        self.entries.retain(|entry| entry.opened.strong_count() > 0);
    }

    /// 지금 알릴 일을 고른다. `found`는 항목마다 지금 되는 일이다. `commit`이면 알린 것으로 적는다.
    fn judge(&mut self, found: &[u16], drained: &Drained, commit: bool) -> Vec<u16> {
        let mut drained = lock(drained);
        self.entries
            .iter_mut()
            .zip(found)
            .map(|(entry, found)| {
                if entry.spent {
                    return 0;
                }
                if entry.events & EDGE == 0 {
                    if commit && *found != 0 && entry.events & ONE_SHOT != 0 {
                        entry.spent = true;
                    }
                    return *found;
                }
                // 가장자리 방식: 되지 않던 것이 되게 된 때만 알린다. 되지 않는 것을 보았으면 잊는다.
                entry.told &= *found;
                // 읽을 것이 남아 있어도 그사이에 새로 생겼으면(`eventfd`에 또 썼으면) 새 일이다.
                let edges = entry
                    .opened
                    .upgrade()
                    .and_then(|opened| opened.try_lock().ok().map(|opened| opened.file.edges()));
                if let Some(edges) = edges
                    && edges != entry.edges
                {
                    entry.told &= !0x1;
                    if commit {
                        entry.edges = edges;
                    }
                }
                if let Some(socket) = &entry.socket
                    && let Some(seen) = drained.get(&socket.token()).copied()
                {
                    entry.told &= !seen;
                    if commit {
                        drained.remove(&socket.token());
                    }
                }
                let fresh = *found & !entry.told;
                if commit {
                    entry.told |= fresh;
                    if fresh != 0 && entry.events & ONE_SHOT != 0 {
                        entry.spent = true;
                    }
                }
                // 새 일이 있으면 Linux처럼 지금 되는 일을 모두 알린다.
                if fresh != 0 { *found } else { 0 }
            })
            .collect()
    }
}

impl Kernel {
    pub(crate) fn epoll_create(&mut self, flags: u64) -> Outcome {
        self.polling = true;
        let descriptor = Descriptor {
            opened: Arc::new(Mutex::new(Opened {
                file: Box::new(PollerFile),
                path: String::new(),
                flags: 2,
                entries: None,
                entry_at: 0,
            })),
            close_on_exec: flags & CLOSE_ON_EXEC != 0,
            socket: None,
            poller: Some(Arc::new(Mutex::new(Poller::default()))),
        };
        self.install(descriptor, 0)
    }

    fn poller(&self, number: u64) -> Result<Arc<Mutex<Poller>>, Errno> {
        self.descriptor(number)?.poller.clone().ok_or(Errno::EINVAL)
    }

    pub(crate) fn epoll_control(
        &mut self,
        number: u64,
        operation: u64,
        target: u64,
        event: u64,
    ) -> Outcome {
        let poller = self.poller(number)?;
        let descriptor = self.descriptor(target)?.clone();
        if descriptor.poller.is_some() {
            return Err(Errno::EINVAL);
        }
        let (events, data) = if operation == 2 {
            (0, 0)
        } else {
            (self.read_u32(event)?, self.read_u64(event + 4)?)
        };
        let mut poller = lock(&poller);
        poller.sweep();
        let at = poller.entries.iter().position(|entry| {
            entry.number == target as u32
                && std::ptr::eq(entry.opened.as_ptr(), Arc::as_ptr(&descriptor.opened))
        });
        match (operation, at) {
            (1, Some(_)) => Err(Errno::EEXIST),
            (1, None) => {
                // 보통 파일과 디렉터리는 지켜볼 수 없다 (Linux와 같다).
                let kind = lock(&descriptor.opened)
                    .file
                    .status()
                    .map(|status| status.kind);
                if matches!(kind, Ok(Kind::Regular | Kind::Directory)) {
                    return Err(Errno::EPERM);
                }
                poller.entries.push(Interest {
                    number: target as u32,
                    opened: Arc::downgrade(&descriptor.opened),
                    socket: descriptor.socket.clone(),
                    events,
                    data,
                    told: 0,
                    spent: false,
                    edges: 0,
                });
                Ok(0)
            }
            (2, Some(at)) => {
                poller.entries.remove(at);
                Ok(0)
            }
            (3, Some(at)) => {
                let entry = &mut poller.entries[at];
                (entry.events, entry.data, entry.told, entry.spent) = (events, data, 0, false);
                Ok(0)
            }
            (2 | 3, None) => Err(Errno::ENOENT),
            _ => Err(Errno::EINVAL),
        }
    }

    pub(crate) fn epoll_wait(
        &mut self,
        number: u64,
        events: u64,
        room: u64,
        limit: Option<Duration>,
    ) -> Outcome {
        let poller = self.poller(number)?;
        if room == 0 || room > i32::MAX as u64 {
            return Err(Errno::EINVAL);
        }
        let watches: Vec<Watch> = {
            let mut poller = lock(&poller);
            poller.sweep();
            poller
                .entries
                .iter()
                .map(|entry| Watch {
                    opened: entry.opened.upgrade(),
                    socket: entry.socket.clone(),
                    events: (entry.events & LEVELS) as u16,
                })
                .collect()
        };
        let drained = Arc::clone(&self.drained);
        let judging = (Arc::clone(&poller), Arc::clone(&drained));
        self.watch_judged(
            watches,
            limit,
            Some(Box::new(move |found| {
                lock(&judging.0).judge(found, &judging.1, false)
            })),
            Box::new(move |kernel, found| {
                let mut poller = lock(&poller);
                // 기다리는 동안 목록이 바뀌었으면 이번에는 알리지 않는다. 다시 부르면 새 목록으로 본다.
                if poller.entries.len() != found.len() {
                    return Ok(0);
                }
                let fresh = poller.judge(found, &drained, true);
                let mut out = Vec::new();
                for (entry, fresh) in poller.entries.iter().zip(&fresh) {
                    if *fresh == 0 {
                        continue;
                    }
                    if out.len() as u64 >= room * 12 {
                        break;
                    }
                    out.extend(u32::from(*fresh).to_le_bytes());
                    out.extend(entry.data.to_le_bytes());
                }
                drop(poller);
                kernel.write_bytes(events, &out)?;
                Ok(out.len() as u64 / 12)
            }),
        )
    }

    /// `eventfd`: 더해 넣고 꺼내 가는 수 하나.
    pub(crate) fn event_counter(&mut self, initial: u64, flags: u64) -> Outcome {
        if flags & !(1 | NON_BLOCKING | CLOSE_ON_EXEC) != 0 {
            return Err(Errno::EINVAL);
        }
        let descriptor = Descriptor {
            opened: Arc::new(Mutex::new(Opened {
                file: Box::new(Device::Counter {
                    count: initial & 0xFFFF_FFFF,
                    semaphore: flags & 1 != 0,
                    writes: 0,
                }),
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
}
