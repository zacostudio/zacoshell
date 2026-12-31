//! 소켓 시스템 콜. 바깥의 소켓은 기다리지 않으므로, 기다리는 일은 여기서 한다: 커널을 놓고, 될 때까지
//! 잠깐씩 기다리며 다시 해 본다. 신호가 오면 그만둔다.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zacosh_kernel::domain::account::{Identity, ROOT};
use zacosh_kernel::domain::permission;

use super::kernel::{Descriptor, Kernel, Opened, Outcome};
use crate::domain::errno::Errno;
use crate::domain::port::{
    Address, Credentials, Entry, File, Kind, Passed, READABLE, Ready, Received, Socket, Status,
    WRITABLE, Whence, filesystem,
};

const HERE: u64 = -100i64 as u64;
const NON_BLOCKING: u64 = 0x800;
const CLOSE_ON_EXEC: u64 = 0x8_0000;
const PEEK: u64 = 0x2;
const DONT_WAIT: u64 = 0x40;
/// `MSG_TRUNC`, `MSG_CTRUNC`: 덩어리나 딸린 자료가 잘렸다. 받을 때 앞의 것을 주면 온전한 길이를 답한다.
const CUT: u64 = 0x20;
const CONTROL_CUT: u32 = 0x8;
const NO_SIGNAL: u64 = 0x4000;
const UNIX: u32 = 1;
const STREAM: u32 = 1;
const DATAGRAM: u32 = 2;
/// 한 번에 주고받는 가장 큰 크기.
const CHUNK: usize = 1 << 20;
/// 기다리다가 신호가 왔는지 돌아보는 간격.
const SLICE: Duration = Duration::from_millis(25);

/// 파일 번호 표에 들어가는 소켓의 모습 (`fstat`, 자식에게 넘기기).
struct SocketFile(Arc<dyn Socket>);

impl File for SocketFile {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Errno> {
        self.0.receive(buffer, false).map(|(count, _)| count)
    }

    fn write(&mut self, bytes: &[u8]) -> Result<usize, Errno> {
        self.0.send(bytes, None)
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
        Ok(Status::plain(
            Kind::Socket,
            0o777,
            self.0.inode(),
            filesystem::SOCKETS,
        ))
    }

    fn is_terminal(&self) -> bool {
        false
    }

    fn ready(&mut self) -> Ready {
        let found = self.0.poll();
        Ready {
            read: found & READABLE != 0,
            write: found & WRITABLE != 0,
        }
    }

    fn pass(&self) -> Result<Passed, Errno> {
        self.0.pass()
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

/// 소켓이 파일 번호 표에 들어갈 꼴.
pub(crate) fn opened(socket: &Arc<dyn Socket>, flags: u64) -> Opened {
    Opened {
        file: Box::new(SocketFile(Arc::clone(socket))),
        path: String::new(),
        // O_RDWR.
        flags: 2 | flags & NON_BLOCKING,
        entries: None,
        entry_at: 0,
    }
}

const SOL_SOCKET: u32 = 1;
const SCM_RIGHTS: u32 = 1;
const SCM_CREDENTIALS: u32 = 2;
const SO_PASSCRED: u32 = 16;
const SO_PEERCRED: u32 = 17;
/// `recvmsg`의 `MSG_CMSG_CLOEXEC`.
const CMSG_CLOEXEC: u64 = 0x4000_0000;
/// 메시지 하나에 딸려 보낼 수 있는 파일의 수 (Linux의 `SCM_MAX_FD`).
const RIGHTS_LIMIT: usize = 253;
/// 딸린 자료에서 들여다보는 가장 긴 길이.
const CONTROL_LIMIT: u64 = 1 << 16;

/// 보낼 메시지에서 꺼낸 것: 보낼 글, 받는 곳, 함께 보낼 파일 번호들, 보낸 이도 적었는가.
type Outgoing = (Vec<u8>, Option<Address>, Vec<u64>, bool);

/// 유닉스 소켓의 이름.
enum Name {
    Path(String),
    /// 파일이 아닌 이름. 앞의 0은 뺐다.
    Abstract(Vec<u8>),
    /// 비어 있다: 골라 달라는 것이다.
    Any,
}

/// `msghdr`에서 읽은 것.
struct Message {
    name: u64,
    name_room: u32,
    vectors: Vec<(u64, u64)>,
    control: u64,
    control_length: u64,
}

impl Kernel {
    /// 그 번호의 소켓과, 그 소켓이 기다리는 방식인가.
    fn socket_of(&self, number: u64) -> Result<(Arc<dyn Socket>, bool), Errno> {
        let descriptor = self.descriptor(number)?;
        let socket = descriptor.socket.clone().ok_or(Errno::ENOTSOCK)?;
        let flags = descriptor
            .opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .flags;
        Ok((socket, flags & NON_BLOCKING == 0))
    }

    /// 그 번호가 소켓인가.
    pub(crate) fn is_socket(&self, number: u64) -> bool {
        self.descriptor(number)
            .is_ok_and(|descriptor| descriptor.socket.is_some())
    }

    fn install_socket(&mut self, socket: Arc<dyn Socket>, flags: u64) -> Outcome {
        let descriptor = Descriptor {
            opened: Arc::new(Mutex::new(opened(&socket, flags))),
            close_on_exec: flags & CLOSE_ON_EXEC != 0,
            socket: Some(socket),
            poller: None,
        };
        self.install(descriptor, 0)
    }

    /// `work`를 해 본다. 당장 할 수 없고(`EAGAIN`) `waits`면, `events`가 되기를 기다리며 다시 해 본다.
    /// 그동안 다른 스레드가 커널을 쓴다. 신호가 오면 `ERESTARTSYS`, `limit`이 지나면 `EAGAIN`으로 끝난다.
    /// 어느 쪽이든 결과는 `finish`가 받는다.
    fn attempt<T: Send + 'static>(
        &mut self,
        socket: Arc<dyn Socket>,
        events: u16,
        waits: bool,
        limit: Option<Duration>,
        mut work: impl FnMut(&dyn Socket) -> Result<T, Errno> + Send + 'static,
        finish: impl FnOnce(&mut Kernel, Result<T, Errno>) -> Outcome + Send + 'static,
    ) -> Outcome {
        match work(&*socket) {
            Err(Errno::EAGAIN) if waits => {}
            result => {
                // `epoll`의 가장자리 방식이 알아야 한다: 이 소켓에서 "당장은 안 된다"를 보았다.
                if self.polling && matches!(result, Err(Errno::EAGAIN | Errno::EINPROGRESS)) {
                    *self
                        .drained
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .entry(socket.token())
                        .or_default() |= events;
                }
                return finish(self, result);
            }
        }
        let waiter = self.host.waiter();
        let wake = Arc::clone(&self.current);
        let deadline = limit.map(|limit| Instant::now() + limit);
        self.block(Box::new(move || {
            let result = loop {
                if wake.kicked() {
                    break Err(Errno::ERESTARTSYS);
                }
                let mut slice = SLICE;
                if let Some(deadline) = deadline {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        break Err(Errno::EAGAIN);
                    }
                    slice = slice.min(left);
                }
                match &waiter {
                    Some(waiter) => waiter.wait(&[(socket.token(), events)], slice),
                    None => std::thread::sleep(slice),
                }
                match work(&*socket) {
                    Err(Errno::EAGAIN) => {}
                    result => break result,
                }
            };
            Box::new(move |kernel: &mut Kernel| finish(kernel, result))
        }))
    }

    // ---- 주소 ----

    /// 손님이 준 `sockaddr`를 읽는다. 이름만 있는(파일이 없는) 유닉스 주소는 쓸 수 없다: `absent`를 돌려준다.
    fn read_address(&mut self, address: u64, length: u64) -> Result<Address, Errno> {
        if !(2..=128).contains(&length) {
            return Err(Errno::EINVAL);
        }
        let bytes = self.read_bytes(address, length as usize)?;
        let port = || u16::from_be_bytes([bytes[2], bytes[3]]);
        match u16::from_le_bytes([bytes[0], bytes[1]]) {
            0 => Ok(Address::None),
            1 => match Self::name_in(&bytes[2..])? {
                Name::Path(path) => {
                    let (path, status) = self.existing(HERE, &path)?;
                    // 쓸 수 있는 소켓에만 잇거나 보낼 수 있다.
                    self.may_write(&path)?;
                    if status.kind != Kind::Socket {
                        return Err(Errno::ECONNREFUSED);
                    }
                    Ok(Address::Path(path))
                }
                Name::Abstract(name) => Ok(Address::Abstract(name)),
                Name::Any => Err(Errno::EINVAL),
            },
            2 if bytes.len() >= 16 => Ok(Address::V4 {
                ip: [bytes[4], bytes[5], bytes[6], bytes[7]],
                port: port(),
            }),
            10 if bytes.len() >= 24 => {
                let mut ip = [0; 16];
                ip.copy_from_slice(&bytes[8..24]);
                let scope = bytes.get(24..28).map_or(0, |scope| {
                    u32::from_le_bytes([scope[0], scope[1], scope[2], scope[3]])
                });
                Ok(Address::V6 {
                    ip,
                    port: port(),
                    flow: u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
                    scope,
                })
            }
            16 if bytes.len() >= 12 => {
                let word = |at: usize| {
                    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
                };
                Ok(Address::Netlink {
                    port: word(4),
                    groups: word(8),
                })
            }
            2 | 10 | 16 => Err(Errno::EINVAL),
            _ => Err(Errno::EAFNOSUPPORT),
        }
    }

    /// `sockaddr_un`에서 종류 뒤에 적힌 이름.
    fn name_in(raw: &[u8]) -> Result<Name, Errno> {
        match raw {
            [] => Ok(Name::Any),
            // 0으로 시작하면 파일이 아닌 이름이고, 주소의 끝까지가 이름이다.
            [0, name @ ..] => Ok(Name::Abstract(name.to_vec())),
            raw => {
                let end = raw.iter().position(|byte| *byte == 0).unwrap_or(raw.len());
                let path = std::str::from_utf8(&raw[..end]).map_err(|_| Errno::EINVAL)?;
                Ok(Name::Path(path.to_string()))
            }
        }
    }

    /// 유닉스 소켓을 묶는다.
    fn bind_unix(&mut self, socket: &dyn Socket, name: Name) -> Result<(), Errno> {
        let (address, text) = match name {
            Name::Path(name) => {
                let path = self.resolve_new(HERE, &name).map_err(|errno| match errno {
                    Errno::EEXIST => Errno::EADDRINUSE,
                    errno => errno,
                })?;
                (Address::Path(path), name)
            }
            Name::Abstract(name) => {
                let text = std::iter::once('\0')
                    .chain(name.iter().map(|byte| char::from(*byte)))
                    .collect();
                (Address::Abstract(name), text)
            }
            Name::Any => {
                // 이름을 골라 달라는 것이다: 다섯 자리 16진수.
                let first = socket.inode() as u32;
                for step in 0..0x1000 {
                    let name = format!("{:05x}", first.wrapping_add(step) & 0xf_ffff);
                    match self.bind_unix(socket, Name::Abstract(name.into_bytes())) {
                        Err(Errno::EADDRINUSE) => {}
                        done => return done,
                    }
                }
                return Err(Errno::ENOSPC);
            }
        };
        socket.bind(&address)?;
        if let Address::Path(path) = &address {
            let owner = self.new_owner(path);
            let mode = permission::creation_mode("", 0o777, self.mask as u32, false);
            self.mark_node(path, owner, mode | 0o140_000);
        }
        socket.present(self.credentials(), Some(&text));
        Ok(())
    }

    /// 소켓의 상대에게 보일 이 프로세스.
    fn credentials(&self) -> Credentials {
        let who = self.who();
        [self.process, who.user, who.group]
    }

    /// 주소를 Linux의 `sockaddr`로 적는다. 주소가 없으면 유닉스 소켓은 이름 없는 주소, 그 밖은 빈 것이다.
    fn address_bytes(from: &Address, domain: u32) -> Vec<u8> {
        match from {
            Address::None if domain == UNIX => vec![1, 0],
            Address::None => Vec::new(),
            Address::V4 { ip, port } => {
                let mut bytes = vec![0; 16];
                bytes[0] = 2;
                bytes[2..4].copy_from_slice(&port.to_be_bytes());
                bytes[4..8].copy_from_slice(ip);
                bytes
            }
            Address::V6 {
                ip,
                port,
                flow,
                scope,
            } => {
                let mut bytes = vec![0; 28];
                bytes[0] = 10;
                bytes[2..4].copy_from_slice(&port.to_be_bytes());
                bytes[4..8].copy_from_slice(&flow.to_be_bytes());
                bytes[8..24].copy_from_slice(ip);
                bytes[24..28].copy_from_slice(&scope.to_le_bytes());
                bytes
            }
            Address::Netlink { port, groups } => {
                let mut bytes = vec![16, 0, 0, 0];
                bytes.extend(port.to_le_bytes());
                bytes.extend(groups.to_le_bytes());
                bytes
            }
            Address::Abstract(name) => {
                let mut bytes = vec![1, 0, 0];
                bytes.extend(name);
                bytes
            }
            Address::Path(path) => {
                let mut bytes = vec![1, 0];
                bytes.extend(path.bytes().take(107));
                bytes.push(0);
                bytes
            }
        }
    }

    /// 받은 것을 보낸 쪽의 주소. 이름 없는 유닉스 소켓이면 커널은 아무것도 적지 않는다.
    fn sender_bytes(from: &Address, domain: u32) -> Vec<u8> {
        match from {
            Address::None if domain == UNIX => Vec::new(),
            from => Self::address_bytes(from, domain),
        }
    }

    fn write_sender_address(
        &mut self,
        address: u64,
        length_at: u64,
        from: &Address,
        domain: u32,
    ) -> Result<(), Errno> {
        if *from == Address::None && domain == UNIX {
            if address != 0 {
                self.write_bytes(length_at, &0u32.to_le_bytes())?;
            }
            return Ok(());
        }
        self.write_address(address, length_at, from, domain)
    }

    /// 주소를 손님의 버퍼에 적는다. 버퍼가 작으면 잘라 적고, 길이 칸에는 온전한 길이를 적는다.
    fn write_address(
        &mut self,
        address: u64,
        length_at: u64,
        from: &Address,
        domain: u32,
    ) -> Result<(), Errno> {
        if address == 0 || length_at == 0 {
            return Ok(());
        }
        let room = self.read_u32(length_at)? as usize;
        let bytes = Self::address_bytes(from, domain);
        self.write_bytes(address, &bytes[..bytes.len().min(room)])?;
        self.write_bytes(length_at, &(bytes.len() as u32).to_le_bytes())
    }

    // ---- 네트워크 장치 ----

    /// 소켓의 `ioctl`로 네트워크 장치를 묻는다 (`SIOCGIFCONF`, `SIOCGIFFLAGS` 등). 답은 `ifreq`에 적는다:
    /// 이름 16바이트 뒤에 값이 온다.
    pub(crate) fn interface_control(&mut self, request: u64, address: u64) -> Outcome {
        let machine = self.machine();
        let v4 = |interface: &zacosh_kernel::domain::procfs::Interface| {
            interface
                .addresses
                .iter()
                .find_map(|(ip, prefix)| match ip {
                    std::net::IpAddr::V4(ip) => Some((u32::from(*ip), *prefix)),
                    std::net::IpAddr::V6(_) => None,
                })
        };
        let socket_address = |ip: u32| {
            let mut bytes = vec![2, 0, 0, 0];
            bytes.extend(ip.to_be_bytes());
            bytes.resize(16, 0);
            bytes
        };
        let named = |name: &str| {
            let mut bytes = name.as_bytes().to_vec();
            bytes.resize(16, 0);
            bytes
        };
        // SIOCGIFCONF: 주소가 있는 장치들의 목록. `ifconf`는 버퍼의 길이와 주소다.
        if request == 0x8912 {
            let room = self.read_u32(address)? as usize;
            let buffer = self.read_u64(address + 8)?;
            let mut list = Vec::new();
            for interface in &machine.interfaces {
                if let Some((ip, _)) = v4(interface) {
                    list.extend(named(&interface.name));
                    list.extend(socket_address(ip));
                    list.resize(list.len().next_multiple_of(40), 0);
                }
            }
            // 버퍼가 없으면 드는 길이만 알려 준다.
            if buffer != 0 {
                list.truncate(room / 40 * 40);
                self.write_bytes(buffer, &list)?;
            }
            self.write_bytes(address, &(list.len() as u32).to_le_bytes())?;
            return Ok(0);
        }
        let request_bytes = self.read_bytes(address, 40)?;
        // SIOCGIFNAME: 번호로 이름을 찾는다.
        if request == 0x8910 {
            let index = u32::from_le_bytes([
                request_bytes[16],
                request_bytes[17],
                request_bytes[18],
                request_bytes[19],
            ]);
            let interface = machine
                .interfaces
                .iter()
                .find(|interface| interface.index == index)
                .ok_or(Errno::ENODEV)?;
            self.write_bytes(address, &named(&interface.name))?;
            return Ok(0);
        }
        let end = request_bytes[..16]
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(16);
        let name = std::str::from_utf8(&request_bytes[..end]).map_err(|_| Errno::ENODEV)?;
        let interface = machine
            .interfaces
            .iter()
            .find(|interface| interface.name == name)
            .ok_or(Errno::ENODEV)?;
        let value = match request {
            // 깃발, 주소, 방송 주소, 그물 가림, MTU, 하드웨어 주소, 번호.
            0x8913 => (interface.flags() as u16).to_le_bytes().to_vec(),
            0x8915 | 0x8919 | 0x891b => {
                let (ip, prefix) = v4(interface).ok_or(Errno::EADDRNOTAVAIL)?;
                let mask = u32::MAX
                    .checked_shl(32 - u32::from(prefix.min(32)))
                    .unwrap_or(0);
                socket_address(match request {
                    0x8915 => ip,
                    0x8919 => ip | !mask,
                    _ => mask,
                })
            }
            0x8921 => interface.mtu.to_le_bytes().to_vec(),
            0x8927 => {
                let mut bytes = interface.kind().to_le_bytes().to_vec();
                bytes.extend(interface.hardware);
                bytes
            }
            0x8933 => interface.index.to_le_bytes().to_vec(),
            _ => return Err(Errno::EINVAL),
        };
        self.write_bytes(address + 16, &value)?;
        Ok(0)
    }

    // ---- 만들기와 잇기 ----

    pub(crate) fn socket(&mut self, domain: u64, kind: u64, protocol: u64) -> Outcome {
        let socket = self
            .host
            .socket(domain as u32, (kind & 0xF) as u32, protocol as u32)?;
        self.install_socket(socket, kind)
    }

    pub(crate) fn socket_pair(&mut self, domain: u64, kind: u64, address: u64) -> Outcome {
        if domain as u32 != UNIX {
            return Err(Errno::EOPNOTSUPP);
        }
        let (first, second) = self.host.socket_pair((kind & 0xF) as u32)?;
        for socket in [&first, &second] {
            socket.present(self.credentials(), None);
        }
        let first = self.install_socket(first, kind)?;
        let second = self.install_socket(second, kind).inspect_err(|_| {
            self.files[first as usize] = None;
        })?;
        let mut numbers = (first as u32).to_le_bytes().to_vec();
        numbers.extend((second as u32).to_le_bytes());
        if let Err(errno) = self.write_bytes(address, &numbers) {
            self.files[first as usize] = None;
            self.files[second as usize] = None;
            return Err(errno);
        }
        Ok(0)
    }

    pub(crate) fn bind(&mut self, number: u64, address: u64, length: u64) -> Outcome {
        let (socket, _) = self.socket_of(number)?;
        if socket.shape().0 == UNIX {
            if !(2..=110).contains(&length) {
                return Err(Errno::EINVAL);
            }
            let bytes = self.read_bytes(address, length as usize)?;
            if bytes[..2] != [1, 0] {
                return Err(Errno::EINVAL);
            }
            let name = Self::name_in(&bytes[2..])?;
            return self.bind_unix(&*socket, name).map(|()| 0);
        }
        let address = self.read_address(address, length)?;
        socket.bind(&address).map(|()| 0)
    }

    pub(crate) fn listen(&mut self, number: u64, backlog: u64) -> Outcome {
        let (socket, _) = self.socket_of(number)?;
        socket.present(self.credentials(), None);
        socket.listen(backlog.min(4096) as i32).map(|()| 0)
    }

    pub(crate) fn connect(&mut self, number: u64, address: u64, length: u64) -> Outcome {
        let (socket, waits) = self.socket_of(number)?;
        let to = self.read_address(address, length)?;
        socket.present(self.credentials(), None);
        let limit = socket.limit(true);
        self.attempt(
            socket,
            WRITABLE,
            waits,
            limit,
            // 기다리는 소켓은 연결이 끝날 때까지 다시 묻는다.
            move |socket| match socket.connect(&to) {
                Err(Errno::EINPROGRESS | Errno::EALREADY) if waits => Err(Errno::EAGAIN),
                result => result,
            },
            |_, result| result.map(|()| 0),
        )
    }

    pub(crate) fn accept(
        &mut self,
        number: u64,
        address: u64,
        length_at: u64,
        flags: u64,
    ) -> Outcome {
        let (socket, waits) = self.socket_of(number)?;
        let limit = socket.limit(false);
        self.attempt(
            socket,
            READABLE,
            waits,
            limit,
            |socket| socket.accept(),
            move |kernel, result| {
                let (accepted, from) = result?;
                let domain = accepted.shape().0;
                let number = kernel.install_socket(accepted, flags)?;
                if let Err(errno) = kernel.write_address(address, length_at, &from, domain) {
                    kernel.files[number as usize] = None;
                    return Err(errno);
                }
                Ok(number)
            },
        )
    }

    pub(crate) fn shut_down(&mut self, number: u64, how: u64) -> Outcome {
        let (socket, _) = self.socket_of(number)?;
        socket.shutdown(how.min(3) as u32).map(|()| 0)
    }

    /// `getsockname`과 `getpeername`.
    pub(crate) fn socket_name(
        &mut self,
        number: u64,
        address: u64,
        length_at: u64,
        peer: bool,
    ) -> Outcome {
        let (socket, _) = self.socket_of(number)?;
        let name = if peer {
            socket.peer()?
        } else {
            socket.local()?
        };
        self.write_address(address, length_at, &name, socket.shape().0)?;
        Ok(0)
    }

    pub(crate) fn socket_option(
        &mut self,
        number: u64,
        level: u64,
        name: u64,
        value: u64,
        length_at: u64,
    ) -> Outcome {
        let (socket, _) = self.socket_of(number)?;
        let room = self.read_u32(length_at)? as usize;
        let bytes = socket.option(level as u32, name as u32)?;
        let count = bytes.len().min(room);
        self.write_bytes(value, &bytes[..count])?;
        self.write_bytes(length_at, &(count as u32).to_le_bytes())?;
        Ok(0)
    }

    pub(crate) fn set_socket_option(
        &mut self,
        number: u64,
        level: u64,
        name: u64,
        value: u64,
        length: u64,
    ) -> Outcome {
        let (socket, _) = self.socket_of(number)?;
        if length > 256 {
            return Err(Errno::EINVAL);
        }
        let bytes = self.read_bytes(value, length as usize)?;
        socket
            .set_option(level as u32, name as u32, &bytes)
            .map(|()| 0)
    }

    /// `ioctl(FIONREAD)`: 기다리지 않고 읽을 수 있는 바이트 수.
    pub(crate) fn socket_pending(&mut self, number: u64, address: u64) -> Outcome {
        let (socket, _) = self.socket_of(number)?;
        let count = socket.pending().min(i32::MAX as usize) as u32;
        self.write_bytes(address, &count.to_le_bytes())?;
        Ok(0)
    }

    // ---- 보내기 ----

    /// `bytes`를 보낸다. 흐름 소켓이 기다리는 방식이면 다 보낼 때까지 기다린다.
    fn transmit(
        &mut self,
        socket: Arc<dyn Socket>,
        waits: bool,
        bytes: Vec<u8>,
        to: Option<Address>,
        flags: u64,
    ) -> Outcome {
        self.transmit_then(socket, waits, bytes, to, flags, |_, _| {})
    }

    /// 보내고, 보낸 바이트 수를 `after`에 알린다 (기다렸다가 보낸 때에도).
    fn transmit_then(
        &mut self,
        socket: Arc<dyn Socket>,
        waits: bool,
        bytes: Vec<u8>,
        to: Option<Address>,
        flags: u64,
        after: impl FnOnce(&mut Kernel, u64) + Send + 'static,
    ) -> Outcome {
        let waits = waits && flags & DONT_WAIT == 0;
        let stream = socket.shape().1 == STREAM;
        // 이어져 있는 소켓이 끊겼으면 `SIGPIPE`도 온다.
        let connected = socket.shape().1 != DATAGRAM;
        if socket.signs() {
            socket.present(self.credentials(), None);
        }
        let quiet = flags & NO_SIGNAL != 0;
        let limit = socket.limit(true);
        let done = Arc::new(AtomicUsize::new(0));
        let progress = Arc::clone(&done);
        self.attempt(
            socket,
            WRITABLE,
            waits,
            limit,
            move |socket| {
                loop {
                    let at = done.load(Ordering::Relaxed);
                    let at = at + socket.send(&bytes[at..], to.as_ref())?;
                    done.store(at, Ordering::Relaxed);
                    if at >= bytes.len() || !stream || !waits {
                        return Ok(());
                    }
                }
            },
            move |kernel, result| {
                let sent = progress.load(Ordering::Relaxed) as u64;
                if sent > 0 {
                    after(kernel, sent);
                }
                match result {
                    Ok(()) => Ok(sent),
                    // 보내다 만 것은 보낸 만큼으로 끝낸다.
                    Err(_) if sent > 0 => Ok(sent),
                    Err(Errno::EPIPE) => {
                        if connected && !quiet {
                            kernel.broken_pipe();
                        }
                        Err(Errno::EPIPE)
                    }
                    Err(errno) => Err(errno),
                }
            },
        )
    }

    /// `sendfile`: 파일의 내용을 프로그램을 거치지 않고 소켓(이나 다른 파일)으로 보낸다.
    ///
    /// `offset`이 있으면 거기 적힌 자리에서 읽고 읽은 만큼 그 값을 올린다 (파일의 자리는 그대로). 없으면
    /// 파일의 지금 자리에서 읽고 그 자리를 옮긴다.
    pub(crate) fn send_file(&mut self, out: u64, input: u64, offset: u64, count: u64) -> Outcome {
        let source = self.opened(input)?;
        fn lock(opened: &Mutex<Opened>) -> std::sync::MutexGuard<'_, Opened> {
            opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        }
        let at = if offset == 0 {
            lock(&source).file.seek(0, Whence::Current)?
        } else {
            self.read_u64(offset)?
        };
        let mut bytes = vec![0; (count as usize).min(CHUNK)];
        let read = lock(&source).file.read_at(at, &mut bytes)?;
        bytes.truncate(read);
        if read == 0 {
            return Ok(0);
        }
        // 실제로 나간 만큼만 자리를 옮긴다.
        let advance = move |kernel: &mut Kernel, sent: u64| {
            if offset == 0 {
                let _ = source
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .file
                    .seek((at + sent) as i64, Whence::Start);
            } else {
                let _ = kernel.write_bytes(offset, &(at + sent).to_le_bytes());
            }
        };
        if self.is_socket(out) {
            let (socket, waits) = self.socket_of(out)?;
            return self.transmit_then(socket, waits, bytes, None, 0, advance);
        }
        let target = self.opened(out)?;
        if Self::is_slow(&target) {
            return self.write_slow_then(target, bytes, advance);
        }
        let written = lock(&target).file.write(&bytes)? as u64;
        advance(self, written);
        Ok(written)
    }

    /// `sendto` (`write`도 이리로 온다).
    pub(crate) fn send_to(
        &mut self,
        number: u64,
        buffer: u64,
        length: u64,
        flags: u64,
        address: u64,
        address_length: u64,
    ) -> Outcome {
        let (socket, waits) = self.socket_of(number)?;
        let to = if address == 0 {
            None
        } else {
            Some(self.read_address(address, address_length)?)
        };
        if socket.shape().1 == DATAGRAM && length > 65_535 {
            return Err(Errno::EMSGSIZE);
        }
        let bytes = self.read_bytes(buffer, (length as usize).min(CHUNK))?;
        self.transmit(socket, waits, bytes, to, flags)
    }

    /// 조각들을 한데 모은다.
    fn gather(&self, vectors: &[(u64, u64)]) -> Result<Vec<u8>, Errno> {
        let mut bytes = Vec::new();
        for (base, length) in vectors {
            let room = CHUNK - bytes.len();
            bytes.extend(self.read_bytes(*base, (*length as usize).min(room))?);
            if bytes.len() >= CHUNK {
                break;
            }
        }
        Ok(bytes)
    }

    /// 받은 것을 조각들에 나눠 담는다.
    fn scatter(&mut self, vectors: &[(u64, u64)], mut bytes: &[u8]) -> Result<(), Errno> {
        for (base, length) in vectors {
            if bytes.is_empty() {
                break;
            }
            let count = bytes.len().min(*length as usize);
            self.write_bytes(*base, &bytes[..count])?;
            bytes = &bytes[count..];
        }
        Ok(())
    }

    fn read_message(&self, message: u64) -> Result<Message, Errno> {
        Ok(Message {
            name: self.read_u64(message)?,
            name_room: self.read_u32(message + 8)?,
            vectors: self.vectors(self.read_u64(message + 16)?, self.read_u64(message + 24)?)?,
            control: self.read_u64(message + 32)?,
            control_length: self.read_u64(message + 40)?,
        })
    }

    /// 메시지에 딸린 자료에서 함께 보낼 파일 번호들을 꺼낸다 (`SCM_RIGHTS`). 다른 종류는 넘어간다.
    fn rights_of(&self, message: &Message) -> Result<(Vec<u64>, bool), Errno> {
        let (mut numbers, mut signed) = (Vec::new(), false);
        if message.control == 0 {
            return Ok((numbers, signed));
        }
        let end = message
            .control
            .checked_add(message.control_length.min(CONTROL_LIMIT))
            .ok_or(Errno::EFAULT)?;
        let mut at = message.control;
        while at + 16 <= end {
            let length = self.read_u64(at)?;
            // `end`는 넘치지 않는 값이므로 남은 자리와 견준다 (큰 길이로 더하면 넘친다).
            if length < 16 || length > end - at {
                return Err(Errno::EINVAL);
            }
            let kind = (self.read_u32(at + 8)?, self.read_u32(at + 12)?);
            if kind == (SOL_SOCKET, SCM_CREDENTIALS) {
                if length != 28 {
                    return Err(Errno::EINVAL);
                }
                // `root`가 아니면 저 자신만 댈 수 있다.
                let own = self.credentials();
                for (index, part) in own.into_iter().enumerate() {
                    if self.user != ROOT && self.read_u32(at + 16 + index as u64 * 4)? != part {
                        return Err(Errno::EPERM);
                    }
                }
                signed = true;
            }
            if kind == (SOL_SOCKET, SCM_RIGHTS) {
                let count = (length - 16) / 4;
                if numbers.len() as u64 + count > RIGHTS_LIMIT as u64 {
                    return Err(Errno::EINVAL);
                }
                for index in 0..count {
                    let number = self.read_u32(at + 16 + index * 4)?;
                    numbers.push(u64::from(number));
                }
            }
            at += (length + 7) & !7;
        }
        Ok((numbers, signed))
    }

    /// 메시지에서 보낼 것과 받는 곳, 함께 보낼 파일 번호들을 꺼낸다.
    fn outgoing(&mut self, message: u64) -> Result<Outgoing, Errno> {
        let message = self.read_message(message)?;
        let (rights, signed) = self.rights_of(&message)?;
        let to = if message.name == 0 || message.name_room == 0 {
            None
        } else {
            Some(self.read_address(message.name, u64::from(message.name_room))?)
        };
        Ok((self.gather(&message.vectors)?, to, rights, signed))
    }

    pub(crate) fn send_message(&mut self, number: u64, message: u64, flags: u64) -> Outcome {
        let (socket, waits) = self.socket_of(number)?;
        let (bytes, to, rights, signed) = self.outgoing(message)?;
        if socket.signs() {
            socket.present(self.credentials(), None);
        }
        // 보낸 이는 파일처럼 딸려 간다. 상대가 Linux 프로그램이 아니면 적을 곳이 없다.
        if rights.is_empty()
            && (!signed || bytes.is_empty() || socket.signs() || !socket.is_bound_to_ours())
        {
            return self.transmit(socket, waits, bytes, to, flags);
        }
        // 파일을 딸려 보낸다: 넘길 꼴로 만들어 적어 두고, 그다음에 글을 보낸다. 받는 쪽이 그 자리의 글을
        // 받을 때 적어 둔 것을 보고 이 프로세스에서 파일을 가져간다.
        let mut files = Vec::new();
        for number in rights {
            match self.pass_file(number) {
                Ok(file) => files.push(file),
                Err(errno) => {
                    self.release_files(&files);
                    return Err(errno);
                }
            }
        }
        let letter = super::handover::encode_letter(self.id, &files);
        if let Err(errno) = socket.attach(&letter, bytes.len()) {
            self.release_files(&files);
            return Err(errno);
        }
        match socket.send(&bytes, to.as_ref()) {
            Ok(sent) => Ok(sent as u64),
            // 기다리는 소켓이 꽉 찼다: 적어 둔 것은 그대로 두고 기다려 보낸다.
            Err(Errno::EAGAIN) if waits && flags & DONT_WAIT == 0 => {
                let sent = self.transmit(Arc::clone(&socket), waits, bytes, to, flags);
                // 끝내 보내지 못했으면(신호에 끊김 등) 적어 둔 것을 거둔다: 다시 보낼 때 두 번 딸려 가지 않게.
                if sent.is_err() && socket.detach() {
                    self.release_files(&files);
                }
                sent
            }
            Err(errno) => {
                if socket.detach() {
                    self.release_files(&files);
                }
                if errno == Errno::EPIPE && flags & NO_SIGNAL == 0 {
                    return self.transmit(socket, waits, bytes, to, flags);
                }
                Err(errno)
            }
        }
    }

    /// 넘기려고 복제해 둔 것들을 닫는다 (넘기지 못했다).
    fn release_files(&mut self, files: &[super::handover::PassedFile]) {
        for file in files {
            self.host.release(&file.passed);
        }
    }

    /// 딸려 온 글에 적힌 파일들을 이 프로세스로 가져와 파일 번호를 준다. 가져오지 못한 것은 뺀다.
    fn take_rights(&mut self, letter: &[u8], close_on_exec: bool) -> Vec<u32> {
        let Some((sender, files)) = super::handover::decode_letter(letter) else {
            return Vec::new();
        };
        let mut numbers = Vec::new();
        for file in files.into_iter().take(RIGHTS_LIMIT) {
            let Ok(passed) = self.host.claim(sender, &file.passed) else {
                continue;
            };
            let file = super::handover::PassedFile { passed, ..file };
            let Some((opened, socket)) = self.reopen(&file) else {
                self.host.release(&file.passed);
                continue;
            };
            let descriptor = Descriptor {
                opened,
                close_on_exec,
                socket,
                poller: None,
            };
            if let Ok(number) = self.install(descriptor, 0) {
                numbers.push(number as u32);
            }
        }
        numbers
    }

    /// 보낸 이를 메시지의 딸린 자료 칸에 적는다 (`SO_PASSCRED`). 적은 길이와, 잘렸는가를 돌려준다. 보낸 이가 스스로 적어 보냈으면
    /// 그 프로세스이고, 아니면 이어진 상대다.
    fn write_sender(
        &mut self,
        socket: &dyn Socket,
        message: &Message,
        letter: Option<&[u8]>,
        known: Option<Credentials>,
    ) -> Result<(u64, bool), Errno> {
        /// 머리말 16바이트에 수 셋.
        const LENGTH: u64 = 28;
        if !socket
            .option(SOL_SOCKET, SO_PASSCRED)
            .is_ok_and(|on| on.first() == Some(&1))
        {
            return Ok((0, false));
        }
        let room = if message.control == 0 {
            0
        } else {
            message.control_length
        };
        if room < LENGTH {
            return Ok((0, true));
        }
        let sender = letter
            .and_then(super::handover::decode_letter)
            .and_then(|(sender, _)| self.courier.member(sender));
        let mut bytes = LENGTH.to_le_bytes().to_vec();
        bytes.extend(SOL_SOCKET.to_le_bytes());
        bytes.extend(SCM_CREDENTIALS.to_le_bytes());
        match (known, sender) {
            (Some(sender), _) => {
                bytes.extend(sender.iter().flat_map(|part| part.to_le_bytes()));
            }
            (None, Some(member)) => {
                let group = Identity::of(member.user).group;
                for part in [member.known_as, member.user, group] {
                    bytes.extend(part.to_le_bytes());
                }
            }
            (None, None) => bytes.extend(socket.option(SOL_SOCKET, SO_PEERCRED)?),
        }
        bytes.resize(32.min(room as usize), 0);
        self.write_bytes(message.control, &bytes)?;
        Ok((bytes.len() as u64, false))
    }

    /// 받은 파일 번호들을 메시지의 딸린 자료 칸에 적는다. 칸이 모자라면 들어가는 만큼만 적고 나머지는
    /// 닫는다. 적은 길이와, 잘렸는가를 돌려준다.
    fn write_rights(&mut self, message: &Message, numbers: &[u32]) -> Result<(u64, bool), Errno> {
        let room = if message.control == 0 {
            0
        } else {
            message.control_length.min(CONTROL_LIMIT)
        };
        let fits = (room.saturating_sub(16) / 4).min(numbers.len() as u64) as usize;
        for number in &numbers[fits..] {
            let _ = self.close(u64::from(*number));
        }
        if fits == 0 {
            return Ok((0, !numbers.is_empty()));
        }
        let length = 16 + 4 * fits as u64;
        let mut bytes = length.to_le_bytes().to_vec();
        bytes.extend(SOL_SOCKET.to_le_bytes());
        bytes.extend(SCM_RIGHTS.to_le_bytes());
        for number in &numbers[..fits] {
            bytes.extend(number.to_le_bytes());
        }
        // 다음 머리말이 올 자리까지(8바이트 맞춤) 0으로 채운다. 칸이 거기까지 안 되면 적은 데까지만.
        let padded = ((length + 7) & !7).min(room);
        bytes.resize(padded as usize, 0);
        if let Err(errno) = self.write_bytes(message.control, &bytes) {
            for number in &numbers[..fits] {
                let _ = self.close(u64::from(*number));
            }
            return Err(errno);
        }
        Ok((padded, fits < numbers.len()))
    }

    /// `sendmmsg`: 메시지 여럿. 기다리지 않고 보낼 수 있는 데까지 보내고, 하나도 못 보냈으면 첫 것을 기다려 보낸다.
    pub(crate) fn send_messages(
        &mut self,
        number: u64,
        messages: u64,
        count: u64,
        flags: u64,
    ) -> Outcome {
        let (socket, waits) = self.socket_of(number)?;
        let mut sent = 0;
        for index in 0..count.min(1024) {
            let at = messages + index * 64;
            let (bytes, to, rights, _) = self.outgoing(at)?;
            // 여러 메시지를 한꺼번에 보낼 때는 파일을 딸려 보내지 못한다.
            if !rights.is_empty() {
                return Err(Errno::EINVAL);
            }
            match socket.send(&bytes, to.as_ref()) {
                Ok(done) => {
                    self.write_bytes(at + 56, &(done as u32).to_le_bytes())?;
                    sent += 1;
                }
                Err(_) if sent > 0 => break,
                Err(Errno::EAGAIN) if waits && flags & DONT_WAIT == 0 => {
                    let done = self.transmit(Arc::clone(&socket), waits, bytes, to, flags)?;
                    if self.pending.is_some() {
                        // 기다리는 중이다. 끝나면 보낸 길이를 적고 하나를 보낸 것으로 답한다.
                        let wait = self.pending.take().ok_or(Errno::EIO)?;
                        return self.block(Box::new(move || {
                            let finish = wait();
                            Box::new(move |kernel: &mut Kernel| {
                                let done = finish(kernel)?;
                                kernel.write_bytes(at + 56, &(done as u32).to_le_bytes())?;
                                Ok(1)
                            })
                        }));
                    }
                    self.write_bytes(at + 56, &(done as u32).to_le_bytes())?;
                    sent += 1;
                }
                Err(Errno::EPIPE) => {
                    if flags & NO_SIGNAL == 0 {
                        self.broken_pipe();
                    }
                    return Err(Errno::EPIPE);
                }
                Err(errno) => return Err(errno),
            }
        }
        Ok(sent)
    }

    /// `writev`.
    pub(crate) fn send_vectors(&mut self, number: u64, address: u64, count: u64) -> Outcome {
        let (socket, waits) = self.socket_of(number)?;
        let bytes = self.gather(&self.vectors(address, count)?)?;
        self.transmit(socket, waits, bytes, None, 0)
    }

    // ---- 받기 ----

    /// [`Self::collect`]와 같되, 받은 것에 딸린 글(`SCM_RIGHTS`)도 함께 넘긴다.
    fn collect_with_letter(
        &mut self,
        socket: Arc<dyn Socket>,
        waits: bool,
        length: usize,
        flags: u64,
        finish: impl FnOnce(&mut Kernel, Vec<u8>, Received) -> Outcome + Send + 'static,
    ) -> Outcome {
        let waits = waits && flags & DONT_WAIT == 0;
        let peek = flags & PEEK != 0;
        let limit = socket.limit(false);
        let mut buffer = vec![0u8; length.min(CHUNK)];
        self.attempt(
            socket,
            READABLE,
            waits,
            limit,
            move |socket| {
                let received = socket.receive_with_letter(&mut buffer, peek)?;
                let mut bytes = std::mem::take(&mut buffer);
                bytes.truncate(received.count);
                Ok((bytes, received))
            },
            move |kernel, result| {
                let (bytes, received) = result?;
                finish(kernel, bytes, received)
            },
        )
    }

    /// 길어야 `length`바이트를 받아 `finish`에 넘긴다.
    fn collect(
        &mut self,
        socket: Arc<dyn Socket>,
        waits: bool,
        length: usize,
        flags: u64,
        finish: impl FnOnce(&mut Kernel, Vec<u8>, Address) -> Outcome + Send + 'static,
    ) -> Outcome {
        let waits = waits && flags & DONT_WAIT == 0;
        let peek = flags & PEEK != 0;
        let limit = socket.limit(false);
        let mut buffer = vec![0u8; length.min(CHUNK)];
        self.attempt(
            socket,
            READABLE,
            waits,
            limit,
            move |socket| {
                let (count, from) = socket.receive(&mut buffer, peek)?;
                let mut bytes = std::mem::take(&mut buffer);
                bytes.truncate(count);
                Ok((bytes, from))
            },
            move |kernel, result| {
                let (bytes, from) = result?;
                finish(kernel, bytes, from)
            },
        )
    }

    /// 잘리더라도 온전한 길이를 알려 달라고(`MSG_TRUNC`) 했을 때, 다음에 받을 덩어리의 길이.
    /// netlink에서만 그렇게 한다: 프로그램이 먼저 길이를 재고 그만한 버퍼로 다시 받는다.
    fn whole_length(socket: &dyn Socket, flags: u64) -> u64 {
        if flags & 0x20 != 0 && socket.shape().0 == 16 {
            socket.pending() as u64
        } else {
            0
        }
    }

    /// `recvfrom` (`read`도 이리로 온다).
    pub(crate) fn receive(
        &mut self,
        number: u64,
        buffer: u64,
        length: u64,
        flags: u64,
        address: u64,
        length_at: u64,
    ) -> Outcome {
        let (socket, waits) = self.socket_of(number)?;
        let domain = socket.shape().0;
        let whole = Self::whole_length(&*socket, flags);
        if domain == UNIX && socket.shape().1 != STREAM {
            return self.collect_with_letter(
                socket,
                waits,
                length as usize,
                flags,
                move |kernel, bytes, received| {
                    kernel.write_bytes(buffer, &bytes)?;
                    kernel.write_sender_address(address, length_at, &received.from, domain)?;
                    // 이렇게 받으면 딸려 온 파일은 버려진다.
                    if let Some(letter) = received.letter {
                        for number in kernel.take_rights(&letter, true) {
                            let _ = kernel.close(u64::from(number));
                        }
                    }
                    let whole = if flags & CUT != 0 { received.whole } else { 0 };
                    Ok(bytes.len().max(whole) as u64)
                },
            );
        }
        self.collect(
            socket,
            waits,
            length as usize,
            flags,
            move |kernel, bytes, from| {
                kernel.write_bytes(buffer, &bytes)?;
                kernel.write_sender_address(address, length_at, &from, domain)?;
                Ok((bytes.len() as u64).max(whole))
            },
        )
    }

    /// 받은 것을 메시지의 조각들에 담고, 보낸 쪽과 나머지 칸을 채운다.
    fn fill_message(
        &mut self,
        at: u64,
        message: &Message,
        bytes: &[u8],
        from: &Address,
        domain: u32,
    ) -> Result<(), Errno> {
        self.scatter(&message.vectors, bytes)?;
        if message.name != 0 {
            let name = Self::sender_bytes(from, domain);
            let count = name.len().min(message.name_room as usize);
            self.write_bytes(message.name, &name[..count])?;
            self.write_bytes(at + 8, &(name.len() as u32).to_le_bytes())?;
        }
        // 딸린 자료는 없다. 깃발도 없다.
        self.write_bytes(at + 40, &0u64.to_le_bytes())?;
        self.write_bytes(at + 48, &0u32.to_le_bytes())
    }

    pub(crate) fn receive_message(&mut self, number: u64, at: u64, flags: u64) -> Outcome {
        let (socket, waits) = self.socket_of(number)?;
        let mut message = self.read_message(at)?;
        let domain = socket.shape().0;
        let from_whom = (domain == UNIX).then(|| Arc::clone(&socket));
        let room: u64 = message.vectors.iter().map(|(_, length)| *length).sum();
        let whole = Self::whole_length(&*socket, flags);
        self.collect_with_letter(
            socket,
            waits,
            room.min(CHUNK as u64) as usize,
            flags,
            move |kernel, bytes, received| {
                let Received { from, letter, .. } = received;
                kernel.fill_message(at, &message, &bytes, &from, domain)?;
                let (mut before, mut marks) = (0, 0u32);
                if let Some(socket) = from_whom {
                    let cut;
                    (before, cut) = kernel.write_sender(
                        &*socket,
                        &message,
                        letter.as_deref(),
                        received.sender,
                    )?;
                    message.control += before;
                    message.control_length -= before;
                    kernel.write_bytes(at + 40, &before.to_le_bytes())?;
                    if cut {
                        marks |= CONTROL_CUT;
                    }
                }
                if let Some(letter) = letter {
                    let numbers = kernel.take_rights(&letter, flags & CMSG_CLOEXEC != 0);
                    let (length, cut) = kernel.write_rights(&message, &numbers)?;
                    kernel.write_bytes(at + 40, &(before + length).to_le_bytes())?;
                    if cut {
                        marks |= CONTROL_CUT;
                    }
                }
                if whole.max(received.whole as u64) > bytes.len() as u64 {
                    marks |= CUT as u32;
                }
                kernel.write_bytes(at + 48, &marks.to_le_bytes())?;
                let whole = if flags & CUT != 0 {
                    whole.max(received.whole as u64)
                } else {
                    0
                };
                Ok((bytes.len() as u64).max(whole))
            },
        )
    }

    /// `recvmmsg`: 첫 메시지는 기다려 받고, 나머지는 이미 와 있는 것만 받는다.
    pub(crate) fn receive_messages(
        &mut self,
        number: u64,
        messages: u64,
        count: u64,
        flags: u64,
    ) -> Outcome {
        if count == 0 {
            return Ok(0);
        }
        let (socket, waits) = self.socket_of(number)?;
        let first = self.read_message(messages)?;
        let domain = socket.shape().0;
        let room: u64 = first.vectors.iter().map(|(_, length)| *length).sum();
        let more = Arc::clone(&socket);
        self.collect(
            socket,
            waits,
            room.min(CHUNK as u64) as usize,
            flags,
            move |kernel, bytes, from| {
                kernel.fill_message(messages, &first, &bytes, &from, domain)?;
                kernel.write_bytes(messages + 56, &(bytes.len() as u32).to_le_bytes())?;
                let mut received = 1;
                while received < count.min(1024) {
                    let at = messages + received * 64;
                    let message = kernel.read_message(at)?;
                    let room: u64 = message.vectors.iter().map(|(_, length)| *length).sum();
                    let mut buffer = vec![0u8; room.min(CHUNK as u64) as usize];
                    let Ok((got, from)) = more.receive(&mut buffer, flags & PEEK != 0) else {
                        break;
                    };
                    kernel.fill_message(at, &message, &buffer[..got], &from, domain)?;
                    kernel.write_bytes(at + 56, &(got as u32).to_le_bytes())?;
                    received += 1;
                }
                Ok(received)
            },
        )
    }

    /// `readv`.
    pub(crate) fn receive_vectors(&mut self, number: u64, address: u64, count: u64) -> Outcome {
        let (socket, waits) = self.socket_of(number)?;
        let vectors = self.vectors(address, count)?;
        let room: u64 = vectors.iter().map(|(_, length)| *length).sum();
        self.collect(
            socket,
            waits,
            room.min(CHUNK as u64) as usize,
            0,
            move |kernel, bytes, _| {
                kernel.scatter(&vectors, &bytes)?;
                Ok(bytes.len() as u64)
            },
        )
    }
}
