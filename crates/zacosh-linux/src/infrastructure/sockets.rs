//! 소켓: Linux 프로그램의 요청을 WinSock으로 옮긴다.
//!
//! Windows의 소켓은 모두 기다리지 않는 상태로 둔다. 기다리는 일은 번역 계층이 맡는다(신호로 깨울 수 있게).

use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use zacosh_kernel::domain::vpath;
use zacosh_win32::queue::SharedQueue;
use zacosh_win32::socket as win;

use crate::domain::errno::Errno;
use crate::domain::port::{Address, FAILED, Passed, READABLE, Socket, WRITABLE, Waiter};

// Linux의 번호.
const UNIX: u32 = 1;
const INET: u32 = 2;
const INET6: u32 = 10;
const STREAM: u32 = 1;
const DATAGRAM: u32 = 2;
const SOL_SOCKET: u32 = 1;
const SOL_IP: u32 = 0;
const SOL_TCP: u32 = 6;
const SOL_IPV6: u32 = 41;

// Windows의 번호.
const WIN_INET6: u16 = 23;
const WIN_SOCKET: i32 = 0xFFFF;
const WIN_READ: i16 = 0x100;
const WIN_WRITE: i16 = 0x10;
const WIN_ERROR: i16 = 0x1;
const WIN_HANG_UP: i16 = 0x2;
/// `sockaddr_un`의 경로 칸 (끝의 0 포함).
const PATH_ROOM: usize = 108;

/// WinSock의 오류 번호를 Linux의 것으로 옮긴다.
fn code(error: i32) -> Errno {
    match error {
        10004 => Errno::EINTR,
        10009 => Errno::EBADF,
        10013 => Errno::EACCES,
        10014 => Errno::EFAULT,
        10022 => Errno::EINVAL,
        10024 => Errno::EMFILE,
        10035 => Errno::EAGAIN,
        10036 => Errno::EINPROGRESS,
        10037 => Errno::EALREADY,
        10038 => Errno::ENOTSOCK,
        10039 => Errno::EDESTADDRREQ,
        10040 => Errno::EMSGSIZE,
        10041 => Errno::EPROTOTYPE,
        10042 => Errno::ENOPROTOOPT,
        10043 => Errno::EPROTONOSUPPORT,
        10044 => Errno::ESOCKTNOSUPPORT,
        10045 => Errno::EOPNOTSUPP,
        10047 => Errno::EAFNOSUPPORT,
        10048 => Errno::EADDRINUSE,
        10049 => Errno::EADDRNOTAVAIL,
        10050 => Errno::ENETDOWN,
        10051 => Errno::ENETUNREACH,
        10052 | 10054 => Errno::ECONNRESET,
        10053 => Errno::ECONNABORTED,
        10055 => Errno::ENOBUFS,
        10056 => Errno::EISCONN,
        10057 => Errno::ENOTCONN,
        10058 => Errno::EPIPE,
        10060 => Errno::ETIMEDOUT,
        10061 => Errno::ECONNREFUSED,
        10064 | 10065 => Errno::EHOSTUNREACH,
        _ => Errno::EIO,
    }
}

fn errno(error: io::Error) -> Errno {
    error
        .raw_os_error()
        .map_or_else(|| Errno::from_io(&error), code)
}

#[derive(Default)]
struct State {
    /// 묶인 경로와 연결한 상대의 경로 (유닉스 소켓).
    name: Option<String>,
    peer: Option<String>,
    /// 기다리지 않는 연결을 시작해 두었다.
    connecting: bool,
    reuse: bool,
    receive_limit: Option<Duration>,
    send_limit: Option<Duration>,
}

pub(crate) struct WinSocket {
    socket: win::Socket,
    /// `fstat`이 답하는 번호. 자식에게 넘길 때 함께 준다.
    inode: u64,
    domain: u32,
    kind: u32,
    protocol: u32,
    /// `socketpair`로 만든 것: 안은 이 컴퓨터 안의 TCP/UDP 연결이고, 손님에게는 이름 없는 유닉스 소켓이다.
    paired: bool,
    state: Mutex<State>,
    /// 이 끝으로 보내고 받은 양 (`socketpair`로 만든 것만 센다): 흐름 소켓은 바이트, 데이터그램은 개수.
    sent: AtomicU64,
    received: AtomicU64,
    /// 쌍의 두 끝만 아는 난수. 대기열의 이름에 넣는다. 없으면 파일을 딸려 보내지 못한다.
    secret: String,
    rights: Mutex<Rights>,
}

/// 딸려 보내는 파일(`SCM_RIGHTS`)을 적는 대기열들. 보내는 방향마다 하나씩이고, 처음 쓸 때 만든다.
#[derive(Default)]
struct Rights {
    outbox: Option<SharedQueue>,
    inbox: Option<SharedQueue>,
    /// 마지막으로 적은 것의 표 ([`SharedQueue::withdraw`]).
    last: Option<u32>,
    /// 받는 방향 대기열의 이름. 한 번만 알아본다 (알 수 없으면 빈 글).
    inbox_name: Option<String>,
}

/// 닫힌 소켓이 남긴, 아직 받아 가지 않은 글이 든 대기열들. 받는 쪽은 이 프로세스에서 파일을 가져가야 하므로,
/// 프로세스가 끝나기 전에 [`linger`]가 잠깐 기다려 준다.
static LINGERING: Mutex<Vec<SharedQueue>> = Mutex::new(Vec::new());

impl Drop for WinSocket {
    fn drop(&mut self) {
        let outbox = self.rights().outbox.take();
        if let Some(outbox) = outbox
            && outbox.front().is_some()
            && let Ok(mut lingering) = LINGERING.lock()
        {
            lingering.push(outbox);
        }
    }
}

/// 딸려 보낸 파일을 받는 쪽이 가져갈 때까지 기다린다. 길어야 `limit`이다. 프로세스가 끝나기 직전에 부른다:
/// 파일을 보내자마자 끝나는 프로그램이 있다.
pub(crate) fn linger(limit: Duration) {
    let Ok(lingering) = LINGERING.lock() else {
        return;
    };
    let started = std::time::Instant::now();
    while lingering.iter().any(|outbox| outbox.front().is_some()) && started.elapsed() < limit {
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// 대기열의 열쇠: 위쪽은 글이 딸린 것이 시작하는 자리, 아래 16비트는 그것의 길이다 (다 찬 값은 "모른다").
const LENGTH_BITS: u32 = 16;
const LENGTH_MASK: u64 = (1 << LENGTH_BITS) - 1;

/// 대기열 하나의 크기. 글 하나는 파일마다 수십 바이트에 경로가 더해진다.
const RIGHTS_ROOM: usize = 64 << 10;

/// 새 소켓. 인자는 Linux의 번호다.
pub(crate) fn create(domain: u32, kind: u32, protocol: u32) -> Result<Arc<dyn Socket>, Errno> {
    if domain == super::netlink::DOMAIN {
        return Ok(Arc::new(super::netlink::Netlink::create(kind, protocol)?));
    }
    if domain == UNIX && kind == DATAGRAM && protocol == 0 {
        return Ok(Arc::new(super::netlink::Hollow::new()));
    }
    let family = match domain {
        UNIX => 1,
        INET => 2,
        INET6 => i32::from(WIN_INET6),
        _ => return Err(Errno::EAFNOSUPPORT),
    };
    match kind {
        STREAM | DATAGRAM => {}
        // 날것의 소켓은 Linux에서도 관리자만 만든다.
        3 => return Err(Errno::EPERM),
        _ => return Err(Errno::ESOCKTNOSUPPORT),
    }
    let protocol = match (domain, kind, protocol) {
        // Windows의 유닉스 소켓은 흐름 방식뿐이다.
        (UNIX, STREAM, 0 | 1) => 0,
        (UNIX, _, _) => return Err(Errno::EPROTONOSUPPORT),
        (_, STREAM, 0 | 6) => 6,
        (_, DATAGRAM, 0 | 17) => 17,
        // ping 소켓. Linux에서도 보통은 막혀 있다.
        (_, DATAGRAM, 1 | 58) => return Err(Errno::EACCES),
        _ => return Err(Errno::EPROTONOSUPPORT),
    };
    let socket = win::Socket::new(family, kind as i32, protocol as i32).map_err(errno)?;
    if kind == DATAGRAM {
        socket.ignore_unreachable();
    }
    if domain == INET6 {
        // Linux의 기본값: IPv4도 함께 받는다 (IPV6_V6ONLY 끔).
        let _ = socket.set_option(41, 27, &0u32.to_le_bytes());
    }
    Ok(Arc::new(WinSocket::new(
        socket, domain, kind, protocol, false,
    )))
}

/// 서로 이어진 한 쌍. 손님에게는 이름 없는 유닉스 소켓으로 보인다.
pub(crate) fn pair(kind: u32) -> Result<crate::domain::port::SocketPair, Errno> {
    let (first, second) = match kind {
        STREAM => {
            let (first, second) = win::pair().map_err(errno)?;
            // 유닉스 소켓처럼 모아 보내지 않는다 (TCP_NODELAY).
            for socket in [&first, &second] {
                let _ = socket.set_option(6, 1, &1u32.to_le_bytes());
            }
            (first, second)
        }
        DATAGRAM => {
            let loopback = windows(&Address::V4 {
                ip: [127, 0, 0, 1],
                port: 0,
            })?;
            let make = || -> io::Result<win::Socket> {
                let socket = win::Socket::new(2, 2, 17)?;
                socket.bind(&loopback)?;
                socket.ignore_unreachable();
                Ok(socket)
            };
            let (first, second) = (make().map_err(errno)?, make().map_err(errno)?);
            first
                .connect(&second.local_address().map_err(errno)?)
                .map_err(errno)?;
            second
                .connect(&first.local_address().map_err(errno)?)
                .map_err(errno)?;
            (first, second)
        }
        _ => return Err(Errno::ESOCKTNOSUPPORT),
    };
    let mut random = [0u8; 16];
    let secret = if zacosh_win32::random::fill(&mut random) {
        random.iter().map(|byte| format!("{byte:02x}")).collect()
    } else {
        String::new()
    };
    let wrap = |socket| -> Arc<dyn Socket> {
        let mut socket = WinSocket::new(socket, UNIX, kind, 0, true);
        socket.secret = secret.clone();
        Arc::new(socket)
    };
    Ok((wrap(first), wrap(second)))
}

/// 부모가 넘겨준 소켓을 되살린다.
pub(crate) fn adopt(passed: &Passed) -> Result<Arc<dyn Socket>, Errno> {
    let Passed::Socket {
        handle,
        domain,
        kind,
        protocol,
        paired,
        name,
        inode,
        sent,
        received,
        secret,
    } = passed
    else {
        return Err(Errno::EBADF);
    };
    let socket = win::Socket::inherited(*handle).ok_or(Errno::EBADF)?;
    let mut adopted = WinSocket::new(socket, *domain, *kind, *protocol, *paired);
    // 넘겨받은 값은 이름에 들어간다: 우리가 만든 꼴(16진수)일 때만 쓴다.
    if secret.len() == 32 && secret.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        adopted.secret = secret.clone();
    }
    adopted.inode = *inode;
    adopted.sent.store(*sent, Ordering::SeqCst);
    adopted.received.store(*received, Ordering::SeqCst);
    adopted.state().name = (!name.is_empty()).then(|| name.clone());
    Ok(Arc::new(adopted))
}

/// 넘기려고 만들어 둔 사본을 닫는다.
pub(crate) fn release(handle: u64) {
    win::close_raw(handle);
}

/// 주소를 Windows의 `sockaddr`로 적는다.
fn windows(address: &Address) -> Result<Vec<u8>, Errno> {
    Ok(match address {
        Address::Netlink { .. } => return Err(Errno::EAFNOSUPPORT),
        Address::None => vec![0; 16],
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
            bytes[0..2].copy_from_slice(&WIN_INET6.to_le_bytes());
            bytes[2..4].copy_from_slice(&port.to_be_bytes());
            bytes[4..8].copy_from_slice(&flow.to_be_bytes());
            bytes[8..24].copy_from_slice(ip);
            bytes[24..28].copy_from_slice(&scope.to_le_bytes());
            bytes
        }
        Address::Path(path) => {
            let native = vpath::mounts().to_windows(path).replace('/', "\\");
            if native.len() >= PATH_ROOM {
                return Err(Errno::ENAMETOOLONG);
            }
            let mut bytes = vec![0; 2 + PATH_ROOM];
            bytes[0] = 1;
            bytes[2..2 + native.len()].copy_from_slice(native.as_bytes());
            bytes
        }
    })
}

/// Windows의 `sockaddr`를 읽는다. 유닉스 소켓의 경로는 따로 적어 둔 것을 쓰므로 여기서는 없는 것으로 친다.
fn linux(bytes: &[u8]) -> Address {
    let family = bytes
        .get(..2)
        .map_or(0, |family| u16::from_le_bytes([family[0], family[1]]));
    match family {
        2 if bytes.len() >= 8 => Address::V4 {
            ip: [bytes[4], bytes[5], bytes[6], bytes[7]],
            port: u16::from_be_bytes([bytes[2], bytes[3]]),
        },
        WIN_INET6 if bytes.len() >= 28 => {
            let mut ip = [0; 16];
            ip.copy_from_slice(&bytes[8..24]);
            Address::V6 {
                ip,
                port: u16::from_be_bytes([bytes[2], bytes[3]]),
                flow: u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
                scope: u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]),
            }
        }
        _ => Address::None,
    }
}

fn number(value: &[u8]) -> u32 {
    let mut bytes = [0; 4];
    let count = value.len().min(4);
    bytes[..count].copy_from_slice(&value[..count]);
    u32::from_le_bytes(bytes)
}

/// 선택 사항을 어떻게 다룰까.
enum Choice {
    /// Windows의 (단계, 번호)로 그대로 넘긴다.
    Pass(i32, i32),
    /// Windows에는 없지만 없어도 되는 것: 받아 주고 아무것도 하지 않는다.
    Ignore,
    Unknown,
}

fn choice(level: u32, name: u32) -> Choice {
    use Choice::{Ignore, Pass, Unknown};
    match (level, name) {
        (SOL_SOCKET, 1) => Pass(WIN_SOCKET, 0x1),
        (SOL_SOCKET, 5) => Pass(WIN_SOCKET, 0x10),
        (SOL_SOCKET, 6) => Pass(WIN_SOCKET, 0x20),
        (SOL_SOCKET, 7) => Pass(WIN_SOCKET, 0x1001),
        (SOL_SOCKET, 8) => Pass(WIN_SOCKET, 0x1002),
        (SOL_SOCKET, 9) => Pass(WIN_SOCKET, 0x8),
        (SOL_SOCKET, 10) => Pass(WIN_SOCKET, 0x100),
        (SOL_SOCKET, 30) => Pass(WIN_SOCKET, 0x2),
        (SOL_SOCKET, 12 | 16 | 18 | 29 | 34) => Ignore,
        (SOL_IP, 1) => Pass(0, 3),
        (SOL_IP, 2) => Pass(0, 4),
        (SOL_IP, 8) => Pass(0, 19),
        (SOL_IP, 32) => Pass(0, 9),
        (SOL_IP, 33) => Pass(0, 10),
        (SOL_IP, 34) => Pass(0, 11),
        (SOL_IP, 35) => Pass(0, 12),
        (SOL_IP, 36) => Pass(0, 13),
        (SOL_IP, 10..=13 | 15) => Ignore,
        (SOL_TCP, 1) => Pass(6, 1),
        (SOL_TCP, 4) => Pass(6, 3),
        (SOL_TCP, 5) => Pass(6, 17),
        (SOL_TCP, 6) => Pass(6, 16),
        (SOL_TCP, 2 | 3 | 7..=10 | 12 | 13 | 18 | 23 | 30) => Ignore,
        (SOL_IPV6, 26) => Pass(41, 27),
        (SOL_IPV6, 16) => Pass(41, 4),
        (SOL_IPV6, 17) => Pass(41, 9),
        (SOL_IPV6, 18) => Pass(41, 10),
        (SOL_IPV6, 19) => Pass(41, 11),
        (SOL_IPV6, 20) => Pass(41, 12),
        (SOL_IPV6, 21) => Pass(41, 13),
        (SOL_IPV6, 49) => Pass(41, 19),
        (SOL_IPV6, 23 | 25 | 51 | 66 | 67) => Ignore,
        _ => Unknown,
    }
}

/// 새 소켓에 붙일 번호. 다른 프로세스의 소켓과도 겹치지 않게 난수로 한다. Linux처럼 32비트 안에 둔다.
pub(super) fn fresh_inode() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(1);
    let mut random = [0u8; 4];
    if zacosh_win32::random::fill(&mut random) {
        u64::from(u32::from_le_bytes(random)) | 1 << 16
    } else {
        u64::from(std::process::id()) << 16 | LAST.fetch_add(1, Ordering::Relaxed) & 0xffff
    }
}

impl WinSocket {
    fn new(socket: win::Socket, domain: u32, kind: u32, protocol: u32, paired: bool) -> Self {
        Self {
            socket,
            inode: fresh_inode(),
            domain,
            kind,
            protocol,
            paired,
            state: Mutex::new(State::default()),
            sent: AtomicU64::new(0),
            received: AtomicU64::new(0),
            secret: String::new(),
            rights: Mutex::new(Rights::default()),
        }
    }

    fn rights(&self) -> MutexGuard<'_, Rights> {
        self.rights
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 한쪽 방향의 대기열 이름. 쌍의 두 끝은 이 컴퓨터 안의 포트 둘로 이어져 있어서, 살아 있는 동안
    /// 그 두 번호가 그 쌍을 가리킨다. `outgoing`이면 이 끝에서 저 끝으로 가는 방향이다.
    fn rights_name(&self, outgoing: bool) -> Option<String> {
        if self.secret.is_empty() {
            return None;
        }
        let port = |address: io::Result<Vec<u8>>| {
            let address = address.ok()?;
            let port = u16::from_be_bytes([*address.get(2)?, *address.get(3)?]);
            (port != 0).then_some(port)
        };
        let (own, other) = (
            port(self.socket.local_address())?,
            port(self.socket.peer_address())?,
        );
        let (from, to) = if outgoing { (own, other) } else { (other, own) };
        Some(format!(
            "Local\\zacosh-rights-{}-{}-{from}-{to}",
            self.secret, self.kind
        ))
    }

    /// 받은 것에 딸린 글을 꺼낸다: 맨 앞의 것이 `before`보다 앞자리의 것이면.
    fn letter_before(inbox: &SharedQueue, before: u64) -> Option<Vec<u8>> {
        (inbox.front()? >> LENGTH_BITS < before)
            .then(|| inbox.pop())
            .flatten()
            .map(|(_, letter)| letter)
    }

    /// 보내거나 받은 양을 적는다.
    fn count(&self, counter: &AtomicU64, bytes: usize) {
        if self.paired {
            let amount = if self.kind == STREAM { bytes as u64 } else { 1 };
            counter.fetch_add(amount, Ordering::SeqCst);
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 주소가 이 소켓의 도메인에 맞는가.
    fn fits(&self, address: &Address) -> bool {
        matches!(
            (self.domain, address),
            (INET, Address::V4 { .. }) | (INET6, Address::V6 { .. }) | (UNIX, Address::Path(_))
        )
    }

    /// 미뤄 둔 오류(`SO_ERROR`)를 꺼낸다.
    fn take_error(&self) -> Option<Errno> {
        let value = self.socket.option(WIN_SOCKET, 0x1007, 4).ok()?;
        match number(&value) {
            0 => None,
            error => Some(code(error as i32)),
        }
    }

    /// 아무 주소도 없는 이 도메인의 주소.
    fn anywhere(&self) -> Address {
        match self.domain {
            INET => Address::V4 {
                ip: [0; 4],
                port: 0,
            },
            INET6 => Address::V6 {
                ip: [0; 16],
                port: 0,
                flow: 0,
                scope: 0,
            },
            _ => Address::None,
        }
    }

    fn events(&self) -> i16 {
        self.socket.poll(WIN_READ | WIN_WRITE, 0)
    }
}

impl Socket for WinSocket {
    fn bind(&self, address: &Address) -> Result<(), Errno> {
        if self.paired {
            return Err(Errno::EINVAL);
        }
        if !self.fits(address) {
            return Err(Errno::EAFNOSUPPORT);
        }
        self.socket.bind(&windows(address)?).map_err(errno)?;
        if let Address::Path(path) = address {
            self.state().name = Some(path.clone());
        }
        Ok(())
    }

    fn connect(&self, address: &Address) -> Result<(), Errno> {
        if self.paired {
            return Err(Errno::EISCONN);
        }
        // 데이터그램 소켓은 주소 없이 불러 맺은 것을 푼다.
        let dissolve = self.kind == DATAGRAM && *address == Address::None;
        if !dissolve && !self.fits(address) {
            return Err(Errno::EAFNOSUPPORT);
        }
        let mut state = self.state();
        if state.connecting {
            // 앞서 시작한 연결의 결과를 묻는 것이다. 실패했는데 다시 부르면 Windows는 새로 연결을 시작하므로
            // 먼저 살핀다.
            let found = self.events();
            if found & (WIN_ERROR | WIN_HANG_UP) != 0 {
                state.connecting = false;
                return Err(self.take_error().unwrap_or(Errno::ECONNREFUSED));
            }
            if found & WIN_WRITE == 0 {
                return Err(Errno::EALREADY);
            }
            state.connecting = false;
            return Ok(());
        }
        if let Address::Path(path) = address
            && std::fs::symlink_metadata(vpath::mounts().to_windows(path)).is_err()
        {
            return Err(Errno::ENOENT);
        }
        if let Address::Path(path) = address {
            state.peer = Some(path.clone());
        }
        match self.socket.connect(&windows(address)?) {
            Ok(()) => Ok(()),
            Err(error) if error.raw_os_error() == Some(10035) => {
                state.connecting = true;
                Err(Errno::EINPROGRESS)
            }
            Err(error) => Err(errno(error)),
        }
    }

    fn listen(&self, backlog: i32) -> Result<(), Errno> {
        self.socket.listen(backlog.max(1)).map_err(errno)
    }

    fn accept(&self) -> Result<(Arc<dyn Socket>, Address), Errno> {
        let (socket, address) = self.socket.accept().map_err(errno)?;
        let accepted = Self::new(socket, self.domain, self.kind, self.protocol, false);
        accepted.state().name = self.state().name.clone();
        Ok((Arc::new(accepted), linux(&address)))
    }

    fn send(&self, bytes: &[u8], to: Option<&Address>) -> Result<usize, Errno> {
        // 이어진 소켓은 받는 곳을 따로 받지 않는다.
        let to = match to {
            Some(address) if self.kind == DATAGRAM && !self.paired => {
                if !self.fits(address) {
                    return Err(Errno::EAFNOSUPPORT);
                }
                Some(windows(address)?)
            }
            _ => None,
        };
        self.socket
            .send(bytes, 0, to.as_deref())
            .inspect(|sent| self.count(&self.sent, *sent))
            .map_err(|error| match error.raw_os_error() {
                // 끊긴 연결에 쓰는 것은 Linux에서는 `EPIPE`다.
                Some(10053 | 10058) if self.kind == STREAM => Errno::EPIPE,
                _ => errno(error),
            })
    }

    fn attach(&self, letter: &[u8], length: usize) -> Result<(), Errno> {
        if !self.paired {
            return Err(Errno::EINVAL);
        }
        let mut rights = self.rights();
        if rights.outbox.is_none() {
            let name = self.rights_name(true).ok_or(Errno::ENOTCONN)?;
            rights.outbox = Some(SharedQueue::create(&name, RIGHTS_ROOM).map_err(errno)?);
        }
        let token = rights
            .outbox
            .as_ref()
            .and_then(|outbox| {
                let length = (length as u64).min(LENGTH_MASK);
                outbox.push(
                    self.sent.load(Ordering::SeqCst) << LENGTH_BITS | length,
                    letter,
                )
            })
            .ok_or(Errno::ENOBUFS)?;
        rights.last = Some(token);
        Ok(())
    }

    fn detach(&self) -> bool {
        let mut rights = self.rights();
        match (rights.last.take(), &rights.outbox) {
            (Some(token), Some(outbox)) => outbox.withdraw(token),
            _ => false,
        }
    }

    fn receive_with_letter(
        &self,
        buffer: &mut [u8],
        peek: bool,
    ) -> Result<(usize, Address, Option<Vec<u8>>), Errno> {
        if !self.paired || peek {
            return self
                .receive(buffer, peek)
                .map(|(count, from)| (count, from, None));
        }
        let mut rights = self.rights();
        let start = self.received.load(Ordering::SeqCst);
        if rights.inbox_name.is_none() {
            rights.inbox_name = Some(self.rights_name(false).unwrap_or_default());
        }
        // 보내는 쪽이 처음으로 파일을 딸려 보낼 때 대기열이 생긴다. 생겼는지 받을 때마다 알아본다.
        let find = |rights: &mut Rights| {
            if rights.inbox.is_none()
                && let Some(name) = rights.inbox_name.as_deref().filter(|name| !name.is_empty())
            {
                rights.inbox = SharedQueue::open(name, RIGHTS_ROOM);
            }
        };
        // 흐름 소켓은 먼저 들여다보기만 한다: 파일이 딸린 것은 앞뒤의 다른 것과 섞어 받지 않아야 한다.
        // 보내는 쪽은 글을 적은 다음에 보내므로, 들여다본 것에 딸린 글은 이미 적혀 있다.
        let mut limit = buffer.len();
        if self.kind == STREAM {
            let (seen, _) = self.receive(buffer, true)?;
            find(&mut rights);
            let seen = seen.max(1).min(buffer.len());
            let boundary = rights
                .inbox
                .as_ref()
                .and_then(SharedQueue::front)
                .map(|key| (key >> LENGTH_BITS, key & LENGTH_MASK));
            limit = match boundary {
                // 파일이 딸린 것이 뒤에 있다: 그 앞까지만 받는다.
                Some((at, _)) if at > start => seen.min((at - start).min(1 << 30) as usize),
                // 지금 받을 것에 파일이 딸려 있다: 그것까지만 받는다 (아주 긴 것은 길이를 적지 않는다).
                Some((at, length)) if length != LENGTH_MASK => {
                    seen.min(length.saturating_sub(start - at).max(1) as usize)
                }
                _ => seen,
            };
        }
        let (count, from) = self.receive(&mut buffer[..limit], false)?;
        if self.kind != STREAM {
            find(&mut rights);
        }
        let end = self.received.load(Ordering::SeqCst).max(start + 1);
        // 끝(0바이트)에는 딸린 것이 없다.
        let letter = if self.kind != STREAM || count > 0 {
            rights
                .inbox
                .as_ref()
                .and_then(|inbox| Self::letter_before(inbox, end))
        } else {
            None
        };
        Ok((count, from, letter))
    }

    fn receive(&self, buffer: &mut [u8], peek: bool) -> Result<(usize, Address), Errno> {
        let flags = if peek { 2 } else { 0 };
        let with_address = self.kind == DATAGRAM && !self.paired;
        match self.socket.receive(buffer, flags, with_address) {
            Ok((count, address)) => {
                if !peek && (count > 0 || self.kind != STREAM) {
                    self.count(&self.received, count);
                }
                Ok((count, linux(&address)))
            }
            Err(error) => Err(match error.raw_os_error() {
                // 받는 쪽을 닫아 둔 소켓: 끝을 읽은 것이다.
                Some(10058) => return Ok((0, Address::None)),
                // 묶지 않은 데이터그램 소켓에서 받기: Linux는 아무 포트에나 묶고 기다린다.
                Some(10022) if self.kind == DATAGRAM => {
                    let _ = self.socket.bind(&windows(&self.anywhere())?);
                    Errno::EAGAIN
                }
                Some(10053) => Errno::ECONNRESET,
                Some(10054) if self.kind == DATAGRAM => Errno::ECONNREFUSED,
                _ => errno(error),
            }),
        }
    }

    fn shutdown(&self, how: u32) -> Result<(), Errno> {
        if how > 2 {
            return Err(Errno::EINVAL);
        }
        self.socket.shutdown(how as i32).map_err(errno)
    }

    fn local(&self) -> Result<Address, Errno> {
        if self.domain == UNIX {
            return Ok(self
                .state()
                .name
                .clone()
                .map_or(Address::None, Address::Path));
        }
        match self.socket.local_address() {
            Ok(address) => Ok(linux(&address)),
            // 아직 묶지 않았다.
            Err(error) if error.raw_os_error() == Some(10022) => Ok(self.anywhere()),
            Err(error) => Err(errno(error)),
        }
    }

    fn peer(&self) -> Result<Address, Errno> {
        if self.paired {
            return Ok(Address::None);
        }
        let address = self.socket.peer_address().map_err(errno)?;
        if self.domain == UNIX {
            return Ok(self
                .state()
                .peer
                .clone()
                .map_or(Address::None, Address::Path));
        }
        Ok(linux(&address))
    }

    fn option(&self, level: u32, name: u32) -> Result<Vec<u8>, Errno> {
        let whole = |value: u32| Ok(value.to_le_bytes().to_vec());
        let time = |limit: Option<Duration>| {
            let limit = limit.unwrap_or_default();
            let mut bytes = (limit.as_secs() as i64).to_le_bytes().to_vec();
            bytes.extend(i64::from(limit.subsec_micros()).to_le_bytes());
            Ok(bytes)
        };
        match (level, name) {
            (SOL_SOCKET, 3) => return whole(self.kind),
            (SOL_SOCKET, 38) => return whole(self.protocol),
            (SOL_SOCKET, 39) => return whole(self.domain),
            (SOL_SOCKET, 4) => return whole(self.take_error().map_or(0, |errno| errno.0 as u32)),
            (SOL_SOCKET, 2 | 15) => return whole(u32::from(self.state().reuse)),
            (SOL_SOCKET, 20 | 66) => return time(self.state().receive_limit),
            (SOL_SOCKET, 21 | 67) => return time(self.state().send_limit),
            (SOL_SOCKET, 13) => {
                let value = self.socket.option(WIN_SOCKET, 0x80, 4).map_err(errno)?;
                let part = |at: usize| {
                    u32::from(u16::from_le_bytes([
                        value.get(at).copied().unwrap_or(0),
                        value.get(at + 1).copied().unwrap_or(0),
                    ]))
                };
                let mut bytes = part(0).to_le_bytes().to_vec();
                bytes.extend(part(2).to_le_bytes());
                return Ok(bytes);
            }
            _ => {}
        }
        if level != SOL_SOCKET && self.domain == UNIX {
            return Err(Errno::EOPNOTSUPP);
        }
        match choice(level, name) {
            Choice::Pass(level, name) => {
                // Windows는 참·거짓을 한 바이트로 줄 때가 있다. 언제나 네 바이트로 맞춘다.
                let value = self.socket.option(level, name, 4).map_err(errno)?;
                whole(number(&value))
            }
            Choice::Ignore => whole(0),
            Choice::Unknown => Err(Errno::ENOPROTOOPT),
        }
    }

    fn set_option(&self, level: u32, name: u32, value: &[u8]) -> Result<(), Errno> {
        let time = |value: &[u8]| -> Result<Option<Duration>, Errno> {
            if value.len() < 16 {
                return Err(Errno::EINVAL);
            }
            let part = |at: usize| {
                let mut bytes = [0; 8];
                bytes.copy_from_slice(&value[at..at + 8]);
                i64::from_le_bytes(bytes)
            };
            let (seconds, micros) = (part(0), part(8));
            if seconds < 0 || !(0..1_000_000).contains(&micros) {
                return Err(Errno::EINVAL);
            }
            let limit = Duration::new(seconds as u64, micros as u32 * 1000);
            Ok((!limit.is_zero()).then_some(limit))
        };
        match (level, name) {
            // 주소 다시 쓰기. Windows에서 이것을 켜면 남이 쓰는 포트도 가로챌 수 있고, 켜지 않아도 방금 닫힌
            // 포트에는 묶을 수 있다. 그래서 흐름 소켓에는 켜지 않고, 여럿이 함께 받는 데이터그램 소켓에만 켠다.
            (SOL_SOCKET, 2 | 15) => {
                self.state().reuse = number(value) != 0;
                if self.kind == DATAGRAM && !self.paired {
                    let _ = self.socket.set_option(WIN_SOCKET, 0x4, value);
                }
                return Ok(());
            }
            (SOL_SOCKET, 20 | 66) => {
                self.state().receive_limit = time(value)?;
                return Ok(());
            }
            (SOL_SOCKET, 21 | 67) => {
                self.state().send_limit = time(value)?;
                return Ok(());
            }
            (SOL_SOCKET, 13) => {
                if value.len() < 8 {
                    return Err(Errno::EINVAL);
                }
                let mut bytes = (number(&value[..4]).min(1) as u16).to_le_bytes().to_vec();
                bytes.extend((number(&value[4..8]).min(0xFFFF) as u16).to_le_bytes());
                return self
                    .socket
                    .set_option(WIN_SOCKET, 0x80, &bytes)
                    .map_err(errno);
            }
            (SOL_SOCKET, 32 | 33) => return Err(Errno::EPERM),
            _ => {}
        }
        if level != SOL_SOCKET && self.domain == UNIX {
            return Err(Errno::EOPNOTSUPP);
        }
        match choice(level, name) {
            Choice::Pass(level, name) => self.socket.set_option(level, name, value).map_err(errno),
            Choice::Ignore => Ok(()),
            Choice::Unknown => Err(Errno::ENOPROTOOPT),
        }
    }

    fn poll(&self) -> u16 {
        let found = self.events();
        let mut events = 0;
        if found & WIN_READ != 0 {
            events |= READABLE;
        }
        if found & WIN_WRITE != 0 {
            events |= WRITABLE;
        }
        // 상대가 닫았다: 읽으면 끝(0바이트)이 나온다.
        if found & WIN_HANG_UP != 0 {
            events |= READABLE;
        }
        if found & WIN_ERROR != 0 {
            events |= FAILED | READABLE | WRITABLE;
        }
        events
    }

    fn pending(&self) -> usize {
        self.socket.available().unwrap_or(0)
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
        (self.domain, self.kind, self.protocol)
    }

    fn token(&self) -> u64 {
        self.socket.token()
    }

    fn inode(&self) -> u64 {
        self.inode
    }

    fn pass(&self) -> Result<Passed, Errno> {
        Ok(Passed::Socket {
            handle: self.socket.inheritable().map_err(errno)?,
            domain: self.domain,
            kind: self.kind,
            protocol: self.protocol,
            paired: self.paired,
            name: self.state().name.clone().unwrap_or_default(),
            inode: self.inode,
            sent: self.sent.load(Ordering::SeqCst),
            received: self.received.load(Ordering::SeqCst),
            secret: self.secret.clone(),
        })
    }
}

pub(crate) struct WinWaiter;

impl Waiter for WinWaiter {
    fn wait(&self, sockets: &[(u64, u16)], limit: Duration) {
        let mut entries: Vec<(u64, i16, i16)> = sockets
            .iter()
            .filter_map(|(token, events)| {
                let mut wanted = 0;
                if events & READABLE != 0 {
                    wanted |= WIN_READ;
                }
                if events & WRITABLE != 0 {
                    wanted |= WIN_WRITE;
                }
                (wanted != 0).then_some((*token, wanted, 0))
            })
            .collect();
        if entries.is_empty() {
            std::thread::sleep(limit);
        } else {
            win::wait(&mut entries, limit.as_millis().clamp(1, 60_000) as u32);
        }
    }
}

/// 이름 풀이 설정 (`/etc/resolv.conf`의 내용). 이 컴퓨터가 쓰는 서버들을 적는다.
pub(crate) fn resolver() -> String {
    let (servers, domain) = win::name_servers();
    let mut text = String::from("# zacosh가 Windows의 설정에서 만든 것\n");
    if !domain.is_empty() {
        text.push_str(&format!("search {domain}\n"));
    }
    for server in servers.iter().take(3) {
        text.push_str(&format!("nameserver {server}\n"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_survive_the_trip_to_windows() {
        let four = Address::V4 {
            ip: [10, 1, 2, 3],
            port: 8080,
        };
        let bytes = windows(&four).unwrap();
        assert_eq!(&bytes[..8], &[2, 0, 0x1F, 0x90, 10, 1, 2, 3]);
        assert_eq!(linux(&bytes), four);
        let six = Address::V6 {
            ip: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1],
            port: 53,
            flow: 7,
            scope: 3,
        };
        let bytes = windows(&six).unwrap();
        assert_eq!((bytes.len(), bytes[0]), (28, 23));
        assert_eq!(linux(&bytes), six);
        assert_eq!(linux(&[1, 0, b'x']), Address::None);
    }

    #[test]
    fn a_stream_connects_and_reports_like_linux() {
        let listener = create(INET, STREAM, 0).unwrap();
        let loopback = Address::V4 {
            ip: [127, 0, 0, 1],
            port: 0,
        };
        // 묶기 전의 이름은 "아무 데나"다.
        assert_eq!(
            listener.local().unwrap(),
            Address::V4 {
                ip: [0; 4],
                port: 0
            }
        );
        listener
            .set_option(SOL_SOCKET, 2, &1u32.to_le_bytes())
            .unwrap();
        assert_eq!(listener.option(SOL_SOCKET, 2).unwrap(), [1, 0, 0, 0]);
        listener.bind(&loopback).unwrap();
        listener.listen(4).unwrap();
        assert_eq!(listener.accept().err(), Some(Errno::EAGAIN));
        let at = listener.local().unwrap();

        let client = create(INET, STREAM, 0).unwrap();
        assert_eq!(client.connect(&at), Err(Errno::EINPROGRESS));
        WinWaiter.wait(&[(client.token(), WRITABLE)], Duration::from_secs(2));
        assert_eq!(client.connect(&at), Ok(()));
        assert_eq!(client.connect(&at), Err(Errno::EISCONN));
        WinWaiter.wait(&[(listener.token(), READABLE)], Duration::from_secs(2));
        let (server, from) = listener.accept().unwrap();
        assert_eq!(from, client.local().unwrap());
        assert_eq!(server.peer().unwrap(), from);
        assert_eq!(server.shape(), (INET, STREAM, 6));

        assert_eq!(
            server.receive(&mut [0; 8], false).err(),
            Some(Errno::EAGAIN)
        );
        assert_eq!(client.send(b"hello", None), Ok(5));
        WinWaiter.wait(&[(server.token(), READABLE)], Duration::from_secs(2));
        assert_eq!(server.pending(), 5);
        let mut buffer = [0; 8];
        // 보기만 하면 남아 있다.
        assert_eq!(server.receive(&mut buffer, true).unwrap().0, 5);
        assert_eq!(server.receive(&mut buffer, false).unwrap().0, 5);
        assert_eq!(&buffer[..5], b"hello");
        assert_eq!(server.option(SOL_SOCKET, 4).unwrap(), [0; 4]);
        assert_eq!(server.option(SOL_TCP, 1).unwrap(), [0; 4]);
        server.set_option(SOL_TCP, 1, &1u32.to_le_bytes()).unwrap();
        assert_eq!(server.option(SOL_TCP, 1).unwrap(), [1, 0, 0, 0]);
        assert_eq!(server.option(SOL_TCP, 11).err(), Some(Errno::ENOPROTOOPT));

        // 상대가 닫으면 읽을 수 있게 되고, 읽으면 끝이 나온다.
        drop(client);
        WinWaiter.wait(&[(server.token(), READABLE)], Duration::from_secs(2));
        assert_ne!(server.poll() & READABLE, 0);
        assert_eq!(server.receive(&mut buffer, false).unwrap().0, 0);
    }

    #[test]
    fn a_refused_connection_reports_its_error() {
        // 묶기만 하고 듣지 않는 포트.
        let closed = create(INET, STREAM, 0).unwrap();
        closed
            .bind(&Address::V4 {
                ip: [127, 0, 0, 1],
                port: 0,
            })
            .unwrap();
        let at = closed.local().unwrap();
        let client = create(INET, STREAM, 0).unwrap();
        assert_eq!(client.connect(&at), Err(Errno::EINPROGRESS));
        let mut result = Err(Errno::EALREADY);
        for _ in 0..100 {
            WinWaiter.wait(&[(client.token(), WRITABLE)], Duration::from_millis(100));
            result = client.connect(&at);
            if result != Err(Errno::EALREADY) {
                break;
            }
        }
        assert_eq!(result, Err(Errno::ECONNREFUSED));
    }

    #[test]
    fn pairs_look_like_unnamed_unix_sockets() {
        for kind in [STREAM, DATAGRAM] {
            let (first, second) = pair(kind).unwrap();
            assert_eq!(first.shape(), (UNIX, kind, 0));
            assert_eq!(first.local().unwrap(), Address::None);
            assert_eq!(second.peer().unwrap(), Address::None);
            assert_eq!(first.send(b"abc", None), Ok(3));
            WinWaiter.wait(&[(second.token(), READABLE)], Duration::from_secs(2));
            let mut buffer = [0; 8];
            assert_eq!(
                second.receive(&mut buffer, false).unwrap(),
                (3, Address::None)
            );
        }
    }

    #[test]
    fn datagrams_receive_without_binding_first() {
        let socket = create(INET, DATAGRAM, 0).unwrap();
        assert_eq!(
            socket.receive(&mut [0; 8], false).err(),
            Some(Errno::EAGAIN)
        );
        assert_eq!(
            socket.receive(&mut [0; 8], false).err(),
            Some(Errno::EAGAIN)
        );
        // 받기 한계 시간은 번역 계층이 지킨다.
        let mut limit = 2i64.to_le_bytes().to_vec();
        limit.extend(500_000i64.to_le_bytes());
        socket.set_option(SOL_SOCKET, 20, &limit).unwrap();
        assert_eq!(socket.limit(false), Some(Duration::from_millis(2500)));
        assert_eq!(socket.option(SOL_SOCKET, 20).unwrap(), limit);
        assert_eq!(create(17, 3, 0).err(), Some(Errno::EAFNOSUPPORT));
        // netlink로는 길(`NETLINK_ROUTE`)만 묻는다.
        assert!(create(16, 3, 0).is_ok());
        assert_eq!(create(16, 3, 9).err(), Some(Errno::EPROTONOSUPPORT));
    }
}
