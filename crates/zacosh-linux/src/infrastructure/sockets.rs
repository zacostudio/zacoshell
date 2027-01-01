//! 소켓: Linux 프로그램의 요청을 WinSock으로 옮긴다.
//!
//! Windows의 소켓은 모두 기다리지 않는 상태로 둔다. 기다리는 일은 번역 계층이 맡는다(신호로 깨울 수 있게).

use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use zacosh_kernel::domain::{account, permission, vpath};
use zacosh_win32::queue::SharedQueue;
use zacosh_win32::shared::Words;
use zacosh_win32::socket as win;

use crate::domain::errno::Errno;
use crate::domain::port::{
    Address, Birth, Credentials, FAILED, Passed, READABLE, Received, Socket, WRITABLE, Waiter,
};

// Linux의 번호.
const UNIX: u32 = 1;
const INET: u32 = 2;
const INET6: u32 = 10;
const STREAM: u32 = 1;
const DATAGRAM: u32 = 2;
const SEQUENCED: u32 = 5;
/// `SOCK_SEQPACKET`의 덩어리 하나의 가장 큰 크기 (Linux의 `SO_SNDBUF` 기본값에서 덤을 뺀 것).
const MOST_SEQUENCED: usize = 212_960;
const SOL_SOCKET: u32 = 1;
const SO_PASSCRED: u32 = 16;
const SO_PEERCRED: u32 = 17;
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

pub(super) fn errno(error: io::Error) -> Errno {
    error
        .raw_os_error()
        .map_or_else(|| Errno::from_io(&error), code)
}

#[derive(Default)]
struct State {
    /// 묶인 경로와 연결한 상대의 경로 (유닉스 소켓).
    name: Option<String>,
    peer: Option<String>,
    /// 묶인 자리 (`name`은 프로그램이 준 그대로다).
    place: Option<Address>,
    /// 기다리지 않는 연결을 시작해 두었다.
    connecting: bool,
    reuse: bool,
    receive_limit: Option<Duration>,
    send_limit: Option<Duration>,
    /// 이 소켓을 쓰는 프로세스와, 이어진 상대.
    own: Option<Credentials>,
    other: Option<Credentials>,
    /// 받을 때마다 보낸 이를 함께 알려 달라고 했다.
    credentials: bool,
    /// 아직 끝나지 않은 연결을 위해 문 앞에 적어 둔 것과 그 열쇠.
    knocked: Option<(SharedQueue, u64)>,
}

impl State {
    /// 잇지 못했다: 문 앞에 적어 둔 것을 거둔다.
    fn leave_the_gate(&mut self) {
        if let Some((gate, key)) = self.knocked.take() {
            gate.take(|other| other == key);
        }
    }
}

/// 이어진 두 끝이 저희끼리 아는 것. 있으면 파일을 딸려 보낼 수 있다.
struct Bond {
    /// 두 끝만 아는 난수. 대기열의 이름에 넣는다.
    secret: String,
    /// 이름으로 이은 것이면 이은 쪽([`CALLER`])인가 받은 쪽([`ANSWERER`])인가. 처음부터 한 쌍이면 0이다.
    end: u32,
}

const CALLER: u32 = 1;
const ANSWERER: u32 = 2;

/// 두 끝을 쥔 모든 프로세스가 함께 보는 수들. 한 끝을 여러 프로세스가 나누어 쥐고 저마다 보낼 수 있으므로, 글이 딸린 자리는 함께
/// 세어야 맞는다. 어느 끝의 것인지는 `side`(0이나 1)로 가린다.
///
/// 만드는 값이 싸지 않아서 쓸 일이 생길 때 만든다: 끝을 다른 프로세스에 넘기거나, 받는 쪽이 보낸 이를 물을 때다. 그 전에는 쥔
/// 프로세스가 하나뿐이므로 저 혼자 센다.
struct Tally {
    words: Words,
    side: usize,
}

impl Tally {
    /// 받을 때마다 보낸 이를 알려 달라고 했는가의 값들. 0이면 아니다.
    const YES: u64 = 2;
    /// 연결을 받기 시작한 소켓이 물었다. 연결은 아직 받지 않았다.
    const SOON: u64 = 1;

    /// 이 끝이 보낸 양: 흐름 소켓은 바이트, 덩어리로 보내는 것은 개수.
    fn sent(&self) -> &AtomicU64 {
        self.words.at(self.side)
    }

    /// 이 끝이 받은 양.
    fn received(&self) -> &AtomicU64 {
        self.words.at(2 + self.side)
    }

    /// 이 끝이 보낸 이를 묻는가.
    fn asks(&self) -> &AtomicU64 {
        self.words.at(4 + self.side)
    }

    /// 상대가 보낸 이를 묻는가.
    fn is_asked(&self) -> &AtomicU64 {
        self.words.at(5 - self.side)
    }
}

/// 누가 보낸 이를 묻기 시작할 때마다 오르는 수. 보내는 쪽은 이것이 달라졌을 때만 제 상대가 물었는지 알아본다.
fn asking() -> Option<&'static AtomicU64> {
    static COUNT: OnceLock<Option<Words>> = OnceLock::new();
    COUNT
        .get_or_init(|| Words::everywhere("asking", 1).ok())
        .as_ref()
        .map(|words| words.at(0))
}

/// 문 앞에 "보낸 이를 묻는다"고 적어 두는 열쇠. 아래쪽은 소켓의 종류다.
const ASKS: u64 = 1 << 8;

/// 보낸 이를 모를 때: 아무 권한도 없는 사용자.
pub(super) const NOBODY: Credentials = [0, 65534, 65534];

/// 대기열의 글 앞에 붙는, 보낸 이의 길이.
const SIGNATURE: usize = 12;

/// 연결을 받는 소켓의 문 앞: 잇는 쪽이 이으면서 저를 알리는 대기열. Windows의 유닉스 소켓은 상대의 프로세스 번호밖에 알려
/// 주지 않으므로, 받는 쪽은 그 번호로 여기에 적힌 것을 찾는다. 받는 쪽이 살아 있는 동안만 있다.
pub(super) const GATE_ROOM: usize = 64 << 10;

/// 유닉스 소켓의 문 앞의 이름. 파일이면 그것이 누구인지로 짓는다: 어느 이름으로 찾아와도 같다.
pub(super) fn gate_name(address: &Address) -> Option<String> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsHandle;
    /// `FILE_FLAG_OPEN_REPARSE_POINT`와 `FILE_FLAG_BACKUP_SEMANTICS`.
    const ITSELF: u32 = 0x0220_0000;
    let path = match address {
        Address::Path(path) => path,
        Address::Abstract(name) => return Some(format!("Local\\zacosh-gate-{}", spelled(name))),
        _ => return None,
    };
    let file = std::fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(ITSELF)
        .open(vpath::mounts().to_windows(path))
        .ok()?;
    let (volume, number) = zacosh_win32::io::file_identity(file.as_handle()).ok()?;
    Some(format!("Local\\zacosh-gate-{volume:x}-{number:x}"))
}

/// 파일이 아닌 이름을 이름으로 쓸 수 있는 글자로 적은 것. 길어야 107바이트이므로 겹치지 않게 그대로 적는다.
fn spelled(name: &[u8]) -> String {
    let digits: String = name.iter().map(|byte| format!("{byte:02x}")).collect();
    // 파일이 아닌 이름은 루트 폴더마다 따로다.
    format!("abstract-{:x}-{digits}", zacosh_win32::shared::scope())
}

/// 파일이 아닌 이름을 차지한다. 문 앞이 곧 이름의 임자이고, 쥔 프로세스가 모두 끝나면 저절로 없어진다.
pub(super) fn claim(address: &Address) -> Result<(String, SharedQueue), Errno> {
    let name = gate_name(address).ok_or(Errno::EINVAL)?;
    let queue = SharedQueue::create_new(&name, GATE_ROOM)
        .map_err(errno)?
        .ok_or(Errno::EADDRINUSE)?;
    Ok((name, queue))
}

/// 문 앞은 있는데 `kind`의 소켓이 아니다: 다른 종류이면 `EPROTOTYPE`, 받지 않는 것이면 `ECONNREFUSED`다. 받는 쪽은 제 종류를
/// 열쇠로 저를 적어 둔다.
pub(super) fn other_kind(gate: &SharedQueue, kind: u32) -> Errno {
    if [STREAM, DATAGRAM, SEQUENCED]
        .iter()
        .any(|other| *other != kind && gate.look(u64::from(*other)).is_some())
    {
        Errno::EPROTOTYPE
    } else {
        Errno::ECONNREFUSED
    }
}

/// 소켓 파일을 만든다.
pub(super) fn make_file(path: &str, birth: Birth) -> Result<(), Errno> {
    use crate::domain::port::Kind;
    super::fifo::make(path, Kind::Socket, birth).map_err(|errno| match errno {
        Errno::EEXIST => Errno::EADDRINUSE,
        errno => errno,
    })
}

/// 이름을 글로 적은 것. 파일이 아닌 이름은 0으로 시작하고 바이트마다 한 글자다.
pub(super) fn text_of(address: &Address) -> String {
    match address {
        Address::Path(path) => path.clone(),
        Address::Abstract(name) => std::iter::once('\0')
            .chain(name.iter().map(|byte| char::from(*byte)))
            .collect(),
        _ => String::new(),
    }
}

/// [`text_of`]로 적은 것을 읽는다.
pub(super) fn named(text: &str) -> Address {
    match text.strip_prefix('\0') {
        Some(name) => Address::Abstract(name.chars().map(|letter| letter as u8).collect()),
        None if text.is_empty() => Address::None,
        None => Address::Path(text.to_string()),
    }
}

/// 소켓의 파일 `native`를 가리키는, Windows의 `sockaddr_un`. 길이는 부른 쪽이 살폈다.
fn file_address(native: &str) -> Vec<u8> {
    let mut bytes = vec![0; 2 + PATH_ROOM];
    bytes[0] = 1;
    bytes[2..2 + native.len()].copy_from_slice(native.replace('/', "\\").as_bytes());
    bytes
}

/// 파일이 아닌 이름의 흐름 소켓을 Windows에서 묶을 파일. Windows의 유닉스 소켓에는 파일이 있어야 한다.
fn hidden_file(name: &[u8]) -> String {
    let folder = std::env::temp_dir().join("zacosh-abstract");
    let hash = zacosh_kernel::domain::links::hashed(&spelled(name));
    let _ = std::fs::create_dir_all(&folder);
    folder
        .join(format!("{hash:x}"))
        .to_string_lossy()
        .into_owned()
}

/// `struct timeval`. 한계가 없으면 0이다.
pub(super) fn time_bytes(limit: Option<Duration>) -> Vec<u8> {
    let limit = limit.unwrap_or_default();
    let mut bytes = (limit.as_secs() as i64).to_le_bytes().to_vec();
    bytes.extend(i64::from(limit.subsec_micros()).to_le_bytes());
    bytes
}

pub(super) fn time_of(value: &[u8]) -> Result<Option<Duration>, Errno> {
    let part = |at: usize| -> Option<i64> {
        Some(i64::from_le_bytes(value.get(at..at + 8)?.try_into().ok()?))
    };
    let (Some(seconds), Some(micros)) = (part(0), part(8)) else {
        return Err(Errno::EINVAL);
    };
    if seconds < 0 || !(0..1_000_000).contains(&micros) {
        return Err(Errno::EINVAL);
    }
    let limit = Duration::new(seconds as u64, micros as u32 * 1000);
    Ok((!limit.is_zero()).then_some(limit))
}

/// (프로세스, 뒤따르는 글)을 적은 것.
pub(super) fn introduce(who: Credentials, text: &str) -> Vec<u8> {
    let mut bytes: Vec<u8> = who.iter().flat_map(|part| part.to_le_bytes()).collect();
    bytes.extend(text.as_bytes());
    bytes
}

pub(super) fn introduced(bytes: &[u8]) -> Option<(Credentials, String)> {
    let part = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let who = [part(0)?, part(4)?, part(8)?];
    Some((who, String::from_utf8(bytes.get(12..)?.to_vec()).ok()?))
}

/// 저를 알리지 않은 상대. Linux 프로그램이면 명부에서 찾고, Windows 프로그램이면 그 프로세스의 주인을 본다.
fn stranger(process: u32) -> Credentials {
    if let Some(member) = super::roster::living(process) {
        let group = account::Identity::of(member.user).group;
        return [member.known_as, member.user, group];
    }
    let sid = zacosh_win32::privilege::process_user_sid(process);
    let user = if sid.is_some() && sid == zacosh_win32::privilege::user_sid() {
        account::USER
    } else {
        account::ROOT
    };
    [process, user, account::Identity::of(user).group]
}

/// 두 끝만 알 난수. 넘겨받은 것은 이름에 들어가므로 우리가 만든 꼴(16진수)일 때만 쓴다.
pub(super) fn fresh_secret() -> Option<String> {
    let mut random = [0u8; 16];
    zacosh_win32::random::fill(&mut random)
        .then(|| random.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub(super) fn is_secret(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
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
    /// 상대와 아는 사이인가. 상대가 Windows 프로그램이면 없고, 그러면 파일을 딸려 보내지 못한다.
    bond: OnceLock<Bond>,
    /// 이 끝으로 보내고 받은 양 (`bond`가 있는 것만 센다). `tally`가 생기면 거기에 이어서 센다.
    sent: AtomicU64,
    received: AtomicU64,
    tally: OnceLock<Tally>,
    /// 세는 곳을 옮기는 동안 세지 못하게 한다.
    counting: Mutex<()>,
    /// 상대가 묻는지 마지막으로 알아본 때의 [`asking`].
    seen: AtomicU64,
    /// 이 소켓으로 보내는 프로세스.
    signer: Mutex<Option<Credentials>>,
    /// 연결을 받는 소켓이면 그 문 앞.
    gate: OnceLock<(String, SharedQueue)>,
    rights: Mutex<Rights>,
}

/// 딸려 보내는 파일(`SCM_RIGHTS`)을 적는 대기열들. 보내는 방향마다 하나씩이고, 처음 쓸 때 만든다.
#[derive(Default)]
struct Rights {
    outbox: Option<SharedQueue>,
    inbox: Option<SharedQueue>,
    /// 다음에 보낼 것에 딸려 보낼 글.
    ready: Option<Vec<u8>>,
    /// 글을 꺼낸 덩어리가 끝나는 자리와 그것을 보낸 이. 나머지를 읽을 때 쓴다.
    rest: Option<(u64, Credentials)>,
    /// 받는 쪽이 가져갈 때까지 대기열이 남아 있어야 하는가.
    kept: bool,
    /// 받는 방향 대기열의 이름. 한 번만 알아본다 (알 수 없으면 빈 글).
    inbox_name: Option<String>,
}

/// 닫힌 소켓이 남긴, 아직 받아 가지 않은 글이 든 대기열들. 받는 쪽은 이 프로세스에서 파일을 가져가야 하므로,
/// 프로세스가 끝나기 전에 [`linger`]가 잠깐 기다려 준다.
static LINGERING: Mutex<Vec<SharedQueue>> = Mutex::new(Vec::new());

impl Drop for WinSocket {
    fn drop(&mut self) {
        let (outbox, kept) = {
            let mut rights = self.rights();
            (rights.outbox.take(), rights.kept)
        };
        if let Some(outbox) = outbox
            && kept
            && outbox.front().is_some()
            && let Ok(mut lingering) = LINGERING.lock()
        {
            lingering.push(outbox);
        }
        // 파일이 아닌 이름의 마지막 임자였으면 Windows에 만들어 둔 파일을 치운다.
        let place = self.state().place.take();
        if let (Some(Address::Abstract(name)), Some((gate, queue))) = (place, self.gate.take()) {
            drop(queue);
            if SharedQueue::open(&gate, GATE_ROOM).is_none() {
                let _ = std::fs::remove_file(hidden_file(&name));
            }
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
        return Ok(Arc::new(super::datagram::Datagram::create()?));
    }
    let family = match domain {
        UNIX => 1,
        INET => 2,
        INET6 => i32::from(WIN_INET6),
        _ => return Err(Errno::EAFNOSUPPORT),
    };
    match kind {
        STREAM | DATAGRAM => {}
        SEQUENCED if domain == UNIX => {}
        // 날것의 소켓은 Linux에서도 관리자만 만든다.
        3 => return Err(Errno::EPERM),
        _ => return Err(Errno::ESOCKTNOSUPPORT),
    }
    let protocol = match (domain, kind, protocol) {
        // Windows의 유닉스 소켓은 흐름 방식뿐이다. 차례를 지키는 덩어리는 그 위에 길이를 붙여 보낸다.
        (UNIX, STREAM | SEQUENCED, 0 | 1) => 0,
        (UNIX, _, _) => return Err(Errno::EPROTONOSUPPORT),
        (_, STREAM, 0 | 6) => 6,
        (_, DATAGRAM, 0 | 17) => 17,
        // ping 소켓. Linux에서도 보통은 막혀 있다.
        (_, DATAGRAM, 1 | 58) => return Err(Errno::EACCES),
        _ => return Err(Errno::EPROTONOSUPPORT),
    };
    let carried = if kind == SEQUENCED { STREAM } else { kind };
    let socket = win::Socket::new(family, carried as i32, protocol as i32).map_err(errno)?;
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
        STREAM | SEQUENCED => {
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
    let secret = fresh_secret();
    let wrap = |socket| -> Arc<dyn Socket> {
        let socket = WinSocket::new(socket, UNIX, kind, 0, true);
        if let Some(secret) = secret.clone() {
            socket.join(secret, 0);
        }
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
        end,
        gate,
        other,
        credentials,
        link: _,
    } = passed
    else {
        return Err(Errno::EBADF);
    };
    if (*domain, *kind, *paired) == (UNIX, DATAGRAM, false) {
        return Ok(Arc::new(super::datagram::Datagram::adopt(passed)?));
    }
    let socket = win::Socket::inherited(*handle).ok_or(Errno::EBADF)?;
    let mut adopted = WinSocket::new(socket, *domain, *kind, *protocol, *paired);
    if is_secret(secret) {
        adopted.sent.store(*sent, Ordering::SeqCst);
        adopted.received.store(*received, Ordering::SeqCst);
        adopted.join(secret.clone(), *end);
        adopted.share();
    }
    if !gate.is_empty()
        && let Some(queue) = SharedQueue::open(gate, GATE_ROOM)
    {
        let _ = adopted.gate.set((gate.clone(), queue));
        // 파일이 아닌 이름은 임자인 동안 기억한다.
        if let place @ Address::Abstract(_) = named(name) {
            adopted.state().place = Some(place);
        }
    }
    adopted.inode = *inode;
    {
        let mut state = adopted.state();
        state.name = (!name.is_empty()).then(|| name.clone());
        state.other = (other[0] != 0).then_some(*other);
        state.credentials = *credentials;
    }
    if *credentials {
        adopted.ask();
    }
    Ok(Arc::new(adopted))
}

/// 넘기려고 만들어 둔 사본을 닫는다.
pub(crate) fn release(handle: u64) {
    win::close_raw(handle);
}

/// 주소를 Windows의 `sockaddr`로 적는다.
pub(super) fn windows(address: &Address) -> Result<Vec<u8>, Errno> {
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
        Address::Path(_) | Address::Abstract(_) => {
            let native = match address {
                Address::Abstract(name) => hidden_file(name),
                address => vpath::mounts().to_windows(&text_of(address)),
            }
            .replace('/', "\\");
            if native.len() >= PATH_ROOM {
                return Err(Errno::ENAMETOOLONG);
            }
            file_address(&native)
        }
    })
}

/// Windows의 `sockaddr`를 읽는다. 유닉스 소켓의 경로는 따로 적어 둔 것을 쓰므로 여기서는 없는 것으로 친다.
pub(super) fn linux(bytes: &[u8]) -> Address {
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
        if kind == SEQUENCED {
            // 가장 큰 덩어리도 통째로 와 있을 수 있어야 한다: 다 올 때까지 꺼내지 않는다.
            for name in [0x1001, 0x1002] {
                let room = 4 * MOST_SEQUENCED as u32;
                let _ = socket.set_option(WIN_SOCKET, name, &room.to_le_bytes());
            }
        }
        Self {
            socket,
            inode: fresh_inode(),
            domain,
            kind,
            protocol,
            paired,
            state: Mutex::new(State::default()),
            bond: OnceLock::new(),
            sent: AtomicU64::new(0),
            received: AtomicU64::new(0),
            tally: OnceLock::new(),
            counting: Mutex::new(()),
            seen: AtomicU64::new(u64::MAX),
            signer: Mutex::new(None),
            gate: OnceLock::new(),
            rights: Mutex::new(Rights::default()),
        }
    }

    fn counting(&self) -> MutexGuard<'_, ()> {
        self.counting
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn rights(&self) -> MutexGuard<'_, Rights> {
        self.rights
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 상대와 아는 사이가 된다.
    fn join(&self, secret: String, end: u32) {
        // 상대가 묻기 전부터 쥐고 있어야 달라진 것을 안다.
        let _ = asking();
        let _ = self.bond.set(Bond { secret, end });
    }

    /// 함께 셀 것의 이름과 이 끝의 번호.
    fn tally_name(&self) -> Option<(String, usize)> {
        let Bond { secret, end } = self.bond.get()?;
        let side = match *end {
            CALLER => 0,
            ANSWERER => 1,
            _ => {
                let port = |address: io::Result<Vec<u8>>| {
                    let address = address.ok()?;
                    Some(u16::from_be_bytes([*address.get(2)?, *address.get(3)?]))
                };
                let own = port(self.socket.local_address());
                usize::from(own > port(self.socket.peer_address()))
            }
        };
        Some((format!("bond-{secret}"), side))
    }

    /// 이제부터 함께 센다. 여태 센 것을 옮겨 적는다.
    fn settle(&self, words: Words, side: usize) -> Option<&Tally> {
        // 그사이 다른 스레드가 저 혼자 세지 못하게 한다.
        let _counting = self.counting();
        self.tally.get_or_init(|| {
            let tally = Tally { words, side };
            for (shared, own) in [
                (tally.sent(), &self.sent),
                (tally.received(), &self.received),
            ] {
                shared.fetch_max(own.load(Ordering::SeqCst), Ordering::SeqCst);
            }
            tally
        });
        self.tally.get()
    }

    /// 함께 셀 것을 만들거나 연다.
    fn share(&self) -> Option<&Tally> {
        if let Some(tally) = self.tally.get() {
            return Some(tally);
        }
        let (name, side) = self.tally_name()?;
        self.settle(Words::everywhere(&name, 6).ok()?, side)
    }

    /// 함께 셀 것이 있으면 그것. 상대가 그사이 물었으면 이때 안다.
    fn shared(&self) -> Option<&Tally> {
        if let Some(tally) = self.tally.get() {
            return Some(tally);
        }
        let now = asking()?.load(Ordering::SeqCst);
        if self.seen.swap(now, Ordering::SeqCst) == now {
            return None;
        }
        let (name, side) = self.tally_name()?;
        self.settle(Words::existing(&name, 6)?, side)
    }

    /// 보내거나 받은 양을 적는다: 흐름 소켓은 바이트, 덩어리로 보내는 것은 개수.
    fn count(&self, bytes: usize, sending: bool) {
        if self.bond.get().is_none() {
            return;
        }
        let amount = if self.kind == STREAM { bytes as u64 } else { 1 };
        let _counting = self.counting();
        let counter = match (self.tally.get(), sending) {
            (Some(tally), true) => tally.sent(),
            (Some(tally), false) => tally.received(),
            (None, true) => &self.sent,
            (None, false) => &self.received,
        };
        counter.fetch_add(amount, Ordering::SeqCst);
    }

    /// 여태 보내고 받은 양.
    fn totals(&self) -> [u64; 2] {
        let counters = match self.tally.get() {
            Some(tally) => [tally.sent(), tally.received()],
            None => [&self.sent, &self.received],
        };
        counters.map(|counter| counter.load(Ordering::SeqCst))
    }

    /// 받을 때마다 보낸 이를 알려 달라고 했는지를 상대에게 알린다. 물으면 보내는 쪽이 먼저 끝나도 적은 것이 남도록 대기열을
    /// 쥐어 둔다.
    fn ask(&self) {
        let asks = self.state().credentials;
        if let Some((_, gate)) = self.gate.get() {
            self.ask_at(gate, asks);
        }
        if !asks {
            if let Some(tally) = self.shared() {
                tally.asks().store(0, Ordering::SeqCst);
            }
            return;
        }
        let (Some(tally), Some(name)) = (self.share(), self.rights_name(false)) else {
            return;
        };
        let mut rights = self.rights();
        if rights.inbox.is_none() {
            rights.inbox = SharedQueue::create(&name, RIGHTS_ROOM).ok();
        }
        drop(rights);
        if tally.asks().swap(Tally::YES, Ordering::SeqCst) != Tally::YES
            && let Some(count) = asking()
        {
            count.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// 연결을 받는 소켓이 묻는지를 문 앞에 적는다: 잇는 쪽은 받아 주기 전에도 보낼 수 있다.
    fn ask_at(&self, gate: &SharedQueue, asks: bool) {
        let key = ASKS | u64::from(self.kind);
        gate.take(|other| other == key);
        if asks {
            gate.push(key, &[]);
        }
    }

    /// 보내면서 그 자리에 적을 것이 있으면 적는다: 딸려 보낼 글과, 상대가 물으면 보낸 이. `send`는 보낸 바이트 수를 답한다.
    fn send_signed(
        &self,
        bytes: &[u8],
        send: impl Fn(&[u8]) -> Result<usize, Errno>,
    ) -> Result<usize, Errno> {
        if self.bond.get().is_none() {
            return send(bytes);
        }
        let asked = self
            .shared()
            .map_or(0, |tally| tally.is_asked().load(Ordering::SeqCst));
        let ready = self.rights().ready.is_some();
        if !ready && (asked == 0 || self.kind == STREAM && bytes.is_empty()) {
            return send(bytes).inspect(|sent| self.count(*sent, true));
        }
        let tally = self.share().ok_or(Errno::ENOBUFS)?;
        let mut rights = self.rights();
        // 이 끝을 나누어 쥔 다른 프로세스가 적는 것과 보내는 것 사이에 끼어들지 못하게 한다.
        let _held = tally.words.hold().map_err(errno)?;
        if rights.outbox.is_none() {
            let name = self.rights_name(true).ok_or(Errno::ENOTCONN)?;
            rights.outbox = Some(SharedQueue::create(&name, RIGHTS_ROOM).map_err(errno)?);
        }
        // 길이를 적을 수 있는 만큼만 보낸다. 나머지는 이어서 보내면서 다시 적는다.
        let bytes = if self.kind == STREAM && rights.ready.is_none() {
            &bytes[..bytes.len().min(LENGTH_MASK as usize - 1)]
        } else {
            bytes
        };
        let signer = *self
            .signer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut record = introduce(signer.unwrap_or(NOBODY), "");
        record.extend(rights.ready.iter().flatten());
        let at = tally.sent().load(Ordering::SeqCst);
        let key = at << LENGTH_BITS | (bytes.len() as u64).min(LENGTH_MASK);
        let token = rights
            .outbox
            .as_ref()
            .and_then(|outbox| outbox.push(key, &record));
        if token.is_none() {
            if rights.ready.is_some() {
                return Err(Errno::ENOBUFS);
            }
            // 받는 쪽이 읽어 자리가 날 때까지는 보내지 못한다.
            return Err(Errno::EAGAIN);
        }
        match send(bytes) {
            Ok(sent) => {
                let amount = if self.kind == STREAM { sent as u64 } else { 1 };
                tally.sent().fetch_add(amount, Ordering::SeqCst);
                let passed = rights.ready.take().is_some();
                rights.kept |= passed || asked == Tally::SOON;
                Ok(sent)
            }
            Err(errno) => {
                if let (Some(token), Some(outbox)) = (token, &rights.outbox) {
                    outbox.withdraw(token);
                }
                Err(errno)
            }
        }
    }

    /// 보낸 이만 적힌 것 가운데 쓸모없는 것을 대기열 앞에서 치운다: 이미 지나간 것과, 이 소켓이 묻지 않으면 모두.
    fn trim(&self, inbox: &SharedQueue, start: u64, asks: bool) {
        while let Some(key) = inbox.front() {
            let (at, length) = (key >> LENGTH_BITS, key & LENGTH_MASK);
            let past = if self.kind == STREAM {
                length != LENGTH_MASK && at + length <= start
            } else {
                at < start
            };
            let plain = inbox
                .look(key)
                .is_some_and(|record| record.len() == SIGNATURE);
            if !plain || asks && !past || inbox.pop().is_none() {
                break;
            }
        }
    }

    /// 한쪽 방향의 대기열 이름. `outgoing`이면 이 끝에서 저 끝으로 가는 방향이다. `socketpair`의 두 끝은 이 컴퓨터 안의 포트
    /// 둘로 이어져 있어서, 살아 있는 동안 그 두 번호가 그 쌍을 가리킨다.
    fn rights_name(&self, outgoing: bool) -> Option<String> {
        let Bond { secret, end } = self.bond.get()?;
        if *end != 0 {
            let from = if outgoing {
                *end
            } else {
                CALLER + ANSWERER - *end
            };
            return Some(format!("Local\\zacosh-signed-{secret}-named-{from}"));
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
            "Local\\zacosh-signed-{secret}-{}-{from}-{to}",
            self.kind
        ))
    }

    /// 받은 것에 딸린 글을 꺼낸다: 맨 앞의 것이 `start`까지에 시작한 것이면. 보낸 이만 적힌 것은 그것이 딸린 `count`바이트가 다
    /// 읽힐 때까지 남겨 둔다: 나누어 읽어도 보낸 이는 같다.
    fn letter_at(
        &self,
        inbox: &SharedQueue,
        start: u64,
        count: usize,
        peek: bool,
    ) -> Option<(u64, Vec<u8>)> {
        let key = inbox.front().filter(|key| key >> LENGTH_BITS <= start)?;
        let end = (key >> LENGTH_BITS) + (key & LENGTH_MASK);
        let record = inbox.look(key)?;
        let more = self.kind == STREAM && end > start + count as u64;
        if !peek && !(more && record.len() == SIGNATURE) {
            inbox.pop();
        }
        Some((end, record))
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
            (INET, Address::V4 { .. })
                | (INET6, Address::V6 { .. })
                | (UNIX, Address::Path(_) | Address::Abstract(_))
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

    /// 덩어리 하나를 길이를 붙여 보낸다. 다 보내거나 하나도 보내지 않는다.
    fn send_whole(&self, bytes: &[u8]) -> Result<usize, Errno> {
        if bytes.len() > MOST_SEQUENCED {
            return Err(Errno::EMSGSIZE);
        }
        let mut packet = (bytes.len() as u32).to_le_bytes().to_vec();
        packet.extend(bytes);
        let mut at = 0;
        while at < packet.len() {
            match self.socket.send(&packet[at..], 0, None) {
                Ok(sent) => at += sent,
                // 보내다 말 수는 없다. Windows는 자리가 조금이라도 있으면 통째로 받으므로 거의 없는 일이다.
                Err(error) if error.raw_os_error() == Some(10035) && at > 0 => {
                    self.socket.poll(WIN_WRITE, 100);
                }
                Err(error) => {
                    return Err(match error.raw_os_error() {
                        Some(10053 | 10054 | 10058) => Errno::EPIPE,
                        _ => errno(error),
                    });
                }
            }
        }
        Ok(bytes.len())
    }

    /// 와 있는 덩어리의 길이. 다 오지 않았으면 `EAGAIN`, 상대가 닫았으면 `None`이다.
    fn next_whole(&self) -> Result<Option<usize>, Errno> {
        let mut head = [0; 4];
        let count = match self.socket.receive(&mut head, 2, false) {
            Ok((count, _)) => count,
            Err(error) if error.raw_os_error() == Some(10058) => 0,
            Err(error) => return Err(errno(error)),
        };
        if count == 0 {
            return Ok(None);
        }
        let length = u32::from_le_bytes(head) as usize;
        if count < 4 || self.socket.available().unwrap_or(0) < 4 + length.min(MOST_SEQUENCED) {
            return Err(Errno::EAGAIN);
        }
        Ok(Some(length.min(MOST_SEQUENCED)))
    }

    /// 덩어리 하나를 받는다. `buffer`에 다 들어가지 않는 것은 버린다. (받은 길이, 온전한 길이).
    fn receive_whole(&self, buffer: &mut [u8], peek: bool) -> Result<(usize, usize), Errno> {
        let Some(length) = self.next_whole()? else {
            return Ok((0, 0));
        };
        let mut packet = vec![0; 4 + length];
        let flags = if peek { 2 } else { 0 };
        let (count, _) = self
            .socket
            .receive(&mut packet, flags, false)
            .map_err(errno)?;
        let whole = count.saturating_sub(4);
        let count = whole.min(buffer.len());
        buffer[..count].copy_from_slice(&packet[4..4 + count]);
        if !peek {
            self.count(whole, false);
        }
        Ok((count, whole))
    }

    /// 이으려는 곳의 문 앞에 저를 알린다. 상대가 Linux 프로그램이 아니면 문 앞이 없다. 알린 것을 무를 때 쓸 열쇠를 돌려준다.
    fn knock(
        &self,
        address: &Address,
        state: &mut State,
    ) -> Result<Option<(SharedQueue, u64)>, Errno> {
        let Some(gate) = gate_name(address).and_then(|name| SharedQueue::open(&name, GATE_ROOM))
        else {
            // 파일이 아닌 이름은 Linux 프로그램만 쓴다.
            return match address {
                Address::Abstract(_) => Err(Errno::ECONNREFUSED),
                _ => Ok(None),
            };
        };
        let Some(host) = gate.look(u64::from(self.kind)) else {
            return Err(other_kind(&gate, self.kind));
        };
        Ok(self.announce(gate, &host, state))
    }

    fn announce(
        &self,
        gate: SharedQueue,
        host: &[u8],
        state: &mut State,
    ) -> Option<(SharedQueue, u64)> {
        let (host, name) = introduced(host)?;
        let secret = match self.bond.get() {
            Some(bond) => bond.secret.clone(),
            None => fresh_secret()?,
        };
        let key = u64::from(std::process::id()) << 32 | fresh_inode() & 0xffff_ffff;
        gate.push(key, &introduce(state.own?, &secret))?;
        if self.bond.get().is_none() {
            self.join(secret, CALLER);
        }
        if gate.look(ASKS | u64::from(self.kind)).is_some()
            && let Some(tally) = self.share()
        {
            tally.is_asked().store(Tally::SOON, Ordering::SeqCst);
        }
        state.other = Some(host);
        state.peer = Some(name);
        Some((gate, key))
    }

    fn events(&self) -> i16 {
        self.socket.poll(WIN_READ | WIN_WRITE, 0)
    }
}

impl WinSocket {
    /// 파일이 있는 이름에 묶는다. 소켓의 파일은 Windows가 만들어서 만들 때 주인을 줄 수 없다: 같은 폴더의 아무도 모르는
    /// 이름에 묶고, 주인과 권한을 적은 다음에 제 이름으로 바꾼다. 묶인 소켓은 바뀐 이름으로 닿는다.
    fn bind_file(&self, path: &str, address: &[u8], birth: Birth) -> Result<(), Errno> {
        let world = permission::world();
        let native = world.mounts.to_windows(path);
        let mark = |native: &str| {
            let (user, group) = birth.owner;
            // 적을 수 없는 파일 시스템이면 기본값으로 보일 뿐이다.
            let _ = world.store.write(native, false, user, group, birth.mode);
        };
        let aside = fresh_secret()
            .zip(native.rsplit_once('/'))
            .map(|(secret, (folder, _))| format!("{folder}/.{}", &secret[..12]))
            // 소켓의 경로에는 길이의 한계가 있다. 넘으면 제 이름에 바로 묶는다.
            .filter(|aside| aside.len() < PATH_ROOM);
        let Some(aside) = aside else {
            self.socket.bind(address).map_err(errno)?;
            mark(&native);
            return Ok(());
        };
        self.socket.bind(&file_address(&aside)).map_err(errno)?;
        mark(&aside);
        zacosh_win32::io::rename_new(aside.as_ref(), native.as_ref()).map_err(|error| {
            let _ = std::fs::remove_file(&aside);
            match error.kind() {
                std::io::ErrorKind::AlreadyExists => Errno::EADDRINUSE,
                _ => errno(error),
            }
        })
    }
}

impl Socket for WinSocket {
    fn present(&self, me: Credentials, name: Option<&str>) {
        let mut state = self.state();
        if self.paired {
            state.other = Some(me);
        } else {
            state.own = Some(me);
        }
        if let Some(name) = name {
            state.name = Some(name.to_string());
        }
    }

    fn sign(&self, me: Credentials) {
        if self.domain == UNIX {
            *self
                .signer
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(me);
        }
    }

    fn bind(&self, address: &Address, birth: Option<Birth>) -> Result<(), Errno> {
        if self.paired {
            return Err(Errno::EINVAL);
        }
        if !self.fits(address) {
            return Err(Errno::EAFNOSUPPORT);
        }
        let claimed = match address {
            Address::Abstract(name) => {
                let claimed = claim(address)?;
                // 임자가 없으므로 남아 있는 파일은 앞서 끝난 프로그램의 것이다.
                let _ = std::fs::remove_file(hidden_file(name));
                Some(claimed)
            }
            _ => None,
        };
        match (address, birth) {
            (Address::Path(path), Some(birth)) => {
                self.bind_file(path, &windows(address)?, birth)?
            }
            _ => self.socket.bind(&windows(address)?).map_err(errno)?,
        }
        if let Some(claimed) = claimed {
            let _ = self.gate.set(claimed);
        }
        if self.domain == UNIX {
            let mut state = self.state();
            state.name = Some(text_of(address));
            state.place = Some(address.clone());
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
                state.leave_the_gate();
                return Err(self.take_error().unwrap_or(Errno::ECONNREFUSED));
            }
            if found & WIN_WRITE == 0 {
                return Err(Errno::EALREADY);
            }
            state.connecting = false;
            state.knocked = None;
            if self.domain == UNIX && state.other.is_none() {
                state.other = self.socket.peer_process().map(stranger);
            }
            return Ok(());
        }
        if let Address::Path(path) = address
            && std::fs::symlink_metadata(vpath::mounts().to_windows(path)).is_err()
        {
            return Err(Errno::ENOENT);
        }
        if self.domain == UNIX {
            state.peer = Some(text_of(address));
        }
        let known = match address {
            Address::Path(_) | Address::Abstract(_) => self.knock(address, &mut state)?,
            _ => None,
        };
        let connected = self.socket.connect(&windows(address)?);
        match connected {
            Ok(()) => {
                if self.domain == UNIX && known.is_none() {
                    // 상대가 Windows 프로그램이다.
                    state.other = self.socket.peer_process().map(stranger);
                }
                Ok(())
            }
            Err(error) if error.raw_os_error() == Some(10035) => {
                state.connecting = true;
                state.knocked = known;
                Err(Errno::EINPROGRESS)
            }
            Err(error) => {
                state.knocked = known;
                state.leave_the_gate();
                Err(errno(error))
            }
        }
    }

    fn listen(&self, backlog: i32) -> Result<(), Errno> {
        // 문 앞은 연결을 받기 시작하기 전에 있어야 한다.
        let place = self.state().place.clone();
        if let Some(place) = place
            && self.gate.get().is_none()
            && let Some(name) = gate_name(&place)
            && let Ok(queue) = SharedQueue::create(&name, GATE_ROOM)
        {
            let _ = self.gate.set((name, queue));
        }
        let mut state = self.state();
        if let (Some((_, gate)), Some(own)) = (self.gate.get(), state.own) {
            let kind = u64::from(self.kind);
            gate.take(|key| key == kind);
            gate.push(
                kind,
                &introduce(own, state.name.as_deref().unwrap_or_default()),
            );
            state.other = Some(own);
            self.ask_at(gate, state.credentials);
        }
        drop(state);
        self.socket.listen(backlog.max(1)).map_err(errno)
    }

    fn accept(&self) -> Result<(Arc<dyn Socket>, Address), Errno> {
        let (socket, address) = self.socket.accept().map_err(errno)?;
        let accepted = Self::new(socket, self.domain, self.kind, self.protocol, false);
        if self.domain == UNIX {
            let process = accepted.socket.peer_process();
            let known = self.gate.get().and_then(|(_, gate)| {
                let process = u64::from(process?);
                introduced(&gate.take(|key| key >> 32 == process)?)
            });
            let own = self.state();
            let mut state = accepted.state();
            state.name = own.name.clone();
            state.credentials = own.credentials;
            state.other = match known {
                Some((who, secret)) => {
                    if is_secret(&secret) {
                        accepted.join(secret, ANSWERER);
                    }
                    Some(who)
                }
                None => process.map(stranger),
            };
            let asks = state.credentials;
            drop(state);
            if asks {
                accepted.ask();
            }
        }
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
        self.send_signed(bytes, |bytes| {
            if self.kind == SEQUENCED {
                return self.send_whole(bytes);
            }
            self.socket
                .send(bytes, 0, to.as_deref())
                .map_err(|error| match error.raw_os_error() {
                    // 끊긴 연결에 쓰는 것은 Linux에서는 `EPIPE`다.
                    Some(10053 | 10058) if self.kind == STREAM => Errno::EPIPE,
                    Some(10054) if self.kind == STREAM && self.domain == UNIX => Errno::EPIPE,
                    _ => errno(error),
                })
        })
    }

    fn attach(&self, letter: &[u8]) -> Result<(), Errno> {
        if self.bond.get().is_none() {
            return Err(Errno::EINVAL);
        }
        self.rights_name(true).ok_or(Errno::ENOTCONN)?;
        self.rights().ready = Some(letter.to_vec());
        Ok(())
    }

    fn is_bound_to_ours(&self) -> bool {
        self.bond.get().is_some()
    }

    fn detach(&self) -> bool {
        self.rights().ready.take().is_some()
    }

    fn receive_with_letter(&self, buffer: &mut [u8], peek: bool) -> Result<Received, Errno> {
        // 덩어리를 받는다: (받은 길이, 온전한 길이, 보낸 곳).
        let take = |buffer: &mut [u8], peek: bool| {
            if self.kind == SEQUENCED {
                let (count, whole) = self.receive_whole(buffer, peek)?;
                return Ok((count, whole, Address::None));
            }
            let (count, from) = self.receive(buffer, peek)?;
            Ok((count, count, from))
        };
        if self.bond.get().is_none() {
            let (count, whole, from) = take(buffer, peek)?;
            return Ok(Received {
                count,
                from,
                whole,
                ..Received::default()
            });
        }
        let asks = self.state().credentials;
        let [_, start] = self.totals();
        let mut rights = self.rights();
        if rights.inbox_name.is_none() {
            rights.inbox_name = Some(self.rights_name(false).unwrap_or_default());
        }
        // 보내는 쪽이 처음으로 무엇을 딸려 보낼 때 대기열이 생긴다. 생겼는지 받을 때마다 알아본다.
        let find = |rights: &mut Rights| {
            if rights.inbox.is_none()
                && let Some(name) = rights.inbox_name.as_deref().filter(|name| !name.is_empty())
            {
                rights.inbox = SharedQueue::open(name, RIGHTS_ROOM);
            }
            if let Some(inbox) = &rights.inbox {
                self.trim(inbox, start, asks);
            }
        };
        // 흐름 소켓은 먼저 들여다보기만 한다: 무엇이 딸린 것은 앞뒤의 다른 것과 섞어 받지 않아야 한다.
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
                // 무엇이 딸린 것이 뒤에 있다: 그 앞까지만 받는다.
                Some((at, _)) if at > start => seen.min((at - start).min(1 << 30) as usize),
                // 지금 받을 것에 딸려 있다: 그것까지만 받는다 (아주 긴 것은 길이를 적지 않는다).
                Some((at, length)) if length != LENGTH_MASK => {
                    seen.min(length.saturating_sub(start - at).max(1) as usize)
                }
                _ => seen,
            };
        }
        let (count, whole, from) = take(&mut buffer[..limit], peek)?;
        if self.kind != STREAM {
            find(&mut rights);
        }
        // 끝(0바이트)에는 딸린 것이 없다.
        let record = if self.kind != STREAM || count > 0 {
            rights
                .inbox
                .as_ref()
                .and_then(|inbox| self.letter_at(inbox, start, count, peek))
        } else {
            None
        };
        let Some((end, record)) = record else {
            // 파일과 함께 온 것의 나머지다.
            let rest = rights.rest.filter(|(end, _)| start < *end);
            return Ok(Received {
                count,
                from,
                sender: rest.map(|(_, sender)| sender),
                whole,
                ..Received::default()
            });
        };
        let sender = introduced(&record[..SIGNATURE.min(record.len())]).map(|(sender, _)| sender);
        if self.kind == STREAM && !peek {
            rights.rest = sender.map(|sender| (end, sender));
        }
        let letter = record.get(SIGNATURE..).filter(|letter| !letter.is_empty());
        Ok(Received {
            count,
            from,
            letter: letter.filter(|_| !peek).map(<[u8]>::to_vec),
            sender,
            whole,
        })
    }

    fn receive(&self, buffer: &mut [u8], peek: bool) -> Result<(usize, Address), Errno> {
        if self.kind == SEQUENCED {
            return self
                .receive_whole(buffer, peek)
                .map(|(count, _)| (count, Address::None));
        }
        let flags = if peek { 2 } else { 0 };
        let with_address = self.kind == DATAGRAM && !self.paired;
        match self.socket.receive(buffer, flags, with_address) {
            Ok((count, address)) => {
                if !peek && (count > 0 || self.kind != STREAM) {
                    self.count(count, false);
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
            return Ok(self.state().name.as_deref().map_or(Address::None, named));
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
            return Ok(self.state().peer.as_deref().map_or(Address::None, named));
        }
        Ok(linux(&address))
    }

    fn option(&self, level: u32, name: u32) -> Result<Vec<u8>, Errno> {
        let whole = |value: u32| Ok(value.to_le_bytes().to_vec());
        match (level, name) {
            // 이은 적이 없으면 아무도 아니다: 번호는 0, 사용자와 그룹은 -1.
            (SOL_SOCKET, SO_PEERCRED) if self.domain == UNIX => {
                let other = self.state().other.unwrap_or([0, u32::MAX, u32::MAX]);
                return Ok(introduce(other, ""));
            }
            (SOL_SOCKET, SO_PASSCRED) if self.domain == UNIX => {
                return whole(u32::from(self.state().credentials));
            }
            (SOL_SOCKET, 3) => return whole(self.kind),
            (SOL_SOCKET, 38) => return whole(self.protocol),
            (SOL_SOCKET, 39) => return whole(self.domain),
            (SOL_SOCKET, 4) => return whole(self.take_error().map_or(0, |errno| errno.0 as u32)),
            (SOL_SOCKET, 2 | 15) => return whole(u32::from(self.state().reuse)),
            (SOL_SOCKET, 20 | 66) => return Ok(time_bytes(self.state().receive_limit)),
            (SOL_SOCKET, 21 | 67) => return Ok(time_bytes(self.state().send_limit)),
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
                self.state().receive_limit = time_of(value)?;
                return Ok(());
            }
            (SOL_SOCKET, 21 | 67) => {
                self.state().send_limit = time_of(value)?;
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
            (SOL_SOCKET, SO_PASSCRED) if self.domain == UNIX => {
                self.state().credentials = number(value) != 0;
                self.ask();
                return Ok(());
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
        if self.kind == SEQUENCED {
            return self.next_whole().ok().flatten().unwrap_or(0);
        }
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
        let state = self.state();
        // 이제 쥔 프로세스가 둘이다.
        let _ = self.share();
        let [sent, received] = self.totals();
        Ok(Passed::Socket {
            handle: self.socket.inheritable().map_err(errno)?,
            domain: self.domain,
            kind: self.kind,
            protocol: self.protocol,
            paired: self.paired,
            name: state.name.clone().unwrap_or_default(),
            inode: self.inode,
            sent,
            received,
            secret: self
                .bond
                .get()
                .map(|bond| bond.secret.clone())
                .unwrap_or_default(),
            end: self.bond.get().map_or(0, |bond| bond.end),
            gate: self
                .gate
                .get()
                .map(|(name, _)| name.clone())
                .unwrap_or_default(),
            other: state.other.unwrap_or_default(),
            credentials: state.credentials,
            link: String::new(),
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
        listener.bind(&loopback, None).unwrap();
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
            .bind(
                &Address::V4 {
                    ip: [127, 0, 0, 1],
                    port: 0,
                },
                None,
            )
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
        for kind in [STREAM, DATAGRAM, SEQUENCED] {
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

    fn ask_who(socket: &dyn Socket) {
        socket
            .set_option(SOL_SOCKET, SO_PASSCRED, &1u32.to_le_bytes())
            .unwrap();
    }

    fn next(socket: &dyn Socket, room: usize, peek: bool) -> (Vec<u8>, Option<Credentials>) {
        WinWaiter.wait(&[(socket.token(), READABLE)], Duration::from_secs(2));
        let mut buffer = vec![0; room];
        let got = socket.receive_with_letter(&mut buffer, peek).unwrap();
        (buffer[..got.count].to_vec(), got.sender)
    }

    #[test]
    fn the_sender_is_who_sends_and_not_who_made_the_socket() {
        let (root, user) = ([7, 0, 0], [8, 1000, 1000]);
        for kind in [STREAM, DATAGRAM, SEQUENCED] {
            let (first, second) = pair(kind).unwrap();
            for socket in [&first, &second] {
                socket.present(root, None);
            }
            ask_who(&*second);
            // 같은 끝을 나누어 쥔 다른 프로세스. 세는 것은 함께 센다.
            let shared = adopt(&first.pass().unwrap()).unwrap();
            first.sign(root);
            shared.sign(user);
            first.send(b"one", None).unwrap();
            shared.send(b"two", None).unwrap();
            first.send(b"three", None).unwrap();
            assert_eq!(next(&*second, 20, true), (b"one".to_vec(), Some(root)));
            assert_eq!(next(&*second, 20, false), (b"one".to_vec(), Some(root)));
            assert_eq!(next(&*second, 20, false), (b"two".to_vec(), Some(user)));
            assert_eq!(next(&*second, 20, false), (b"three".to_vec(), Some(root)));
            // 이어진 상대는 만든 이 그대로다.
            let peer = second.option(SOL_SOCKET, SO_PEERCRED).unwrap();
            assert_eq!(peer[..4], root[0].to_le_bytes());
        }
    }

    #[test]
    fn a_message_read_in_parts_keeps_its_sender() {
        let (first, second) = pair(STREAM).unwrap();
        second.present([7, 0, 0], None);
        ask_who(&*second);
        first.sign([8, 1000, 1000]);
        first.send(b"abcdef", None).unwrap();
        first.attach(b"files").unwrap();
        first.send(b"ghi", None).unwrap();
        for part in [b"ab", b"cd", b"ef", b"gh"] {
            assert_eq!(
                next(&*second, 2, false),
                (part.to_vec(), Some([8, 1000, 1000]))
            );
        }
        assert_eq!(
            next(&*second, 2, false),
            (b"i".to_vec(), Some([8, 1000, 1000]))
        );
        // 누가 보내는지 알리지 않은 것은 아무 권한도 없는 사용자의 것이다.
        let (first, second) = pair(STREAM).unwrap();
        ask_who(&*second);
        first.send(b"x", None).unwrap();
        assert_eq!(next(&*second, 2, false), (b"x".to_vec(), Some(NOBODY)));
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
