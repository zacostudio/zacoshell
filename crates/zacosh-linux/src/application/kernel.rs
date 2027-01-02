//! 손님 프로세스 하나의 상태와 시스템 콜의 갈림길.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use zacosh_kernel::domain::account;

use super::signals::{self, Pump, Signals, Wake, Woke};
use crate::domain::elf;
use crate::domain::errno::Errno;
use crate::domain::layout::{Layout, Spans};
use crate::domain::lent;
use crate::domain::port::Stream;
use crate::domain::port::{
    Children, Courier, Entry, File, Host, Kicker, Memory, Signal, Socket, SystemCalls, Thread,
};

/// 열린 파일 하나. `dup`으로 생긴 번호들은 이것을 함께 가리킨다(파일 위치를 나눠 쓴다).
pub(crate) struct Opened {
    pub(crate) file: Box<dyn File + Send>,
    pub(crate) path: String,
    /// `open`에 준 상태 깃발 (`O_APPEND` 등).
    pub(crate) flags: u64,
    /// 디렉터리를 읽는 중이면 그 항목들과 다음에 줄 자리.
    pub(crate) entries: Option<Vec<Entry>>,
    pub(crate) entry_at: usize,
}

#[derive(Clone)]
pub(crate) struct Descriptor {
    pub(crate) opened: Arc<Mutex<Opened>>,
    pub(crate) close_on_exec: bool,
    /// 소켓이면 그 소켓. 열린 파일의 잠금 밖에 둔다: 한 스레드가 받으며 기다리는 동안 다른 스레드가 보낸다.
    pub(crate) socket: Option<Arc<dyn Socket>>,
    /// `epoll`이면 지켜보는 목록.
    pub(crate) poller: Option<Arc<Mutex<super::epoll::Poller>>>,
}

impl Descriptor {
    /// 띄운 쪽에게서 물려받은 것.
    fn inherited(stream: Stream) -> Self {
        let device = super::devices::Device::at(&stream.path, || 0);
        Self {
            opened: Arc::new(Mutex::new(Opened {
                file: match device {
                    Some(device) => Box::new(device),
                    None => stream.file,
                },
                path: stream.path,
                flags: stream.flags,
                entries: None,
                entry_at: 0,
            })),
            close_on_exec: false,
            socket: None,
            poller: None,
        }
    }
}

/// 프로그램을 올린 결과: 시작할 주소와 스택 꼭대기.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Start {
    pub entry: u64,
    pub stack: u64,
}

#[derive(Debug)]
pub enum LoadError {
    Open(Errno),
    Format(elf::Error),
    Memory(Errno),
    /// 아직 하지 못하는 것.
    Unsupported(String),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open(Errno::ENOENT) => write!(f, "No such file or directory"),
            Self::Open(Errno::EACCES) => write!(f, "Permission denied"),
            Self::Open(errno) => write!(f, "cannot read the file (error {})", errno.0),
            Self::Format(error) => write!(f, "{error}"),
            Self::Memory(errno) => write!(f, "cannot set up memory (error {})", errno.0),
            Self::Unsupported(what) => write!(f, "{what}"),
        }
    }
}

pub struct Kernel {
    /// 이 프로세스가 잠근 적이 있는 파일들 (`F_SETLK`). 그 가운데 하나를 닫으면 잠금을 푼다.
    pub(crate) locked: HashSet<(u64, u64)>,
    /// 혼자 쓰는 메모리 가운데 파일로 채운 범위.
    pub(crate) from_files: Spans,
    /// `fork`의 자식에게 주지 않을 범위와, 자식에게서 0으로 만들 범위 (`madvise`).
    pub(crate) not_forked: Spans,
    pub(crate) wiped: Spans,
    /// 함께 보는 메모리의 futex를 깨우는 신호들.
    pub(crate) wakers: HashMap<String, Arc<dyn Signal>>,
    /// 이름 없는 함께 보는 메모리에 붙일 번호.
    pub(crate) shared_count: u64,
    /// 소켓에 적는 이 프로세스의 (사용자, 그룹). 보낼 때마다 계정 장부를 찾지 않게 기억한다.
    pub(crate) signature: std::cell::Cell<Option<(u32, u32)>>,
    pub(crate) memory: Box<dyn Memory + Send>,
    pub(crate) host: Box<dyn Host + Send>,
    pub(crate) layout: Layout,
    pub(crate) files: Vec<Option<Descriptor>>,
    /// 현재 디렉터리 (Linux식 절대 경로).
    pub(crate) directory: String,
    /// `directory`가 링크를 모두 푼 경로인가.
    pub(crate) settled: bool,
    /// 마지막으로 경로를 풀기 시작한 디렉터리. 그 위는 닫혀 있어도 지나온 것으로 친다.
    pub(crate) start: String,
    /// 바로 앞의 시스템 콜들이 있다고 확인한 경로(손님이 준 글 그대로)와, 링크를 따라가서 본 것인지.
    /// `ls -l`이 파일마다 상태를 읽은 뒤 잇달아 부르는 확장 속성 호출이 파일을 또 읽지 않게 한다.
    /// 확장 속성이 아닌 시스템 콜이 오면 지운다.
    pub(crate) seen: Option<(String, bool)>,
    /// 바로 앞의 시스템 콜이 실행할 수 있다고 답한, 확장자 없는 Windows 프로그램의 경로. zsh는 명령을 찾을 때
    /// 실행할 수 있는지 물은 뒤 잇달아 그것이 파일인지 본다.
    pub(crate) runs: Option<String>,
    /// 지나갈 수 있음을 확인한 디렉터리(링크가 아니다)와 그때. 지우거나 옮기거나 권한이 바뀌면 비운다.
    pub(crate) plain: HashMap<String, super::files::Known>,
    /// 실행 파일의 경로 (`/proc/self/exe`).
    pub(crate) executable: String,
    /// 이 프로세스의 Windows 번호. `execve`를 지나면 프로그램이 아는 번호([`Kernel::process`])와 다르다.
    pub(crate) id: u32,
    /// 부모가 끝나면 받을 신호 (`PR_SET_PDEATHSIG`). 0이면 받지 않는다.
    pub(crate) death: u32,
    /// 멈췄다가 다시 돈다고 아직 알리지 않은 자식들 (`WCONTINUED`). 기다리는 스레드도 본다.
    pub(crate) resumed: Arc<Mutex<Vec<u32>>>,
    /// `execve` 앞의 프로그램에서 물려받아, 돌기 시작할 때 지켜볼 자식들.
    pub(crate) inherited: Vec<(u32, u64)>,
    /// `execve` 앞의 프로그램들이 쓴 CPU 시간과, 거둔 자식들이 쓴 것 (사용자, 커널). 100나노초.
    pub(crate) spent: [(u64, u64); 2],
    /// 이 프로세스의 최상위 디렉터리 (`chroot`). 쉘의 루트 그대로면 빈 글이고, 아니면 `/`로 끝나지 않는 전체 경로다.
    pub(crate) root: String,
    /// 방금 알아본 컴퓨터의 상태와 그때 (`/proc`).
    pub(crate) machine: Option<(u64, Arc<crate::domain::port::Machine>)>,
    /// 방금 알아본, 붙어 있는 파일 시스템들과 그때.
    pub(crate) mounted: Option<(u64, Arc<Vec<crate::domain::port::Mount>>)>,
    /// `brk`로 늘리는 힙: 시작과 지금의 끝.
    pub(crate) heap: (u64, u64),
    /// 새 `mmap`은 이 주소 아래에 놓는다 (스택 아래).
    pub(crate) map_ceiling: u64,
    pub(crate) process: u32,
    /// 신호마다의 처리 방법 (커널의 `sigaction` 32바이트 그대로)과 막아 둔 신호.
    pub(crate) actions: Vec<[u8; 32]>,
    pub(crate) blocked: u64,
    /// 시스템 콜을 표준 오류로 적는가 (`ZACOSH_LINUX_TRACE`).
    pub(crate) trace: bool,
    /// 살아 있는 스레드와, 끝날 때 0을 써 주고 깨울 주소 (`CLONE_CHILD_CLEARTID`).
    pub(crate) threads: HashMap<u32, u64>,
    pub(crate) next_thread: u32,
    /// 주소마다 `futex`로 잠든 스레드들.
    pub(crate) sleepers: HashMap<u64, VecDeque<Arc<Sleeper>>>,
    /// 방금의 시스템 콜이 커널을 놓고 기다려야 하는 일.
    pub(crate) pending: Option<Blocking>,
    /// 이 프로세스를 만든 프로세스 (`getppid`).
    pub(crate) parent: u32,
    /// 누구로 도는가: `root`(0)이거나 쉘을 쓰는 사람(1000).
    pub(crate) user: u32,
    pub(crate) children: Arc<dyn Children>,
    /// 신호를 보내 죽인 자식과 그 신호.
    pub(crate) killed: HashMap<u32, u64>,
    /// 새 파일의 권한에서 뺄 비트 (`umask`).
    pub(crate) mask: u64,
    /// 바꿔 쓴 `syscall`들이 거쳐 가는 징검돌을 두는 곳들.
    pub(crate) stones: Vec<Stones>,
    pub(crate) signals: Signals,
    /// 스레드마다의 깨우는 손잡이와, 지금 시스템 콜을 하고 있는 스레드와 그 손잡이.
    pub(crate) wakes: HashMap<u32, Arc<Wake>>,
    pub(crate) current: Arc<Wake>,
    pub(crate) current_thread: u32,
    pub(crate) kicker: Option<Arc<dyn Kicker>>,
    pub(crate) pump: Arc<Pump>,
    pub(crate) courier: Arc<dyn Courier>,
    /// 이 프로세스의 프로세스 그룹 (`getpgrp`).
    pub(crate) group: u32,
    /// 부모가 이 프로세스를 아는 번호. `execve`로 새 프로세스에서 돌게 된 프로그램이면 처음 프로세스(대리인)의
    /// 번호이고, 아니면 제 번호다.
    pub(crate) known_as: u32,
    /// 지금 여는 파일에서 이미 본 주인과 권한. 여는 동안에만 있다.
    pub(crate) glance: Option<Vec<(String, Option<zacosh_kernel::domain::permission::Facts>)>>,
    /// 방금 물어본 다른 프로세스의 열어 둔 파일들 ([`Kernel::files_elsewhere`]).
    pub(crate) asked: Option<(u32, std::time::Instant, super::procfs::OpenFiles)>,
    /// 세션과 제어 터미널. 명부([`Kernel::member`])가 있으면 그쪽이 옳다.
    pub(crate) session: u32,
    pub(crate) terminal: u32,
    /// 쉘이 바로 띄운 프로그램인가: 어느 세션의 누구인지 이어받은 것이 없다.
    pub(crate) launched: bool,
    /// 멈췄다고 `wait4`로 이미 알린 자식들.
    pub(crate) stops: Vec<u32>,
    /// 스레드들이 스스로 지은 이름 (`PR_SET_NAME`).
    pub(crate) names: std::collections::HashMap<u32, [u8; 16]>,
    /// 끝났고, 거두기를 기다리는 자식들. `SIGCHLD`를 무시하는 동안 끝난 자식은 여기 들지 않고 사라진다.
    pub(crate) zombies: Vec<u32>,
    /// 스레드들이 함께 쓰는, 이 커널을 싼 것 ([`Kernel::shared`]가 채운다).
    pub(crate) this: Weak<Mutex<Kernel>>,
    /// `fork`로 태어났으면, 준비가 끝났을 때 부모에게 알릴 파이프.
    pub(crate) ready: Option<Box<dyn File + Send>>,
    /// `epoll`을 쓰는 프로그램인가, 그리고 그 가장자리 방식을 위한 기록.
    pub(crate) polling: bool,
    pub(crate) drained: super::epoll::Drained,
    /// 비동기 입출력의 문맥들 (`io_setup`).
    pub(crate) aio: super::aio::Contexts,
}

/// 징검돌을 두는 메모리 한 덩이. 맨 앞 8바이트에는 문(시스템 콜을 받는 곳)의 주소가 적혀 있다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stones {
    pub(crate) start: u64,
    pub(crate) end: u64,
    /// 다음 징검돌을 놓을 자리.
    pub(crate) next: u64,
}

pub(crate) type Outcome = Result<u64, Errno>;

/// 커널을 놓고(다른 스레드가 시스템 콜을 할 수 있게) 하는 오래 걸리는 일. 끝나면 마무리를 돌려준다.
pub(crate) type Blocking = Box<dyn FnOnce() -> Finish + Send>;
/// 기다린 뒤 커널을 다시 잡고 하는 마무리. 이것의 결과가 시스템 콜의 결과다.
pub(crate) type Finish = Box<dyn FnOnce(&mut Kernel) -> Outcome + Send>;

/// `futex`로 잠든 스레드 하나.
pub(crate) struct Sleeper {
    woken: AtomicBool,
    /// 잠든 스레드의 손잡이.
    wake: Arc<Wake>,
    /// `FUTEX_WAIT_BITSET`의 무리 표시. 깨우는 쪽의 것과 겹쳐야 깬다.
    set: u32,
}

/// 프로그램을 올린 커널을 스레드들이 함께 쓰게 싼 것.
pub struct Shared(Arc<Mutex<Kernel>>);

impl Kernel {
    pub fn new(
        memory: Box<dyn Memory + Send>,
        mut host: Box<dyn Host + Send>,
        layout: Layout,
        directory: String,
        process: u32,
    ) -> Self {
        super::mounts::set_booted(host.booted());
        let files = (0..3)
            .map(|number| Some(Descriptor::inherited(host.standard(number))))
            .collect();
        let map_ceiling = layout.high.end;
        let children = host.children();
        let courier = host.courier();
        Self {
            memory,
            host,
            layout,
            files,
            directory,
            settled: false,
            start: String::new(),
            seen: None,
            runs: None,
            plain: HashMap::new(),
            executable: String::new(),
            id: process,
            death: 0,
            resumed: Arc::default(),
            inherited: Vec::new(),
            spent: Default::default(),
            root: String::new(),
            machine: None,
            mounted: None,
            heap: (0, 0),
            map_ceiling,
            process,
            actions: vec![[0; 32]; 65],
            blocked: 0,
            trace: false,
            threads: HashMap::from([(process, 0)]),
            next_thread: process.wrapping_add(1),
            sleepers: HashMap::new(),
            from_files: Spans::default(),
            not_forked: Spans::default(),
            wiped: Spans::default(),
            wakers: HashMap::new(),
            locked: HashSet::new(),
            shared_count: 0,
            signature: std::cell::Cell::new(None),
            pending: None,
            parent: 1,
            user: account::USER,
            children,
            killed: HashMap::new(),
            mask: 0o022,
            stones: Vec::new(),
            signals: Signals::default(),
            wakes: HashMap::new(),
            current: Arc::new(Wake::new()),
            current_thread: process,
            kicker: None,
            pump: Arc::new(Pump::new()),
            courier,
            group: process,
            known_as: process,
            asked: None,
            glance: None,
            session: process,
            terminal: crate::domain::port::CONSOLE,
            launched: true,
            stops: Vec::new(),
            zombies: Vec::new(),
            names: std::collections::HashMap::new(),
            this: Weak::new(),
            ready: None,
            polling: false,
            drained: Default::default(),
            aio: Default::default(),
        }
    }

    /// 다른 스레드를 깨우는 방법을 정한다 (신호를 전할 때 쓴다).
    pub fn set_kicker(&mut self, kicker: Arc<dyn Kicker>) {
        self.kicker = Some(kicker);
    }

    /// `sysinfo`: 켜진 뒤로 흐른 시간, 부하, 메모리, 프로세스의 수. `/proc`에 보이는 것과 같은 값이다.
    fn system_information(&mut self, address: u64) -> Outcome {
        let machine = self.machine();
        let mut bytes = [0u8; 112];
        let mut put = |at: usize, value: u64| {
            bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
        };
        put(0, machine.up / 100);
        // 부하는 65536을 1로 친 값이다.
        for (index, load) in machine.load.iter().enumerate() {
            put(8 + index * 8, u64::from(*load) * 65_536 / 100);
        }
        let cached = machine.memory_cached.min(machine.memory_available);
        put(32, machine.memory_total);
        put(40, machine.memory_available - cached);
        put(64, machine.swap_total);
        put(72, machine.swap_free);
        // 메모리의 단위는 1바이트다.
        bytes[104] = 1;
        let processes = machine.processes.len().min(usize::from(u16::MAX)) as u16;
        bytes[80..82].copy_from_slice(&processes.to_le_bytes());
        self.write_bytes(address, &bytes)?;
        Ok(0)
    }

    /// 이 시스템 콜을 하는 스레드를 적어 둔다.
    fn enter(&mut self, thread: u32) {
        self.current_thread = thread;
        super::signalfd::enter(thread);
        self.current = Arc::clone(
            self.wakes
                .entry(thread)
                .or_insert_with(|| Arc::new(Wake::new())),
        );
    }

    /// 프로그램을 실행할 준비가 끝났다. 스레드들이 함께 쓸 수 있게 싼다.
    ///
    /// 여기서부터 신호를 받는다: 타이머를 울리고 스레드를 깨우는 스레드를 띄우고, 다른 프로세스가 보내는
    /// 신호와 터미널의 Ctrl+C를 받기 시작한다. `fork`로 태어났으면 부모에게 준비가 끝났다고 알린다.
    pub fn shared(mut self) -> Shared {
        let ready = self.ready.take();
        let pump = Arc::clone(&self.pump);
        let kernel = Arc::new_cyclic(|this| {
            self.this = this.clone();
            Mutex::new(self)
        });
        {
            let mut guard = kernel
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let inbox = signals::inbox(Arc::downgrade(&kernel), Arc::clone(&pump));
            guard.host.listen(Box::new(inbox));
        }
        let weak = Arc::downgrade(&kernel);
        let _ = std::thread::Builder::new()
            .stack_size(256 << 10)
            .spawn(move || signals::pump(weak, pump));
        {
            let mut guard = kernel
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.enroll();
            guard.adopt_inherited();
            if guard.death != 0 {
                guard.watch_parent();
            }
        }
        if let Some(mut ready) = ready {
            let _ = ready.write(&[1]);
        }
        Shared(kernel)
    }

    /// 시스템 콜을 표준 오류에 적게 한다.
    /// 프로그램이 누구로 도는가를 정한다 (쉘이 환경 변수로 전해 준 사용자 번호).
    pub fn set_user(&mut self, user: u32) {
        self.user = user;
    }

    /// 새 파일의 권한에서 뺄 비트를 정한다 (쉘이 환경 변수로 전해 준 `umask`).
    pub fn set_mask(&mut self, mask: u32) {
        self.mask = u64::from(mask & 0o777);
    }

    /// 쉘이 넘겨준 3번부터의 파일들을 받는다. `text`는 [`lent::VARIABLE`]의 값이다.
    pub fn take_lent(&mut self, text: &str) {
        for (number, stream) in lent::parse(text)
            .map(|lent| self.host.lent(&lent))
            .unwrap_or_default()
        {
            let number = number as usize;
            if self.files.len() <= number {
                self.files.resize(number + 1, None);
            }
            self.files[number] = Some(Descriptor::inherited(stream));
        }
    }

    /// 띄운 쪽이 무시하던 신호들을 처음부터 무시한다 (`mask`는 신호 번호 자리의 비트).
    pub fn ignore_signals(&mut self, mask: u64) {
        for signal in (1..64usize).filter(|signal| mask & 1 << signal != 0) {
            self.actions[signal][..8].copy_from_slice(&1u64.to_le_bytes());
        }
    }

    /// 지금 무시하고 있는 신호들.
    pub(crate) fn ignored_signals(&self) -> u64 {
        (1..64usize)
            .filter(|signal| self.actions[*signal][..8] == 1u64.to_le_bytes())
            .fold(0, |mask, signal| mask | 1 << signal)
    }

    pub fn set_trace(&mut self, trace: bool) {
        self.trace = trace;
    }

    // ---- 손님 메모리 읽고 쓰기 ----

    pub(crate) fn read_bytes(&self, address: u64, length: usize) -> Result<Vec<u8>, Errno> {
        let mut bytes = vec![0; length];
        self.memory.read(address, &mut bytes)?;
        Ok(bytes)
    }

    pub(crate) fn read_u64(&self, address: u64) -> Result<u64, Errno> {
        let mut bytes = [0; 8];
        self.memory.read(address, &mut bytes)?;
        Ok(u64::from_le_bytes(bytes))
    }

    pub(crate) fn read_u32(&self, address: u64) -> Result<u32, Errno> {
        let mut bytes = [0; 4];
        self.memory.read(address, &mut bytes)?;
        Ok(u32::from_le_bytes(bytes))
    }

    /// 0으로 끝나는 글(경로)을 읽는다. 쪽 경계를 넘지 않게 끊어 읽는다.
    /// 끝의 0까지 4096바이트(`PATH_MAX`)를 넘으면 `ENAMETOOLONG`이다.
    pub(crate) fn read_text(&self, address: u64) -> Result<String, Errno> {
        if address == 0 {
            return Err(Errno::EFAULT);
        }
        let mut bytes = Vec::new();
        let mut at = address;
        while bytes.len() < 4096 {
            let room = (4096 - at % 4096) as usize;
            let mut chunk = vec![0; room];
            self.memory.read(at, &mut chunk)?;
            if let Some(end) = chunk.iter().position(|byte| *byte == 0) {
                bytes.extend_from_slice(&chunk[..end]);
                if bytes.len() >= 4096 {
                    break;
                }
                return Ok(String::from_utf8_lossy(&bytes).into_owned());
            }
            bytes.extend_from_slice(&chunk);
            at += room as u64;
        }
        Err(Errno::ENAMETOOLONG)
    }

    pub(crate) fn write_bytes(&mut self, address: u64, bytes: &[u8]) -> Result<(), Errno> {
        self.memory.write(address, bytes)
    }

    /// 초와 나노초를 `timespec`으로 쓴다.
    fn write_time(&mut self, address: u64, time: (i64, u32)) -> Result<(), Errno> {
        let mut bytes = [0; 16];
        bytes[..8].copy_from_slice(&time.0.to_le_bytes());
        bytes[8..].copy_from_slice(&i64::from(time.1).to_le_bytes());
        self.write_bytes(address, &bytes)
    }

    pub(crate) fn read_duration(&self, address: u64) -> Result<Duration, Errno> {
        let seconds = self.read_u64(address)? as i64;
        let nanos = self.read_u64(address + 8)? as i64;
        if seconds < 0 || !(0..1_000_000_000).contains(&nanos) {
            return Err(Errno::EINVAL);
        }
        Ok(Duration::new(seconds as u64, nanos as u32))
    }

    /// 커널을 놓고 `wait`를 한 뒤 그 마무리로 시스템 콜을 끝내게 한다. 지금은 아무 값이나 돌려주면 된다.
    pub(crate) fn block(&mut self, wait: Blocking) -> Outcome {
        self.pending = Some(wait);
        Ok(0)
    }
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, Kernel> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl SystemCalls for Shared {
    fn first_thread(&self) -> u32 {
        self.lock().process
    }

    /// 시스템 콜 하나에 답한다. 오류는 음수 번호로 돌려준다.
    fn system_call(&self, number: u64, a: [u64; 6], thread: &mut dyn Thread) -> u64 {
        let mut kernel = self.lock();
        kernel.enter(thread.id());
        loop {
            let mut outcome = kernel.dispatch(number, a, thread);
            let trace = kernel.trace;
            // 마무리가 다시 기다리게 할 수도 있다 (잠금이 풀리기를 기다릴 때).
            while let Some(wait) = kernel.pending.take() {
                if outcome.is_err() {
                    break;
                }
                // 기다리는 동안 다른 스레드가 커널을 쓴다.
                drop(kernel);
                let finish = wait();
                kernel = self.lock();
                kernel.enter(thread.id());
                outcome = finish(&mut kernel);
            }
            if trace {
                // 경로를 받는 시스템 콜은 그 경로도 적는다.
                let path = match number {
                    2 | 4 | 6 | 21 | 59 | 80 | 89 | 137 => Some(a[0]),
                    257 | 262 | 263 | 267 | 268 | 269 | 332 | 437 | 439 | 452 => Some(a[1]),
                    _ => None,
                };
                let path = path
                    .and_then(|address| kernel.read_text(address).ok())
                    .map(|path| format!(" {path:?}"))
                    .unwrap_or_default();
                eprintln!(
                    "[linux {}] {number}({:#x}, {:#x}, {:#x}, {:#x}, {:#x}, {:#x}){path} = {}",
                    thread.id(),
                    a[0],
                    a[1],
                    a[2],
                    a[3],
                    a[4],
                    a[5],
                    match outcome {
                        Ok(value) => format!("{value:#x}"),
                        Err(errno) => format!("-{} (errno)", errno.0),
                    }
                );
            }
            // 받을 신호가 있으면 전한다. 신호 때문에 그만둔 시스템 콜은 처음부터 다시 할 수도 있다.
            if let Some(value) = kernel.settle(number, outcome, thread) {
                return value;
            }
        }
    }

    fn interrupted(&self, thread: &mut dyn Thread) {
        let mut kernel = self.lock();
        kernel.enter(thread.id());
        kernel.settle_stopped(thread);
    }

    fn fault(&self, signal: u32, address: u64, write: bool, thread: &mut dyn Thread) -> u32 {
        let mut kernel = self.lock();
        kernel.enter(thread.id());
        kernel.fault(signal, address, write, thread)
    }
}

impl Kernel {
    fn dispatch(&mut self, number: u64, a: [u64; 6], thread: &mut dyn Thread) -> Outcome {
        /// `AT_FDCWD`: 경로를 현재 디렉터리에서 푼다.
        const HERE: u64 = -100i64 as u64;
        if !(188..=199).contains(&number) {
            self.seen = None;
        }
        // `stat`, `newfstatat`, `statx`
        if !matches!(number, 4 | 262 | 332) {
            self.runs = None;
        }
        // 읽고 쓰는 시스템 콜은 자리만 가리키는 번호(`O_PATH`)를 받지 않는다.
        if matches!(
            number,
            0 | 1 | 8 | 16..=20 | 73..=75 | 77 | 91 | 93 | 190 | 193 | 196 | 199 | 217 | 221 | 326
        ) && self.is_path_only(a[0])
        {
            return Err(Errno::EBADF);
        }
        match number {
            0 => self.read(a[0], a[1], a[2]),
            1 => self.write(a[0], a[1], a[2]),
            2 => self.open(HERE, a[0], a[1], a[2]),
            // creat: `open`에 쓰기 전용·만들기·비우기(`O_WRONLY | O_CREAT | O_TRUNC`)를 준 것과 같다.
            // GNU tar가 압축한 묶음 파일을 이것으로 만든다.
            85 => self.open(HERE, a[0], 0o1 | 0o100 | 0o1000, a[1]),
            // 확장 속성: 어느 파일에도 속성이 없다고 답한다. 없는 시스템 콜이라고 답하면 GNU `ls -l`이 링크마다
            // 오류를 찍고(`lgetxattr`), 지원하지 않는다고 답하면 `tar --xattrs`가 파일마다 경고한다.
            // 읽기(getxattr, lgetxattr, fgetxattr)는 그런 속성이 없다, 목록(listxattr …)은 비었다,
            // 쓰기와 지우기(setxattr …, removexattr …)는 지원하지 않는다.
            // 파일이 없거나 열린 파일이 아니면 그것부터 알린다 (`ENOENT`, `EBADF`).
            188..=199 => {
                match number {
                    // fsetxattr, fgetxattr, flistxattr, fremovexattr: 열린 파일.
                    190 | 193 | 196 | 199 => {
                        self.descriptor(a[0])?;
                    }
                    // 나머지는 경로다. l로 시작하는 것들은 링크를 따라가지 않는다.
                    _ => {
                        let follow = !matches!(number, 189 | 192 | 195 | 198);
                        let text = self.read_text(a[0])?;
                        let known = self.seen.as_ref().is_some_and(|(seen, followed)| {
                            *seen == text && (*followed || !follow)
                        });
                        if !known {
                            self.status_at(HERE, a[0], if follow { 0 } else { 0x100 })?;
                        }
                    }
                }
                match number {
                    191..=193 => Err(Errno::ENODATA),
                    194..=196 => Ok(0),
                    _ => Err(Errno::EOPNOTSUPP),
                }
            }
            3 => self.close(a[0]),
            4 => self.stat(HERE, a[0], a[1], 0),
            5 => self.fstat(a[0], a[1]),
            6 => self.stat(HERE, a[0], a[1], 0x100),
            7 => {
                let limit = u64::try_from(a[2] as i32).ok().map(Duration::from_millis);
                self.poll(a[0], a[1], limit)
            }
            8 => self.seek(a[0], a[1] as i64, a[2]),
            9 => self.map(a[0], a[1], a[2], a[3], a[4], a[5]),
            10 => self.protect(a[0], a[1], a[2]),
            11 => self.unmap(a[0], a[1]),
            12 => Ok(self.set_break(a[0])),
            13 => self.signal_action(a[0], a[1], a[2]),
            14 => self.signal_mask(a[0], a[1], a[2]),
            15 => self.signal_return(thread),
            34 => self.suspend(0, 0),
            36 => self.get_interval_timer(a[0], a[1]),
            37 => self.alarm(a[0]),
            38 => self.set_interval_timer(a[0], a[1], a[2]),
            127 => self.signal_pending(a[0]),
            128 => self.signal_wait(a[0], a[1], a[2]),
            // rt_sigqueueinfo: 딸린 값은 전하지 못하고 신호만 보낸다.
            129 => self.queue_signal(a[0], None, a[1], a[2]),
            297 => self.queue_signal(a[0], Some(a[1]), a[2], a[3]),
            130 => self.suspend(a[0], a[1]),
            222 => self.timer_create(a[0], a[1], a[2]),
            223 => self.timer_set(a[0], a[1], a[2], a[3]),
            224 => self.timer_get(a[0], a[1]),
            225 => self.timer_overrun(a[0]),
            226 => self.timer_delete(a[0]),
            16 => self.control(a[0], a[1], a[2]),
            17 => self.read_at(a[0], a[1], a[2], a[3]),
            18 => self.write_at(a[0], a[1], a[2], a[3]),
            19 => self.read_vector(a[0], a[1], a[2]),
            20 => self.write_vector(a[0], a[1], a[2]),
            21 => self.access(HERE, a[0], a[1], 0),
            22 => self.pipe(a[0], 0),
            23 => {
                let limit = self.select_limit(a[4], true)?;
                self.select(a[0], [a[1], a[2], a[3]], limit)
            }
            // sched_yield: 할 일이 없다.
            24 => Ok(0),
            25 => self.remap(a[0], a[1], a[2], a[3], a[4]),
            26 => self.sync_memory(a[0], a[1], a[2]),
            28 => self.advise_memory(a[0], a[1], a[2]),
            // fsync, fdatasync.
            74 | 75 => self.sync_file(a[0]),
            162 => self.sync_all(),
            306 => self.sync_system(a[0]),
            277 => self.sync_range(a[0], a[1] as i64, a[2] as i64, a[3]),
            // set_robust_list: 할 일이 없다.
            273 => Ok(0),
            // 권한과 소유자는 파일에 적어 둔다.
            // chmod, fchmod, fchmodat, fchmodat2.
            90 => self.change_mode(HERE, Some(a[0]), a[1], 0),
            91 => self.change_mode(a[0], None, a[1], 0),
            268 => self.change_mode(a[0], Some(a[1]), a[2], 0),
            452 => self.change_mode(a[0], Some(a[1]), a[2], a[3]),
            // chown, fchown, lchown, fchownat.
            92 => self.change_owner(HERE, Some(a[0]), a[1], a[2], 0),
            93 => self.change_owner(a[0], None, a[1], a[2], 0),
            94 => self.change_owner(HERE, Some(a[0]), a[1], a[2], 0x100),
            260 => self.change_owner(a[0], Some(a[1]), a[2], a[3], a[4]),
            95 => Ok(std::mem::replace(&mut self.mask, a[0] & 0o777)),
            // setuid, setreuid, setresuid, setfsuid: `root`는 다른 사용자가 될 수 있고, 다른 사용자는
            // 지금의 자기 번호로만 "바꿀" 수 있다.
            105 | 113 | 117 | 122 => {
                let count = match number {
                    105 | 122 => 1,
                    113 => 2,
                    _ => 3,
                };
                let wanted: Vec<u32> = a[..count]
                    .iter()
                    .map(|value| *value as u32)
                    .filter(|value| *value != u32::MAX)
                    .collect();
                if self.user != account::ROOT && wanted.iter().any(|value| *value != self.user) {
                    return Err(Errno::EPERM);
                }
                // 실효 사용자는 마지막에서 둘째(`setresuid`)이거나 마지막이다.
                let effective = match number {
                    117 => a[1] as u32,
                    113 => a[1] as u32,
                    _ => a[0] as u32,
                };
                if effective != u32::MAX && number != 122 {
                    self.user = effective;
                    // 남에게도 그 사용자로 보여야 한다: `/proc`, 신호를 보낼 수 있는가.
                    self.courier
                        .change(self.process, &mut |me| me.user = effective);
                    self.forget_directories();
                }
                Ok(0)
            }
            // setgid, setregid, setresgid, setfsgid, setgroups: 그룹은 사용자를 따라간다.
            106 | 114 | 119 | 123 | 116 => {
                if self.user != account::ROOT && number == 116 {
                    return Err(Errno::EPERM);
                }
                Ok(0)
            }
            // getgroups
            115 => {
                let groups = account::groups(self.user);
                if a[0] == 0 {
                    return Ok(groups.len() as u64);
                }
                if (a[0] as usize) < groups.len() {
                    return Err(Errno::EINVAL);
                }
                for (index, group) in groups.iter().enumerate() {
                    self.write_bytes(a[1] + 4 * index as u64, &group.to_le_bytes())?;
                }
                Ok(groups.len() as u64)
            }
            118 | 120 => {
                for address in &a[..3] {
                    self.write_bytes(*address, &self.user.to_le_bytes())?;
                }
                Ok(0)
            }
            // setpgid, getpgrp, setsid, getpgid, getsid
            109 => self.set_group(a[0] as u32, a[1] as u32),
            111 => self.group_or_session(0, false),
            112 => self.new_session(),
            121 => self.group_or_session(a[0] as u32, false),
            124 => self.group_or_session(a[0] as u32, true),
            97 => self.limit(a[0], a[1]),
            98 => self.resource_usage(a[0] as i32, a[1]),
            100 => {
                if a[0] != 0 {
                    let (own, reaped) = (self.used(), self.spent[1]);
                    let mut bytes = Vec::new();
                    // 100분의 1초 단위다.
                    for time in [own.0, own.1, reaped.0, reaped.1] {
                        bytes.extend((time / 100_000).to_le_bytes());
                    }
                    self.write_bytes(a[0], &bytes)?;
                }
                let (seconds, nanos) = self.host.monotonic();
                Ok(seconds as u64 * 100 + u64::from(nanos) / 10_000_000)
            }
            99 => self.system_information(a[0]),
            137 => {
                let path = self.read_text(a[0])?;
                let (path, _) = self.existing(HERE, &path)?;
                self.file_system(&path, a[1])
            }
            138 => {
                use crate::domain::port::Kind as FileKind;
                let (status, path) = self.status_open(a[0])?;
                if path.starts_with('/') {
                    self.file_system(&path, a[1])
                } else {
                    // 이름이 없는 것들의 파일 시스템.
                    self.write_file_system(
                        a[1],
                        match status.kind {
                            FileKind::Pipe => 0x5049_5045,
                            FileKind::Socket => 0x534f_434b,
                            FileKind::Character if status.special != 0 => 0x1cd1,
                            _ => 0x0904_1934,
                        },
                        [0; 5],
                    )
                }
            }
            157 => self.process_control(a[0], a[1]),
            161 => self.change_root(a[0]),
            // pivot_root, mount, umount2, unshare, setns: 붙은 자리를 바꿀 힘은 없다 (권한 없는 컨테이너의 `root`와 같다).
            155 | 165 | 166 | 272 | 308 => Err(Errno::EPERM),
            // getpriority: 커널은 20에서 nice 값을 뺀 것을 준다. 우선순위는 언제나 보통(0)이다.
            140 => Ok(20),
            // setpriority(`nice`): 받아만 둔다. zsh는 백그라운드 작업마다 부르고, 실패하면 경고를 찍는다.
            141 => Ok(0),
            125 => self.capabilities(a[0], a[1]),
            // capset: 권한을 내려놓는 것은 받아만 둔다.
            126 => Ok(0),
            // setrlimit, sched_setaffinity: 받아 주기만 한다.
            160 | 203 => Ok(0),
            32 => self.duplicate(a[0], None, false),
            33 => self.duplicate(a[0], Some(a[1]), false),
            35 => self.sleep(a[0]),
            39 => Ok(u64::from(self.process)),
            // clone: 메모리를 함께 쓰는 스레드이거나, 따로 가지는 자식 프로세스다.
            213 | 291 => self.epoll_create(if number == 291 { a[0] } else { 0 }),
            233 => self.epoll_control(a[0], a[1], a[2], a[3]),
            232 | 281 => {
                if number == 281 {
                    self.swap_mask(a[4], a[5])?;
                }
                let limit = u64::try_from(a[3] as i32).ok().map(Duration::from_millis);
                self.epoll_wait(a[0], a[1], a[2], limit)
            }
            441 => {
                self.swap_mask(a[4], a[5])?;
                let limit = if a[3] == 0 {
                    None
                } else {
                    Some(self.read_duration(a[3])?)
                };
                self.epoll_wait(a[0], a[1], a[2], limit)
            }
            282 => self.signal_file(a[0], a[1], a[2], 0),
            289 => self.signal_file(a[0], a[1], a[2], a[3]),
            284 => self.event_counter(a[0], 0),
            290 => self.event_counter(a[0], a[1]),
            40 => self.send_file(a[0], a[1], a[2], a[3]),
            41 => self.socket(a[0], a[1], a[2]),
            42 => self.connect(a[0], a[1], a[2]),
            43 => self.accept(a[0], a[1], a[2], 0),
            288 => self.accept(a[0], a[1], a[2], a[3]),
            44 => self.send_to(a[0], a[1], a[2], a[3], a[4], a[5]),
            45 => self.receive(a[0], a[1], a[2], a[3], a[4], a[5]),
            46 => self.send_message(a[0], a[1], a[2]),
            47 => self.receive_message(a[0], a[1], a[2]),
            307 => self.send_messages(a[0], a[1], a[2], a[3]),
            299 => self.receive_messages(a[0], a[1], a[2], a[3]),
            48 => self.shut_down(a[0], a[1]),
            49 => self.bind(a[0], a[1], a[2]),
            50 => self.listen(a[0], a[1]),
            51 => self.socket_name(a[0], a[1], a[2], false),
            52 => self.socket_name(a[0], a[1], a[2], true),
            53 => self.socket_pair(a[0], a[1], a[3]),
            54 => self.set_socket_option(a[0], a[1], a[2], a[3], a[4]),
            55 => self.socket_option(a[0], a[1], a[2], a[3], a[4]),
            56 if a[0] & 0x1_0000 != 0 => self.clone_thread(a, thread),
            56 => self.fork(a, thread),
            // fork와 vfork: 둘 다 본뜬 자식을 만든다.
            57 | 58 => self.fork([17, 0, 0, 0, 0, 0], thread),
            59 => self.execute(a[0], a[1], a[2]),
            61 => self.wait_child(a[0], a[1], a[2], a[3]),
            247 => self.wait_id(a[0], a[1], a[2], a[3], a[4]),
            60 => self.exit_thread((a[0] & 0xff) as i32, thread),
            186 => Ok(u64::from(thread.id())),
            231 => self.leave((a[0] & 0xff) as i32),
            62 => self.kill_process(a[0], a[1]),
            200 => self.kill_thread(None, a[0], a[1]),
            234 => self.kill_thread(Some(a[0]), a[1], a[2]),
            63 => self.system_name(a[0]),
            72 => self.file_control(a[0], a[1], a[2]),
            73 => self.flock(a[0], a[1]),
            // utime, utimes, futimesat, utimensat
            132 => self.set_times(HERE, a[0], a[1], 0, 2),
            235 => self.set_times(HERE, a[0], a[1], 0, 1),
            261 => self.set_times(a[0], a[1], a[2], 0, 1),
            280 => self.set_times(a[0], a[1], a[2], a[3] as u32 as u64, 0),
            77 => self.truncate(a[0], a[1]),
            285 => self.allocate(a[0], a[1], a[2] as i64, a[3] as i64),
            79 => self.current_directory(a[0], a[1]),
            76 => self.truncate_path(a[0], a[1]),
            80 => self.change_directory(a[0]),
            81 => self.change_directory_open(a[0]),
            82 => self.rename(HERE, a[0], HERE, a[1], 0),
            83 => self.make_directory(HERE, a[0], a[1]),
            84 => self.remove(HERE, a[0], 0x200),
            86 => self.hard_link(HERE, a[0], HERE, a[1], 0),
            87 => self.remove(HERE, a[0], 0),
            88 => self.symbolic_link(a[0], HERE, a[1]),
            89 => self.read_link(HERE, a[0], a[1], a[2]),
            96 => self.time_of_day(a[0]),
            // getuid, getgid, geteuid, getegid.
            102 | 104 | 107 | 108 => Ok(u64::from(self.user)),
            110 => Ok(u64::from(self.parent_now())),
            131 => {
                let stack = thread.registers().general[4];
                self.alternate_stack(a[0], a[1], stack)
            }
            158 => self.architecture(a[0], a[1], thread),
            201 => self.time(a[0]),
            202 => self.futex(a),
            204 => self.affinity(a[1], a[2]),
            309 => self.current_processor(a[0], a[1]),
            217 => self.directory_entries(a[0], a[1], a[2]),
            218 => {
                self.threads.insert(thread.id(), a[0]);
                Ok(u64::from(thread.id()))
            }
            228 => self.clock(a[0], a[1]),
            229 => self.clock_resolution(a[1]),
            230 => self.clock_sleep(a[0], a[1], a[2]),
            257 => self.open(a[0], a[1], a[2], a[3]),
            258 => self.make_directory(a[0], a[1], a[2]),
            262 => self.stat(a[0], a[1], a[2], a[3] as u32 as u64),
            133 => self.make_node(HERE, a[0], a[1]),
            259 => self.make_node(a[0], a[1], a[2]),
            221 => self.advise(a[0], a[3]),
            326 => self.copy_range(a),
            437 => self.open_how(a[0], a[1], a[2], a[3]),
            263 => self.remove(a[0], a[1], a[2] as u32 as u64),
            264 => self.rename(a[0], a[1], a[2], a[3], 0),
            316 => self.rename(a[0], a[1], a[2], a[3], a[4] as u32 as u64),
            265 => self.hard_link(a[0], a[1], a[2], a[3], a[4] as u32 as u64),
            266 => self.symbolic_link(a[0], a[1], a[2]),
            267 => self.read_link(a[0], a[1], a[2], a[3]),
            269 => self.access(a[0], a[1], a[2], 0),
            436 => self.close_range(a[0], a[1], a[2]),
            439 => self.access(a[0], a[1], a[2], a[3]),
            270 => {
                // 여섯째 인자는 가림의 주소와 크기를 적은 곳의 주소다.
                let (mask, size) = if a[5] == 0 {
                    (0, 0)
                } else {
                    (self.read_u64(a[5])?, self.read_u64(a[5] + 8)?)
                };
                let limit = self.select_limit(a[4], false)?;
                self.swap_mask(mask, size)?;
                self.select(a[0], [a[1], a[2], a[3]], limit)
            }
            271 => self.poll_until(a[0], a[1], a[2], (a[3], a[4])),
            293 => self.pipe(a[0], a[1]),
            292 => self.duplicate(a[0], Some(a[1]), a[2] & 0x8_0000 != 0),
            302 => self.limit(a[1], a[3]),
            318 => self.random(a[0], a[1]),
            319 => self.memory_file(a[0], a[1]),
            332 => self.extended_stat(a[0], a[1], a[2] as u32 as u64, a[3], a[4]),
            206 => self.aio_setup(a[0], a[1]),
            207 => self.aio_destroy(a[0]),
            208 => self.aio_events(a[0], a[1], a[2], a[3]),
            209 => self.aio_submit(a[0], a[1], a[2]),
            210 => self.aio_cancel(a[0]),
            _ => Err(Errno::ENOSYS),
        }
    }

    // ---- 시간 ----

    fn clock(&mut self, clock: u64, address: u64) -> Outcome {
        let time = match clock {
            0 | 5 => self.host.real_time(),
            // CLOCK_PROCESS_CPUTIME_ID, CLOCK_THREAD_CPUTIME_ID
            2 | 3 => {
                let (user, kernel) = if clock == 2 {
                    self.used()
                } else {
                    self.host.thread_usage()
                };
                let time = user + kernel;
                ((time / 10_000_000) as i64, (time % 10_000_000) as u32 * 100)
            }
            1 | 4 | 6 | 7 => self.host.monotonic(),
            _ => return Err(Errno::EINVAL),
        };
        self.write_time(address, time)?;
        Ok(0)
    }

    fn clock_resolution(&mut self, address: u64) -> Outcome {
        if address != 0 {
            self.write_time(address, (0, 100))?;
        }
        Ok(0)
    }

    fn time_of_day(&mut self, address: u64) -> Outcome {
        if address != 0 {
            let (seconds, nanos) = self.host.real_time();
            let mut bytes = [0; 16];
            bytes[..8].copy_from_slice(&seconds.to_le_bytes());
            bytes[8..].copy_from_slice(&i64::from(nanos / 1000).to_le_bytes());
            self.write_bytes(address, &bytes)?;
        }
        Ok(0)
    }

    fn time(&mut self, address: u64) -> Outcome {
        let (seconds, _) = self.host.real_time();
        if address != 0 {
            self.write_bytes(address, &seconds.to_le_bytes())?;
        }
        Ok(seconds as u64)
    }

    fn sleep(&mut self, request: u64) -> Outcome {
        let duration = self.read_duration(request)?;
        self.rest(duration)
    }

    /// 다른 스레드를 막지 않고 쉰다.
    fn rest(&mut self, duration: Duration) -> Outcome {
        let deadline = self.deadline(Some(duration));
        let wake = Arc::clone(&self.current);
        self.block(Box::new(move || {
            let woke = wake.wait(deadline, || false);
            Box::new(move |_| match woke {
                Woke::Kicked => Err(Errno::ERESTARTNOHAND),
                _ => Ok(0),
            })
        }))
    }

    fn clock_sleep(&mut self, clock: u64, flags: u64, request: u64) -> Outcome {
        let mut duration = self.read_duration(request)?;
        // `TIMER_ABSTIME`: 그 시각까지.
        if flags & 1 != 0 {
            let (seconds, nanos) = if clock == 0 {
                self.host.real_time()
            } else {
                self.host.monotonic()
            };
            let now = Duration::new(seconds.max(0) as u64, nanos);
            duration = duration.saturating_sub(now);
        }
        self.rest(duration)
    }

    // ---- 그 밖 ----

    fn architecture(&mut self, code: u64, value: u64, thread: &mut dyn Thread) -> Outcome {
        match code {
            // ARCH_SET_FS
            0x1002 => {
                thread.set_fs_base(value);
                Ok(0)
            }
            // ARCH_GET_FS
            0x1003 => {
                self.write_bytes(value, &thread.fs_base().to_le_bytes())?;
                Ok(0)
            }
            _ => Err(Errno::EINVAL),
        }
    }

    /// `statfs`: `path`가 있는 파일 시스템의 크기. Windows의 볼륨은 ext4라고 답하고, 크기를 알 수 없으면 넉넉하다고 한다.
    fn file_system(&mut self, path: &str, address: u64) -> Outcome {
        const FILES: [u64; 2] = [1 << 24, 1 << 23];
        let magic = super::mounts::magic(path);
        let room = match magic {
            // 장치 폴더에는 내용이 들지 않는다.
            _ if path == "/dev" || path.starts_with("/dev/") && !path.starts_with("/dev/shm") => {
                if magic == 0x1cd1 {
                    [0; 5]
                } else {
                    [1024, 1024, 1024, FILES[0], FILES[1]]
                }
            }
            0xEF53 | 0x0102_1994 => {
                let space = path.starts_with('/').then(|| self.host.space(path));
                let (total, free, available) = match space.flatten() {
                    Some((total, free, available)) => (total / 4096, free / 4096, available / 4096),
                    None => (1 << 28, 1 << 27, 1 << 27),
                };
                [total, free, available, FILES[0], FILES[1]]
            }
            _ => [0; 5],
        };
        self.write_file_system(address, magic, room)
    }

    /// `struct statfs`. `room`은 블록의 수(전체, 빈 것, 쓸 수 있는 것)와 파일의 수(전체, 빈 것)다.
    fn write_file_system(&mut self, address: u64, magic: u64, room: [u64; 5]) -> Outcome {
        let mut bytes = [0u8; 120];
        let fields: [(usize, u64); 10] = [
            (0, magic),
            (8, 4096),
            (16, room[0]),
            (24, room[1]),
            (32, room[2]),
            (40, room[3]),
            (48, room[4]),
            (64, 255),
            (72, 4096),
            // ST_VALID, ST_RELATIME: `/proc/mounts`의 `rw,relatime`과 같다.
            (80, 0x1020),
        ];
        for (at, value) in fields {
            bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
        }
        self.write_bytes(address, &bytes)?;
        Ok(0)
    }

    /// `prctl`: 스레드 이름만 받는다.
    fn process_control(&mut self, option: u64, argument: u64) -> Outcome {
        match option {
            // PR_SET_PDEATHSIG, PR_GET_PDEATHSIG
            1 => {
                if argument > 64 {
                    return Err(Errno::EINVAL);
                }
                self.death = argument as u32;
                self.watch_parent();
                Ok(0)
            }
            2 => {
                self.write_bytes(argument, &self.death.to_le_bytes())?;
                Ok(0)
            }
            // PR_SET_CHILD_SUBREAPER, PR_GET_CHILD_SUBREAPER
            36 => {
                self.courier.reaps(self.process, Some(argument != 0));
                Ok(0)
            }
            37 => {
                let reaps = self.courier.reaps(self.process, None);
                self.write_bytes(argument, &u32::from(reaps).to_le_bytes())?;
                Ok(0)
            }
            // PR_GET_DUMPABLE, PR_SET_DUMPABLE: 죽을 때 코어 파일을 남길 것인가. 여기서는 남기지 않지만,
            // 권한을 내린 뒤에 이것을 켜는 프로그램(nginx)이 있어 받아 둔다.
            3 => Ok(1),
            4 if argument <= 1 => Ok(0),
            // PR_SET_NAME
            15 => {
                // 열다섯 바이트까지다. 0이 나올 때까지만 읽는다: 바로 뒤가 없는 자리일 수 있다.
                let mut name = [0; 16];
                for (at, byte) in (argument..).zip(name.iter_mut().take(15)) {
                    *byte = self.read_bytes(at, 1)?[0];
                    if *byte == 0 {
                        break;
                    }
                }
                self.names.insert(self.current_thread, name);
                if self.current_thread == self.process {
                    self.courier.rename(self.process, name);
                    self.machine = None;
                }
                Ok(0)
            }
            // PR_GET_NAME: 스레드의 짧은 이름. 지은 적이 없으면 프로그램의 이름이다. 언제나 16바이트를 적는다.
            16 => {
                let name = self.names.get(&self.current_thread).copied();
                let name = name.unwrap_or_else(|| {
                    // `fork`로 태어났으면 부모가 지은 이름을 물려받았다.
                    let names = self.courier.names();
                    let inherited = names.iter().find(|(id, _)| *id == self.process);
                    let name = inherited.map_or_else(
                        || self.executable.rsplit('/').next().unwrap_or(""),
                        |(_, name)| name,
                    );
                    let mut bytes = [0; 16];
                    for (to, from) in bytes.iter_mut().zip(name.bytes().take(15)) {
                        *to = from;
                    }
                    bytes
                });
                self.write_bytes(argument, &name)?;
                Ok(0)
            }
            // PR_CAPBSET_READ: 그 권한이 있는 것인가. 마흔한 가지가 있다.
            23 if argument <= 40 => Ok(1),
            _ => Err(Errno::EINVAL),
        }
    }

    /// `capget`: 이 프로세스가 가진 권한들. `root`는 모두 가졌고 보통 사용자는 하나도 없다.
    fn capabilities(&mut self, header: u64, data: u64) -> Outcome {
        const VERSION: u32 = 0x2008_0522;
        let version = self.read_u32(header)?;
        if version != VERSION {
            // 모르는 판이면 쓰는 판을 알려 준다.
            self.write_bytes(header, &VERSION.to_le_bytes())?;
            if data != 0 {
                return Err(Errno::EINVAL);
            }
            return Ok(0);
        }
        let process = self.read_u32(header + 4)?;
        if process != 0 && process != self.process {
            return Err(Errno::ESRCH);
        }
        if data == 0 {
            return Ok(0);
        }
        // 서른두 가지씩 두 묶음: 쓰고 있는 것, 가질 수 있는 것, 물려주는 것.
        let (low, high) = if self.user == account::ROOT {
            (u32::MAX, 0x1ffu32)
        } else {
            (0, 0)
        };
        let mut bytes = Vec::new();
        for half in [low, high] {
            bytes.extend(half.to_le_bytes());
            bytes.extend(half.to_le_bytes());
            bytes.extend(0u32.to_le_bytes());
        }
        self.write_bytes(data, &bytes)?;
        Ok(0)
    }

    fn system_name(&mut self, address: u64) -> Outcome {
        let mut bytes = vec![0u8; 65 * 6];
        let host = self.host.host_name();
        let fields = [
            "Linux",
            host.as_str(),
            "6.6.0-zacosh",
            "#1 SMP zacosh",
            "x86_64",
            "(none)",
        ];
        for (index, field) in fields.iter().enumerate() {
            let text = &field.as_bytes()[..field.len().min(64)];
            bytes[index * 65..index * 65 + text.len()].copy_from_slice(text);
        }
        self.write_bytes(address, &bytes)?;
        Ok(0)
    }

    fn random(&mut self, address: u64, length: u64) -> Outcome {
        let length = length.min(1 << 20) as usize;
        let mut bytes = vec![0; length];
        self.host.random(&mut bytes);
        self.write_bytes(address, &bytes)?;
        Ok(length as u64)
    }

    fn limit(&mut self, resource: u64, old: u64) -> Outcome {
        if old != 0 {
            let (now, most): (u64, u64) = match resource {
                // RLIMIT_STACK
                3 => (8 << 20, u64::MAX),
                // RLIMIT_NOFILE
                7 => (1024, 4096),
                _ => (u64::MAX, u64::MAX),
            };
            let mut bytes = [0; 16];
            bytes[..8].copy_from_slice(&now.to_le_bytes());
            bytes[8..].copy_from_slice(&most.to_le_bytes());
            self.write_bytes(old, &bytes)?;
        }
        Ok(0)
    }

    /// `getcpu`: 지금의 프로세서와 메모리 노드. 노드는 하나로 보인다.
    fn current_processor(&mut self, processor: u64, node: u64) -> Outcome {
        // `sched_getaffinity`가 알려 주는 번호들 안에 들게 한다.
        let count = self.host.processors().clamp(1, 64);
        let number = self.host.processor() % count;
        if processor != 0 {
            self.write_bytes(processor, &number.to_le_bytes())?;
        }
        if node != 0 {
            self.write_bytes(node, &0u32.to_le_bytes())?;
        }
        Ok(0)
    }

    fn affinity(&mut self, size: u64, address: u64) -> Outcome {
        if size < 8 {
            return Err(Errno::EINVAL);
        }
        let count = self.host.processors().clamp(1, 64);
        let mask = if count == 64 {
            u64::MAX
        } else {
            (1 << count) - 1
        };
        self.write_bytes(address, &mask.to_le_bytes())?;
        Ok(8)
    }

    // ---- 스레드 ----

    /// `clone`: 메모리를 함께 쓰는 새 스레드를 만든다. (프로세스를 새로 만드는 것은 아직 못 한다.)
    fn clone_thread(&mut self, a: [u64; 6], thread: &mut dyn Thread) -> Outcome {
        const VM: u64 = 0x100;
        const THREAD: u64 = 0x1_0000;
        const SET_TLS: u64 = 0x8_0000;
        const PARENT_SET_TID: u64 = 0x10_0000;
        const CHILD_CLEAR_TID: u64 = 0x20_0000;
        const CHILD_SET_TID: u64 = 0x100_0000;
        let [flags, stack, parent_tid, child_tid, tls, _] = a;
        if flags & VM == 0 || flags & THREAD == 0 {
            return Err(Errno::ENOSYS);
        }
        if stack == 0 {
            return Err(Errno::EINVAL);
        }
        let id = self.next_thread;
        if flags & PARENT_SET_TID != 0 {
            self.write_bytes(parent_tid, &id.to_le_bytes())?;
        }
        if flags & CHILD_SET_TID != 0 {
            self.write_bytes(child_tid, &id.to_le_bytes())?;
        }
        thread.spawn(id, stack, (flags & SET_TLS != 0).then_some(tls))?;
        self.next_thread = self.next_thread.wrapping_add(1);
        let clear = if flags & CHILD_CLEAR_TID != 0 {
            child_tid
        } else {
            0
        };
        self.threads.insert(id, clear);
        self.inherit_mask(id, thread.id());
        Ok(u64::from(id))
    }

    /// `exit`: 이 스레드만 끝난다. 마지막 스레드였으면 프로세스가 끝난다.
    /// 프로세스를 끝낸다. 열린 파일을 먼저 닫는다: 소켓을 연 채로 끝나면 Windows는 보내던 것을 버리고
    /// 연결을 끊어 버려서(RST), 상대가 마지막 글을 받지 못한다.
    pub(crate) fn leave(&mut self, status: i32) -> ! {
        self.depart();
        self.files.clear();
        self.host.exit(status)
    }

    fn exit_thread(&mut self, status: i32, thread: &mut dyn Thread) -> Outcome {
        let clear = self.threads.remove(&thread.id()).unwrap_or(0);
        self.forget_thread(thread.id());
        if self.threads.is_empty() {
            self.leave(status);
        }
        // 이 스레드가 끝나기를 기다리는 쪽(`pthread_join`)을 깨운다.
        if clear != 0 && self.write_bytes(clear, &0u32.to_le_bytes()).is_ok() {
            self.wake(clear, 1, u32::MAX);
        }
        thread.leave();
        Ok(0)
    }

    /// `address`에서 잠든 스레드를 `count`까지 깨운다. 깨운 수를 돌려준다.
    fn wake(&mut self, address: u64, count: u64, set: u32) -> u64 {
        let Some(queue) = self.sleepers.get_mut(&address) else {
            return 0;
        };
        let mut woken = 0;
        let mut at = 0;
        while at < queue.len() && woken < count {
            if queue[at].set & set == 0 {
                at += 1;
                continue;
            }
            if let Some(sleeper) = queue.remove(at) {
                sleeper.woken.store(true, Ordering::SeqCst);
                sleeper.wake.notify();
                woken += 1;
            }
        }
        if queue.is_empty() {
            self.sleepers.remove(&address);
        }
        woken
    }

    /// `address`의 값이 `expected`이면 누가 깨울 때까지(또는 `limit`까지) 잔다.
    fn wait(&mut self, address: u64, expected: u32, limit: Option<Duration>, set: u32) -> Outcome {
        // 값을 보는 것과 줄을 서는 것 사이에 깨우는 쪽이 끼어들지 못한다: 둘 다 커널을 잡고 한다.
        if self.read_u32(address)? != expected {
            return Err(Errno::EAGAIN);
        }
        let wake = Arc::clone(&self.current);
        let sleeper = Arc::new(Sleeper {
            woken: AtomicBool::new(false),
            wake: Arc::clone(&wake),
            set,
        });
        self.sleepers
            .entry(address)
            .or_default()
            .push_back(Arc::clone(&sleeper));
        let deadline = self.deadline(limit);
        self.block(Box::new(move || {
            let woke = wake.wait(deadline, || sleeper.woken.load(Ordering::SeqCst));
            Box::new(move |kernel: &mut Kernel| {
                // 시간이 다 된 뒤에 깨워졌을 수도 있다. 커널을 잡은 지금의 상태가 맞다.
                if sleeper.woken.load(Ordering::SeqCst) {
                    return Ok(0);
                }
                if let Some(queue) = kernel.sleepers.get_mut(&address) {
                    queue.retain(|other| !Arc::ptr_eq(other, &sleeper));
                    if queue.is_empty() {
                        kernel.sleepers.remove(&address);
                    }
                }
                Err(if woke == Woke::Kicked {
                    Errno::ERESTARTSYS
                } else {
                    Errno::ETIMEDOUT
                })
            })
        }))
    }

    fn signal(&mut self, key: &str) -> Option<Arc<dyn Signal>> {
        if let Some(signal) = self.wakers.get(key) {
            return Some(Arc::clone(signal));
        }
        let signal = self.host.shared_signal(key)?;
        self.wakers.insert(key.to_string(), Arc::clone(&signal));
        Some(signal)
    }

    /// 함께 보는 메모리의 futex에서 잔다. 깨우는 쪽이 다른 프로세스일 수 있어서 줄을 세울 수 없다.
    /// 신호를 기다리되 오래 기다리지 않고 돌아간다: 까닭 없이 깨어나는 것은 futex에서 허락된 일이고,
    /// 부른 쪽은 값을 다시 보고 다시 잔다.
    fn wait_shared(
        &mut self,
        key: &str,
        address: u64,
        expected: u32,
        limit: Option<Duration>,
    ) -> Outcome {
        const SLICE: Duration = Duration::from_millis(10);
        if self.read_u32(address)? != expected {
            return Err(Errno::EAGAIN);
        }
        let signal = self.signal(key);
        let (span, last) = match limit {
            Some(limit) if limit <= SLICE => (limit, true),
            _ => (SLICE, false),
        };
        self.block(Box::new(move || {
            let woken = match &signal {
                Some(signal) => signal.wait(span),
                None => {
                    std::thread::sleep(span.min(Duration::from_millis(1)));
                    false
                }
            };
            Box::new(move |_: &mut Kernel| {
                if woken || !last {
                    Ok(0)
                } else {
                    Err(Errno::ETIMEDOUT)
                }
            })
        }))
    }

    fn futex(&mut self, a: [u64; 6]) -> Outcome {
        let [address, operation, value, extra, second, third] = a;
        if address % 4 != 0 {
            return Err(Errno::EINVAL);
        }
        if let Some(key) = self.memory.shared_key(address) {
            match operation & 0x7f {
                0 | 9 => {
                    let limit = if extra == 0 {
                        None
                    } else if operation & 0x7f == 0 {
                        Some(self.read_duration(extra)?)
                    } else {
                        let until = self.read_duration(extra)?;
                        let (seconds, nanos) = if operation & 256 != 0 {
                            self.host.real_time()
                        } else {
                            self.host.monotonic()
                        };
                        Some(until.saturating_sub(Duration::new(seconds.max(0) as u64, nanos)))
                    };
                    return self.wait_shared(&key, address, value as u32, limit);
                }
                1 | 10 => {
                    // 이 프로세스의 스레드도, 다른 프로세스도 같은 신호를 기다린다.
                    let local = self.wake(address, value & 0xffff_ffff, u32::MAX);
                    if let Some(signal) = self.signal(&key) {
                        signal.set();
                    }
                    return Ok(local.max(1).min(value & 0xffff_ffff));
                }
                _ => {}
            }
        }
        // `FUTEX_PRIVATE_FLAG`(128)는 뜻이 같고, `FUTEX_CLOCK_REALTIME`(256)은 시계를 고른다.
        let real_time = operation & 256 != 0;
        match operation & 0x7f {
            // FUTEX_WAIT: 기다릴 시간이 `extra`에 있다.
            0 => {
                let limit = if extra == 0 {
                    None
                } else {
                    Some(self.read_duration(extra)?)
                };
                self.wait(address, value as u32, limit, u32::MAX)
            }
            // FUTEX_WAIT_BITSET: 기다릴 끝 시각이 `extra`에 있다.
            9 => {
                if third as u32 == 0 {
                    return Err(Errno::EINVAL);
                }
                let limit = if extra == 0 {
                    None
                } else {
                    let until = self.read_duration(extra)?;
                    let (seconds, nanos) = if real_time {
                        self.host.real_time()
                    } else {
                        self.host.monotonic()
                    };
                    Some(until.saturating_sub(Duration::new(seconds.max(0) as u64, nanos)))
                };
                self.wait(address, value as u32, limit, third as u32)
            }
            // FUTEX_WAKE
            1 => Ok(self.wake(address, value & 0xffff_ffff, u32::MAX)),
            // FUTEX_WAKE_BITSET
            10 => Ok(self.wake(address, value & 0xffff_ffff, third as u32)),
            // FUTEX_REQUEUE, FUTEX_CMP_REQUEUE: 몇을 깨우고 나머지는 다른 주소의 줄로 옮긴다.
            3 | 4 => {
                if operation & 0x7f == 4 && self.read_u32(address)? != third as u32 {
                    return Err(Errno::EAGAIN);
                }
                let woken = self.wake(address, value & 0xffff_ffff, u32::MAX);
                let mut moved = 0;
                if let Some(mut queue) = self.sleepers.remove(&address) {
                    let target = self.sleepers.entry(second).or_default();
                    while moved < (extra & 0xffff_ffff) {
                        match queue.pop_front() {
                            Some(sleeper) => target.push_back(sleeper),
                            None => break,
                        }
                        moved += 1;
                    }
                    if target.is_empty() {
                        self.sleepers.remove(&second);
                    }
                    if !queue.is_empty() {
                        self.sleepers.insert(address, queue);
                    }
                }
                Ok(woken + moved)
            }
            _ => Err(Errno::ENOSYS),
        }
    }
}
