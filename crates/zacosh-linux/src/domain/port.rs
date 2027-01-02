//! 번역 계층이 바깥에 바라는 것: 손님의 메모리, 손님이 보는 파일과 시계.

use crate::domain::errno::Errno;
use crate::domain::locks::Lock;
use crate::domain::signals::Info;

/// 쪽의 접근 권한 (`PROT_READ`, `PROT_WRITE`, `PROT_EXEC`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Access {
    pub read: bool,
    pub write: bool,
    pub execute: bool,
}

impl Access {
    pub const NONE: Self = Self {
        read: false,
        write: false,
        execute: false,
    };
    pub const READ_WRITE: Self = Self {
        read: true,
        write: true,
        execute: false,
    };

    pub fn from_bits(bits: u64) -> Self {
        Self {
            read: bits & 1 != 0,
            write: bits & 2 != 0,
            execute: bits & 4 != 0,
        }
    }
}

/// 손님의 주소 공간. 주소와 길이는 쪽(4KB) 단위다.
pub trait Memory {
    /// 0으로 채운 새 메모리를 붙인다. 겹치는 것은 버린다.
    fn map(&mut self, address: u64, length: u64, access: Access) -> Result<(), Errno>;
    fn unmap(&mut self, address: u64, length: u64) -> Result<(), Errno>;
    fn protect(&mut self, address: u64, length: u64, access: Access) -> Result<(), Errno>;
    /// 손님 메모리를 읽는다. 읽을 수 없으면 `EFAULT`.
    fn read(&self, address: u64, buffer: &mut [u8]) -> Result<(), Errno>;
    fn write(&mut self, address: u64, bytes: &[u8]) -> Result<(), Errno>;
    /// 코드 안의 `syscall` 명령들(시작 주소)을 가로채게 한다. 그 쪽들은 지금 쓸 수 있어야 한다.
    fn intercept(&mut self, sites: &[u64]) -> Result<(), Errno>;
    /// 점프로 바꿔 쓴 `syscall`이 뛰어들 곳의 주소. 그 방식을 쓸 수 없으면 `None`이다.
    /// 거기로 뛸 때는 `r11`에 돌아올 주소를 담는다.
    fn gate(&self) -> Option<u64>;
    /// 가로채고 있는 자리들 (`fork`로 자식에게 알려 준다).
    fn intercepted(&self) -> Vec<u64>;
    /// 프로세스 `source`의 주소 공간을 그대로 옮겨 온다 (`fork`의 자식). `mappings`는 (시작, 끝, 권한)이고
    /// `sites`는 그 안에서 이미 바꿔 써 둔 `syscall` 자리들이다.
    /// `sharings`는 그 가운데 함께 보거나 파일을 붙인 것들이다 ([`Memory::sharings`]). 이것들은 베끼지 않고 같은 것을 붙인다.
    fn inherit(
        &mut self,
        source: u32,
        mappings: &[(u64, u64, Access)],
        sites: &[u64],
        sharings: &[Sharing],
    ) -> Result<(), Errno>;
    /// 여러 프로세스가 함께 보는 메모리 `name`을 붙인다. 그런 메모리가 아직 없으면 0으로 채워 만든다.
    fn map_shared(
        &mut self,
        address: u64,
        length: u64,
        access: Access,
        name: &str,
    ) -> Result<(), Errno>;
    /// 파일을 붙인다. 쓴 것은 곧 파일에 쓴 것이고, 파일이 바뀌면 바로 보인다.
    fn map_file(
        &mut self,
        address: u64,
        length: u64,
        access: Access,
        view: FileView,
    ) -> Result<(), Errno>;
    /// 함께 보는 메모리 `address`를 새 자리 `to`에도 붙인다. 그런 메모리가 아니면 `false`다.
    fn map_again(&mut self, address: u64, to: u64, length: u64) -> Result<bool, Errno>;
    /// 함께 보거나 파일을 붙인 것들 (`fork`의 자식에게 넘긴다).
    fn sharings(&self) -> Vec<Sharing>;
    /// `address`가 여러 프로세스가 함께 보는 메모리 안이면 그 자리의 이름. 어느 프로세스에서 보아도 같다.
    fn shared_key(&self, address: u64) -> Option<String>;
    fn is_shared(&self, start: u64, end: u64) -> bool;
    /// 파일 `identity`를 함께 쓸 수 있게 붙인 것이 있는가.
    fn is_written(&self, identity: (u64, u64)) -> bool;
    /// 쓸 수 없게 연 파일을 함께 보는 것인가. 거기에는 쓰기 권한을 줄 수 없다.
    fn is_read_only(&self, start: u64, end: u64) -> bool;
    /// `address`에 하려던 일이 막혔다. 고칠 수 있으면 고친다.
    fn repair(&mut self, address: u64, write: bool) -> Repair;
    /// 붙인 파일에 쓴 것을 디스크까지 내린다.
    fn flush(&mut self, address: u64, length: u64) -> Result<(), Errno>;
    /// 파일 `identity`를 붙인 것을 잠시 뗀다. 다시 건드리면 붙는다. Windows는 붙어 있는 파일을 줄이지 못하게 한다.
    /// 뗀 것이 있으면 `true`다.
    fn shed(&mut self, identity: (u64, u64)) -> bool;
}

/// 메모리에 붙일 파일 ([`File::backing`]). 안은 붙이는 쪽만 안다.
pub type Backing = Box<dyn std::any::Any + Send>;

pub struct FileView {
    pub backing: Backing,
    pub offset: u64,
    /// 파일을 쓸 수 있게 열었는가.
    pub writable: bool,
    /// 혼자 쓰는 메모리의, 파일의 끝을 넘은 부분. 파일이 자란 뒤에 건드리면 그 내용으로 채워진다.
    pub private: bool,
}

/// [`Memory::repair`]가 한 일.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repair {
    /// 이제 된다.
    Retry,
    /// 붙인 파일의 끝을 넘었다 (`SIGBUS`).
    Beyond,
    /// 고칠 것이 없다.
    Fault,
}

/// 함께 보거나 파일을 붙인 메모리 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sharing {
    pub start: u64,
    pub end: u64,
    pub access: Access,
    pub offset: u64,
    pub writable: bool,
    pub private: bool,
    /// 이름 없는 메모리의 이름과 길이. 파일이면 빈 글과, 알려 주는 프로세스가 쥔 파일의 핸들.
    pub name: String,
    pub value: u64,
}

/// 여러 프로세스가 함께 쓰는 신호. 함께 보는 메모리의 futex를 깨우는 데 쓴다.
pub trait Signal: Send + Sync {
    /// 신호가 오를 때까지 `limit`만큼 기다린다. 신호를 받았으면 `true`다.
    fn wait(&self, limit: std::time::Duration) -> bool;
    /// 기다리는 쪽 하나를 깨운다. 없으면 다음에 기다리는 쪽이 바로 깨어난다.
    fn set(&self);
}

/// 시스템 콜에 답하는 쪽 (커널 역할). 돌려주는 값은 `rax`에 들어갈 값이다. 손님의 스레드들이 동시에 부른다.
pub trait SystemCalls: Send + Sync {
    fn system_call(&self, number: u64, arguments: [u64; 6], thread: &mut dyn Thread) -> u64;
    /// 손님 코드를 돌던 스레드를 멈춰 세웠다([`Kicker::interrupt`]). 전할 신호가 있으면 전한다.
    fn interrupted(&self, thread: &mut dyn Thread);
    /// 손님 코드가 잘못을 저질렀다(`signal`은 `SIGSEGV` 등, `address`는 잘못된 주소, `write`는 쓰려고 했는가). 고쳤거나
    /// 프로그램의 처리기로 보냈으면 0, 아니면 죽을 신호다.
    fn fault(&self, signal: u32, address: u64, write: bool, thread: &mut dyn Thread) -> u32;
    /// 첫 스레드의 번호: 프로세스의 번호와 같다. `execve`를 지나도 그대로라 Windows의 번호와 다를 수 있다.
    fn first_thread(&self) -> u32;
}

/// 다른 스레드를 건드리는 방법. 스레드는 [`Thread::id`]의 번호로 가리킨다.
pub trait Kicker: Send + Sync {
    /// 그 스레드가 멈춰 있는 입출력(파이프나 터미널 읽기)을 그만두게 한다.
    fn cancel_io(&self, thread: u32);
    /// 그 스레드가 손님 코드를 돌고 있으면 멈춰 세워 [`SystemCalls::interrupted`]를 부르게 한다.
    fn interrupt(&self, thread: u32);
}

/// 손님 스레드의 레지스터를 뜬 것: 열여섯 레지스터(rax, rcx, rdx, rbx, rsp, rbp, rsi, rdi, r8 … r15),
/// 이어서 실행할 주소, FS 바탕 주소.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Registers {
    pub general: [u64; 16],
    pub resume: u64,
    pub fs_base: u64,
}

/// 시스템 콜을 한 스레드.
pub trait Thread {
    /// 지금의 레지스터 (`fork`로 자식에게 넘긴다).
    fn registers(&self) -> Registers;
    /// 이 스레드의 번호 (`gettid`).
    fn id(&self) -> u32;
    fn fs_base(&self) -> u64;
    fn set_fs_base(&mut self, value: u64);
    /// 지금의 레지스터를 가진 새 스레드를 시작한다. 새 스레드는 이 시스템 콜의 다음부터 실행하고
    /// 거기서 결과는 0이다. `fs_base`가 없으면 지금 것을 물려준다.
    fn spawn(&mut self, id: u32, stack: u64, fs_base: Option<u64>) -> Result<(), Errno>;
    /// 이 시스템 콜을 끝으로 이 스레드를 끝낸다.
    fn leave(&mut self);
    /// 플래그 레지스터.
    fn flags(&self) -> u64;
    /// 레지스터와 플래그를 통째로 바꾼다 (신호 처리기로 보내거나 처리기에서 돌아올 때). FS는 그대로다.
    fn restore(&mut self, registers: &Registers, flags: u64);
    /// 벡터 레지스터의 상태 (`xsave` 꼴).
    fn vector_state(&self) -> Vec<u8>;
    /// 벡터 레지스터의 상태를 바꾼다. 받아들일 수 없는 내용이면 그대로 두고 `false`다.
    fn set_vector_state(&mut self, state: &[u8]) -> bool;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Regular,
    Directory,
    Link,
    /// 터미널과 `/dev/null` 같은 장치.
    Character,
    /// 파이프. 경로가 있으면 이름 붙은 파이프(FIFO)다.
    Pipe,
    Socket,
}

/// `stat`이 알려 주는 것.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub kind: Kind,
    /// 권한 비트 (`0o755` 등).
    pub permissions: u32,
    pub size: u64,
    pub links: u64,
    pub inode: u64,
    pub device: u64,
    /// 장치 파일이면 그것이 가리키는 장치의 번호 (`st_rdev`). 아니면 0이다.
    pub special: u64,
    /// 디스크에서 차지하는 바이트 수.
    pub room: u64,
    /// 초와 나노초.
    pub modified: (i64, u32),
    pub accessed: (i64, u32),
    pub changed: (i64, u32),
    /// 만들어진 때. 그런 것이 적히지 않는 것(파이프, `/proc`)이면 없다.
    pub born: Option<(i64, u32)>,
    /// 파일에 적힌 주인과 그룹. 상태와 함께 읽었으면 권한(`permissions`)도 적힌 것이다. 아니면 없고, 따로 알아본다.
    pub marked: Option<(u32, u32)>,
}

impl Status {
    /// 디스크에 없는 것(장치, 파이프, `/proc` 등)의 상태. 크기도 시각도 없다.
    pub const fn plain(kind: Kind, permissions: u32, inode: u64, device: u64) -> Self {
        Self {
            kind,
            permissions,
            size: 0,
            links: 1,
            inode,
            device,
            special: 0,
            room: 0,
            modified: (0, 0),
            accessed: (0, 0),
            changed: (0, 0),
            born: None,
            marked: None,
        }
    }

    /// 세 시각을 모두 `time`으로 한 것.
    #[must_use]
    pub const fn at(self, time: (i64, u32)) -> Self {
        Self {
            modified: time,
            accessed: time,
            changed: time,
            ..self
        }
    }
}

/// 파일 시스템의 장치 번호.
pub use zacosh_kernel::domain::mounts::filesystem;

/// 장치 번호를 `st_dev`, `st_rdev`에 적는 꼴로 (주 번호 12비트, 부 번호 8비트까지).
pub const fn device_number(major: u64, minor: u64) -> u64 {
    major << 8 | minor
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Open {
    pub read: bool,
    pub write: bool,
    pub create: bool,
    /// 이미 있으면 실패한다 (`O_EXCL`).
    pub exclusive: bool,
    pub truncate: bool,
    pub append: bool,
    /// 디렉터리여야 한다 (`O_DIRECTORY`).
    pub directory: bool,
}

/// 파일에 적힌 주인, 그룹, `st_mode`. 적히지 않은 것은 `None`이다.
pub type Recorded = (Option<u32>, Option<u32>, Option<u32>);

/// 새로 만드는 것의 주인, 그룹, `st_mode`(종류 비트 포함).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Birth {
    pub owner: (u32, u32),
    pub mode: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whence {
    Start,
    Current,
    End,
}

/// `fallocate`가 할 일.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Allocate {
    /// 디스크의 자리를 잡아 둔다. 적힌 것은 그대로다.
    Room,
    /// 자리를 잡고 0으로 만든다.
    Zero,
    /// 자리를 비운다. 0으로 읽힌다.
    Hole,
    /// 빼내고 뒤를 당긴다.
    Collapse,
    /// 끼워 넣고 뒤를 민다.
    Insert,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ready {
    pub read: bool,
    pub write: bool,
}

/// 열린 파일을 자식 프로세스에게 넘길 때의 모습. 핸들은 자식이 물려받게 따로 복제한 것이고,
/// 자식을 만든 뒤 [`Host::release`]로 닫는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Passed {
    /// 프로세스가 물려받은 표준 입출력 (0, 1, 2). 자식도 같은 것을 물려받는다.
    Standard(u32),
    Regular {
        handle: u64,
        path: String,
        append: bool,
        /// 잠금을 쥔 쪽의 번호와, 그것이 있다는 표시의 핸들.
        keeper: (u64, u64),
    },
    /// 파이프. 핸들은 읽는 쪽과 쓰는 쪽의 것이고 없는 쪽은 0이다.
    Pipe {
        reader: u64,
        writer: u64,
        number: u64,
    },
    Directory {
        path: String,
        keeper: (u64, u64),
    },
    /// 프로세스가 잠금을 쥐고 있다는 표시.
    Keeper {
        handle: u64,
    },
    /// 이름 붙은 파이프. 핸들은 버퍼, 읽는 쪽, 쓰는 쪽의 것이고 없는 쪽은 0이다.
    Fifo {
        section: u64,
        reader: u64,
        writer: u64,
        /// 버퍼의 이름과 그 파일의 Windows 경로.
        name: String,
        path: String,
    },
    /// 가상 터미널의 한쪽. 핸들은 버퍼와, 이쪽이 있다는 표시의 것이다.
    Terminal {
        section: u64,
        end: u64,
        number: u32,
        master: bool,
    },
    /// 번역 계층이 만든 장치 (`/dev/null` 등)와 그 상태.
    Device {
        kind: u8,
        state: u64,
    },
    /// 번역 계층이 만들어 보여 주는 파일 (`/proc/meminfo` 등)과 읽던 자리. 자식은 새로 만들어 연다.
    Made {
        path: String,
        position: u64,
    },
    /// 소켓. `domain`, `kind`, `protocol`은 Linux의 번호다.
    Socket {
        handle: u64,
        domain: u32,
        kind: u32,
        protocol: u32,
        /// `socketpair`로 만든 것인가.
        paired: bool,
        /// 묶인 경로 (유닉스 소켓). 없으면 빈 글.
        name: String,
        /// inode 번호. 어느 프로세스에서 보아도 같다.
        inode: u64,
        /// 이 끝으로 지금까지 보내고 받은 양 (`socketpair`로 만든 것만 센다). 딸려 보낸 파일이 어느
        /// 자리의 것인지 맞추는 데 쓴다.
        sent: u64,
        received: u64,
        /// 쌍의 두 끝만 아는 난수 (`socketpair`로 만든 것). 딸려 보내는 파일을 적는 대기열의 이름에 들어가,
        /// 다른 프로세스가 그 대기열을 미리 만들거나 열지 못한다.
        secret: String,
        /// 이름으로 이은 유닉스 소켓이면 이은 쪽(1)인가 받은 쪽(2)인가. 아니면 0이다.
        end: u32,
        /// 연결을 받는 소켓이면, 잇는 쪽이 저를 알리는 곳의 이름. 아니면 빈 글.
        gate: String,
        /// 상대 (`SO_PEERCRED`).
        other: Credentials,
        /// 받을 때마다 보낸 이를 함께 알려 달라고 했다 (`SO_PASSCRED`).
        credentials: bool,
        /// 이어 둔 데이터그램 소켓의 문 앞. 없으면 빈 글.
        link: String,
    },
}

impl Passed {
    /// 핸들들을 `new`로 바꾼 것. 순서는 [`Passed::handles`]와 같다.
    #[must_use]
    pub fn with_handles(&self, new: &[u64]) -> Self {
        let mut passed = self.clone();
        let mut new = new.iter().copied();
        let mut put = |slot: &mut u64| {
            if *slot != 0
                && let Some(value) = new.next()
            {
                *slot = value;
            }
        };
        match &mut passed {
            Self::Regular { handle, keeper, .. } => {
                put(handle);
                put(&mut keeper.1);
            }
            Self::Socket { handle, .. } | Self::Keeper { handle } => put(handle),
            Self::Directory { keeper, .. } => put(&mut keeper.1),
            Self::Pipe { reader, writer, .. } => {
                put(reader);
                put(writer);
            }
            Self::Fifo {
                section,
                reader,
                writer,
                ..
            } => {
                put(section);
                put(reader);
                put(writer);
            }
            Self::Terminal { section, end, .. } => {
                put(section);
                put(end);
            }
            Self::Standard(_) | Self::Device { .. } | Self::Made { .. } => {}
        }
        passed
    }

    /// 넘기려고 복제해 둔 핸들들.
    pub fn handles(&self) -> Vec<u64> {
        let handles = match self {
            Self::Regular { handle, keeper, .. } => [*handle, keeper.1, 0],
            Self::Socket { handle, .. } | Self::Keeper { handle } => [*handle, 0, 0],
            Self::Directory { keeper, .. } => [keeper.1, 0, 0],
            Self::Pipe { reader, writer, .. } => [*reader, *writer, 0],
            Self::Fifo {
                section,
                reader,
                writer,
                ..
            } => [*section, *reader, *writer],
            Self::Terminal { section, end, .. } => [*section, *end, 0],
            Self::Standard(_) | Self::Device { .. } | Self::Made { .. } => [0; 3],
        };
        handles.into_iter().filter(|handle| *handle != 0).collect()
    }
}

/// 소켓의 주소.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Address {
    /// 주소가 없다 (이름 없는 유닉스 소켓, `AF_UNSPEC`).
    #[default]
    None,
    V4 {
        ip: [u8; 4],
        port: u16,
    },
    V6 {
        ip: [u8; 16],
        port: u16,
        flow: u32,
        scope: u32,
    },
    /// 유닉스 소켓의 경로 (Linux식 절대 경로).
    Path(String),
    /// 파일이 아닌 유닉스 소켓의 이름. 앞의 0은 뺐다.
    Abstract(Vec<u8>),
    /// netlink 소켓의 번호와 듣는 묶음. 커널은 0번이다.
    Netlink {
        port: u32,
        groups: u32,
    },
}

/// [`Socket::poll`]과 [`Waiter::wait`]가 쓰는 일의 표시. Linux의 `poll` 번호와 같다.
pub const READABLE: u16 = 0x1;
pub const WRITABLE: u16 = 0x4;
pub const FAILED: u16 = 0x8;

/// 소켓에서 받은 것.
#[derive(Debug, Default)]
pub struct Received {
    pub count: usize,
    pub from: Address,
    /// 딸려 온 글 ([`Socket::attach`]).
    pub letter: Option<Vec<u8>>,
    /// 보낸 이를 덩어리마다 아는 소켓이면 그 사람.
    pub sender: Option<Credentials>,
    /// 버퍼가 작아 잘렸으면 덩어리의 온전한 길이, 아니면 `count` 이하다.
    pub whole: usize,
}

/// 소켓 하나. 어느 것도 기다리지 않는다: 당장 할 수 없으면 `EAGAIN`이다(연결은 `EINPROGRESS`).
/// 선택 사항의 번호는 Linux의 것이다.
pub trait Socket: Send + Sync {
    /// 이 소켓을 쓰는 프로세스를 알린다. 잇거나(`connect`) 연결을 받기 시작하기(`listen`) 전에 부르고, 그때의 것이 상대에게
    /// 보인다 (`SO_PEERCRED`). `name`은 프로그램이 묶으면서 준 경로 그대로다.
    fn present(&self, _me: Credentials, _name: Option<&str>) {}
    /// 이제부터 이 소켓으로 보내는 것은 `me`가 보내는 것이다 (`SCM_CREDENTIALS`). 상대에게 보일 이 소켓의 임자
    /// (`SO_PEERCRED`)는 그대로다.
    fn sign(&self, _me: Credentials) {}
    /// 이름을 붙인다. 파일이 생기는 이름([`Address::Path`])이면 그 파일은 처음부터 `birth`대로다.
    fn bind(&self, address: &Address, birth: Option<Birth>) -> Result<(), Errno>;
    /// 연결을 시작한다. 아직 끝나지 않았으면 `EINPROGRESS`(다시 부르면 `EALREADY`)이고, 쓸 수 있게 되면
    /// 다시 불러 결과를 받는다.
    fn connect(&self, address: &Address) -> Result<(), Errno>;
    fn listen(&self, backlog: i32) -> Result<(), Errno>;
    fn accept(&self) -> Result<(std::sync::Arc<dyn Socket>, Address), Errno>;
    /// `fstat`이 답하는 inode 번호.
    fn inode(&self) -> u64;
    fn send(&self, bytes: &[u8], to: Option<&Address>) -> Result<usize, Errno>;
    /// 받는다. `peek`이면 꺼내지 않고 보기만 한다. 보낸 쪽을 모르면 [`Address::None`]이다.
    fn receive(&self, buffer: &mut [u8], peek: bool) -> Result<(usize, Address), Errno>;
    /// 다음에 보낼 것에 딸려 보낼 글을 적어 둔다 (`SCM_RIGHTS`). 받는 쪽은 그 자리의 것을
    /// 받을 때 [`Socket::receive_with_letter`]로 함께 받는다. 그렇게 할 수 없는 소켓이면 `EINVAL`이다.
    fn attach(&self, _letter: &[u8]) -> Result<(), Errno> {
        Err(Errno::EINVAL)
    }
    /// 받는 쪽이 묻지 않아도 보내는 덩어리마다 보낸 이를 적는가.
    fn signs(&self) -> bool {
        false
    }
    /// 상대도 Linux 프로그램이어서 글을 딸려 보낼 수 있는가.
    fn is_bound_to_ours(&self) -> bool {
        false
    }
    /// [`Socket::attach`]로 적어 둔 것을 무른다 (보내지 못했다). 이미 보냈으면 `false`다.
    fn detach(&self) -> bool {
        false
    }
    /// 받는다. 받은 것에 딸린 글이 있으면 함께 준다. 글이 딸린 것은 앞뒤의 다른 것과 섞어 받지 않는다.
    fn receive_with_letter(&self, buffer: &mut [u8], peek: bool) -> Result<Received, Errno> {
        let (count, from) = self.receive(buffer, peek)?;
        Ok(Received {
            count,
            from,
            ..Received::default()
        })
    }
    /// 한쪽 방향을 닫는다: 0은 받기, 1은 보내기, 2는 둘 다.
    fn shutdown(&self, how: u32) -> Result<(), Errno>;
    fn local(&self) -> Result<Address, Errno>;
    fn peer(&self) -> Result<Address, Errno>;
    fn option(&self, level: u32, name: u32) -> Result<Vec<u8>, Errno>;
    fn set_option(&self, level: u32, name: u32, value: &[u8]) -> Result<(), Errno>;
    /// 지금 할 수 있는 일 ([`READABLE`], [`WRITABLE`], [`FAILED`]).
    fn poll(&self) -> u16;
    /// 기다리지 않고 읽을 수 있는 바이트 수.
    fn pending(&self) -> usize;
    /// 받기(`sending`이 거짓)나 보내기를 기다릴 가장 긴 시간 (`SO_RCVTIMEO`, `SO_SNDTIMEO`).
    fn limit(&self, sending: bool) -> Option<std::time::Duration>;
    /// (도메인, 종류, 프로토콜). Linux의 번호다.
    fn shape(&self) -> (u32, u32, u32);
    /// [`Waiter::wait`]에서 이 소켓을 가리키는 값.
    fn token(&self) -> u64;
    /// 자식 프로세스에게 넘길 때의 모습.
    fn pass(&self) -> Result<Passed, Errno>;
}

/// 프로세스 번호, 사용자, 그룹 (`struct ucred`).
pub type Credentials = [u32; 3];

/// 서로 이어진 소켓 한 쌍.
pub type SocketPair = (std::sync::Arc<dyn Socket>, std::sync::Arc<dyn Socket>);

/// 소켓 여럿을 함께 기다리는 길.
pub trait Waiter: Send + Sync {
    /// ([`Socket::token`], 기다릴 일) 가운데 하나가 되거나 `limit`이 지날 때까지 기다린다.
    fn wait(&self, sockets: &[(u64, u16)], limit: std::time::Duration);
}

/// 만들 자식 프로세스.
pub struct Spawn<'a> {
    pub program: Program<'a>,
    /// 프로그램에게 줄 인자 (프로그램 이름은 빼고).
    pub arguments: &'a [String],
    /// 자식의 환경 변수. 없으면 이 프로세스의 것을 물려준다.
    pub environment: Option<&'a [(String, String)]>,
    /// 자식의 현재 디렉터리 (Linux식 경로).
    pub directory: &'a str,
    /// 자식의 표준 입력, 출력, 오류.
    pub standard: [Option<&'a Passed>; 3],
    /// 그 밖에 자식이 물려받을 것들.
    pub inherit: &'a [Passed],
    /// 자식을 이 프로세스에 묶는다: 이 프로세스가 어떻게든 끝나면 자식도 끝난다 (`execve`의 대리인).
    pub tied: bool,
    /// 터미널을 통째로 내줄 수 있다: 이 프로세스의 그룹과, 밖에 알려진 번호. 표준 입출력이 모두 터미널이고
    /// 이 프로세스가 터미널의 앞쪽 작업일 때만 준다. 글쇠를 이쪽에서 먼저 받아 전해 주므로, 키보드를 읽는
    /// Windows 프로그램도 Ctrl+Z로 멈출 수 있다.
    pub terminal: Option<(u32, u32)>,
}

pub enum Program<'a> {
    /// 이 번역기를 한 번 더 띄운다 (Linux 프로그램 실행, `fork`).
    Translator,
    /// Windows 프로그램 (Linux식 경로).
    Windows(&'a str),
}

/// 이 프로세스가 만든 자식들. 기다리는 동안 커널을 잡고 있지 않도록 따로 둔다.
pub trait Children: Send + Sync {
    /// 끝난 자식 하나를 거둔다: (번호, 종료 코드). `id`가 없으면 아무 자식이나 본다. `block`이면 끝날 때까지
    /// 기다리고, 아니면 아직 끝난 것이 없을 때 `None`이다. 볼 자식이 없으면 `ECHILD`다.
    fn reap(&self, id: Option<u32>, block: bool) -> Result<Option<(u32, i32)>, Errno>;
    /// 자식을 강제로 끝낸다. 종료 코드는 `status`가 된다.
    fn kill(&self, id: u32, status: i32) -> Result<(), Errno>;
    fn has(&self, id: u32) -> bool;
    /// 지금 있는 자식들의 번호.
    fn all(&self) -> Vec<u32>;
    /// 자식(`id`가 없으면 아무 자식) 하나가 끝나거나 `limit`이 지날 때까지 기다린다. 거두지는 않는다.
    fn pause(&self, id: Option<u32>, limit: std::time::Duration);
    /// 그 자식이 끝나면 `gone`을 종료 코드와 함께 부른다 (다른 스레드에서). 거두지는 않는다.
    fn watch(&self, id: u32, gone: Box<dyn FnOnce(i32) + Send>);
    /// 끝난 자식 하나를 거두지 않고 본다: (번호, 종료 코드). `among`에 든 것만 본다.
    fn ended(&self, among: &[u32]) -> Option<(u32, i32)>;
    /// 자식이 쓴 CPU 시간 (사용자, 커널). 100나노초.
    fn usage(&self, id: u32) -> (u64, u64);
    /// 자식들을 프로세스 `heir`에게 건넨다: 번호와, 그 프로세스 안에서의 핸들.
    fn bequeath(&self, heir: u32) -> Vec<(u32, u64)>;
    /// `execve`로 이어질 프로세스가 물려받을 자식들: 번호와, 물려줄 수 있는 핸들.
    fn pass(&self) -> Vec<(u32, u64)>;
    /// 다른 프로세스가 건넨 자식을 받는다. 핸들이 0이면 번호로 찾는다. 받지 못했으면 `false`다.
    fn adopt(&self, id: u32, handle: u64) -> bool;
}

/// 우편함의 신호 자리에 얹는 비트: 열어 둔 파일들을 알려 달라는 물음이다. 아래 비트들은 물음의 번호다.
pub const ASKED: u32 = 0x2000_0000;
/// [`ASKED`]와 함께: 열어 둔 파일을 묻는 것이 아니라, 붙인 파일을 잠시 떼어 달라는 부탁이다 ([`Memory::shed`]).
pub const SHED: u32 = 0x1_0000;

/// 터미널 번호 자리의 값: 이 쉘이 도는 Windows 콘솔.
pub const CONSOLE: u32 = u32::MAX;

/// 돌고 있는 Linux 프로세스 하나.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Member {
    pub process: u32,
    /// 부모가 아는 번호. `execve`로 새 프로세스에서 돌게 되어도 그대로다.
    pub known_as: u32,
    pub parent: u32,
    pub group: u32,
    pub session: u32,
    /// 제어 터미널의 번호. 없으면 0이고 Windows 콘솔이면 [`CONSOLE`]이다.
    pub terminal: u32,
    pub user: u32,
}

impl Member {
    /// 세션의 우두머리인가.
    pub fn leads(&self) -> bool {
        self.session == self.process || self.session == self.known_as
    }

    /// `target`에게 `signal`을 보낼 수 있는가: `root`이거나 같은 사용자다. 같은 세션이면 다시 돌리는 신호도 된다.
    pub fn may_signal(&self, target: &Self, signal: u32) -> bool {
        const SIGCONT: u32 = 18;
        self.user == zacosh_kernel::domain::account::ROOT
            || self.user == target.user
            || signal == SIGCONT && self.session == target.session
    }

    /// 제어 터미널이 번역 계층이 만든 것인가.
    pub fn has_pseudo(&self) -> bool {
        self.terminal != 0 && self.terminal != CONSOLE
    }
}

/// 번역 계층이 만든 터미널 하나의 손잡이. 이것을 쥐고 있어도 터미널을 연 것으로 치지 않는다.
pub trait Terminal: Send + Sync {
    fn number(&self) -> u32;
    fn is_master(&self) -> bool;
    fn state(&self) -> Option<super::terminal::State>;
    /// 터미널을 쥐고 일한다.
    fn change(&self, work: &mut dyn FnMut(&mut super::terminal::Line<'_>)) -> Result<(), Errno>;
}

/// 스스로 멈추는 일 하나 ([`Courier::prepare_stop`]).
pub trait Rest: Send + Sync {
    /// 깨운다. 아직 자지 않았으면 자지 않고 지나간다.
    fn wake(&self);
    /// 이 프로세스가 띄운 것들과 이 프로세스를 멈추고, 깨울 때까지 잔다.
    fn sleep(&self);
}

/// 다른 프로세스에게 신호를 보내는 길.
pub trait Courier: Send + Sync {
    /// 그 프로세스가 Linux 프로그램이 아니면(받는 곳이 없으면) `false`다. 신호 0은 받는 곳이 있는지만 본다.
    fn signal(&self, process: u32, signal: u32) -> bool;

    /// [`Courier::signal`]처럼 보내되 딸린 정보까지 보낸다.
    fn send(&self, process: u32, signal: u32, _info: &Info) -> bool {
        self.signal(process, signal)
    }

    // ---- 작업 제어 ----

    /// 돌고 있는 Linux 프로세스의 명부에 이름을 올린다. 그사이 부모가 고친 것이 있으면 고친 것을 돌려준다.
    fn join(&self, member: Member) -> Member {
        member
    }

    /// 명부에서 그 번호(부모가 아는 번호여도 된다)의 프로세스를 찾는다.
    fn member(&self, _process: u32) -> Option<Member> {
        None
    }

    fn change(&self, _process: u32, _work: &mut dyn FnMut(&mut Member)) {}

    /// 그룹 `group`이 든 세션. 그런 그룹이 없으면 `None`이다.
    fn session_of(&self, _group: u32) -> Option<u32> {
        None
    }

    /// 프로세스가 끝난다. 부모가 거둘 때까지는 이름이 남는다. `usage`는 저와 거둔 자식들이 쓴 CPU 시간이다.
    fn depart(&self, _process: u32, _usage: (u64, u64)) {}

    /// 거두지 않은 자식까지, 그 프로세스가 든 그룹.
    fn group_of(&self, _known_as: u32) -> Option<u32> {
        None
    }

    /// 끝난 자식이 적어 둔 CPU 시간 (사용자, 커널). 100나노초.
    fn usage_of(&self, _known_as: u32) -> Option<(u64, u64)> {
        None
    }

    /// 지금의 부모. 부모가 먼저 끝났으면 고아를 거두는 이(없으면 1번)다. 명부에 없으면 `None`이다.
    fn parent_of(&self, _process: u32) -> Option<u32> {
        None
    }

    /// 고아가 된 자손을 거둘 것인가를 정한다 (`PR_SET_CHILD_SUBREAPER`). `None`이면 묻기만 한다.
    fn reaps(&self, _process: u32, _wanted: Option<bool>) -> bool {
        false
    }

    /// 그 프로세스가 끝나면 자식들을 거둘 프로세스 (Windows의 번호). 1번이 거둘 것이면 `None`이다.
    fn heir_of(&self, _process: u32) -> Option<u32> {
        None
    }

    /// 거둘 이에게 건넨 자식들의 핸들을 적어 둔다.
    fn leave_handles(&self, _handles: &[(u32, u64)]) {}

    /// 자손을 거두는 프로세스에게 새로 맡겨진 자식들: 번호와 [`Children::bequeath`]가 건넨 핸들.
    fn take_orphans(&self, _process: u32) -> Vec<(u32, u64)> {
        Vec::new()
    }

    /// 프로세스가 끝나면 `gone`을 부른다 (다른 스레드에서). 이미 없으면 부르지 않는다.
    fn watch(&self, _process: u32, _gone: Box<dyn FnOnce() + Send>) {}

    /// 돌고 있는 Linux 프로세스들.
    fn members(&self) -> Vec<Member> {
        Vec::new()
    }

    /// 부모가 끝난 자식을 거뒀다.
    fn bury(&self, _known_as: u32) {}

    /// 명부에 있는 프로세스에게 신호를 보낸다. 멈춰 있어도 전해진다.
    fn deliver(&self, _process: u32, _signal: u32, _info: &Info) -> bool {
        false
    }

    /// 그룹의 모두에게(`except`는 빼고) 신호를 보낸다. `sender`가 보내는 것이면 보낼 수 있는 것에게만 가고
    /// ([`Member::may_signal`]), 커널이 내는 것(터미널, 고아가 된 그룹)이면 `None`이다. 보낸 것이 없으면 까닭이 `Err`이다:
    /// 보낼 수 있는 것이 없으면 `EPERM`, 그룹이 비었으면 `ESRCH`.
    fn signal_group(
        &self,
        _group: u32,
        _signal: u32,
        _info: &Info,
        _except: u32,
        _sender: Option<&Member>,
    ) -> Result<(), Errno> {
        Err(Errno::ESRCH)
    }

    /// 명부에 없는 프로세스 `target`에 `me`가 신호를 보내도 되는가. 쉘과 그 도구는 저를 띄운 사용자의 것이다.
    fn may_reach(&self, _me: &Member, _target: u32, _signal: u32) -> Result<(), Errno> {
        Ok(())
    }

    /// 명부에는 없지만 지금 도는 쉘이나 그 도구인가.
    fn is_shell(&self, _process: u32) -> bool {
        false
    }

    /// 다른 루트 폴더에서 도는 Linux 프로세스인가. 이 컴퓨터에는 없는 것이다.
    fn is_stranger(&self, _process: u32) -> bool {
        false
    }

    /// 짧은 이름을 짓는다 (`PR_SET_NAME`). 뒤는 0으로 채운다.
    fn rename(&self, _process: u32, _name: [u8; 16]) {}

    /// 스스로 이름을 지은 프로세스들.
    fn names(&self) -> Vec<(u32, String)> {
        Vec::new()
    }

    /// `execve`로 바뀌는 중인 프로세스에게 온 신호를 명부에 남긴다. 새 프로그램이 [`Courier::take_pending`]으로 꺼낸다.
    fn leave(&self, _process: u32, _signal: u32, _info: &Info) {}

    /// 멈춰 있는 동안 온 신호들을 꺼낸다 과, 알면 딸린 정보.
    fn take_pending(&self, _process: u32) -> Vec<(u32, Option<Info>)> {
        Vec::new()
    }

    /// 다른 Linux 프로세스가 열어 둔 파일들: 번호와 가리키는 것. 답이 없으면 `None`이다.
    fn files_of(&self, _process: u32) -> Option<Vec<(u32, String)>> {
        None
    }

    /// 프로세스 `asker`의 물음 `question`에 [`Courier::files_of`]의 답을 준다.
    fn answer(&self, _asker: u32, _question: u32, _files: &[(u32, String)]) {}

    /// 다른 Linux 프로세스들에게 파일 `identity`를 붙인 것을 잠시 떼어 달라고 하고, 뗄 때까지 기다린다.
    fn shed_elsewhere(&self, _identity: (u64, u64)) {}

    /// 프로세스 `asker`가 떼어 달라고 한 파일.
    fn shed_question(&self, _asker: u32, _question: u32) -> Option<(u64, u64)> {
        None
    }

    /// 세션의 모두가 터미널을 잃는다.
    fn forget_terminal(&self, _session: u32, _terminal: u32) {}

    /// 터미널이 낸 신호로 그 프로세스가 멈춰도 되는가: 다시 돌릴 이가 있는가.
    fn may_stop(&self, _process: u32) -> bool {
        self.foreground().is_some()
    }

    /// 이 프로세스가 `signal`로 멈춘다: 부모(`parent`)가 `known_as`라는 번호로 아는 프로세스가 멈췄다고
    /// 적고, 부모에게 알리고, 이 프로세스가 띄운 것들과 이 프로세스를 멈춘다. 누가 다시 돌리면 돌아온다.
    /// 멈춘 동안에는 물음에 답하지 못하므로, 열어 둔 파일들(`files`)을 다른 프로세스가 볼 수 있게 내놓고 멈춘다.
    fn stop_self(
        &self,
        _rest: &dyn Rest,
        _known_as: u32,
        _signal: u32,
        _parent: u32,
        _files: &[(u32, String)],
    ) {
    }

    /// `known_as`라는 번호로 알려진 이 프로세스가 멈출 채비를 한다. 멈출 수 없으면 `None`이다.
    fn prepare_stop(&self, _known_as: u32) -> Option<std::sync::Arc<dyn Rest>> {
        None
    }

    /// 신호를 받지 못하는 프로세스(Windows 프로그램)와 그것이 띄운 것들을 멈춘다. 멈춘 것은 `known_as`라는
    /// 번호로 적는다.
    fn stop(&self, _process: u32, _known_as: u32, _signal: u32) {}

    /// 멈춘 프로세스와 그것이 띄운 것들을 다시 돌린다. 멈춰 있지 않았으면 아무 일도 없다.
    fn resume(&self, _process: u32) {}

    /// 그 프로세스가 멈춰 있으면 멈춘 신호.
    fn stopped(&self, _process: u32) -> Option<u32> {
        None
    }

    /// 자식을 기다리는 부모가 묻는 [`Courier::stopped`]. 멈춘 자식이 이 프로세스가 끝난 뒤에 홀로 남지 않게 묶어 둔다. 자식이
    /// 아닌 것을 이것으로 물으면, 묻고 끝난 프로세스가 남의 멈춘 프로그램까지 끝내게 된다.
    fn stopped_child(&self, process: u32) -> Option<u32> {
        self.stopped(process)
    }

    /// 터미널의 앞쪽에 있는 프로세스 그룹과 그렇게 정한 쉘. 작업 제어를 하는 쉘이 없으면 `None`이다.
    fn foreground(&self) -> Option<(u32, u32)> {
        None
    }

    /// 터미널의 앞쪽을 정한다 (`tcsetpgrp`).
    fn set_foreground(&self, _group: u32, _shell: u32) {}
}

/// 프로세스 밖에서 오는 일.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outside {
    /// 다른 프로세스가 보낸 신호.
    Signal {
        signal: u32,
        sender: u32,
        /// 딸린 정보. 쉘이 보낸 것에는 없다.
        info: Option<Info>,
    },
    /// 터미널에서 Ctrl+C.
    Interrupt,
    /// 터미널에서 Ctrl+Break.
    Quit,
    /// 터미널이 닫혔다.
    HangUp,
    /// 터미널 창의 크기가 바뀌었다.
    Resize,
}

pub use zacosh_kernel::domain::mounts::Mount;
pub use zacosh_kernel::domain::procfs::{Machine, Running};

/// 디렉터리의 한 항목.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
    pub inode: u64,
}

/// 파일을 잠그지 않고 그 파일에 일이 생기기를 기다리는 손잡이.
pub trait Pause: Send {
    /// 읽을 것이 생기거나(`writing`이면 쓸 자리가 나거나) `limit`이 지날 때까지 기다린다. 까닭 없이 깰 수 있다.
    fn wait(&self, writing: bool, limit: std::time::Duration);
}

/// 열린 파일 하나.
pub trait File {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Errno>;
    /// 기다리지 않고 읽는다. 읽을 것이 없으면 `EAGAIN`이다. 읽을 것이 있는지 본 뒤에 부르는데, 그사이 다른 프로세스가 가져가도
    /// 기다리지 않아야 하는 파일만 따로 둔다.
    fn read_now(&mut self, buffer: &mut [u8]) -> Result<usize, Errno> {
        self.read(buffer)
    }
    fn write(&mut self, bytes: &[u8]) -> Result<usize, Errno>;
    /// 기다리지 않고 쓸 수 있는 만큼만 쓴다. 하나도 못 쓰면 `EAGAIN`이다.
    fn write_now(&mut self, bytes: &[u8]) -> Result<usize, Errno> {
        self.write(bytes)
    }
    /// 파이프면 담을 수 있는 바이트 수 (`F_GETPIPE_SZ`).
    fn capacity(&mut self) -> Option<u32> {
        None
    }
    fn seek(&mut self, offset: i64, whence: Whence) -> Result<u64, Errno>;
    /// 파일 위치를 바꾸지 않고 `offset`에서 읽는다.
    fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> Result<usize, Errno>;
    /// 그때그때 만들어 보여 주는 파일(`/proc/stat`)을 이미 읽고 나서 처음(`offset`, 없으면 지금 위치)부터
    /// 다시 읽으려 하면 그 경로. Linux는 그럴 때마다 내용을 새로 만든다.
    fn stale(&self, _offset: Option<u64>) -> Option<String> {
        None
    }
    /// 새로 만든 내용을 받는다 ([`File::stale`]).
    fn renew(&mut self, _bytes: Vec<u8>) {}
    fn write_at(&mut self, offset: u64, bytes: &[u8]) -> Result<usize, Errno>;
    fn status(&mut self) -> Result<Status, Errno>;
    /// [`File::status`]이되 권한은 맞지 않아도 된다: 파일에 적힌 것([`File::marks`])을 부르는 쪽이 안다.
    fn status_but_mode(&mut self) -> Result<Status, Errno> {
        self.status()
    }
    /// 파일의 종류만. 연 뒤로 바뀌지 않으므로 [`File::status`]보다 빨리 답할 수 있다.
    fn kind(&mut self) -> Result<Kind, Errno> {
        Ok(self.status()?.kind)
    }
    fn is_terminal(&self) -> bool;
    /// 지금 읽거나 쓰면 멈추지 않는가 (`poll`). 보통 파일은 언제나 그렇다.
    fn ready(&mut self) -> Ready {
        Ready {
            read: true,
            write: true,
        }
    }
    /// 읽기와 쓰기가 기다리지 않는가: 당장 할 수 없으면 `EAGAIN`을 주고, 될 때는 [`File::ready`]로 안다.
    /// 그런 파일은 번역 계층이 기다려 준다.
    fn polls(&self) -> bool {
        false
    }
    /// 상대가 없어졌다는 표시: `POLLHUP`(0x10), `POLLERR`(0x8).
    fn hang_up(&mut self) -> u16 {
        0
    }
    /// 읽기와 쓰기가 기다리지 않고 `EAGAIN`을 주는 파일(FIFO)이면, 기다리는 손잡이.
    fn pause(&self) -> Option<Box<dyn Pause>> {
        None
    }
    /// 읽지 않고 남은 바이트 수 (`FIONREAD`). 셀 수 없는 파일이면 `ENOTTY`다.
    fn unread(&mut self) -> Result<u32, Errno> {
        Err(Errno::ENOTTY)
    }
    /// 여는 일이 끝났는가. FIFO는 상대 쪽이 열릴 때까지 끝나지 않는다.
    fn is_met(&self) -> bool {
        true
    }
    /// `signalfd`면 그것으로 읽는 신호들.
    fn signals(&self) -> Option<std::sync::Arc<std::sync::atomic::AtomicU64>> {
        None
    }
    /// 번역 계층이 만든 터미널이면 그 손잡이.
    fn terminal(&self) -> Option<std::sync::Arc<dyn Terminal>> {
        None
    }
    /// 이 파일을 자식 프로세스에게 넘길 때의 모습. 넘길 수 없는 것이면 `EBADF`다.
    fn pass(&self) -> Result<Passed, Errno>;
    /// 읽을 것이 새로 생길 때마다 달라지는 수 (`eventfd`에 쓴 횟수). 가장자리 방식의 `epoll`은 읽을 것이
    /// 남아 있어도 이것이 달라지면 새 일로 알린다. 그런 것이 없는 파일은 늘 0이다.
    fn edges(&self) -> u64 {
        0
    }
    /// 읽기나 쓰기가 오래 멈춰 있을 수 있는가 (터미널, 파이프). 그런 파일은 다른 스레드를 막지 않게 다룬다.
    fn may_block(&self) -> bool {
        false
    }
    /// 터미널이면 (줄 수, 칸 수).
    fn terminal_size(&self) -> Option<(u16, u16)>;
    /// 터미널이면 입력을 받는 방식: (줄 단위로 받는가, 메아리를 보여 주는가, Ctrl+C를 신호로 받는가).
    fn terminal_style(&self) -> Option<(bool, bool, bool)> {
        None
    }
    /// 터미널이 입력을 받는 방식을 바꾼다. 터미널이 아니면 아무 일도 하지 않는다.
    fn set_terminal_style(&mut self, _line: bool, _echo: bool, _signals: bool) {}
    /// 이 터미널에 마지막으로 정해 둔 설정(`termios` 36바이트). 어느 프로그램이 정했든 터미널에 남는다.
    /// 그 뒤에 누가 터미널을 다르게 바꿔 놓았으면 `None`이다.
    fn terminal_settings(&self) -> Option<Vec<u8>> {
        None
    }
    /// 지금의 터미널 상태에 딸린 설정으로 적어 둔다. [`File::set_terminal_style`] 뒤에 부른다.
    fn remember_terminal_settings(&mut self, _settings: &[u8]) {}
    /// 디렉터리면 그 안의 항목들 (`.`과 `..` 포함).
    fn entries(&mut self) -> Result<Vec<Entry>, Errno>;
    fn truncate(&mut self, length: u64) -> Result<(), Errno>;
    /// 쓴 것을 디스크까지 내린다 (`fsync`). 그럴 수 없는 것(파이프, 장치)이면 `EINVAL`이다.
    fn sync(&mut self) -> Result<(), Errno> {
        Err(Errno::EINVAL)
    }
    /// 이제부터 쓸 때마다 디스크까지 내린다 (`O_SYNC`, `O_DSYNC`).
    fn set_synchronous(&mut self) {}
    /// 연 파일 자신에 적힌 주인, 그룹, `st_mode`. 이름이 바뀌거나 지워진 뒤에도 맞다. 적히지 않았으면 `None`이다.
    fn marks(&self) -> Option<(u32, u32, u32)> {
        None
    }
    /// [`File::marks`]와 같되 적히지 않은 것도 알린다 (주인, 그룹, `st_mode`). 장치처럼 적어 둘 수 없는 것이면 `None`이고,
    /// 그사이에 지워진 파일이면 [`Errno::ENOENT`]다. 지워진 뒤에도 [`File::marks`]가 답할 수 있게 기억해 둔다.
    fn recorded(&mut self) -> Result<Option<Recorded>, Errno> {
        Ok(None)
    }
    /// 연 디스크의 파일. 그것이 정말 있는 곳을 물을 때 쓴다.
    fn on_disk(&self) -> Option<&std::fs::File> {
        None
    }
    /// 연 파일 자신에 적는다. 적을 수 없으면 `false`다.
    fn set_marks(&mut self, _user: u32, _group: u32, _mode: u32) -> bool {
        false
    }
    /// 봉인할 수 있는 파일(`memfd_create`)이면 그 봉인.
    fn seals(&self) -> Option<u32> {
        None
    }
    fn set_seals(&mut self, _seals: u32) -> Result<(), Errno> {
        Err(Errno::EINVAL)
    }
    /// 봉인할 수 있는 파일을 다시 연 것이다: 고칠 때마다 봉인을 본다.
    fn mind_seals(&mut self) {}
    /// 메모리에 붙일 수 있는 파일이면 그 손잡이.
    fn backing(&self) -> Option<Backing> {
        None
    }
    /// `offset`부터 처음 만나는, 내용이 있는 자리(`hole`이면 구멍)로 옮긴다 (`SEEK_DATA`, `SEEK_HOLE`).
    fn seek_extent(&mut self, _offset: i64, _hole: bool) -> Result<u64, Errno> {
        self.seek(0, Whence::Current)?;
        Err(Errno::EINVAL)
    }
    /// 디스크의 자리를 잡거나 비운다. `keep`이면 파일의 길이를 바꾸지 않는다. 보통 파일만 할 수 있다.
    fn allocate(
        &mut self,
        _how: Allocate,
        _keep: bool,
        _from: u64,
        _end: u64,
    ) -> Result<(), Errno> {
        Err(Errno::ENODEV)
    }
    /// 같은 것을 새로 연다 (`/proc/self/fd/3`을 여는 것): 자리와 깃발을 나눠 쓰지 않는다. `EBADF`면 이쪽 끝으로는
    /// 그렇게 열 수 없는 파이프다. 소켓처럼 이름으로 열 수 없는 것은 `ENXIO`다.
    fn again(&self, _options: Open) -> Result<Box<dyn File + Send>, Errno> {
        Err(Errno::ENXIO)
    }
    /// 쓸 때마다 끝에 덧붙일 것인가 (`F_SETFL`의 `O_APPEND`).
    fn set_append(&mut self, _on: bool) {}
    /// 디스크의 파일이면 지금 그 파일의 경로. 지워졌으면 `Some(None)`이고, 디스크의 파일이 아니면 `None`이다.
    fn whereabouts(&self) -> Option<Option<String>> {
        None
    }
    /// 보통 파일이면 그 파일이 누구인지 알려 주는 수 둘. 어느 이름으로, 어느 프로세스가 열어도 같다.
    /// 여러 프로세스가 같은 파일을 메모리에 붙여 함께 볼 때 쓴다.
    fn identity(&self) -> Option<(u64, u64)> {
        None
    }
    /// 이 열린 파일이 쥔 잠금에 적을 번호 (`flock`, `F_OFD_SETLK`). 잠글 수 없는 것이면 `None`이다.
    fn lock_owner(&self) -> Option<u64> {
        None
    }
}

/// 물려받은 표준 입출력 하나.
pub struct Stream {
    pub file: Box<dyn File + Send>,
    /// 파일이나 장치면 그 경로. 아니면 빈 글이다.
    pub path: String,
    /// 열린 방식 (`O_WRONLY`, `O_APPEND` 등).
    pub flags: u64,
}

/// 파이프의 두 끝: (읽는 쪽, 쓰는 쪽).
pub type Ends = (Box<dyn File + Send>, Box<dyn File + Send>);

/// 손님이 보는 바깥 세상. 경로는 모두 `/`로 시작하는 Linux식 절대 경로다.
pub trait Host {
    fn open(
        &mut self,
        path: &str,
        options: Open,
        permissions: u32,
    ) -> Result<Box<dyn File + Send>, Errno>;
    /// 파일을 새로 만들어 연다. 그 이름이 있으면 언제나 [`Errno::EEXIST`]다. 주인과 권한은 만들 때부터 적혀 있다.
    fn create(
        &mut self,
        path: &str,
        options: Open,
        birth: Birth,
    ) -> Result<Box<dyn File + Send>, Errno>;
    /// 그 이름에 파일이 없어도 열면 지어낸 내용이 나오는가 (`/etc/resolv.conf`).
    fn makes_up(&self, _path: &str) -> bool {
        false
    }
    /// 컴퓨터가 켜진 때 (1970년부터의 초). 장치 파일과 `/proc`의 시각으로 보인다.
    fn booted(&self) -> i64 {
        0
    }
    /// 물려받은 표준 입출력 (0, 1, 2).
    fn standard(&mut self, number: u32) -> Stream;
    /// 쉘이 넘겨준 3번부터의 파일들. 핸들이 이 프로세스가 물려받은 것이 아니면 하나도 받지 않고, 다룰 수 없는 종류면
    /// 그것만 뺀다.
    fn lent(&mut self, _lent: &[super::lent::Lent]) -> Vec<(u32, Stream)> {
        Vec::new()
    }
    /// 가상 터미널 안에서 Windows 프로그램(쉘 등)을 거쳐 떴으면 그 터미널과 세션, 그룹이 든 것.
    fn launched_in(&mut self) -> Option<Member> {
        None
    }
    /// 손님이 표준 입출력 `number`를 닫거나 다른 것으로 바꿨다: 이 프로세스가 물려받은 파이프나 파일을 따로 쥐고 있지 않게
    /// 한다. 쥐고 있으면 저쪽은 이 프로세스가 끝날 때까지 끝(EOF)을 보지 못한다.
    fn let_go(&mut self, _number: u32) {}
    fn status(&mut self, path: &str, follow: bool) -> Result<Status, Errno>;
    fn read_link(&mut self, path: &str) -> Result<String, Errno>;
    fn unlink(&mut self, path: &str) -> Result<(), Errno>;
    /// `birth`가 있으면 주인과 권한은 만들 때부터 적혀 있다.
    fn make_directory(&mut self, path: &str, birth: Option<Birth>) -> Result<(), Errno>;
    fn remove_directory(&mut self, path: &str) -> Result<(), Errno>;
    fn rename(&mut self, from: &str, to: &str) -> Result<(), Errno>;
    /// `link` 자리에 `target`을 가리키는 심볼릭 링크를 만든다. `target`은 프로그램이 적은 그대로다
    /// (`/`로 시작하지 않으면 링크가 놓인 디렉터리에서 본 상대 경로다). `owner`는 링크의 주인과 그룹이다.
    fn symbolic_link(&mut self, target: &str, link: &str, owner: (u32, u32)) -> Result<(), Errno>;
    /// 그 이름이 무엇인가. 링크면 링크다. 상태를 다 알아보는 것보다 싸다: 이름의 수를 세지 않는다.
    fn kind(&mut self, path: &str) -> Result<Kind, Errno> {
        self.status(path, false).map(|status| status.kind)
    }
    /// 링크를 모두 푼 경로 `path`가, 링크로는 가지 못하게 막은 Windows의 폴더인가.
    fn is_guarded(&mut self, _path: &str) -> bool {
        false
    }
    /// 링크 `link`에 적을 글 `target`을 Windows가 제 경로로 읽으면 그런 폴더인가.
    fn names_guarded(&mut self, _target: &str, _link: &str) -> bool {
        false
    }
    /// 디렉터리 `path` 안(아래까지)에 있다고 적힌 링크들과 그것이 가리키는 곳.
    fn links_below(&mut self, _path: &str) -> Vec<(String, String)> {
        Vec::new()
    }
    /// 링크 `path` 자신에 적힌 주인과 그룹. 적혀 있지 않으면 `None`이다.
    fn link_owner(&mut self, _path: &str) -> Option<(u32, u32)> {
        None
    }
    /// 링크 자신의 주인과 그룹을 적는다. 적을 곳이 없으면 `false`다: 그러면 파일에 적는다.
    fn set_link_owner(&mut self, _path: &str, _owner: (u32, u32)) -> bool {
        false
    }
    /// 이름 붙은 파이프나 소켓이 있는 자리를 만든다. 처음부터 `birth`대로다.
    fn make_node(&mut self, _path: &str, _kind: Kind, _birth: Birth) -> Result<(), Errno> {
        Err(Errno::EPERM)
    }
    /// 이름 붙은 파이프를 연다. 상대를 기다리지는 않는다 ([`File::is_met`]). `needs_reader`면 읽는 쪽이 없을 때
    /// `ENXIO`다.
    fn open_fifo(
        &mut self,
        _path: &str,
        _read: bool,
        _write: bool,
        _needs_reader: bool,
    ) -> Result<Box<dyn File + Send>, Errno> {
        Err(Errno::ENXIO)
    }
    /// 어느 프로세스든 쥐고 있는 파이프를 번호로 찾아 연다.
    fn open_pipe(
        &mut self,
        _number: u64,
        _read: bool,
        _write: bool,
    ) -> Result<Box<dyn File + Send>, Errno> {
        Err(Errno::ENXIO)
    }
    /// 새 가상 터미널을 만들고 그 주인 쪽을 연다 (`/dev/ptmx`).
    fn open_master(&mut self, _user: u32) -> Result<Box<dyn File + Send>, Errno> {
        Err(Errno::ENXIO)
    }
    /// 가상 터미널의 프로그램 쪽을 연다.
    fn open_slave(&mut self, _number: u32) -> Result<Box<dyn File + Send>, Errno> {
        Err(Errno::ENOENT)
    }
    /// 번호로 찾은 가상 터미널.
    fn terminal(&mut self, _number: u32) -> Option<std::sync::Arc<dyn Terminal>> {
        None
    }
    fn terminal_status(&mut self, _number: u32) -> Option<Status> {
        None
    }
    /// 지금 있는 가상 터미널들의 번호.
    fn terminals(&mut self) -> Vec<u32> {
        Vec::new()
    }
    /// 세션 `session`의 우두머리로서, 그 터미널의 주인이 갑자기 사라지는지 지켜본다.
    fn guard_terminal(&mut self, _number: u32, _session: u32) {}
    /// 두 이름을 한 번에 맞바꾼다. 그럴 수 없으면 `false`이고 아무것도 바뀌지 않았다.
    fn exchange(&mut self, _one: &str, _two: &str, _aside: &str) -> bool {
        false
    }
    /// 디렉터리 `path`에 놓인 것들의 목록(`listed`)을 Linux에서 보일 목록으로 고친다: 링크를 대신해 놓은 것은 링크로,
    /// 아무것도 놓지 못한 링크도 넣고, `/usr/bin`이면 겹쳐 보여 주는 두 폴더의 것을 모은다.
    fn complete(&mut self, _path: &str, listed: Vec<Entry>) -> Vec<Entry> {
        listed
    }
    /// `path`에 링크가 있다고 적혀 있지만 정말인지 알 수 없으면(예전 방식의 기록이고 놓인 것이 없다) 그 기록을
    /// 버리고 `true`를 준다. 그 이름을 새로 만들려 할 때 부른다.
    fn drop_doubtful_link(&mut self, _path: &str) -> bool {
        false
    }
    /// 링크 `from` 자체에 이름 `to`를 더 붙인다. 가리키는 곳은 보지 않는다.
    fn link_again(&mut self, from: &str, to: &str) -> Result<(), Errno> {
        let target = self.read_link(from)?;
        self.symbolic_link(&target, to, (0, 0))
    }
    /// `from`과 같은 파일을 가리키는 이름 `to`를 만든다.
    fn hard_link(&mut self, from: &str, to: &str) -> Result<(), Errno>;
    /// 1970년부터의 초와 나노초.
    fn real_time(&self) -> (i64, u32);
    /// 이 프로세스를 띄운 프로세스의 Windows 번호.
    fn parent(&self) -> Option<u32> {
        None
    }
    /// 이 프로세스가 쓴 CPU 시간 (사용자, 커널). 100나노초.
    fn usage(&self) -> (u64, u64) {
        (0, 0)
    }
    /// 이 스레드가 쓴 CPU 시간.
    fn thread_usage(&self) -> (u64, u64) {
        (0, 0)
    }
    /// 멈추지 않고 흐르는 시계.
    fn monotonic(&self) -> (i64, u32);
    fn random(&mut self, buffer: &mut [u8]);
    fn host_name(&self) -> String;
    /// 쓸 수 있는 CPU의 수.
    fn processors(&self) -> u32;
    /// 지금 돌고 있는 프로세서의 번호.
    fn processor(&self) -> u32 {
        0
    }
    /// 손님 프로세스를 끝낸다.
    fn exit(&mut self, status: i32) -> !;
    /// 파일의 접근 시각과 수정 시각(초와 나노초)을 바꾼다. `None`인 쪽은 그대로 둔다.
    /// `follow`가 아니면 링크 자체의 시각을 바꾼다.
    fn set_times(
        &mut self,
        _path: &str,
        _accessed: Option<(i64, u32)>,
        _modified: Option<(i64, u32)>,
        _follow: bool,
    ) -> Result<(), Errno> {
        Err(Errno::ENOSYS)
    }
    /// 이름이 `name`인, 여러 프로세스가 함께 쓰는 신호. 만들 수 없으면 `None`이다.
    fn shared_signal(&mut self, _name: &str) -> Option<std::sync::Arc<dyn Signal>> {
        None
    }
    /// 파이프를 만든다: (읽는 쪽, 쓰는 쪽).
    fn pipe(&mut self, owner: u32) -> Result<Ends, Errno>;
    /// 부모가 넘겨준 파일을 되살린다.
    fn adopt(&mut self, passed: &Passed) -> Result<Box<dyn File + Send>, Errno>;
    /// 넘기려고 복제해 둔 핸들을 닫는다.
    fn release(&mut self, passed: &Passed);
    /// 프로세스 `sender`가 넘기려고 복제해 둔 것을 이 프로세스로 가져온다. 그쪽의 것은 닫힌다.
    /// 돌려준 것은 [`Host::adopt`]나 [`Host::adopt_socket`]에 넘긴다.
    fn claim(&mut self, _sender: u32, _passed: &Passed) -> Result<Passed, Errno> {
        Err(Errno::ENOSYS)
    }
    /// 자식 프로세스를 만들고 그 번호를 돌려준다. 자식은 [`Host::children`]에 들어간다.
    fn spawn(&mut self, request: &Spawn<'_>) -> Result<u32, Errno>;
    fn children(&self) -> std::sync::Arc<dyn Children>;
    /// 다른 프로세스의 메모리를 읽는다 (부모가 남겨 둔 인계 자료).
    fn read_foreign(&mut self, process: u32, address: u64, length: usize)
    -> Result<Vec<u8>, Errno>;
    /// 다른 프로세스에게 신호를 보내는 길.
    /// 모든 프로세스의 파일 잠금이 든 표를 쥐고 `work`를 한다.
    fn locks(&self, _work: &mut dyn FnMut(&mut Vec<Lock>)) -> Result<(), Errno> {
        Err(Errno::ENOLCK)
    }
    /// 잠금을 쥔 쪽이 아직 있는가.
    fn is_lock_owner(&self, _owner: u64) -> bool {
        true
    }
    /// 이 프로세스가 쥔 잠금에 적을 번호 (`F_SETLK`). `execve`를 해도 이어진다.
    fn lock_owner(&mut self) -> Option<u64> {
        None
    }
    /// `execve`로 잠금을 넘긴다: 번호와 핸들. 잠근 적이 없으면 둘 다 0이다.
    fn pass_lock_owner(&self) -> (u64, u64) {
        (0, 0)
    }
    fn adopt_lock_owner(&mut self, _keeper: (u64, u64)) {}
    /// 이제 잠금은 다른 프로세스의 것이다.
    fn drop_lock_owner(&mut self) {}
    /// 지금까지 쓴 모든 것을 디스크까지 내린다 (`sync`).
    fn sync(&mut self) -> Result<(), Errno>;
    fn courier(&self) -> std::sync::Arc<dyn Courier>;
    /// 프로세스 밖에서 오는 일(다른 프로세스가 보낸 신호, 터미널의 Ctrl+C)을 `inbox`로 받기 시작한다.
    /// `inbox`는 다른 스레드에서 불린다.
    fn listen(&mut self, inbox: Box<dyn Fn(Outside) + Send + Sync>);
    /// 새 소켓. 인자는 Linux의 번호다.
    fn socket(
        &mut self,
        _domain: u32,
        _kind: u32,
        _protocol: u32,
    ) -> Result<std::sync::Arc<dyn Socket>, Errno> {
        Err(Errno::EAFNOSUPPORT)
    }
    /// 서로 이어진 소켓 한 쌍 (`socketpair`).
    fn socket_pair(&mut self, _kind: u32) -> Result<SocketPair, Errno> {
        Err(Errno::EAFNOSUPPORT)
    }
    /// 부모가 넘겨준 소켓을 되살린다.
    fn adopt_socket(&mut self, _passed: &Passed) -> Result<std::sync::Arc<dyn Socket>, Errno> {
        Err(Errno::EBADF)
    }
    /// 소켓을 기다리는 길.
    fn waiter(&self) -> Option<std::sync::Arc<dyn Waiter>> {
        None
    }
    /// 그 번호의 프로세스가 돌고 있는가.
    fn lives(&mut self, _process: u32) -> bool {
        true
    }
    /// 컴퓨터의 지금 상태. 알 수 없는 것은 0이거나 비어 있다.
    fn machine(&mut self) -> Machine {
        Machine::default()
    }
    /// 붙어 있는 파일 시스템들.
    fn mounts(&mut self) -> Vec<Mount> {
        Vec::new()
    }
    /// `path`가 있는 파일 시스템의 크기: (전체, 빈 것, 이 사용자가 쓸 수 있는 것). 바이트다.
    fn space(&mut self, _path: &str) -> Option<(u64, u64, u64)> {
        None
    }
    /// 이 프로그램이 시작할 때 받은 `PATH`에 든 폴더인가. Linux 프로그램이 거기서 이름을 찾으면 Windows 프로그램을
    /// 확장자 없이 찾는 것일 수 있다.
    fn keeps_programs(&self, _folder: &str) -> bool {
        false
    }
    /// 드라이브에 있고, 가상 루트나 쉘의 도구 폴더 안이 아닌 경로인가: Windows 프로그램이 있을 만한 곳이다.
    fn is_windows_place(&self, _path: &str) -> bool {
        false
    }
    /// 확장자 없는 이름 `path`(그런 파일은 없다)로 부를 수 있는 Windows 프로그램: `.exe`를 붙인 경로.
    fn windows_program(&mut self, _path: &str) -> Option<String> {
        None
    }
    /// Linux식 경로가 가리키는 파일이 있는가, 있다면 무엇으로 시작하는가 (앞의 몇 바이트).
    fn peek(&mut self, path: &str, length: usize) -> Result<Vec<u8>, Errno>;
}
