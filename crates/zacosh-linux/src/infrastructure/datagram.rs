//! 이름을 붙일 수 있는 유닉스 데이터그램 소켓 (`/dev/log`, `sd_notify`). Windows의 유닉스 소켓은 흐름 방식뿐이라, 이 컴퓨터
//! 안의 UDP로 흉내 낸다.
//!
//! 묶은 소켓은 문 앞([`super::sockets::gate_name`])에 제 포트와 난수를 적어 둔다. 문 앞은 같은 사용자만 볼 수 있고, 난수를 대지
//! 못한 것은 버리므로 다른 사용자의 프로그램이 그 포트로 보낸 것은 받지 않는다. 덩어리마다 보낸 이와 그 이름, 딸려 보내는
//! 파일의 목록이 앞에 붙는다.

use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use zacosh_win32::queue::SharedQueue;
use zacosh_win32::socket as win;

use super::sockets::{self, GATE_ROOM};
use crate::domain::errno::Errno;
use crate::domain::port::{
    Address, Birth, Credentials, Passed, READABLE, Received, Socket, WRITABLE,
};

const UNIX: u32 = 1;
const DATAGRAM: u32 = 2;
/// UDP 한 덩어리에 실을 수 있는 가장 큰 크기.
const MOST: usize = 65_507;
/// 받는 쪽에 쌓아 둘 수 있는 양. UDP는 넘친 것을 버리므로 넉넉히 둔다.
const QUEUE: u32 = 8 << 20;
/// 앞에 붙는 것의 고정된 부분: 난수, 보낸 이, 이름의 길이, 목록의 길이.
const HEAD: usize = SECRET + 12 + 4 + 4;
const SECRET: usize = 32;

/// 받는 소켓.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    /// 문 앞의 이름. 보낼 때마다 살아 있는지 본다.
    gate: String,
    port: u16,
    secret: String,
    name: String,
}

#[derive(Default)]
struct State {
    name: Option<String>,
    /// `connect`로 정해 둔 받는 곳.
    link: Option<Target>,
    own: Option<Credentials>,
    /// 다음에 보낼 것에 딸려 보낼 글.
    letter: Option<Vec<u8>>,
    credentials: bool,
    receive_limit: Option<Duration>,
    send_limit: Option<Duration>,
    /// 받기와 보내기를 닫았는가.
    closed: [bool; 2],
}

pub(super) struct Datagram {
    socket: win::Socket,
    port: u16,
    inode: u64,
    secret: String,
    gate: OnceLock<(String, SharedQueue)>,
    state: Mutex<State>,
}

/// 덩어리 하나.
struct Packet<'a> {
    sender: Credentials,
    name: String,
    letter: &'a [u8],
    bytes: &'a [u8],
}

fn wrap(secret: &str, sender: Credentials, name: &str, letter: &[u8], bytes: &[u8]) -> Vec<u8> {
    let mut packet = secret.as_bytes().to_vec();
    packet.extend(sender.iter().flat_map(|part| part.to_le_bytes()));
    packet.extend((name.len() as u32).to_le_bytes());
    packet.extend((letter.len() as u32).to_le_bytes());
    packet.extend(name.as_bytes());
    packet.extend(letter);
    packet.extend(bytes);
    packet
}

/// 덩어리를 읽는다. 난수가 틀리거나 꼴이 아니면 `None`이다.
fn unwrap<'a>(secret: &str, packet: &'a [u8]) -> Option<Packet<'a>> {
    let rest = packet.strip_prefix(secret.as_bytes())?;
    let (head, rest) = rest.split_at_checked(HEAD - SECRET)?;
    let word = |at: usize| Some(u32::from_le_bytes(head.get(at..at + 4)?.try_into().ok()?));
    let (name, rest) = rest.split_at_checked(word(12)? as usize)?;
    let (letter, bytes) = rest.split_at_checked(word(16)? as usize)?;
    Some(Packet {
        sender: [word(0)?, word(4)?, word(8)?],
        name: String::from_utf8(name.to_vec()).ok()?,
        letter,
        bytes,
    })
}

fn loopback(port: u16) -> Result<Vec<u8>, Errno> {
    sockets::windows(&Address::V4 {
        ip: [127, 0, 0, 1],
        port,
    })
}

impl Datagram {
    pub(super) fn create() -> Result<Self, Errno> {
        let socket = win::Socket::new(2, 2, 17).map_err(sockets::errno)?;
        socket.bind(&loopback(0)?).map_err(sockets::errno)?;
        socket.ignore_unreachable();
        let _ = socket.set_option(0xFFFF, 0x1002, &QUEUE.to_le_bytes());
        let secret = sockets::fresh_secret().ok_or(Errno::EIO)?;
        Self::with(socket, secret, sockets::fresh_inode())
    }

    fn with(socket: win::Socket, secret: String, inode: u64) -> Result<Self, Errno> {
        let address = socket.local_address().map_err(sockets::errno)?;
        let Address::V4 { port, .. } = sockets::linux(&address) else {
            return Err(Errno::EIO);
        };
        Ok(Self {
            socket,
            port,
            inode,
            secret,
            gate: OnceLock::new(),
            state: Mutex::default(),
        })
    }

    /// 부모가 넘겨준 것을 되살린다.
    pub(super) fn adopt(passed: &Passed) -> Result<Self, Errno> {
        let Passed::Socket {
            handle,
            name,
            inode,
            secret,
            gate,
            credentials,
            link,
            ..
        } = passed
        else {
            return Err(Errno::EBADF);
        };
        let socket = win::Socket::inherited(*handle).ok_or(Errno::EBADF)?;
        if !sockets::is_secret(secret) {
            return Err(Errno::EBADF);
        }
        let adopted = Self::with(socket, secret.clone(), *inode)?;
        if !gate.is_empty()
            && let Some(queue) = SharedQueue::open(gate, GATE_ROOM)
        {
            let _ = adopted.gate.set((gate.clone(), queue));
        }
        {
            let mut state = adopted.state();
            state.name = (!name.is_empty()).then(|| name.clone());
            state.credentials = *credentials;
            state.link = (!link.is_empty())
                .then(|| Self::find(link))
                .and_then(Result::ok);
        }
        Ok(adopted)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 문 앞 `gate`를 쥔 소켓. 아무도 없으면 `ECONNREFUSED`, 다른 종류의 소켓이면 `EPROTOTYPE`이다.
    fn find(gate: &str) -> Result<Target, Errno> {
        let queue = SharedQueue::open(gate, GATE_ROOM).ok_or(Errno::ECONNREFUSED)?;
        let Some(card) = queue.look(u64::from(DATAGRAM)) else {
            return Err(sockets::other_kind(&queue, DATAGRAM));
        };
        let ([port, ..], text) = sockets::introduced(&card).ok_or(Errno::ECONNREFUSED)?;
        let (secret, name) = text.split_at_checked(SECRET).ok_or(Errno::ECONNREFUSED)?;
        Ok(Target {
            gate: gate.to_string(),
            port: port as u16,
            secret: secret.to_string(),
            name: name.to_string(),
        })
    }

    fn target(address: &Address) -> Result<Target, Errno> {
        if !matches!(address, Address::Path(_) | Address::Abstract(_)) {
            return Err(Errno::EINVAL);
        }
        Self::find(&sockets::gate_name(address).ok_or(Errno::ECONNREFUSED)?)
    }

    /// 덩어리 하나를 받는다. 난수가 틀린 것은 버린다.
    fn take(&self, buffer: &mut [u8], peek: bool) -> Result<Received, Errno> {
        if self.state().closed[0] {
            return Ok(Received::default());
        }
        let mut packet = vec![0; 1 << 16];
        loop {
            let (count, _) = self
                .socket
                .receive(&mut packet, if peek { 2 } else { 0 }, true)
                .map_err(sockets::errno)?;
            let Some(found) = unwrap(&self.secret, &packet[..count]) else {
                if peek {
                    let _ = self.socket.receive(&mut packet, 0, true);
                }
                continue;
            };
            let count = found.bytes.len().min(buffer.len());
            buffer[..count].copy_from_slice(&found.bytes[..count]);
            return Ok(Received {
                count,
                from: sockets::named(&found.name),
                letter: (!peek && !found.letter.is_empty()).then(|| found.letter.to_vec()),
                sender: Some(found.sender),
                whole: found.bytes.len(),
            });
        }
    }
}

impl Socket for Datagram {
    fn present(&self, me: Credentials, name: Option<&str>) {
        let mut state = self.state();
        state.own = Some(me);
        if let Some(name) = name {
            state.name = Some(name.to_string());
        }
        drop(state);
        // 묶었으면 문 앞에 이름을 적는다.
        if let (Some(name), Some((_, gate))) = (name, self.gate.get()) {
            let key = u64::from(DATAGRAM);
            gate.take(|other| other == key);
            gate.push(
                key,
                &sockets::introduce(
                    [u32::from(self.port), 0, 0],
                    &format!("{}{name}", self.secret),
                ),
            );
        }
    }

    fn sign(&self, me: Credentials) {
        self.state().own = Some(me);
    }

    fn signs(&self) -> bool {
        true
    }

    fn bind(&self, address: &Address, birth: Option<Birth>) -> Result<(), Errno> {
        if self.gate.get().is_some() {
            return Err(Errno::EINVAL);
        }
        match address {
            Address::Path(path) => {
                sockets::make_file(path, birth.ok_or(Errno::EINVAL)?)?;
                let name = sockets::gate_name(address).ok_or(Errno::EIO)?;
                let queue = SharedQueue::create(&name, GATE_ROOM).map_err(sockets::errno)?;
                let _ = self.gate.set((name, queue));
            }
            Address::Abstract(_) => {
                let _ = self.gate.set(sockets::claim(address)?);
            }
            _ => return Err(Errno::EINVAL),
        }
        Ok(())
    }

    fn connect(&self, address: &Address) -> Result<(), Errno> {
        let link = match address {
            Address::None => None,
            address => Some(Self::target(address)?),
        };
        self.state().link = link;
        Ok(())
    }

    fn listen(&self, _backlog: i32) -> Result<(), Errno> {
        Err(Errno::EOPNOTSUPP)
    }

    fn accept(&self) -> Result<(Arc<dyn Socket>, Address), Errno> {
        Err(Errno::EOPNOTSUPP)
    }

    fn send(&self, bytes: &[u8], to: Option<&Address>) -> Result<usize, Errno> {
        let mut state = self.state();
        let letter = state.letter.take().unwrap_or_default();
        if state.closed[1] {
            return Err(Errno::EPIPE);
        }
        let target = match (to, &state.link) {
            (Some(address), _) => Self::target(address)?,
            (None, Some(link)) => {
                // 받는 쪽이 그사이 끝났을 수 있다. 그 자리에 다른 소켓이 생겼어도 이어진 것은 아니다.
                Self::find(&link.gate)
                    .ok()
                    .filter(|found| found == link)
                    .ok_or(Errno::ECONNREFUSED)?
            }
            (None, None) => return Err(Errno::ENOTCONN),
        };
        let name = state.name.clone().unwrap_or_default();
        let packet = wrap(
            &target.secret,
            state.own.unwrap_or(sockets::NOBODY),
            &name,
            &letter,
            bytes,
        );
        drop(state);
        if packet.len() > MOST {
            return Err(Errno::EMSGSIZE);
        }
        self.socket
            .send(&packet, 0, Some(&loopback(target.port)?))
            .map_err(sockets::errno)?;
        Ok(bytes.len())
    }

    fn attach(&self, letter: &[u8]) -> Result<(), Errno> {
        self.state().letter = Some(letter.to_vec());
        Ok(())
    }

    fn is_bound_to_ours(&self) -> bool {
        true
    }

    fn detach(&self) -> bool {
        // 보내지 못했으면 아무도 가져가지 않는다.
        self.state().letter = None;
        true
    }

    fn receive_with_letter(&self, buffer: &mut [u8], peek: bool) -> Result<Received, Errno> {
        self.take(buffer, peek)
    }

    fn receive(&self, buffer: &mut [u8], peek: bool) -> Result<(usize, Address), Errno> {
        self.take(buffer, peek)
            .map(|received| (received.count, received.from))
    }

    fn shutdown(&self, how: u32) -> Result<(), Errno> {
        if how > 2 {
            return Err(Errno::EINVAL);
        }
        let mut state = self.state();
        if state.link.is_none() {
            return Err(Errno::ENOTCONN);
        }
        state.closed[0] |= how != 1;
        state.closed[1] |= how != 0;
        Ok(())
    }

    fn local(&self) -> Result<Address, Errno> {
        Ok(sockets::named(self.state().name.as_deref().unwrap_or("")))
    }

    fn peer(&self) -> Result<Address, Errno> {
        let state = self.state();
        let link = state.link.as_ref().ok_or(Errno::ENOTCONN)?;
        Ok(sockets::named(&link.name))
    }

    fn option(&self, level: u32, name: u32) -> Result<Vec<u8>, Errno> {
        let whole = |value: u32| Ok(value.to_le_bytes().to_vec());
        if level != 1 {
            return Err(Errno::EOPNOTSUPP);
        }
        let state = self.state();
        match name {
            1 | 4 | 5 | 6 | 9 | 30 | 38 => whole(0),
            3 => whole(DATAGRAM),
            39 => whole(UNIX),
            7 | 8 => whole(212_992),
            16 => whole(u32::from(state.credentials)),
            17 => Ok(sockets::introduce([0, u32::MAX, u32::MAX], "")),
            20 | 66 => Ok(sockets::time_bytes(state.receive_limit)),
            21 | 67 => Ok(sockets::time_bytes(state.send_limit)),
            _ => Err(Errno::ENOPROTOOPT),
        }
    }

    fn set_option(&self, level: u32, name: u32, value: &[u8]) -> Result<(), Errno> {
        if level != 1 {
            return Err(Errno::EOPNOTSUPP);
        }
        match name {
            16 => self.state().credentials = value.iter().any(|byte| *byte != 0),
            20 | 66 => self.state().receive_limit = sockets::time_of(value)?,
            21 | 67 => self.state().send_limit = sockets::time_of(value)?,
            _ => {}
        }
        Ok(())
    }

    fn poll(&self) -> u16 {
        let readable = self.state().closed[0] || self.socket.poll(0x100, 0) & 0x100 != 0;
        WRITABLE | if readable { READABLE } else { 0 }
    }

    fn pending(&self) -> usize {
        self.take(&mut [], true)
            .map_or(0, |received| received.whole)
    }

    fn limit(&self, sending: bool) -> Option<Duration> {
        let state = self.state();
        if sending {
            state.send_limit
        } else {
            state.receive_limit
        }
    }

    fn shape(&self) -> (u32, u32, u32) {
        (UNIX, DATAGRAM, 0)
    }

    fn token(&self) -> u64 {
        self.socket.token()
    }

    fn inode(&self) -> u64 {
        self.inode
    }

    fn pass(&self) -> Result<Passed, Errno> {
        let handle = self.socket.inheritable().map_err(sockets::errno)?;
        let state = self.state();
        Ok(Passed::Socket {
            handle,
            domain: UNIX,
            kind: DATAGRAM,
            protocol: 0,
            paired: false,
            name: state.name.clone().unwrap_or_default(),
            inode: self.inode,
            sent: 0,
            received: 0,
            secret: self.secret.clone(),
            end: 0,
            gate: self
                .gate
                .get()
                .map(|(name, _)| name.clone())
                .unwrap_or_default(),
            other: [0; 3],
            credentials: state.credentials,
            link: state
                .link
                .as_ref()
                .map(|link| link.gate.clone())
                .unwrap_or_default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packet_reads_back_only_with_its_secret() {
        let secret = "0f".repeat(16);
        let packet = wrap(&secret, [7, 1000, 1000], "/run/a", b"files", b"text");
        let found = unwrap(&secret, &packet).expect("it reads back");
        assert_eq!(found.sender, [7, 1000, 1000]);
        assert_eq!(
            (found.name.as_str(), found.letter),
            ("/run/a", &b"files"[..])
        );
        assert_eq!(found.bytes, b"text");
        assert!(unwrap(&"0e".repeat(16), &packet).is_none());
        // 잘린 것, 길이를 부풀린 것.
        assert!(unwrap(&secret, &packet[..HEAD + 3]).is_none());
        let mut long = packet;
        long[SECRET + 12..SECRET + 16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(unwrap(&secret, &long).is_none());
    }

    #[test]
    fn a_datagram_finds_an_abstract_name() {
        let name = format!("zacosh-test-{}", std::process::id()).into_bytes();
        let address = Address::Abstract(name);
        let (server, client) = (Datagram::create().unwrap(), Datagram::create().unwrap());
        assert_eq!(client.connect(&address), Err(Errno::ECONNREFUSED));
        server.bind(&address, None).unwrap();
        server.present([1, 2, 3], Some(&sockets::text_of(&address)));
        assert_eq!(
            Datagram::create().unwrap().bind(&address, None),
            Err(Errno::EADDRINUSE)
        );
        client.present([4, 5, 6], None);
        client.connect(&address).unwrap();
        assert_eq!(client.peer(), Ok(address));
        assert_eq!(client.send(b"hello", None), Ok(5));
        let mut buffer = [0; 3];
        for _ in 0..200 {
            if server.poll() & READABLE != 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let got = server.receive_with_letter(&mut buffer, false).unwrap();
        assert_eq!((got.count, got.whole, &buffer), (3, 5, b"hel"));
        assert_eq!((got.sender, got.from), (Some([4, 5, 6]), Address::None));
        // 물려받은 소켓은 쓰는 이를 알리기 전에는 아무 권한도 없는 사용자의 것이고, 그 뒤에는 그 사람의 것이다.
        let adopted = Datagram::adopt(&client.pass().unwrap()).unwrap();
        for (me, expected) in [(None, sockets::NOBODY), (Some([7, 8, 9]), [7, 8, 9])] {
            if let Some(me) = me {
                adopted.sign(me);
            }
            assert_eq!(adopted.send(b"again", None), Ok(5));
            for _ in 0..200 {
                if server.poll() & READABLE != 0 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            let got = server.receive_with_letter(&mut buffer, false).unwrap();
            assert_eq!(got.sender, Some(expected));
        }
        drop(server);
        assert_eq!(client.send(b"x", None), Err(Errno::ECONNREFUSED));
    }
}
