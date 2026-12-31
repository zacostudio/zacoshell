//! netlink 소켓: 네트워크 장치와 주소를 묻는 길 (`getifaddrs`, `ip addr`).
//!
//! 진짜 소켓이 아니다. 프로그램이 보낸 물음에 바로 답을 지어 쌓아 두고, 받으려 할 때 꺼내 준다.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use crate::domain::errno::Errno;
use crate::domain::netlink;
use crate::domain::port::{Address, Passed, READABLE, Socket, WRITABLE};

/// `AF_NETLINK`, 그리고 길(`NETLINK_ROUTE`).
pub(crate) const DOMAIN: u32 = 16;
const ROUTE: u32 = 0;

pub(crate) struct Netlink {
    kind: u32,
    inode: u64,
    state: Mutex<State>,
}

struct State {
    /// 이 소켓의 번호. 묶을 때 정하고, 정하지 않았으면 프로세스 번호다.
    port: u32,
    answers: VecDeque<Vec<u8>>,
}

impl Netlink {
    pub(crate) fn create(kind: u32, protocol: u32) -> Result<Self, Errno> {
        // 날것(3)과 묶음(2) 방식을 가리지 않는다. Linux도 그렇다.
        if !matches!(kind, 2 | 3) {
            return Err(Errno::ESOCKTNOSUPPORT);
        }
        if protocol != ROUTE {
            return Err(Errno::EPROTONOSUPPORT);
        }
        Ok(Self {
            kind,
            inode: super::sockets::fresh_inode(),
            state: Mutex::new(State {
                port: 0,
                answers: VecDeque::new(),
            }),
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn port(state: &mut State) -> u32 {
        if state.port == 0 {
            state.port = std::process::id();
        }
        state.port
    }
}

impl Socket for Netlink {
    fn bind(&self, address: &Address) -> Result<(), Errno> {
        let Address::Netlink { port, .. } = address else {
            return Err(Errno::EINVAL);
        };
        let mut state = self.state();
        if *port != 0 {
            state.port = *port;
        }
        Self::port(&mut state);
        Ok(())
    }

    fn connect(&self, address: &Address) -> Result<(), Errno> {
        // 커널(0번)에게만 잇는다.
        match address {
            Address::Netlink { port: 0, .. } | Address::None => Ok(()),
            _ => Err(Errno::ECONNREFUSED),
        }
    }

    fn listen(&self, _backlog: i32) -> Result<(), Errno> {
        Err(Errno::EOPNOTSUPP)
    }

    fn accept(&self) -> Result<(std::sync::Arc<dyn Socket>, Address), Errno> {
        Err(Errno::EOPNOTSUPP)
    }

    fn send(&self, bytes: &[u8], to: Option<&Address>) -> Result<usize, Errno> {
        if let Some(Address::Netlink { port, .. }) = to
            && *port != 0
        {
            return Err(Errno::ECONNREFUSED);
        }
        let mut state = self.state();
        // 답을 받아 가지 않고 묻기만 하면 쌓이지 않게 한다. Linux도 받는 쪽이 차면 이렇게 답한다.
        let waiting: usize = state.answers.iter().map(Vec::len).sum();
        if waiting > 1 << 20 {
            return Err(Errno::ENOBUFS);
        }
        let port = Self::port(&mut state);
        // 한 번 보낸 것 안의 물음들은 같은 상태를 본다.
        let machine = super::machine::machine();
        let answers = netlink::answer(bytes, port, &mut || machine.interfaces.clone());
        state.answers.extend(answers);
        Ok(bytes.len())
    }

    fn receive(&self, buffer: &mut [u8], peek: bool) -> Result<(usize, Address), Errno> {
        let mut state = self.state();
        let answer = state.answers.front().ok_or(Errno::EAGAIN)?;
        // 버퍼가 작으면 잘린다. 묶음 방식의 소켓이 그렇다.
        let count = answer.len().min(buffer.len());
        buffer[..count].copy_from_slice(&answer[..count]);
        if !peek {
            state.answers.pop_front();
        }
        Ok((count, Address::Netlink { port: 0, groups: 0 }))
    }

    fn shutdown(&self, _how: u32) -> Result<(), Errno> {
        Ok(())
    }

    fn local(&self) -> Result<Address, Errno> {
        let mut state = self.state();
        Ok(Address::Netlink {
            port: Self::port(&mut state),
            groups: 0,
        })
    }

    fn peer(&self) -> Result<Address, Errno> {
        Ok(Address::Netlink { port: 0, groups: 0 })
    }

    fn option(&self, level: u32, name: u32) -> Result<Vec<u8>, Errno> {
        // SOL_SOCKET: 종류(3), 오류(4), 보내는·받는 버퍼의 크기(7, 8).
        match (level, name) {
            (1, 3) => Ok(self.kind.to_le_bytes().to_vec()),
            (1, 4) => Ok(0u32.to_le_bytes().to_vec()),
            (1, 7 | 8) => Ok(212_992u32.to_le_bytes().to_vec()),
            _ => Err(Errno::ENOPROTOOPT),
        }
    }

    fn set_option(&self, _level: u32, _name: u32, _value: &[u8]) -> Result<(), Errno> {
        // 버퍼 크기, 엄격한 검사 같은 바람은 받아만 둔다.
        Ok(())
    }

    fn poll(&self) -> u16 {
        if self.state().answers.is_empty() {
            WRITABLE
        } else {
            READABLE | WRITABLE
        }
    }

    fn pending(&self) -> usize {
        self.state().answers.front().map_or(0, Vec::len)
    }

    fn limit(&self, _sending: bool) -> Option<Duration> {
        None
    }

    fn shape(&self) -> (u32, u32, u32) {
        (DOMAIN, self.kind, ROUTE)
    }

    fn token(&self) -> u64 {
        0
    }

    fn inode(&self) -> u64 {
        self.inode
    }

    fn pass(&self) -> Result<Passed, Errno> {
        // 물음과 답이 한 프로세스 안에서 끝난다. 자식에게는 넘기지 않는다.
        Err(Errno::EOPNOTSUPP)
    }
}

/// 유닉스 데이터그램 소켓의 껍데기. Windows에는 이런 소켓이 없어 주고받지는 못하지만, 프로그램은 이것을
/// 네트워크 장치를 묻는 `ioctl`의 손잡이로 만들곤 한다 (`if_nametoindex`). 기록 서비스(`/dev/log`)에
/// 이으려는 것은 "거기 아무도 없다"로 끝난다.
pub(crate) struct Hollow {
    inode: u64,
}

impl Hollow {
    pub(crate) fn new() -> Self {
        Self {
            inode: super::sockets::fresh_inode(),
        }
    }
}

impl Socket for Hollow {
    fn bind(&self, _address: &Address) -> Result<(), Errno> {
        Err(Errno::EOPNOTSUPP)
    }

    fn connect(&self, address: &Address) -> Result<(), Errno> {
        match address {
            Address::None => Ok(()),
            _ => Err(Errno::ECONNREFUSED),
        }
    }

    fn listen(&self, _backlog: i32) -> Result<(), Errno> {
        Err(Errno::EOPNOTSUPP)
    }

    fn accept(&self) -> Result<(std::sync::Arc<dyn Socket>, Address), Errno> {
        Err(Errno::EOPNOTSUPP)
    }

    fn send(&self, _bytes: &[u8], to: Option<&Address>) -> Result<usize, Errno> {
        Err(if to.is_some() {
            Errno::ECONNREFUSED
        } else {
            Errno::ENOTCONN
        })
    }

    fn receive(&self, _buffer: &mut [u8], _peek: bool) -> Result<(usize, Address), Errno> {
        Err(Errno::EAGAIN)
    }

    fn shutdown(&self, _how: u32) -> Result<(), Errno> {
        Err(Errno::ENOTCONN)
    }

    fn local(&self) -> Result<Address, Errno> {
        Ok(Address::None)
    }

    fn peer(&self) -> Result<Address, Errno> {
        Err(Errno::ENOTCONN)
    }

    fn option(&self, level: u32, name: u32) -> Result<Vec<u8>, Errno> {
        match (level, name) {
            (1, 3) => Ok(2u32.to_le_bytes().to_vec()),
            (1, 4) => Ok(0u32.to_le_bytes().to_vec()),
            (1, 7 | 8) => Ok(212_992u32.to_le_bytes().to_vec()),
            _ => Err(Errno::ENOPROTOOPT),
        }
    }

    fn set_option(&self, _level: u32, _name: u32, _value: &[u8]) -> Result<(), Errno> {
        Ok(())
    }

    fn poll(&self) -> u16 {
        WRITABLE
    }

    fn pending(&self) -> usize {
        0
    }

    fn limit(&self, _sending: bool) -> Option<Duration> {
        None
    }

    fn shape(&self) -> (u32, u32, u32) {
        (1, 2, 0)
    }

    fn token(&self) -> u64 {
        0
    }

    fn inode(&self) -> u64 {
        self.inode
    }

    fn pass(&self) -> Result<Passed, Errno> {
        Err(Errno::EOPNOTSUPP)
    }
}
