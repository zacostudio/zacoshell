//! 파일을 다루는 시스템 콜.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zacosh_kernel::domain::account::{self, Identity};
use zacosh_kernel::domain::permission;

use super::devices::Device;
use super::kernel::{Descriptor, FileLocks, Kernel, Opened, Outcome};
use super::process::Watch;
use super::procfs::{self, Node};
use super::signals::{Info, SIGPIPE, Woke};
use crate::domain::errno::Errno;
use crate::domain::port::{File, Kind, Open, Status, Whence};

/// `AT_FDCWD`.
const HERE: u64 = -100i64 as u64;
/// `O_NONBLOCK`: 읽을 것이 없으면 기다리지 않고 `EAGAIN`으로 돌아온다.
const NON_BLOCKING: u64 = 0x800;
/// 한 번의 읽기나 쓰기에서 옮기는 가장 큰 덩어리.
const CHUNK: usize = 1 << 20;
/// 잠글 수 있는 범위의 끝. "파일 끝까지"는 여기까지다.
const LOCK_LIMIT: u64 = 1 << 62;
/// `flock`이 잠그는 자리. `fcntl`의 잠금이 닿지 않는 곳이다.
const FLOCK_AT: u64 = 1 << 62;
/// 잠금이 풀리기를 기다릴 때 다시 해 보는 사이.
const LOCK_RETRY: std::time::Duration = std::time::Duration::from_millis(20);

/// `.`과 `..`, 겹친 `/`를 정리한 절대 경로.
/// `termios`의 `c_lflag` 비트: Ctrl+C를 신호로, 줄 단위 입력, 메아리.
const ISIG: u32 = 0x1;
const ICANON: u32 = 0x2;
const ECHO: u32 = 0x8;

/// 보통의 터미널 설정 (`stty sane`): 줄 단위 입력과 메아리가 켜져 있다.
fn default_terminal() -> [u8; 36] {
    let mut bytes = [0u8; 36];
    bytes[0..4].copy_from_slice(&0x6d02u32.to_le_bytes());
    bytes[4..8].copy_from_slice(&0x5u32.to_le_bytes());
    bytes[8..12].copy_from_slice(&0xbfu32.to_le_bytes());
    bytes[12..16].copy_from_slice(&0x8a3bu32.to_le_bytes());
    // 특수 글자들: Ctrl+C, Ctrl+\, 지우기, Ctrl+U, Ctrl+D, 그리고 한 글자씩 읽기(VMIN).
    for (index, value) in [
        (0, 3),
        (1, 0x1c),
        (2, 0x7f),
        (3, 0x15),
        (4, 4),
        (6, 1),
        (10, 0x1a),
    ] {
        bytes[17 + index] = value;
    }
    bytes
}

/// 터미널의 지금 설정. 정해 둔 것이 터미널에 남아 있으면 그것이고, 없으면 보통의 설정에 터미널이 입력을
/// 받는 방식(다른 프로그램이 바꿔 두었을 수 있다)을 입힌 것이다.
fn terminal_of(file: &dyn File) -> [u8; 36] {
    if let Some(settings) = file.terminal_settings()
        && let Ok(settings) = <[u8; 36]>::try_from(settings.as_slice())
    {
        return settings;
    }
    let mut bytes = default_terminal();
    if let Some((line, echo, signals)) = file.terminal_style() {
        let mut local = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        for (bit, on) in [(ISIG, signals), (ICANON, line), (ECHO, echo && line)] {
            local = local & !bit | if on { bit } else { 0 };
        }
        bytes[12..16].copy_from_slice(&local.to_le_bytes());
    }
    bytes
}

pub(crate) fn normalize(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    format!("/{}", parts.join("/"))
}

/// 경로의 이름 하나가 가질 수 있는 길이 (`NAME_MAX`, 바이트).
const NAME_MAX: usize = 255;

/// 디렉터리임을 확인한 경로를 이만큼 기억한다. 권한 검사가 디렉터리를 기억하는 것처럼 짧다.
const REMEMBER: Duration = Duration::from_millis(300);

/// 너무 긴 이름이 처음 나오는 자리(바이트). UTF-8이 아니어서 바꿔 읽은 글자는 원래 한 바이트였다고 본다.
fn overlong(path: &str) -> Option<usize> {
    let mut at = 0;
    for part in path.split('/') {
        if part.len() > NAME_MAX {
            let replaced = part.matches(char::REPLACEMENT_CHARACTER).count();
            if part.len() - 2 * replaced > NAME_MAX {
                return Some(at);
            }
        }
        at += part.len() + 1;
    }
    None
}

/// 링크를 따라가는 횟수의 끝 (Linux의 `MAXSYMLINKS`).
const MOST_LINKS: usize = 40;

/// 경로가 무엇으로 끝나는가. 이름을 만들고 지우는 시스템 콜은 끝이 보통 이름일 때만 뜻이 있고, 나머지는
/// 이름 뒤의 `/`까지 링크를 따라가 디렉터리여야 한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Last {
    Name,
    /// `/`가 붙은 이름.
    Slash,
    /// `.`
    Here,
    /// `..`
    Above,
    /// `/`만 있다.
    Root,
}

impl Last {
    fn of(path: &str) -> Self {
        let name = path.trim_end_matches('/');
        match name.rsplit('/').next().unwrap_or("") {
            "" => Self::Root,
            "." => Self::Here,
            ".." => Self::Above,
            _ if name.len() < path.len() => Self::Slash,
            _ => Self::Name,
        }
    }

    /// 만들거나 지울 이름이 아닌가 (`.`, `..`, `/`).
    fn is_place(self) -> bool {
        matches!(self, Self::Here | Self::Above | Self::Root)
    }
}

/// 경로에 `..`이 있는가. 거의 모든 경로는 첫 검사에서 끝난다.
fn climbs(path: &str) -> bool {
    path.contains("..") && path.split('/').any(|part| part == "..")
}

/// 경로를 이루는 이름들을 거꾸로. 뒤에서부터 꺼내 쓴다.
fn steps(path: &str) -> impl Iterator<Item = String> + '_ {
    path.rsplit('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .map(str::to_string)
}

/// 디렉터리의 경로와 그 안의 이름. 최상위의 경로는 빈 글이다.
fn parted(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// 다른 곳이 붙은 자리인가 (`/tmp`, `/c`, 사용자의 홈): 그 Windows 폴더가 바로 위 폴더 안의 같은 이름이 아니다.
/// 그 폴더가 Windows의 링크여도 여기서는 붙은 자리일 뿐이고, 그 위는 글에 적힌 위다.
fn is_mount(path: &str) -> bool {
    let mounts = permission::world().mounts;
    let native = mounts.to_windows(path);
    let above = mounts.to_windows(match parted(path).0 {
        "" => "/",
        above => above,
    });
    parted(native.trim_end_matches('/')).0 != above.trim_end_matches('/')
}

/// Linux 배포판에서 `/usr` 아래로 가는 링크인 것들 (`/bin`, `/lib64` 등)이면 그 진짜 자리.
fn merged(path: &str) -> Option<String> {
    if !matches!(path, "/bin" | "/sbin" | "/lib" | "/lib64") {
        return None;
    }
    let mounts = permission::world().mounts;
    let real = format!("/usr{path}");
    (mounts.to_windows(path) == mounts.to_windows(&real)).then_some(real)
}

/// 파일에 하려는 일.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wish {
    Read,
    /// 파일이면 실행, 디렉터리면 지나가기.
    Execute,
    /// 있는 것의 내용이나 속성을 고친다.
    Write,
    /// 그 이름을 만들거나 지우거나 바꾼다.
    ChangeEntry,
}

fn mode(status: &Status) -> u32 {
    let kind = match status.kind {
        Kind::Regular => 0o100_000,
        Kind::Directory => 0o040_000,
        Kind::Link => 0o120_000,
        Kind::Character => 0o020_000,
        Kind::Pipe => 0o010_000,
        Kind::Socket => 0o140_000,
    };
    kind | (status.permissions & 0o7777)
}

/// 파일의 주인과 그룹.
type Owner = (u32, u32);

/// `struct stat` (x86-64, 144바이트).
fn stat_bytes(status: &Status, owner: Owner) -> [u8; 144] {
    let mut bytes = [0; 144];
    let mut put = |at: usize, value: u64| bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
    put(0, status.device);
    put(8, status.inode);
    put(16, status.links);
    put(24, u64::from(mode(status)) | (u64::from(owner.0) << 32));
    put(32, u64::from(owner.1));
    put(48, status.size);
    put(56, 4096);
    put(64, status.size.div_ceil(512));
    put(72, status.accessed.0 as u64);
    put(80, u64::from(status.accessed.1));
    put(88, status.modified.0 as u64);
    put(96, u64::from(status.modified.1));
    put(104, status.changed.0 as u64);
    put(112, u64::from(status.changed.1));
    bytes
}

/// `struct statx` (256바이트).
fn statx_bytes(status: &Status, owner: Owner) -> [u8; 256] {
    let mut bytes = [0; 256];
    let mut put32 = |at: usize, value: u32| bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    // 기본 항목을 모두 채웠다 (`STATX_BASIC_STATS`).
    put32(0, 0x7ff);
    put32(4, 4096);
    put32(16, status.links as u32);
    put32(20, owner.0);
    put32(24, owner.1);
    put32(28, mode(status) & 0xffff);
    put32(136, (status.device >> 8) as u32);
    put32(140, (status.device & 0xff) as u32);
    let mut put = |at: usize, value: u64| bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
    put(32, status.inode);
    put(40, status.size);
    put(48, status.size.div_ceil(512));
    for (at, time) in [
        (64, status.accessed),
        (80, status.changed),
        (96, status.changed),
        (112, status.modified),
    ] {
        put(at, time.0 as u64);
        put(at + 8, u64::from(time.1));
    }
    bytes
}

impl Kernel {
    pub(crate) fn descriptor(&self, number: u64) -> Result<&Descriptor, Errno> {
        self.files
            .get(usize::try_from(number).map_err(|_| Errno::EBADF)?)
            .and_then(Option::as_ref)
            .ok_or(Errno::EBADF)
    }

    pub(crate) fn opened(&self, number: u64) -> Result<Arc<Mutex<Opened>>, Errno> {
        Ok(Arc::clone(&self.descriptor(number)?.opened))
    }

    /// 가장 작은 빈 번호(`least` 이상)에 넣는다.
    pub(crate) fn install(&mut self, descriptor: Descriptor, least: usize) -> Result<u64, Errno> {
        let free = (least..self.files.len()).find(|index| self.files[*index].is_none());
        let index = match free {
            Some(index) => index,
            None => {
                let index = self.files.len().max(least);
                if index >= 4096 {
                    return Err(Errno::EMFILE);
                }
                self.files.resize(index + 1, None);
                index
            }
        };
        self.files[index] = Some(descriptor);
        Ok(index as u64)
    }

    /// 있는 것을 찾는 경로를 절대 경로로 푼다. 상대 경로는 `directory`(파일 번호나 `AT_FDCWD`)에서 시작한다.
    /// 끝 이름이 링크여도 따라가지 않은 채로 준다: 끝에 `/`가 붙었으면([`Last`]) 부르는 쪽이 따라간다.
    pub(crate) fn resolve(&mut self, directory: u64, path: &str) -> Result<String, Errno> {
        self.resolve_as(directory, path, Last::of(path) != Last::Name)
    }

    /// 만들거나 지우거나 이름을 바꿀 이름을 푼다. 이름 뒤의 `/`는 부르는 쪽이 저마다의 규칙으로 다룬다.
    fn resolve_entry(&mut self, directory: u64, path: &str) -> Result<(String, Last), Errno> {
        let last = Last::of(path);
        Ok((self.resolve_as(directory, path, last.is_place())?, last))
    }

    /// `within`이면 그 경로가 디렉터리여야 한다.
    fn resolve_as(&mut self, directory: u64, path: &str, within: bool) -> Result<String, Errno> {
        let mut full = self.absolute(directory, path)?;
        if climbs(path) || procfs::passes_link(&full) {
            let base = self.base(directory, path)?;
            full = self.walk(&base, path, false)?;
        } else if let Some(at) = overlong(path) {
            // 그 앞에서 먼저 막히면 그것부터 알린다. `/proc`에는 이름의 길이 제한이 없다.
            let above = match &path[..at] {
                "" => self.absolute(directory, ".")?,
                above => self.absolute(directory, above)?,
            };
            if !procfs::covers(&above) {
                let inside = format!("{}/_", above.trim_end_matches('/'));
                return Err(self.obstacle(&inside).unwrap_or(Errno::ENAMETOOLONG));
            }
        }
        self.walked.push(full.clone());
        // 지나갈 수 없는 디렉터리 안의 것은 있는지도 알 수 없다.
        if !self.reaches(&full) {
            return Err(Errno::EACCES);
        }
        if within && full != "/" && self.status_of(&full, true)?.kind != Kind::Directory {
            return Err(Errno::ENOTDIR);
        }
        Ok(full)
    }

    /// `base`에서 `path`를 이름 하나씩 밟아 간다. Linux처럼 `..`은 지금까지 닿은 진짜 디렉터리의 위이고,
    /// `/proc` 안의 링크(`/proc/self/cwd`)는 거기서 갈아탄다.
    ///
    /// 그 밖의 링크는 `..`이 그것을 되짚을 때만 푼다. 나머지는 적힌 이름 그대로 두어 Windows가 따라가게 한다:
    /// 같은 파일은 어떻게 가든 같은 이름(그리고 거기서 만든 번호)으로 보여야 한다. `real`이면 모두 푼다.
    fn walk(&mut self, base: &str, path: &str, real: bool) -> Result<String, Errno> {
        // 최상위는 빈 글로 둔다.
        let mut current = String::new();
        let mut rest: Vec<String> = steps(path).collect();
        if !path.starts_with('/') {
            if real {
                rest.extend(steps(base));
            } else {
                current.push_str(base.trim_end_matches('/'));
            }
        }
        let mut links = 0;
        while let Some(name) = rest.pop() {
            let up = name == "..";
            if up {
                if current.is_empty() {
                    continue;
                }
                if !real && !self.reaches(&current) {
                    return Err(self.stuck(current, Errno::EACCES));
                }
            } else {
                if overlong(&name).is_some() && !procfs::covers(&current) {
                    let inside = format!("{current}/_");
                    return Err(self.obstacle(&inside).unwrap_or(Errno::ENAMETOOLONG));
                }
                current = procfs::aliased(format!("{current}/{name}"));
                let jumps = !rest.is_empty() && procfs::passes_link(&format!("{current}/_"));
                if !real && !jumps {
                    continue;
                }
            }
            let target = match self.link_at(&current) {
                Ok(target) => target,
                Err(_) if real && !up => None,
                Err(error) => return Err(self.stuck(current, error)),
            };
            let Some(target) = target else {
                if up {
                    // `..`도 그 디렉터리 안의 이름이라, 지나갈 권한이 있어야 한다.
                    if !real && !self.reaches(&format!("{current}/_")) {
                        return Err(self.stuck(current, Errno::EACCES));
                    }
                    current.truncate(parted(&current).0.len());
                }
                continue;
            };
            links += 1;
            if links > MOST_LINKS {
                return Err(Errno::ELOOP);
            }
            if up {
                rest.push(name);
            }
            if target.starts_with('/') {
                current.clear();
            } else if procfs::covers(&current) {
                // 파이프나 소켓(`pipe:[3]`)은 지나갈 수 없다.
                return Err(Errno::ENOTDIR);
            } else {
                current.truncate(parted(&current).0.len());
            }
            rest.extend(steps(&target));
        }
        if current.is_empty() {
            current.push('/');
        }
        Ok(current)
    }

    /// `path`에서 막혔다. 까닭을 짚어 볼 수 있게([`Kernel::blamed`]) 적어 둔다.
    fn stuck(&mut self, path: String, error: Errno) -> Errno {
        self.walked.push(path);
        error
    }

    /// `path`가 링크면 가리키는 곳이고, 디렉터리면 `None`이다. 둘 다 아니면 `ENOTDIR`이다.
    fn link_at(&mut self, path: &str) -> Result<Option<String>, Errno> {
        if let Some(real) = merged(path) {
            return Ok(Some(real));
        }
        let made = procfs::covers(path);
        let kind = self.status_of(path, !made && is_mount(path))?.kind;
        if kind == Kind::Directory {
            return Ok(None);
        }
        if kind != Kind::Link {
            return Err(Errno::ENOTDIR);
        }
        if made {
            return match self.made(path)? {
                Node::Link(target) => Ok(Some(target)),
                _ => Err(Errno::ENOTDIR),
            };
        }
        let target = self.host.read_link(path)?;
        // 드라이브 글자가 없는 볼륨이나 네트워크로 가는 Windows의 링크: 가상 경로로 적을 수 없다. 거기 붙은
        // 자리로 본다.
        let foreign = target.starts_with("//")
            || ["Volume{", "UNC/"]
                .iter()
                .any(|head| target.starts_with(head))
                && self
                    .host
                    .status(&format!("{}/{target}", parted(path).0), true)
                    .is_err();
        if foreign && self.host.status(path, true)?.kind == Kind::Directory {
            return Ok(None);
        }
        Ok(Some(target))
    }

    /// 링크를 모두 푼 현재 디렉터리 (`getcwd`, `/proc/self/cwd`). 풀 수 없으면 적힌 그대로다.
    fn real_directory(&mut self) -> String {
        let path = self.directory.clone();
        self.walk("/", &path, true).unwrap_or(path)
    }

    /// 새로 만들 이름을 푼다 (`symlink`, `link`). 디렉터리가 아닌 것은 `/`를 붙인 이름으로 만들 수 없다.
    /// 보통 이름이 이미 있는지는 만드는 쪽이 본다.
    fn resolve_new(&mut self, directory: u64, path: &str) -> Result<String, Errno> {
        let (path, last) = self.resolve_entry(directory, path)?;
        if last.is_place() {
            return Err(Errno::EEXIST);
        }
        if last == Last::Slash {
            self.status_of(&path, false)?;
            return Err(Errno::EEXIST);
        }
        Ok(path)
    }

    fn reaches(&self, path: &str) -> bool {
        procfs::covers(path) || permission::world().reach(&self.who(), path).is_ok()
    }

    /// `path`로 가는 길을 위에서부터 짚어 처음 막히는 곳의 오류. 끝 이름은 보지 않는다.
    fn obstacle(&mut self, path: &str) -> Option<Errno> {
        for (at, _) in path.match_indices('/').skip(1) {
            let above = &path[..at];
            if !self.reaches(above) {
                return Some(Errno::EACCES);
            }
            match self.status_of(above, true) {
                Ok(status) if status.kind == Kind::Directory => {}
                Ok(_) => return Some(Errno::ENOTDIR),
                Err(error) => return Some(error),
            }
        }
        (!self.reaches(path)).then_some(Errno::EACCES)
    }

    /// 경로를 받는 시스템 콜이 실패한 까닭을 Linux처럼 고친다: 파일을 디렉터리처럼 지나가려 했으면 `ENOTDIR`이다.
    /// Windows는 그것을 없는 경로라고 하고, 권한 검사는 지나갈 수 없는 디렉터리로 본다.
    /// 성공한 시스템 콜에 값을 물리지 않게 실패한 뒤에만 본다.
    pub(crate) fn blamed(&mut self, error: Errno) -> Errno {
        if !matches!(error, Errno::ENOENT | Errno::EACCES) {
            return error;
        }
        let walked = std::mem::take(&mut self.walked);
        if walked.is_empty() {
            return error;
        }
        // 프로그램은 같은 디렉터리에서 없는 이름을 잇달아 찾으므로(PATH, 라이브러리, 모듈) 디렉터리임을
        // 확인한 것을 잠깐 기억한다. 시계를 읽는 값이 싸지 않은 컴퓨터가 있어 한 번만 읽는다.
        let now = Instant::now();
        for path in walked {
            // 아래에서 위로 가며 처음 있는 것을 찾는다: 거의 언제나 바로 위나 그 위다. 그것이 디렉터리면
            // 그 앞도 모두 디렉터리다.
            for (at, _) in path.rmatch_indices('/') {
                let above = &path[..at];
                if above.is_empty()
                    || self
                        .passable
                        .get(above)
                        .is_some_and(|at| now.duration_since(*at) < REMEMBER)
                {
                    break;
                }
                let Ok(status) = self.status_of(above, true) else {
                    continue;
                };
                if status.kind == Kind::Directory {
                    if self.passable.len() >= 1024 {
                        self.passable.clear();
                    }
                    self.passable.insert(above.to_string(), now);
                    break;
                }
                // 파일을 지나가려 했다. 그 앞에 지나갈 수 없는 디렉터리가 있으면 그것이 먼저다.
                return match self.obstacle(&path) {
                    Some(Errno::ENOTDIR) => Errno::ENOTDIR,
                    _ => error,
                };
            }
        }
        error
    }

    /// 글로만 푼 절대 경로.
    fn absolute(&self, directory: u64, path: &str) -> Result<String, Errno> {
        if path.is_empty() {
            return Err(Errno::ENOENT);
        }
        if path.starts_with('/') {
            return Ok(procfs::aliased(normalize(path)));
        }
        let base = self.base(directory, path)?;
        Ok(procfs::aliased(normalize(&format!("{base}/{path}"))))
    }

    /// `path`를 풀기 시작할 디렉터리.
    fn base(&self, directory: u64, path: &str) -> Result<String, Errno> {
        if path.starts_with('/') {
            return Ok("/".to_string());
        }
        if directory as i32 == -100 {
            return Ok(self.directory.clone());
        }
        let opened = self.opened(directory)?;
        let opened = opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if opened.path.is_empty() {
            return Err(Errno::ENOTDIR);
        }
        Ok(opened.path.clone())
    }

    pub(crate) fn status_of(&mut self, path: &str, follow: bool) -> Result<Status, Errno> {
        if Device::at(path, || 0).is_some() {
            return Ok(Device::status());
        }
        // 열어 둔 파일을 가리키는 이름: 그 파일 자체를 본다 (파이프처럼 경로가 없는 것도 있다).
        if follow && let Some(number) = self.descriptor_named(path) {
            let opened = self.opened(number)?;
            return opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .file
                .status();
        }
        if procfs::covers(path) {
            return match self.made(path)? {
                Node::Link(target) if follow => {
                    // 링크를 따라가는 횟수에는 끝이 있다.
                    let target = self.through_made(target)?;
                    if !procfs::covers(&target) {
                        return self.host.status(&target, true);
                    }
                    match self.made(&target)? {
                        Node::Link(_) => Err(Errno::ELOOP),
                        _ => self.status_of(&target, false),
                    }
                }
                Node::Link(_) => Ok(procfs::status(Kind::Link)),
                Node::Directory(_) => Ok(procfs::status(Kind::Directory)),
                Node::Text(_) => Ok(procfs::status(Kind::Regular)),
            };
        }
        self.host.status(path, follow)
    }

    /// `/proc` 안의 링크를 끝까지 따라간 경로. 그 밖의 경로는 그대로다.
    pub(crate) fn through_made(&mut self, path: String) -> Result<String, Errno> {
        let mut path = path;
        for _ in 0..8 {
            if !procfs::covers(&path) {
                break;
            }
            match self.made(&path)? {
                Node::Link(target) => path = target,
                _ => break,
            }
        }
        Ok(path)
    }

    pub(crate) fn open(
        &mut self,
        directory: u64,
        path: u64,
        flags: u64,
        permissions: u64,
    ) -> Outcome {
        let text = self.read_text(path)?;
        let last = Last::of(&text);
        // `/`나 `.`으로 끝나는 이름의 파일은 만들 수 없다 (`O_CREAT`). 그 이름이 있든 없든 디렉터리라고 답한다.
        if flags & 0x40 != 0 && last != Last::Name {
            let (path, _) = self.resolve_entry(directory, &text)?;
            return Err(if !last.is_place() {
                self.obstacle(&path).unwrap_or(Errno::EISDIR)
            } else if flags & 0x80 != 0 {
                Errno::EEXIST
            } else {
                Errno::EISDIR
            });
        }
        let mut path = self.resolve(directory, &text)?;
        // 열어 둔 파일을 가리키는 이름(`/dev/stdin`, `/dev/fd/3`). 경로가 있는 보통 파일과 디렉터리는
        // Linux처럼 그 경로를 새로 연다(자리와 깃발을 나눠 쓰지 않고, 권한도 다시 본다). 파이프, 터미널,
        // 소켓처럼 다시 열 수 없는 것은 그 파일을 하나 더 가리킨다.
        if let Some(number) = self.descriptor_named(&path) {
            let descriptor = self.descriptor(number)?.clone();
            let again = descriptor.socket.is_none().then(|| {
                let mut opened = descriptor
                    .opened
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let plain = !opened.path.is_empty()
                    && !procfs::covers(&opened.path)
                    && !opened.file.is_terminal()
                    && opened
                        .file
                        .status()
                        .is_ok_and(|status| matches!(status.kind, Kind::Regular | Kind::Directory));
                plain.then(|| opened.path.clone())
            });
            match again.flatten() {
                Some(real) => path = real,
                None => return self.duplicate(number, None, flags & 0x8_0000 != 0),
            }
        }
        let path = self.through_made(path)?;
        let options = Open {
            read: flags & 3 != 1,
            write: flags & 3 != 0,
            create: flags & 0x40 != 0,
            exclusive: flags & 0x80 != 0,
            truncate: flags & 0x200 != 0,
            append: flags & 0x400 != 0,
            directory: flags & 0x1_0000 != 0,
        };
        let seed = {
            let mut seed = [0; 8];
            self.host.random(&mut seed);
            u64::from_le_bytes(seed)
        };
        let device = Device::at(&path, || seed);
        let mut made = false;
        let synthetic = procfs::covers(&path);
        if synthetic && (options.write || options.create || options.truncate) {
            return Err(Errno::EACCES);
        }
        if device.is_none() && !synthetic {
            let exists = self.host.status(&path, true).is_ok();
            let allowed = if exists {
                (!options.read || self.may(Wish::Read, &path))
                    && (!(options.write || options.truncate) || self.may(Wish::Write, &path))
            } else if options.create {
                self.may(Wish::ChangeEntry, &path)
            } else {
                self.may(Wish::Read, &path)
            };
            if !allowed {
                return Err(Errno::EACCES);
            }
            made = !exists && options.create;
        }
        let file: Box<dyn File + Send> = match device {
            Some(device) => Box::new(device),
            None if synthetic => {
                let mut file = self.open_made(&path, 0)?;
                if options.directory && file.status()?.kind != Kind::Directory {
                    return Err(Errno::ENOTDIR);
                }
                Box::new(file)
            }
            None => self
                .host
                .open(&path, options, permissions as u32 & 0o7777)?,
        };
        if made {
            self.stamp(&path, permissions as u32, false);
        }
        let descriptor = Descriptor {
            opened: Arc::new(Mutex::new(Opened {
                file,
                path,
                flags: flags & !0x8_0000,
                entries: None,
                entry_at: 0,
            })),
            close_on_exec: flags & 0x8_0000 != 0,
            socket: None,
            poller: None,
        };
        self.install(descriptor, 0)
    }

    pub(crate) fn close(&mut self, number: u64) -> Outcome {
        let opened = Arc::clone(&self.descriptor(number)?.opened);
        if !self.locks.is_empty() {
            self.drop_locks(&opened);
        }
        self.files[number as usize] = None;
        Ok(0)
    }

    pub(crate) fn duplicate(&mut self, from: u64, to: Option<u64>, close_on_exec: bool) -> Outcome {
        let descriptor = Descriptor {
            close_on_exec,
            ..self.descriptor(from)?.clone()
        };
        match to {
            None => self.install(descriptor, 0),
            Some(to) if to == from => Ok(to),
            Some(to) => {
                let index = usize::try_from(to).map_err(|_| Errno::EBADF)?;
                if index >= 4096 {
                    return Err(Errno::EBADF);
                }
                if index >= self.files.len() {
                    self.files.resize(index + 1, None);
                }
                self.files[index] = Some(descriptor);
                Ok(to)
            }
        }
    }

    pub(crate) fn file_control(&mut self, number: u64, command: u64, argument: u64) -> Outcome {
        let descriptor = self.descriptor(number)?.clone();
        match command {
            // F_DUPFD, F_DUPFD_CLOEXEC
            0 | 1030 => {
                let descriptor = Descriptor {
                    close_on_exec: command == 1030,
                    ..descriptor
                };
                self.install(descriptor, argument.min(4096) as usize)
            }
            // F_GETFD, F_SETFD
            1 => Ok(u64::from(descriptor.close_on_exec)),
            2 => {
                if let Some(slot) = self.files[number as usize].as_mut() {
                    slot.close_on_exec = argument & 1 != 0;
                }
                Ok(0)
            }
            // F_GETFL, F_SETFL
            3 => Ok(descriptor
                .opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .flags),
            // 바꿀 수 있는 것은 `O_APPEND`, `O_NONBLOCK` 같은 상태 깃발뿐이다.
            4 => {
                const CHANGEABLE: u64 = 0x400 | 0x800 | 0x2000 | 0x4000 | 0x4_0000;
                let mut opened = descriptor
                    .opened
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                opened.flags = opened.flags & !CHANGEABLE | argument & CHANGEABLE;
                Ok(0)
            }
            // F_SETOWN, F_GETOWN: SIGIO를 받을 프로세스. 그 신호는 보내지 않으므로 받아만 둔다.
            8 => Ok(0),
            9 => Ok(0),
            // F_GETLK, F_SETLK, F_SETLKW와 열린 파일에 거는 것들(F_OFD_*): 파일의 한 범위를 잠근다.
            5 | 36 => self.test_lock(&descriptor.opened, argument),
            6 | 7 | 37 | 38 => {
                self.record_lock(&descriptor.opened, argument, matches!(command, 7 | 38))
            }
            _ => Err(Errno::EINVAL),
        }
    }

    /// 손님의 `struct flock`을 읽는다: (종류, 시작, 끝). 끝은 그 바이트를 포함하지 않는다.
    fn read_lock(
        &mut self,
        opened: &Arc<Mutex<Opened>>,
        address: u64,
    ) -> Result<(u16, u64, u64), Errno> {
        let bytes = self.read_bytes(address, 24)?;
        let kind = u16::from_le_bytes([bytes[0], bytes[1]]);
        let whence = u16::from_le_bytes([bytes[2], bytes[3]]);
        let number = |at: usize| {
            let mut field = [0; 8];
            field.copy_from_slice(&bytes[at..at + 8]);
            i64::from_le_bytes(field)
        };
        let (offset, length) = (number(8), number(16));
        let base = {
            let mut opened = opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match whence {
                0 => 0,
                1 => opened.file.seek(0, Whence::Current)? as i64,
                2 => opened.file.status()?.size as i64,
                _ => return Err(Errno::EINVAL),
            }
        };
        let start = base.checked_add(offset).ok_or(Errno::EINVAL)?;
        let (start, end) = match length {
            0 => (start, LOCK_LIMIT as i64),
            length if length > 0 => (start, start.saturating_add(length)),
            length => (start.saturating_add(length), start),
        };
        if kind > 2 || start < 0 || end <= start {
            return Err(Errno::EINVAL);
        }
        Ok((kind, start as u64, (end as u64).min(LOCK_LIMIT)))
    }

    /// `F_GETLK`: 그 잠금을 걸 수 있는지 알아본다. 걸 수 있으면 종류를 `F_UNLCK`으로 고쳐 준다.
    fn test_lock(&mut self, opened: &Arc<Mutex<Opened>>, address: u64) -> Outcome {
        let (kind, start, end) = self.read_lock(opened, address)?;
        let identity = opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .file
            .identity();
        let mut free = true;
        if let Some(identity) = identity
            && kind != 2
        {
            // 이 프로세스가 이미 쥔 범위는 뺀다. 나머지를 잠가 보고 바로 푼다.
            let (holder, held) = match self.locks.get(&identity) {
                Some(locks) => (Arc::clone(&locks.opened), locks.held.clone()),
                None => (Arc::clone(opened), Vec::new()),
            };
            let mut gaps = vec![(start, end)];
            for (low, high, _) in held {
                gaps = gaps
                    .into_iter()
                    .flat_map(|(from, to)| {
                        [(from, to.min(low)), (from.max(high), to)]
                            .into_iter()
                            .filter(|(from, to)| from < to)
                    })
                    .collect();
            }
            let mut file = holder
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for (from, to) in gaps {
                match file.file.lock(from, to - from, kind == 1) {
                    Ok(()) => {
                        let _ = file.file.unlock(from, to - from);
                    }
                    Err(_) => {
                        free = false;
                        break;
                    }
                }
            }
        }
        if free {
            self.write_bytes(address, &2u16.to_le_bytes())?;
        } else {
            // 누가 쥐고 있는지는 알 수 없다. 번호는 0으로 둔다.
            self.write_bytes(address + 24, &0u32.to_le_bytes())?;
        }
        Ok(0)
    }

    /// `F_SETLK`, `F_SETLKW`: 범위를 잠그거나(읽기, 쓰기) 푼다.
    fn record_lock(&mut self, opened: &Arc<Mutex<Opened>>, address: u64, waits: bool) -> Outcome {
        let (kind, start, end) = self.read_lock(opened, address)?;
        let identity = opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .file
            .identity();
        // 보통 파일이 아니면 다툴 상대가 없다.
        let Some(identity) = identity else {
            return Ok(0);
        };
        let locks = self.locks.entry(identity).or_insert_with(|| FileLocks {
            opened: Arc::clone(opened),
            held: Vec::new(),
        });
        let holder = Arc::clone(&locks.opened);
        let mut file = holder
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Windows의 잠금은 건 범위 그대로만 풀 수 있다. 겹치는 것을 모두 풀고, 범위 밖에 남는 부분을 다시 건다.
        let (inside, outside): (Vec<_>, Vec<_>) = locks
            .held
            .iter()
            .copied()
            .partition(|(low, high, _)| *low < end && start < *high);
        locks.held = outside;
        for (low, high, _) in &inside {
            let _ = file.file.unlock(*low, high - low);
        }
        for (low, high, exclusive) in &inside {
            for (from, to) in [(*low, start.min(*high)), (end.max(*low), *high)] {
                if from < to && file.file.lock(from, to - from, *exclusive).is_ok() {
                    locks.held.push((from, to, *exclusive));
                }
            }
        }
        if kind == 2 {
            if locks.held.is_empty() {
                drop(file);
                self.locks.remove(&identity);
            }
            return Ok(0);
        }
        let exclusive = kind == 1;
        if file.file.lock(start, end - start, exclusive).is_ok() {
            locks.held.push((start, end, exclusive));
            return Ok(0);
        }
        // 걸지 못했다. 범위 안에 쥐고 있던 것을 되돌려 놓는다.
        for (low, high, old) in &inside {
            let (from, to) = ((*low).max(start), (*high).min(end));
            if from < to && file.file.lock(from, to - from, *old).is_ok() {
                locks.held.push((from, to, *old));
            }
        }
        drop(file);
        if !waits {
            return Err(Errno::EAGAIN);
        }
        // 잠금이 풀리기를 기다린다: 조금 쉬고 다시 해 본다. 신호가 오면 그만둔다.
        let opened = Arc::clone(opened);
        let deadline = self.deadline(Some(LOCK_RETRY));
        let wake = Arc::clone(&self.current);
        self.block(Box::new(move || {
            let woke = wake.wait(deadline, || false);
            Box::new(move |kernel: &mut Kernel| match woke {
                Woke::Kicked => Err(Errno::ERESTARTSYS),
                _ => kernel.record_lock(&opened, address, true),
            })
        }))
    }

    /// 닫는 파일에 이 프로세스가 걸어 둔 잠금을 모두 푼다 (POSIX의 규칙: 그 파일을 가리키는 번호를 어느 것이든
    /// 닫으면 풀린다).
    fn drop_locks(&mut self, opened: &Arc<Mutex<Opened>>) {
        let identity = opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .file
            .identity();
        if let Some(locks) = identity.and_then(|identity| self.locks.remove(&identity)) {
            let mut file = locks
                .opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for (low, high, _) in locks.held {
                let _ = file.file.unlock(low, high - low);
            }
        }
    }

    /// `flock`: 열린 파일을 통째로 잠근다. `fcntl`의 잠금과는 따로 논다.
    pub(crate) fn flock(&mut self, number: u64, operation: u64) -> Outcome {
        const NON_BLOCKING_LOCK: u64 = 4;
        let opened = self.opened(number)?;
        self.flocks.retain(|(file, _)| file.strong_count() > 0);
        let at = self.flocks.iter().position(|(file, _)| {
            file.upgrade()
                .is_some_and(|file| Arc::ptr_eq(&file, &opened))
        });
        let held = at.map(|at| self.flocks[at].1);
        let wanted = match operation & !NON_BLOCKING_LOCK {
            1 => Some(false),
            2 => Some(true),
            8 => None,
            _ => return Err(Errno::EINVAL),
        };
        if held == wanted {
            return Ok(0);
        }
        let mut file = opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if file.file.identity().is_none() {
            return Ok(0);
        }
        if held.is_some() {
            let _ = file.file.unlock(FLOCK_AT, 1);
        }
        if let Some(at) = at {
            self.flocks.remove(at);
        }
        let Some(exclusive) = wanted else {
            return Ok(0);
        };
        if file.file.lock(FLOCK_AT, 1, exclusive).is_ok() {
            self.flocks.push((Arc::downgrade(&opened), exclusive));
            return Ok(0);
        }
        if let Some(old) = held
            && file.file.lock(FLOCK_AT, 1, old).is_ok()
        {
            self.flocks.push((Arc::downgrade(&opened), old));
        }
        drop(file);
        if operation & NON_BLOCKING_LOCK != 0 {
            return Err(Errno::EAGAIN);
        }
        let deadline = self.deadline(Some(LOCK_RETRY));
        let wake = Arc::clone(&self.current);
        self.block(Box::new(move || {
            let woke = wake.wait(deadline, || false);
            Box::new(move |kernel: &mut Kernel| match woke {
                Woke::Kicked => Err(Errno::ERESTARTSYS),
                _ => kernel.flock(number, operation),
            })
        }))
    }

    pub(crate) fn read(&mut self, number: u64, address: u64, length: u64) -> Outcome {
        if self.is_socket(number) {
            return self.receive(number, address, length, 0, 0, 0);
        }
        let opened = self.opened(number)?;
        // 기다리지 않는 파일(`eventfd`): 읽을 것이 없으면 생길 때까지 기다렸다가 다시 한다.
        if let Ok(mut file) = opened.try_lock()
            && file.file.polls()
        {
            let waits = file.flags & NON_BLOCKING == 0;
            let mut buffer = vec![0; (length as usize).min(64)];
            let result = file.file.read(&mut buffer);
            drop(file);
            return match result {
                Err(Errno::EAGAIN) if waits => self.watch(
                    vec![Watch {
                        opened: Some(Arc::clone(&opened)),
                        socket: None,
                        events: 1,
                    }],
                    None,
                    Box::new(|_, _| Err(Errno::ERESTARTSYS)),
                ),
                Err(errno) => Err(errno),
                Ok(count) => {
                    self.write_bytes(address, &buffer[..count])?;
                    Ok(count as u64)
                }
            };
        }
        if Self::is_slow(&opened) {
            // 기다리지 않기로 한 파일은 읽을 것이 있을 때만 읽는다.
            if let Ok(mut file) = opened.try_lock()
                && file.flags & NON_BLOCKING != 0
                && !file.file.ready().read
            {
                return Err(Errno::EAGAIN);
            }
            // 줄 단위가 아닌 터미널에서 "한 글자도 기다리지 않는다"(VMIN 0)고 해 두었으면, 온 것이 없을 때
            // VTIME(10분의 1초)만큼만 기다리고 0을 돌려준다.
            let limit = match opened.try_lock() {
                Ok(mut file) if file.file.is_terminal() => {
                    let settings = terminal_of(&*file.file);
                    let limit = (u32::from(settings[12]) & ICANON == 0 && settings[17 + 6] == 0)
                        .then(|| {
                            std::time::Duration::from_millis(u64::from(settings[17 + 5]) * 100)
                        });
                    if limit == Some(std::time::Duration::ZERO) && !file.file.ready().read {
                        return Ok(0);
                    }
                    limit
                }
                _ => None,
            };
            // 터미널이나 파이프에서 읽기: 올 때까지 멈춰 있는 동안 다른 스레드를 막지 않는다.
            let length = (length as usize).min(CHUNK);
            let wake = Arc::clone(&self.current);
            return self.block(Box::new(move || {
                let mut buffer = vec![0; length];
                if let Some(limit) = limit {
                    let until = std::time::Instant::now() + limit;
                    let ready = || {
                        opened
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .file
                            .ready()
                            .read
                    };
                    while !ready() {
                        if std::time::Instant::now() >= until {
                            return Box::new(|_: &mut Kernel| Ok(0));
                        }
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                }
                // 신호가 오면 이 읽기를 그만두게 한다. 그러면 읽은 것 없이 끝난다.
                let result = wake
                    .io(|| {
                        opened
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .file
                            .read(&mut buffer)
                    })
                    .unwrap_or(Err(Errno::EINTR));
                Box::new(move |kernel: &mut Kernel| {
                    let count = result.map_err(|errno| {
                        if errno == Errno::EINTR {
                            Errno::ERESTARTSYS
                        } else {
                            errno
                        }
                    })?;
                    kernel.write_bytes(address, &buffer[..count])?;
                    Ok(count as u64)
                })
            }));
        }
        self.renew(&opened, None);
        let mut buffer = vec![0; (length as usize).min(CHUNK)];
        let count = opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .file
            .read(&mut buffer)?;
        self.write_bytes(address, &buffer[..count])?;
        Ok(count as u64)
    }

    pub(crate) fn read_at(
        &mut self,
        number: u64,
        address: u64,
        length: u64,
        offset: u64,
    ) -> Outcome {
        let opened = self.opened(number)?;
        self.renew(&opened, Some(offset));
        let mut buffer = vec![0; (length as usize).min(CHUNK)];
        let count = opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .file
            .read_at(offset, &mut buffer)?;
        self.write_bytes(address, &buffer[..count])?;
        Ok(count as u64)
    }

    /// 터미널이나 파이프에 쓰기: 받는 쪽이 읽을 때까지 멈춰 있는 동안 다른 스레드를 막지 않는다.
    fn write_slow(&mut self, opened: Arc<Mutex<Opened>>, bytes: Vec<u8>) -> Outcome {
        self.block(Box::new(move || {
            let mut done = 0;
            let mut failure = None;
            {
                let mut opened = opened
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                while done < bytes.len() {
                    match opened.file.write(&bytes[done..]) {
                        Ok(0) => break,
                        Ok(count) => done += count,
                        Err(errno) => {
                            failure = Some(errno);
                            break;
                        }
                    }
                }
            }
            Box::new(move |kernel: &mut Kernel| match failure {
                Some(Errno::EPIPE) if done == 0 => {
                    kernel.broken_pipe();
                    Err(Errno::EPIPE)
                }
                Some(errno) if done == 0 => Err(errno),
                _ => Ok(done as u64),
            })
        }))
    }

    fn is_slow(opened: &Arc<Mutex<Opened>>) -> bool {
        // 다른 스레드가 거기서 멈춰 있다면 그것부터가 느린 파일이다.
        opened
            .try_lock()
            .map_or(true, |opened| opened.file.may_block())
    }

    pub(crate) fn write(&mut self, number: u64, address: u64, length: u64) -> Outcome {
        if self.is_socket(number) {
            return self.send_to(number, address, length, 0, 0, 0);
        }
        let opened = self.opened(number)?;
        if Self::is_slow(&opened) {
            let bytes = self.read_bytes(address, (length as usize).min(CHUNK))?;
            return self.write_slow(opened, bytes);
        }
        let mut done = 0u64;
        while done < length {
            let chunk = ((length - done) as usize).min(CHUNK);
            let bytes = self.read_bytes(address + done, chunk)?;
            let mut opened = opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match opened.file.write(&bytes) {
                Ok(count) => {
                    done += count as u64;
                    if count < chunk {
                        break;
                    }
                }
                Err(Errno::EPIPE) => {
                    drop(opened);
                    self.broken_pipe();
                    return Err(Errno::EPIPE);
                }
                Err(errno) if done == 0 => return Err(errno),
                Err(_) => break,
            }
        }
        Ok(done)
    }

    /// 읽는 쪽이 닫힌 파이프에 썼다. Linux는 `SIGPIPE`를 보낸다: 프로그램이 따로 정하지 않았으면 죽는다.
    pub(crate) fn broken_pipe(&mut self) {
        let (info, thread) = (Info::sent_by(self.process), self.current_thread);
        self.raise(SIGPIPE, info, Some(thread));
    }

    pub(crate) fn write_at(
        &mut self,
        number: u64,
        address: u64,
        length: u64,
        offset: u64,
    ) -> Outcome {
        let opened = self.opened(number)?;
        let bytes = self.read_bytes(address, (length as usize).min(CHUNK))?;
        let count = opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .file
            .write_at(offset, &bytes)?;
        Ok(count as u64)
    }

    /// `iovec` 배열을 읽는다: (주소, 길이)들.
    pub(crate) fn vectors(&self, address: u64, count: u64) -> Result<Vec<(u64, u64)>, Errno> {
        if count > 1024 {
            return Err(Errno::EINVAL);
        }
        (0..count)
            .map(|index| {
                let at = address + index * 16;
                Ok((self.read_u64(at)?, self.read_u64(at + 8)?))
            })
            .collect()
    }

    pub(crate) fn read_vector(&mut self, number: u64, address: u64, count: u64) -> Outcome {
        if self.is_socket(number) {
            return self.receive_vectors(number, address, count);
        }
        let mut total = 0;
        for (base, length) in self.vectors(address, count)? {
            if length == 0 {
                continue;
            }
            let got = self.read(number, base, length)?;
            // 기다려야 하는 읽기는 첫 조각만 채운다. 덜 읽는 것은 허용된다.
            if self.pending.is_some() {
                return Ok(0);
            }
            total += got;
            if got < length {
                break;
            }
        }
        Ok(total)
    }

    pub(crate) fn write_vector(&mut self, number: u64, address: u64, count: u64) -> Outcome {
        if self.is_socket(number) {
            return self.send_vectors(number, address, count);
        }
        let opened = self.opened(number)?;
        if Self::is_slow(&opened) {
            // 조각들을 한데 모아 한 번에 쓴다. 다른 스레드의 글이 사이에 끼지 않는다.
            let mut bytes = Vec::new();
            for (base, length) in self.vectors(address, count)? {
                let room = CHUNK - bytes.len();
                bytes.extend(self.read_bytes(base, (length as usize).min(room))?);
                if bytes.len() >= CHUNK {
                    break;
                }
            }
            return self.write_slow(opened, bytes);
        }
        let mut total = 0;
        for (base, length) in self.vectors(address, count)? {
            if length == 0 {
                continue;
            }
            match self.write(number, base, length) {
                Ok(done) => {
                    total += done;
                    if done < length {
                        break;
                    }
                }
                Err(errno) if total == 0 => return Err(errno),
                Err(_) => break,
            }
        }
        Ok(total)
    }

    pub(crate) fn seek(&mut self, number: u64, offset: i64, whence: u64) -> Outcome {
        let whence = match whence {
            0 => Whence::Start,
            1 => Whence::Current,
            2 => Whence::End,
            _ => return Err(Errno::EINVAL),
        };
        let opened = self.opened(number)?;
        let mut opened = opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // 디렉터리를 처음으로 되감으면 다시 읽는다.
        if offset == 0 && whence == Whence::Start {
            opened.entries = None;
            opened.entry_at = 0;
        }
        opened.file.seek(offset, whence)
    }

    pub(crate) fn truncate(&mut self, number: u64, length: u64) -> Outcome {
        let opened = self.opened(number)?;
        let mut opened = opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        opened.file.truncate(length)?;
        Ok(0)
    }

    pub(crate) fn fstat(&mut self, number: u64, address: u64) -> Outcome {
        let opened = self.opened(number)?;
        let (status, path) = {
            let mut opened = opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (opened.file.status()?, opened.path.clone())
        };
        let (status, owner) = self.owned(status, &path);
        self.write_bytes(address, &stat_bytes(&status, owner))?;
        Ok(0)
    }

    /// 지금 사용자와 그 사람이 든 그룹들.
    fn who(&self) -> Identity {
        Identity::of(self.user)
    }

    /// 지금 사용자가 그 경로에 그 일을 할 수 있는가. Linux의 권한 그대로다.
    fn may(&self, wish: Wish, path: &str) -> bool {
        // `/proc`은 `root`도 고치지 못한다: 만들기, 지우기, 이름 바꾸기가 진짜 폴더에 닿지 않게 한다.
        if procfs::covers(path) {
            return matches!(wish, Wish::Read | Wish::Execute);
        }
        if self.user == account::ROOT && wish != Wish::Execute {
            return true;
        }
        let (world, who) = (permission::world(), self.who());
        match wish {
            Wish::Read => world.access(&who, path, permission::Wish::Read),
            Wish::Write => world.access(&who, path, permission::Wish::Write),
            Wish::Execute => world.access(&who, path, permission::Wish::Execute),
            Wish::ChangeEntry => world
                .reach(&who, path)
                .and_then(|()| world.entry(&who, path)),
        }
        .is_ok()
    }

    /// 방금 만든 파일에 주인과 권한을 적는다.
    fn stamp(&self, path: &str, wanted: u32, directory: bool) {
        let mode = permission::creation_mode(path, wanted, self.mask as u32, directory);
        permission::world().created(&self.who(), path, mode, directory);
    }

    /// 파일의 주인과 그룹을 정하고 권한을 입힌다: 파일에 적힌 것, 없으면 경로로 정한 것.
    /// 경로가 없는 것(파이프, 소켓)은 지금 사용자의 것이다.
    fn owned(&mut self, mut status: Status, path: &str) -> (Status, Owner) {
        if procfs::covers(path) && status.device == procfs::status(Kind::Regular).device {
            let user = self.made_owner(path);
            return (status, (user, user));
        }
        if !path.starts_with('/') {
            let who = self.who();
            return (status, (who.user, who.group));
        }
        let world = permission::world();
        let facts = if status.kind == Kind::Link {
            world.link_facts(path)
        } else {
            world.facts(path)
        };
        let Some(facts) = facts else {
            let user = account::owner(world.mounts, path);
            return (status, (user, user));
        };
        if status.kind != Kind::Link {
            if facts.exact {
                status.permissions = facts.mode;
            } else if status.kind == Kind::Directory
                && let Some(fixed) = account::fixed_mode(world.mounts, path)
            {
                status.permissions = fixed;
            }
        }
        (status, (facts.user, facts.group))
    }

    /// `flags`: `AT_SYMLINK_NOFOLLOW`(0x100), `AT_EMPTY_PATH`(0x1000).
    /// `AT_EMPTY_PATH`면 경로가 0이어도 빈 글과 같다 (Linux 6.11부터).
    pub(crate) fn status_at(
        &mut self,
        directory: u64,
        path: u64,
        flags: u64,
    ) -> Result<(Status, Owner), Errno> {
        let text = if path == 0 && flags & 0x1000 != 0 {
            String::new()
        } else {
            self.read_text(path)?
        };
        if text.is_empty() {
            if flags & 0x1000 == 0 {
                return Err(Errno::ENOENT);
            }
            if directory as i32 == -100 {
                let path = self.directory.clone();
                let status = self.status_of(&path, true)?;
                return Ok(self.owned(status, &path));
            }
            let opened = self.opened(directory)?;
            let (status, path) = {
                let mut opened = opened
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                (opened.file.status()?, opened.path.clone())
            };
            return Ok(self.owned(status, &path));
        }
        let path = self.resolve(directory, &text)?;
        let follow = flags & 0x100 == 0 || Last::of(&text) != Last::Name;
        let status = self.status_of(&path, follow)?;
        // 현재 디렉터리에서 풀었거나 절대 경로일 때만 적어 둔다 (확장 속성 호출이 푸는 방식과 같다).
        // 손님은 번호를 32비트로 주기도 한다.
        if directory as u32 as i32 == -100 || text.starts_with('/') {
            // 링크가 아니면 따라가서 본 것과 같다.
            self.seen = Some((text, follow || status.kind != Kind::Link));
        }
        Ok(self.owned(status, &path))
    }

    pub(crate) fn stat(&mut self, directory: u64, path: u64, address: u64, flags: u64) -> Outcome {
        let (status, owner) = self.status_at(directory, path, flags)?;
        self.write_bytes(address, &stat_bytes(&status, owner))?;
        Ok(0)
    }

    pub(crate) fn extended_stat(
        &mut self,
        directory: u64,
        path: u64,
        flags: u64,
        address: u64,
    ) -> Outcome {
        let (status, owner) = self.status_at(directory, path, flags)?;
        self.write_bytes(address, &statx_bytes(&status, owner))?;
        Ok(0)
    }

    /// `utimensat`, `futimesat`, `utimes`, `utime`: 파일의 시각을 바꾼다. `unit`은 손님이 준 시각의 꼴이다:
    /// 0은 `timespec` 둘(초, 나노초), 1은 `timeval` 둘(초, 마이크로초), 2는 `utimbuf`(초 둘).
    pub(crate) fn set_times(
        &mut self,
        directory: u64,
        path: u64,
        times: u64,
        flags: u64,
        unit: u8,
    ) -> Outcome {
        const NOW: u64 = 0x3fff_ffff;
        const OMIT: u64 = 0x3fff_fffe;
        const NO_FOLLOW: u64 = 0x100;
        let mut follow = flags & NO_FOLLOW == 0;
        // 경로가 없으면 열린 파일 `directory` 자체다 (`futimens`). 현재 디렉터리에서 푸는 것이면 잘못된 주소다.
        let target = if path == 0 && directory as i32 != -100 {
            let opened = self.opened(directory)?;
            let path = opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .path
                .clone();
            if path.is_empty() {
                return Err(Errno::EINVAL);
            }
            path
        } else {
            let path = self.read_text(path)?;
            follow |= Last::of(&path) != Last::Name;
            self.resolve(directory, &path)?
        };
        let now = self.host.real_time();
        let mut wanted = [Some(now), Some(now)];
        if times != 0 {
            for (index, slot) in wanted.iter_mut().enumerate() {
                let (first, second) = match unit {
                    2 => (self.read_u64(times + 8 * index as u64)?, 0),
                    _ => (
                        self.read_u64(times + 16 * index as u64)?,
                        self.read_u64(times + 16 * index as u64 + 8)?,
                    ),
                };
                *slot = match (unit, second) {
                    (0, NOW) => Some(now),
                    (0, OMIT) => None,
                    (0, nanos) if nanos < 1_000_000_000 => Some((first as i64, nanos as u32)),
                    (1, micros) if micros < 1_000_000 => Some((first as i64, micros as u32 * 1000)),
                    (2, _) => Some((first as i64, 0)),
                    _ => return Err(Errno::EINVAL),
                };
            }
        }
        // 주인이거나 쓸 수 있어야 한다.
        if permission::world().owned(&self.who(), &target).is_err()
            && !self.may(Wish::Write, &target)
        {
            return Err(Errno::EACCES);
        }
        self.host.set_times(&target, wanted[0], wanted[1], follow)?;
        Ok(0)
    }

    /// `access`, `faccessat`: `mode`의 4는 읽기, 2는 쓰기, 1은 실행이다.
    pub(crate) fn access(&mut self, directory: u64, path: u64, mode: u64) -> Outcome {
        let path = self.read_text(path)?;
        let path = self.resolve(directory, &path)?;
        self.status_of(&path, true)?;
        if procfs::covers(&path) {
            // 읽기만 하는 곳이다.
            return if mode & 2 != 0 {
                Err(Errno::EACCES)
            } else {
                Ok(0)
            };
        }
        // 실행 권한은 파일에 권한이 적혀 있을 때만 따진다. 적히지 않은 파일은 Windows처럼 실행할 수 있다고 본다.
        let exact = permission::world()
            .facts(&path)
            .is_some_and(|facts| facts.exact || facts.directory);
        if (mode & 2 != 0 && !self.may(Wish::Write, &path))
            || (mode & 4 != 0 && !self.may(Wish::Read, &path))
            || (mode & 1 != 0 && exact && !self.may(Wish::Execute, &path))
        {
            return Err(Errno::EACCES);
        }
        Ok(0)
    }

    /// 경로나 열린 파일이 가리키는 것과, 링크를 따라가서 볼 것인지. `path`가 없으면 `directory`가 열린 파일의
    /// 번호다. `empty`(`AT_EMPTY_PATH`)면 빈 글인 경로도 그렇다.
    fn target(
        &mut self,
        directory: u64,
        path: Option<u64>,
        follow: bool,
        empty: bool,
    ) -> Result<(String, bool), Errno> {
        let text = match path {
            Some(path) => self.read_text(path)?,
            None => String::new(),
        };
        if text.is_empty() && (path.is_none() || empty) {
            if path.is_some() && directory as i32 == -100 {
                return Ok((self.directory.clone(), true));
            }
            let opened = self.opened(directory)?;
            let opened = opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !opened.path.starts_with('/') {
                return Err(Errno::EINVAL);
            }
            return Ok((opened.path.clone(), true));
        }
        let path = self.resolve(directory, &text)?;
        let follow = follow || Last::of(&text) != Last::Name;
        self.status_of(&path, follow)?;
        // 주인, 권한, 시각을 바꾸는 일은 `/proc`에 하지 못한다.
        if procfs::covers(&path) {
            return Err(Errno::EPERM);
        }
        Ok((path, follow))
    }

    /// `chmod`와 그 친척들: 주인과 `root`만 권한을 바꾼다.
    pub(crate) fn change_mode(&mut self, directory: u64, path: Option<u64>, mode: u64) -> Outcome {
        let (path, _) = self.target(directory, path, true, false)?;
        let world = permission::world();
        if world.owned(&self.who(), &path).is_err() {
            return Err(Errno::EPERM);
        }
        // 적을 수 없는 파일 시스템이면 받아만 둔다.
        let _ = world.set_mode(&path, mode as u32 & 0o7777);
        Ok(0)
    }

    /// `chown`과 그 친척들: 주인은 `root`만 바꾸고, 그룹은 주인이 자기가 든 그룹으로만 바꾼다.
    /// 번호가 -1이면 그대로 둔다. `flags`는 `fchownat`의 것이다: `AT_SYMLINK_NOFOLLOW`(0x100),
    /// `AT_EMPTY_PATH`(0x1000).
    pub(crate) fn change_owner(
        &mut self,
        directory: u64,
        path: Option<u64>,
        user: u64,
        group: u64,
        flags: u64,
    ) -> Outcome {
        let (path, follow) =
            self.target(directory, path, flags & 0x100 == 0, flags & 0x1000 != 0)?;
        let pick = |value: u64| (value as u32 != u32::MAX).then_some(value as u32);
        let (user, group) = (pick(user), pick(group));
        let world = permission::world();
        let who = self.who();
        if !who.is_root() {
            let facts = if follow {
                world.facts(&path)
            } else {
                world.link_facts(&path)
            };
            let Some(facts) = facts else {
                return Err(Errno::ENOENT);
            };
            let allowed = facts.user == who.user
                && user.is_none_or(|user| user == facts.user)
                && group.is_none_or(|group| group == facts.group || who.groups.contains(&group));
            if !allowed {
                return Err(Errno::EPERM);
            }
        }
        if user.is_some() || group.is_some() {
            let _ = world.set_owner(&path, user, group, follow);
        }
        Ok(0)
    }

    pub(crate) fn read_link(
        &mut self,
        directory: u64,
        path: u64,
        address: u64,
        size: u64,
    ) -> Outcome {
        let text = self.read_text(path)?;
        let path = self.resolve(directory, &text)?;
        // 끝의 `/`가 링크를 따라가게 했다: 디렉터리다.
        if Last::of(&text) != Last::Name {
            return Err(Errno::EINVAL);
        }
        let target = if procfs::covers(&path) {
            match self.made(&path)? {
                Node::Link(_) if path.ends_with("/cwd") => self.real_directory(),
                Node::Link(target) => target,
                _ => return Err(Errno::EINVAL),
            }
        } else {
            self.host.read_link(&path)?
        };
        let bytes = &target.as_bytes()[..target.len().min(size as usize)];
        self.write_bytes(address, bytes)?;
        Ok(bytes.len() as u64)
    }

    pub(crate) fn remove(&mut self, directory: u64, path: u64, is_directory: bool) -> Outcome {
        let path = self.read_text(path)?;
        let (path, last) = self.resolve_entry(directory, &path)?;
        match last {
            Last::Name | Last::Slash => {}
            _ if !is_directory => return Err(Errno::EISDIR),
            Last::Here => return Err(Errno::EINVAL),
            Last::Above => return Err(Errno::ENOTEMPTY),
            Last::Root => return Err(Errno::EBUSY),
        }
        let kind = self.host.status(&path, false).map(|status| status.kind);
        // 링크를 따라가지 않으므로, `/`가 붙은 링크는 디렉터리가 아니다.
        if !is_directory && last == Last::Slash {
            return Err(match kind? {
                Kind::Directory => Errno::EISDIR,
                _ => Errno::ENOTDIR,
            });
        }
        if kind.is_ok() && !self.may(Wish::ChangeEntry, &path) {
            return Err(Errno::EACCES);
        }
        if is_directory {
            if kind? != Kind::Directory {
                return Err(Errno::ENOTDIR);
            }
            self.host.remove_directory(&path)?;
        } else {
            self.host.unlink(&path)?;
        }
        self.passable.clear();
        Ok(0)
    }

    pub(crate) fn make_directory(
        &mut self,
        directory: u64,
        path: u64,
        permissions: u64,
    ) -> Outcome {
        let path = self.read_text(path)?;
        let (path, last) = self.resolve_entry(directory, &path)?;
        if last.is_place() {
            return Err(Errno::EEXIST);
        }
        if self.host.status(&path, false).is_err() && !self.may(Wish::ChangeEntry, &path) {
            return Err(Errno::EACCES);
        }
        self.host
            .make_directory(&path, permissions as u32 & 0o7777)?;
        self.stamp(&path, permissions as u32, true);
        Ok(0)
    }

    pub(crate) fn rename(
        &mut self,
        from_directory: u64,
        from: u64,
        to_directory: u64,
        to: u64,
    ) -> Outcome {
        let from = self.read_text(from)?;
        let to = self.read_text(to)?;
        let (from, from_last) = self.resolve_entry(from_directory, &from)?;
        let (to, to_last) = self.resolve_entry(to_directory, &to)?;
        if from_last.is_place() || to_last.is_place() {
            return Err(Errno::EBUSY);
        }
        // 이름 뒤의 `/`는 디렉터리를 옮길 때만 된다. 링크는 디렉터리가 아니다.
        if (from_last == Last::Slash || to_last == Last::Slash)
            && (self.status_of(&from, false)?.kind != Kind::Directory
                || self
                    .status_of(&to, false)
                    .is_ok_and(|status| status.kind != Kind::Directory))
        {
            return Err(Errno::ENOTDIR);
        }
        if !self.may(Wish::ChangeEntry, &from) || !self.may(Wish::ChangeEntry, &to) {
            return Err(Errno::EACCES);
        }
        self.host.rename(&from, &to)?;
        self.passable.clear();
        Ok(0)
    }

    /// `symlink`, `symlinkat`.
    pub(crate) fn symbolic_link(&mut self, target: u64, directory: u64, link: u64) -> Outcome {
        let target = self.read_text(target)?;
        if target.is_empty() {
            return Err(Errno::ENOENT);
        }
        let link = self.read_text(link)?;
        let link = self.resolve_new(directory, &link)?;
        if !self.may(Wish::ChangeEntry, &link) {
            return Err(Errno::EACCES);
        }
        self.host.symbolic_link(&target, &link)?;
        Ok(0)
    }

    /// `link`, `linkat`.
    pub(crate) fn hard_link(
        &mut self,
        from_directory: u64,
        from: u64,
        to_directory: u64,
        to: u64,
    ) -> Outcome {
        let from = self.read_text(from)?;
        let to = self.read_text(to)?;
        let within = Last::of(&from) != Last::Name;
        let from = self.resolve(from_directory, &from)?;
        let kind = self.status_of(&from, within)?.kind;
        let to = self.resolve_new(to_directory, &to)?;
        if !self.may(Wish::ChangeEntry, &to) {
            return Err(Errno::EACCES);
        }
        // 디렉터리에는 이름을 더 붙일 수 없다.
        if kind == Kind::Directory {
            return Err(Errno::EPERM);
        }
        self.host.hard_link(&from, &to)?;
        Ok(0)
    }

    pub(crate) fn current_directory(&mut self, address: u64, size: u64) -> Outcome {
        let mut bytes = self.real_directory().into_bytes();
        bytes.push(0);
        if bytes.len() as u64 > size {
            return Err(Errno::ERANGE);
        }
        self.write_bytes(address, &bytes)?;
        Ok(bytes.len() as u64)
    }

    pub(crate) fn change_directory(&mut self, path: u64) -> Outcome {
        let path = self.read_text(path)?;
        let path = self.resolve(HERE, &path)?;
        let path = self.through_made(path)?;
        if self.status_of(&path, true)?.kind != Kind::Directory {
            return Err(Errno::ENOTDIR);
        }
        // 들어갈 권한이 있어야 한다.
        if !self.may(Wish::Execute, &path) {
            return Err(Errno::EACCES);
        }
        self.directory = path;
        Ok(0)
    }

    /// `getdents64`: 디렉터리 항목을 `linux_dirent64` 꼴로 채운다.
    pub(crate) fn directory_entries(&mut self, number: u64, address: u64, size: u64) -> Outcome {
        let opened = self.opened(number)?;
        let mut out = Vec::new();
        {
            let mut opened = opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if opened.entries.is_none() {
                let mut entries = opened.file.entries()?;
                // 장치들은 폴더에 파일로 놓여 있지 않다. Linux에서 보이는 이름으로 보탠다.
                if opened.path == "/dev" {
                    let devices = [
                        ("fd", Kind::Link),
                        ("null", Kind::Character),
                        ("random", Kind::Character),
                        ("stderr", Kind::Link),
                        ("stdin", Kind::Link),
                        ("stdout", Kind::Link),
                        ("tty", Kind::Character),
                        ("urandom", Kind::Character),
                        ("zero", Kind::Character),
                    ];
                    for (index, (name, kind)) in devices.into_iter().enumerate() {
                        if !entries.iter().any(|entry| entry.name == name) {
                            entries.push(crate::domain::port::Entry {
                                name: name.to_string(),
                                kind,
                                inode: index as u64 + 16,
                            });
                        }
                    }
                }
                opened.entries = Some(entries);
                opened.entry_at = 0;
            }
            let mut at = opened.entry_at;
            let entries = opened.entries.as_deref().unwrap_or(&[]);
            while let Some(entry) = entries.get(at) {
                // 머리 19바이트, 이름, 끝의 0. 8바이트 단위로 맞춘다.
                let length = (19 + entry.name.len() + 1).next_multiple_of(8);
                if out.len() + length > size as usize {
                    break;
                }
                let start = out.len();
                out.resize(start + length, 0);
                out[start..start + 8].copy_from_slice(&entry.inode.max(1).to_le_bytes());
                out[start + 8..start + 16].copy_from_slice(&(at as u64 + 1).to_le_bytes());
                out[start + 16..start + 18].copy_from_slice(&(length as u16).to_le_bytes());
                out[start + 18] = match entry.kind {
                    Kind::Pipe => 1,
                    Kind::Character => 2,
                    Kind::Directory => 4,
                    Kind::Regular => 8,
                    Kind::Link => 10,
                    Kind::Socket => 12,
                };
                out[start + 19..start + 19 + entry.name.len()]
                    .copy_from_slice(entry.name.as_bytes());
                at += 1;
            }
            // 항목 하나도 들어가지 않는 크기다.
            if out.is_empty() && at < entries.len() {
                return Err(Errno::EINVAL);
            }
            opened.entry_at = at;
        }
        self.write_bytes(address, &out)?;
        Ok(out.len() as u64)
    }

    /// `ioctl`: 터미널에 묻는 것들만 답한다.
    pub(crate) fn control(&mut self, number: u64, request: u64, address: u64) -> Outcome {
        let opened = self.opened(number)?;
        // 어느 파일에나 통하는 것들.
        match request {
            // FIONBIO: 기다리지 않는 방식을 켜고 끈다.
            0x5421 => {
                let on = self.read_u32(address)? != 0;
                let mut opened = opened
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                opened.flags = opened.flags & !NON_BLOCKING | if on { NON_BLOCKING } else { 0 };
                return Ok(0);
            }
            // FIOASYNC: 읽을 것이 생기면 SIGIO를 보내 달라는 깃발(`O_ASYNC`). 깃발은 기억하지만 신호는 보내지
            // 않는다. 이것을 켜는 프로그램(nginx)은 신호 없이도 `epoll`로 같은 것을 안다.
            0x5452 => {
                const ASYNC: u64 = 0x2000;
                let on = self.read_u32(address)? != 0;
                let mut opened = opened
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                opened.flags = opened.flags & !ASYNC | if on { ASYNC } else { 0 };
                return Ok(0);
            }
            // FIONREAD: 소켓에 와 있는 바이트 수.
            0x541B if self.is_socket(number) => return self.socket_pending(number, address),
            // SIOCGIF…: 네트워크 장치를 묻는다. 어느 소켓으로든 묻는다.
            0x8910..=0x8933 if self.is_socket(number) => {
                return self.interface_control(request, address);
            }
            // FIOCLEX, FIONCLEX: `close_on_exec`을 켜고 끈다.
            0x5451 | 0x5450 => {
                if let Some(slot) = self.files[number as usize].as_mut() {
                    slot.close_on_exec = request == 0x5451;
                }
                return Ok(0);
            }
            _ => {}
        }
        let (terminal, size) = {
            let opened = opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (opened.file.is_terminal(), opened.file.terminal_size())
        };
        if !terminal {
            return Err(Errno::ENOTTY);
        }
        match request {
            // TCGETS: 프로그램이 정해 둔 설정. 입력을 받는 방식은 터미널의 지금 상태를 따른다
            // (다른 프로그램이 바꿔 두었을 수 있다).
            0x5401 => {
                let bytes = terminal_of(
                    &*opened
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .file,
                );
                self.write_bytes(address, &bytes)?;
                Ok(0)
            }
            // TCSETS, TCSETSW, TCSETSF
            0x5402..=0x5404 => {
                let bytes: [u8; 36] = self
                    .read_bytes(address, 36)?
                    .try_into()
                    .map_err(|_| Errno::EFAULT)?;
                let local = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
                let mut opened = opened
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                opened.file.set_terminal_style(
                    local & ICANON != 0,
                    local & ECHO != 0,
                    local & ISIG != 0,
                );
                opened.file.remember_terminal_settings(&bytes);
                Ok(0)
            }
            // TIOCGPGRP
            0x540F => {
                let group = self
                    .courier
                    .foreground()
                    .map_or(self.group, |front| front.0);
                self.write_bytes(address, &group.to_le_bytes())?;
                Ok(0)
            }
            // TIOCSPGRP: 작업 제어를 하는 쉘(`zsh`)이 터미널의 앞쪽에 둘 작업을 정한다. Ctrl+Z가 그 작업을
            // 멈춘다.
            0x5410 => {
                let bytes: [u8; 4] = self
                    .read_bytes(address, 4)?
                    .try_into()
                    .map_err(|_| Errno::EFAULT)?;
                let group = u32::from_le_bytes(bytes);
                // 쉘이 띄운 자식도 제 그룹을 앞에 세우려고 부른다. 그때 작업을 다루는 쉘은 그 부모다.
                let shell = if group == self.group && self.courier.signal(self.parent, 0) {
                    self.parent
                } else {
                    self.known_as
                };
                self.courier.set_foreground(group, shell);
                Ok(0)
            }
            // TIOCSCTTY, TIOCSPGRP: 터미널을 쥔 프로세스 그룹은 하나뿐이다. 작업 제어를 하는 쉘(`zsh`)이
            // 자기를 앞에 세우려고 부른다. 받아들인다.
            0x540E => Ok(0),
            // TIOCGWINSZ
            0x5413 => {
                let (rows, columns) = size.unwrap_or((24, 80));
                let mut bytes = [0u8; 8];
                bytes[0..2].copy_from_slice(&rows.to_le_bytes());
                bytes[2..4].copy_from_slice(&columns.to_le_bytes());
                self.write_bytes(address, &bytes)?;
                Ok(0)
            }
            _ => Err(Errno::EINVAL),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_normalized() {
        assert_eq!(normalize("/a/b/../c/./d//e"), "/a/c/d/e");
        assert_eq!(normalize("/../.."), "/");
        assert_eq!(normalize("/"), "/");
        assert_eq!(normalize("/a/"), "/a");
    }

    #[test]
    fn names_have_a_longest_length_in_bytes() {
        let long = "n".repeat(255);
        assert_eq!(overlong(&format!("/a/{long}/b")), None);
        assert_eq!(overlong(&format!("/a/{long}n/b")), Some(3));
        assert_eq!(overlong(&format!("{long}n")), Some(0));
        // 한글은 한 글자가 세 바이트다.
        assert_eq!(overlong(&"가".repeat(85)), None);
        assert_eq!(overlong(&"가".repeat(86)), Some(0));
        // UTF-8이 아닌 이름 100바이트.
        assert_eq!(overlong(&String::from_utf8_lossy(&[0xb0; 100])), None);
    }

    #[test]
    fn a_path_ends_in_a_name_or_a_place() {
        for (path, last) in [
            ("/a", Last::Name),
            ("a", Last::Name),
            ("/a.", Last::Name),
            ("/a/.b", Last::Name),
            ("..a", Last::Name),
            ("/a/", Last::Slash),
            ("a//", Last::Slash),
            (".", Last::Here),
            ("a/./", Last::Here),
            ("..", Last::Above),
            ("/a/../", Last::Above),
            ("/", Last::Root),
            ("//", Last::Root),
        ] {
            assert_eq!(Last::of(path), last, "{path}");
        }
    }

    #[test]
    fn only_whole_names_climb() {
        assert!(climbs("..") && climbs("/a/../b") && climbs("a/.."));
        assert!(!climbs("/a..b/c...d/..e") && !climbs("/a/./b"));
    }

    #[test]
    fn steps_come_from_the_end() {
        assert_eq!(
            steps("/a//b/./../c/").collect::<Vec<_>>(),
            ["c", "..", "b", "a"]
        );
        assert_eq!(steps("/").count(), 0);
    }

    #[test]
    fn stat_has_the_kernel_layout() {
        let status = Status {
            kind: Kind::Regular,
            permissions: 0o644,
            size: 1000,
            links: 1,
            inode: 7,
            device: 9,
            modified: (100, 5),
            accessed: (200, 6),
            changed: (300, 7),
        };
        let bytes = stat_bytes(&status, (1000, 1000));
        assert_eq!(u64::from_le_bytes(bytes[8..16].try_into().unwrap()), 7);
        assert_eq!(
            u32::from_le_bytes(bytes[24..28].try_into().unwrap()),
            0o100_644
        );
        assert_eq!(u32::from_le_bytes(bytes[28..32].try_into().unwrap()), 1000);
        assert_eq!(u64::from_le_bytes(bytes[48..56].try_into().unwrap()), 1000);
        assert_eq!(u64::from_le_bytes(bytes[64..72].try_into().unwrap()), 2);
        assert_eq!(u64::from_le_bytes(bytes[88..96].try_into().unwrap()), 100);
        let bytes = statx_bytes(&status, (1000, 1000));
        assert_eq!(
            u16::from_le_bytes(bytes[28..30].try_into().unwrap()),
            0o100_644
        );
        assert_eq!(u64::from_le_bytes(bytes[40..48].try_into().unwrap()), 1000);
        assert_eq!(u64::from_le_bytes(bytes[112..120].try_into().unwrap()), 100);
    }
}
