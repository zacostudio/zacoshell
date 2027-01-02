//! 파일을 다루는 시스템 콜.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zacosh_kernel::domain::account::{self, Identity};
use zacosh_kernel::domain::links::normalize;
use zacosh_kernel::domain::permission;

use super::devices::Device;
use super::kernel::{Descriptor, Kernel, Opened, Outcome};
use super::mounts;
use super::process::Watch;
use super::procfs::{self, Node};
use super::signals::SIGPIPE;
use super::terminals::{Named, terminal_in};
use crate::domain::errno::Errno;
use crate::domain::locks::Family;
use crate::domain::port::{
    Allocate, Birth, Entry, File, Kind, Mount, Open, Passed, Status, Whence, device_number,
    filesystem,
};

/// `AT_FDCWD`.
pub(crate) const HERE: u64 = -100i64 as u64;
/// `O_NONBLOCK`: 읽을 것이 없으면 기다리지 않고 `EAGAIN`으로 돌아온다.
pub(crate) const NON_BLOCKING: u64 = 0x800;
/// `O_PATH`: 파일을 열지 않고 자리만 가리킨다.
pub(crate) const PATH_ONLY: u64 = 0x20_0000;

/// 파일에 적힌 주인, 그룹, `st_mode`.
type Marks = (u32, u32, u32);

/// 주인이 `owner`인 파일을 `who`가 `user`와 `group`의 것으로 바꿀 수 있는가.
fn may_give(who: &account::Identity, owner: Owner, user: Option<u32>, group: Option<u32>) -> bool {
    who.is_root()
        || owner.0 == who.user
            && user.is_none_or(|user| user == owner.0)
            && group.is_none_or(|group| group == owner.1 || who.groups.contains(&group))
}

/// `O_DSYNC`. `O_SYNC`에도 들어 있다.
pub(crate) const SYNCHRONOUS: u64 = 0x1000;
/// `*at` 시스템 콜의 깃발들: `AT_SYMLINK_NOFOLLOW`, `AT_SYMLINK_FOLLOW`, `AT_EMPTY_PATH`.
const AT_NO_FOLLOW: u64 = 0x100;
const AT_FOLLOW: u64 = 0x400;
const AT_EMPTY: u64 = 0x1000;
/// `newfstatat`, `statx`가 받는 깃발: 위의 둘과 `AT_NO_AUTOMOUNT`, `AT_STATX_*`.
const STATUS_FLAGS: u64 = AT_NO_FOLLOW | AT_EMPTY | 0x800 | 0x6000;
/// 한 번의 읽기나 쓰기에서 옮기는 가장 큰 덩어리.
pub(crate) const CHUNK: usize = 1 << 20;
/// 이름 붙은 파이프의 상대가 갑자기 죽었는지, 신호가 왔는지 다시 보는 사이.
pub(crate) const FIFO_WAIT: Duration = Duration::from_millis(20);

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

/// 경로의 이름 하나가 가질 수 있는 길이 (`NAME_MAX`, 바이트).
const NAME_MAX: usize = 255;

/// 지나가 본 디렉터리를 이만큼 기억한다. 권한 검사가 디렉터리를 기억하는 것처럼 짧다.
const REMEMBER: Duration = Duration::from_millis(300);

/// 너무 긴 이름인가. UTF-8이 아니어서 바꿔 읽은 글자는 원래 한 바이트였다고 본다.
fn overlong(name: &str) -> bool {
    name.len() > NAME_MAX
        && name.len() - 2 * name.matches(char::REPLACEMENT_CHARACTER).count() > NAME_MAX
}

/// 경로를 나누는 글자. 역슬래시는 Windows의 이름에 들어갈 수 없고 거기서는 경로를 나눈다. 여기서도 나눠야
/// `닫힌디렉터리\파일`이 권한 검사를 비켜 가지 못한다.
const SEPARATORS: [char; 2] = ['/', '\\'];

/// 링크를 따라가는 횟수의 끝 (Linux의 `MAXSYMLINKS`).
const MOST_LINKS: usize = 40;

/// 경로가 무엇으로 끝나는가. 이름을 만들고 지우는 시스템 콜은 끝이 보통 이름일 때만 뜻이 있고, 나머지는
/// 이름 뒤의 `/`까지 링크를 따라가 디렉터리여야 한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Last {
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
    pub(super) fn of(path: &str) -> Self {
        let name = path.trim_end_matches(SEPARATORS);
        match name.rsplit(SEPARATORS).next().unwrap_or("") {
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
    path.contains("..") && path.split(SEPARATORS).any(|part| part == "..")
}

/// 경로를 이루는 이름들을 거꾸로. 뒤에서부터 꺼내 쓴다.
fn steps(path: &str) -> impl Iterator<Item = String> + '_ {
    path.rsplit(SEPARATORS)
        .filter(|part| !part.is_empty() && *part != ".")
        .map(str::to_string)
}

/// 디렉터리의 경로와 그 안의 이름. 최상위의 경로는 빈 글이다.
pub(super) fn parted(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// 경로를 푸는 규칙 (`openat2`의 `resolve`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Rules(u64);

impl Rules {
    const NO_CROSSING: u64 = 0x1;
    const NO_MAGIC: u64 = 0x2;
    const NO_LINKS: u64 = 0x4;
    const BENEATH: u64 = 0x8;
    const IN_ROOT: u64 = 0x10;
    const CACHED: u64 = 0x20;
    /// 손님은 줄 수 없는 것: 권한을 보지 않고, 없는 이름은 디렉터리로 친다. 링크를 만들기 전에 그것이 어디에 닿을지
    /// 미리 따라가 볼 때 쓴다.
    const LOOSE: u64 = 1 << 40;

    fn has(self, bits: u64) -> bool {
        self.0 & bits != 0
    }
}

/// 경로가 가리키는 것. 경로에는 링크도 `..`도 남아 있지 않다(따라가지 않기로 한 끝의 링크만 빼고).
struct Found {
    path: String,
    /// 이미 알아본 것이면 그 상태. 끝 이름이 없으면 오류다.
    status: Option<Result<Status, Errno>>,
}

/// 잠깐 기억해 둔 디렉터리.
#[derive(Clone, Copy)]
pub(crate) struct Known {
    at: Instant,
    /// 최상위에서부터 지나갈 권한을 보며 여기까지 왔다.
    rooted: bool,
    /// 이 디렉터리를 지나갈 수 있는가.
    open: Option<bool>,
    facts: Option<Option<permission::Facts>>,
}

/// 다른 곳이 붙은 자리인가 (`/tmp`, `/c`, 사용자의 홈): 그 Windows 폴더가 바로 위 폴더 안의 같은 이름이 아니다.
/// 그 폴더가 Windows의 링크여도 여기서는 붙은 자리일 뿐이고, 그 위는 글에 적힌 위다.
///
/// `/usr/bin`은 쉘의 도구 폴더와 루트의 폴더를 겹쳐 보여 주는 곳이라, 그 안의 파일은 어느 쪽에 있든 붙은 자리가 아니다.
fn is_mount(path: &str) -> bool {
    if parted(path).0 == "/usr/bin" {
        return false;
    }
    let mounts = permission::world().mounts;
    let native = mounts.to_windows(path);
    let above = mounts.to_windows(match parted(path).0 {
        "" => "/",
        above => above,
    });
    parted(native.trim_end_matches('/')).0 != above.trim_end_matches('/')
}

/// 언제나 링크인 것들이면 그것이 가리키는 곳: Linux 배포판에서 `/usr` 아래로 가는 `/bin`, `/lib64` 등과, 열어 둔
/// 파일을 가리키는 `/dev/fd`, `/dev/stdin` 등. 앞의 것은 적힌 글이 상대 경로다([`merged_text`]).
fn merged(path: &str) -> Option<String> {
    let open = match path {
        "/dev/fd" => Some("/proc/self/fd"),
        "/dev/stdin" => Some("/proc/self/fd/0"),
        "/dev/stdout" => Some("/proc/self/fd/1"),
        "/dev/stderr" => Some("/proc/self/fd/2"),
        _ => None,
    };
    if let Some(open) = open {
        return Some(open.to_string());
    }
    if !matches!(path, "/bin" | "/sbin" | "/lib" | "/lib64") {
        return None;
    }
    let mounts = permission::world().mounts;
    let real = format!("/usr{path}");
    (mounts.to_windows(path) == mounts.to_windows(&real)).then_some(real)
}

/// 붙어 있는 파일 시스템들의 표. 배포판이 링크를 놓아 두지 않았어도 있는 것으로 보인다.
const MOUNT_TABLE: &str = "/etc/mtab";
const MOUNT_TABLE_TEXT: &str = "../proc/self/mounts";

/// 언제나 있는 링크의 상태.
fn open_link(text: &str, inode: u64) -> Status {
    Status {
        size: text.len() as u64,
        ..Status::plain(Kind::Link, 0o777, inode, filesystem::DEVICES).at(mounts::booted())
    }
}

/// [`merged`]인 링크에 적힌 글.
fn merged_text(real: &str) -> &str {
    if real.starts_with("/usr/") {
        &real[1..]
    } else {
        real
    }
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
    // 이름 없는 것(`eventfd`, `epoll`)에는 종류가 없다.
    if status.device == filesystem::ANONYMOUS {
        return status.permissions & 0o7777;
    }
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

/// 차지하는 블록(512바이트)의 수. 파일 시스템은 4096바이트씩 내준다.
fn blocks(status: &Status) -> u64 {
    status.room.div_ceil(4096) * 8
}

/// 입출력에 알맞은 크기 (`st_blksize`).
fn unit(status: &Status) -> u64 {
    if status.device == filesystem::PROCESSES {
        1024
    } else {
        4096
    }
}

/// 파일의 주인과 그룹.
type Owner = (u32, u32);
/// 없던 이름을 만들려는데 그사이에 누가 만들었을 때, 처음부터 다시 보는 횟수.
const ROUNDS: usize = 40;

/// `struct stat` (x86-64, 144바이트).
fn stat_bytes(status: &Status, owner: Owner) -> [u8; 144] {
    let mut bytes = [0; 144];
    let mut put = |at: usize, value: u64| bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
    put(0, status.device);
    put(8, status.inode);
    put(16, status.links);
    put(24, u64::from(mode(status)) | (u64::from(owner.0) << 32));
    put(32, u64::from(owner.1));
    put(40, status.special);
    put(48, status.size);
    put(56, unit(status));
    put(64, blocks(status));
    put(72, status.accessed.0 as u64);
    put(80, u64::from(status.accessed.1));
    put(88, status.modified.0 as u64);
    put(96, u64::from(status.modified.1));
    put(104, status.changed.0 as u64);
    put(112, u64::from(status.changed.1));
    bytes
}

/// `struct statx` (256바이트). `mount`는 붙은 자리의 번호와, 이것이 바로 그 자리인지다. `wanted`는 손님이 달라고 한 항목들이다.
fn statx_bytes(status: &Status, owner: Owner, mount: (u64, bool), wanted: u64) -> [u8; 256] {
    /// `STATX_BASIC_STATS`, `STATX_BTIME`, `STATX_MNT_ID`.
    const BASIC: u32 = 0x7ff;
    const BORN: u32 = 0x800;
    const MOUNT: u32 = 0x1000;
    /// `STATX_ATTR_MOUNT_ROOT`.
    const MOUNT_ROOT: u64 = 0x2000;
    /// 어느 파일 시스템이나 답할 수 있는 속성(AUTOMOUNT, MOUNT_ROOT, DAX)과 ext4가 더 답하는 것.
    const COMMON: u64 = 0x20_3000;
    const DISK: u64 = 0x10_0874;
    // 만들어진 때는 달라고 했고 적혀 있을 때만 준다.
    let born = status.born.filter(|_| wanted & u64::from(BORN) != 0);
    let mut bytes = [0; 256];
    let mut put32 = |at: usize, value: u32| bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    put32(0, BASIC | MOUNT | if born.is_some() { BORN } else { 0 });
    put32(4, unit(status) as u32);
    put32(16, status.links as u32);
    put32(20, owner.0);
    put32(24, owner.1);
    put32(28, mode(status) & 0xffff);
    for (at, device) in [(128, status.special), (136, status.device)] {
        put32(at, (device >> 8) as u32);
        put32(at + 4, (device & 0xff) as u32);
    }
    let mut put = |at: usize, value: u64| bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
    put(8, if mount.1 { MOUNT_ROOT } else { 0 });
    put(32, status.inode);
    put(40, status.size);
    put(48, blocks(status));
    // 주 번호가 0이 아니면 디스크의 것이다.
    put(56, COMMON | if status.device > 0xff { DISK } else { 0 });
    put(144, mount.0);
    for (at, time) in [
        (64, status.accessed),
        (80, born.unwrap_or((0, 0))),
        (96, status.changed),
        (112, status.modified),
    ] {
        put(at, time.0 as u64);
        put(at + 8, u64::from(time.1));
    }
    bytes
}

/// `/dev` 안의 것(`path`)이면 Linux에서 거기 붙어 있는 파일 시스템의 것으로 보인다.
fn placed(path: &str, status: Status) -> Status {
    let Some(device) = mounts::device(path) else {
        return status;
    };
    if path == "/dev/tty" {
        return Status {
            special: device_number(5, 0),
            ..Status::plain(Kind::Character, 0o666, 20, device).at(mounts::booted())
        };
    }
    Status {
        device,
        // 메모리에 있는 파일 시스템의 폴더는 블록을 차지하지 않는다.
        room: if status.kind == Kind::Directory {
            0
        } else {
            status.room
        },
        ..if status.modified == (0, 0) {
            status.at(mounts::booted())
        } else {
            status
        }
    }
}

/// `O_PATH`로 연 것: 열지 않고 자리만 가리킨다. 상태는 물을 때마다 그 자리에서 다시 본다.
pub(crate) struct Place {
    pub(crate) path: String,
    pub(crate) status: Status,
}

impl File for Place {
    fn read(&mut self, _buffer: &mut [u8]) -> Result<usize, Errno> {
        Err(Errno::EBADF)
    }

    fn write(&mut self, _bytes: &[u8]) -> Result<usize, Errno> {
        Err(Errno::EBADF)
    }

    fn seek(&mut self, _offset: i64, _whence: Whence) -> Result<u64, Errno> {
        Err(Errno::EBADF)
    }

    fn read_at(&mut self, _offset: u64, _buffer: &mut [u8]) -> Result<usize, Errno> {
        Err(Errno::EBADF)
    }

    fn write_at(&mut self, _offset: u64, _bytes: &[u8]) -> Result<usize, Errno> {
        Err(Errno::EBADF)
    }

    fn status(&mut self) -> Result<Status, Errno> {
        Ok(self.status)
    }

    fn is_terminal(&self) -> bool {
        false
    }

    fn pass(&self) -> Result<Passed, Errno> {
        Ok(Passed::Made {
            path: self.path.clone(),
            position: 0,
        })
    }

    fn terminal_size(&self) -> Option<(u16, u16)> {
        None
    }

    fn entries(&mut self) -> Result<Vec<Entry>, Errno> {
        Err(Errno::EBADF)
    }

    fn truncate(&mut self, _length: u64) -> Result<(), Errno> {
        Err(Errno::EBADF)
    }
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

    /// 지나가 본 디렉터리들을 잊는다. 디렉터리를 옮기거나 지웠거나, 권한이나 사용자가 바뀌었을 때 부른다.
    pub(crate) fn forget_directories(&mut self) {
        self.plain.clear();
    }

    /// 있는 것을 찾는다. 상대 경로는 `directory`(파일 번호나 `AT_FDCWD`)에서 시작한다.
    /// `follow`면 끝 이름이 링크일 때 따라간다. 끝에 `/`가 붙었으면 언제나 따라가고, 디렉터리여야 한다.
    fn locate(&mut self, directory: u64, path: &str, follow: bool) -> Result<Found, Errno> {
        let last = Last::of(path);
        if last == Last::Name && !climbs(path) && !path.contains('\\') {
            // 거의 모든 경로: 방금 지나가 본 디렉터리 안의 이름이다.
            let base = self.base(directory, path)?;
            let full = normalize(&format!("{base}/{path}"));
            let (above, name) = parted(&full);
            let now = Instant::now();
            // 상대 경로의 첫 이름이면 그 디렉터리만, 아니면 최상위부터 지나온 것이어야 한다.
            let short = !path.contains('/');
            if (short && self.is_plain(above, now) || self.is_rooted(above, now))
                && !overlong(name)
                && !procfs::covers(&full)
            {
                self.look_into(above, now)?;
                if !follow {
                    return Ok(Found {
                        path: full,
                        status: None,
                    });
                }
                let status = self.status_of(&full);
                if !status.is_ok_and(|status| status.kind == Kind::Link) {
                    return Ok(Found {
                        path: full,
                        status: Some(status),
                    });
                }
                // 링크가 가리키는 곳은 그 링크가 든 디렉터리에서 푼다.
                let target = self.link_at(&full)?;
                let Some(target) = target else {
                    return Ok(Found {
                        path: full,
                        status: None,
                    });
                };
                let checked = merged(&full).is_none();
                let above = parted(&full).0.to_string();
                return self.walk_from(above, 1, &target, true, Rules::default(), checked);
            }
        }
        self.walk(
            directory,
            path,
            follow || last != Last::Name,
            Rules::default(),
        )
    }

    /// 지금 사용자가 `path`에 쓸 수 있는가.
    pub(super) fn may_write(&mut self, path: &str) -> Result<(), Errno> {
        self.may(Wish::Write, path)
    }

    /// 있어야 하는 것을 따라가 찾는다.
    pub(crate) fn existing(
        &mut self,
        directory: u64,
        path: &str,
    ) -> Result<(String, Status), Errno> {
        let found = self.locate(directory, path, true)?;
        let status = self.status_of_found(&found)?;
        Ok((found.path, status))
    }

    /// 링크를 끝까지 따라간 경로. 그 이름이 아직 없어도 된다.
    pub(crate) fn resolve(&mut self, directory: u64, path: &str) -> Result<String, Errno> {
        Ok(self.locate(directory, path, true)?.path)
    }

    /// 만들거나 지우거나 이름을 바꿀 이름을 푼다: 끝 이름은 링크여도 따라가지 않는다. 이름 뒤의 `/`는 부르는
    /// 쪽이 저마다의 규칙으로 다룬다.
    fn resolve_entry(&mut self, directory: u64, path: &str) -> Result<(String, Last), Errno> {
        let last = Last::of(path);
        let found = if last == Last::Slash {
            self.walk(directory, path, false, Rules::default())?
        } else {
            self.locate(directory, path, false)?
        };
        Ok((found.path, last))
    }

    fn status_of_found(&mut self, found: &Found) -> Result<Status, Errno> {
        match found.status {
            Some(status) => status,
            None => self.status_of(&found.path),
        }
    }

    /// 방금 본, 링크가 아닌 디렉터리인가. 최상위는 빈 글이다.
    fn is_plain(&self, path: &str, now: Instant) -> bool {
        path.is_empty() || path == self.root || self.known(path, now).is_some()
    }

    /// 방금 최상위에서부터 지나온 디렉터리인가.
    fn is_rooted(&self, path: &str, now: Instant) -> bool {
        path.is_empty()
            || path == self.root
            || self.known(path, now).is_some_and(|known| known.rooted)
    }

    fn known(&self, path: &str, now: Instant) -> Option<&Known> {
        self.plain
            .get(path)
            .filter(|known| now.duration_since(known.at) < REMEMBER)
    }

    /// 디렉터리 `path`(최상위는 빈 글)에 대해 기억할 자리.
    fn remember(&mut self, path: &str, now: Instant) -> &mut Known {
        if self.plain.len() >= 4096 {
            self.plain.clear();
        }
        let fresh = Known {
            at: now,
            rooted: path.is_empty(),
            open: None,
            facts: None,
        };
        let known = self.plain.entry(path.to_string()).or_insert(fresh);
        if now.duration_since(known.at) >= REMEMBER {
            *known = fresh;
        }
        known
    }

    /// 디렉터리 `path`의 주인과 권한.
    fn directory_facts(&mut self, path: &str, now: Instant) -> Option<permission::Facts> {
        if let Some(facts) = self.known(path, now).and_then(|known| known.facts) {
            return facts;
        }
        let facts = permission::world().facts(if path.is_empty() { "/" } else { path });
        self.remember(path, now).facts = Some(facts);
        facts
    }

    /// 디렉터리 `path`에서 이름을 찾아도 되는가. 커널처럼 이름을 찾는 그 디렉터리의 것만 본다: 현재 디렉터리나 열어 둔
    /// 디렉터리의 위가 닫혀 있어도 그 안은 볼 수 있다.
    fn look_into(&mut self, path: &str, now: Instant) -> Result<(), Errno> {
        if self.user == account::ROOT || procfs::covers(path) {
            return Ok(());
        }
        let open = match self.known(path, now).and_then(|known| known.open) {
            Some(open) => open,
            None => {
                let open = self.directory_facts(path, now).is_none_or(|facts| {
                    permission::permits(&self.who(), &facts, permission::Wish::Execute)
                });
                self.remember(path, now).open = Some(open);
                open
            }
        };
        if open { Ok(()) } else { Err(Errno::EACCES) }
    }

    /// 디렉터리 `above`에 있는 링크 `link`로 경로가 끝날 때, 따라가도 되는가 (`protected_symlinks`): 누구나 쓰는
    /// 끈적이 디렉터리에서는 제 링크이거나 그 디렉터리 주인의 링크여야 한다. `root`도 마찬가지다.
    fn may_follow(&mut self, above: &str, link: &str, now: Instant) -> Result<(), Errno> {
        const SHARED: u32 = permission::STICKY | 0o002;
        if procfs::covers(link) {
            return Ok(());
        }
        let Some(facts) = self.directory_facts(above, now) else {
            return Ok(());
        };
        if facts.mode & SHARED != SHARED {
            return Ok(());
        }
        match self.own_owner(link) {
            Some((owner, _)) if owner != self.user && owner != facts.user => Err(Errno::EACCES),
            _ => Ok(()),
        }
    }

    /// 이미 있는 `path`를 `O_CREAT`로 열어도 되는가 (`protected_regular`, `protected_fifos`): 누구나 쓰는 끈적이
    /// 디렉터리에서는 제 것이거나 그 디렉터리 주인의 것이어야 한다. `root`도 마찬가지다.
    fn may_reuse(&mut self, path: &str, kind: Kind) -> Result<(), Errno> {
        self.may_reuse_of(path, |files| files.owner_of(path, kind).0)
    }

    /// [`Files::may_reuse`]이되 그 파일의 주인은 `owner`가 안다.
    fn may_reuse_of(
        &mut self,
        path: &str,
        owner: impl FnOnce(&mut Self) -> u32,
    ) -> Result<(), Errno> {
        const SHARED: u32 = permission::STICKY | 0o002;
        match self.directory_facts(parted(path).0, Instant::now()) {
            Some(above) if above.mode & SHARED == SHARED => {
                let owner = owner(self);
                if owner == self.user || owner == above.user {
                    Ok(())
                } else {
                    Err(Errno::EACCES)
                }
            }
            _ => Ok(()),
        }
    }

    /// 경로를 커널처럼 이름 하나씩 밟아 간다. 디렉터리마다 지나갈 권한을 보고, 링크는 만날 때마다 풀어 그것이
    /// 가리키는 곳까지의 디렉터리들도 똑같이 지나간다. Windows에게 링크를 따라가게 맡기지 않는다: Windows는
    /// 이 권한을 모른다. `..`은 지금까지 닿은 진짜 디렉터리의 위다.
    fn walk(
        &mut self,
        directory: u64,
        path: &str,
        follow: bool,
        rules: Rules,
    ) -> Result<Found, Errno> {
        if path.is_empty() {
            return Err(Errno::ENOENT);
        }
        let now = Instant::now();
        let mut links = 0;
        // 최상위는 빈 글로 둔다.
        let scoped = rules.has(Rules::BENEATH | Rules::IN_ROOT);
        let mut current = String::new();
        if !path.starts_with('/') || scoped {
            let base = self.base(directory, if scoped { "." } else { path })?;
            current = self.enter_all(&base, &mut links, now)?;
        }
        if path.starts_with('/') && rules.has(Rules::BENEATH) {
            return Err(Errno::EXDEV);
        }
        self.walk_from(current, links, path, follow, rules, false)
    }

    /// 따라간 링크들 가운데 가리키는 곳까지 다 온 것이 있으면, 거기가 링크로는 가지 못하게 막은 곳인지 본다.
    /// `marks`는 링크마다 그것을 다 풀었을 때 남아 있을 이름의 수다.
    fn landed(&mut self, marks: &mut Vec<usize>, rest: usize, path: &str) -> Result<(), Errno> {
        let mut any = false;
        while marks.last().is_some_and(|mark| *mark >= rest) {
            marks.pop();
            any = true;
        }
        if any && !procfs::covers(path) {
            let path = if path.is_empty() { "/" } else { path };
            if self.host.is_guarded(path) {
                return Err(Errno::EACCES);
            }
        }
        Ok(())
    }

    /// 이미 지나가 본 디렉터리 `current`에서 `path`를 밟아 간다. `links`는 지금까지 따라간 링크의 수다. `linked`면 `path`가
    /// 링크에 적힌 글이다.
    fn walk_from(
        &mut self,
        mut current: String,
        mut links: usize,
        path: &str,
        follow: bool,
        rules: Rules,
        linked: bool,
    ) -> Result<Found, Errno> {
        let now = Instant::now();
        let loose = rules.has(Rules::LOOSE);
        let scoped = rules.has(Rules::BENEATH | Rules::IN_ROOT);
        let floor = if scoped {
            current.clone()
        } else {
            self.root.clone()
        };
        if path.starts_with('/') && !scoped {
            current.clone_from(&floor);
        }
        let mut rooted = !loose && self.is_rooted(&current, now);
        let mut marks = if linked { vec![0] } else { Vec::new() };
        let last = Last::of(path);
        // `이름/.`은 그 디렉터리 안을 보는 것이라, 끝 이름도 지나가야 한다.
        let inside = last == Last::Here;
        let mut within = follow && last != Last::Name;
        let mut rest: Vec<String> = steps(path).collect();
        loop {
            self.landed(&mut marks, rest.len(), &current)?;
            if !loose && (inside || !rest.is_empty()) {
                self.look_into(&current, now)?;
            }
            let Some(name) = rest.pop() else {
                break;
            };
            if name == ".." {
                // 제 최상위 밖에 있어도(`chroot` 전에 들어가 있던 곳) 쉘의 최상위에서는 멈춘다.
                if current == floor || current.is_empty() {
                    if rules.has(Rules::BENEATH) {
                        return Err(Errno::EXDEV);
                    }
                    continue;
                }
                if rules.has(Rules::NO_CROSSING) && is_mount(&current) {
                    return Err(Errno::EXDEV);
                }
                current.truncate(parted(&current).0.len());
                continue;
            }
            if overlong(&name) && !procfs::covers(&current) {
                return Err(Errno::ENAMETOOLONG);
            }
            let next = format!("{current}/{name}");
            if rules.has(Rules::NO_CROSSING)
                && (is_mount(&next) || procfs::covers(&next) != procfs::covers(&current))
            {
                return Err(Errno::EXDEV);
            }
            let ends = rest.is_empty() && !inside;
            // 어디에 닿는지만 알면 된다: 링크가 아니면 그것이 무엇이든 거기다.
            if ends
                && loose
                && (procfs::covers(&next)
                    || next != MOUNT_TABLE
                        && merged(&next).is_none()
                        && Device::at(&next, || 0).is_none()
                        && self.host.kind(&next) != Ok(Kind::Link))
            {
                self.landed(&mut marks, 0, &next)?;
                return Ok(Found {
                    path: next,
                    status: None,
                });
            }
            if ends && !follow {
                return Ok(Found {
                    path: next,
                    status: None,
                });
            }
            let magic = procfs::is_magic(&next);
            if magic && rules.has(Rules::NO_MAGIC | Rules::NO_LINKS) {
                return Err(Errno::ELOOP);
            }
            if magic && scoped {
                return Err(Errno::EXDEV);
            }
            let target = if ends {
                // 열어 둔 파일을 가리키는 이름: 그 파일 자체다 (파이프처럼 경로가 없는 것도 있다).
                if let Some(number) = self.descriptor_named(&next) {
                    let found = self.found_open(number, next)?;
                    if within
                        && !matches!(found.status, Some(Ok(status)) if status.kind == Kind::Directory)
                    {
                        return Err(Errno::ENOTDIR);
                    }
                    return Ok(found);
                }
                // 다른 프로세스가 열어 둔 파이프.
                if let Some(number) = self.pipe_elsewhere(&next) {
                    if within {
                        return Err(Errno::ENOTDIR);
                    }
                    let status = self
                        .host
                        .open_pipe(number, false, false)
                        .and_then(|mut pipe| pipe.status());
                    return Ok(Found {
                        path: next,
                        status: Some(status),
                    });
                }
                let status = self.status_of(&next);
                match status {
                    Ok(status) if status.kind == Kind::Link => {
                        if !loose {
                            self.may_follow(&current, &next, now)?;
                        }
                        self.link_at(&next)?
                    }
                    Ok(status) if within && !loose && status.kind != Kind::Directory => {
                        return Err(Errno::ENOTDIR);
                    }
                    Err(error) if within && !loose => return Err(error),
                    _ => {
                        self.landed(&mut marks, 0, &next)?;
                        return Ok(Found {
                            path: next,
                            status: Some(status),
                        });
                    }
                }
            } else {
                match self.pass_through(&next, now, rooted) {
                    Err(error) if !loose || error == Errno::EACCES => return Err(error),
                    passed => passed.unwrap_or(None),
                }
            };
            let Some(target) = target else {
                current = next;
                continue;
            };
            // 제 프로세스의 현재 디렉터리나 열어 둔 디렉터리(`/proc/self/cwd`, `/proc/self/fd/3`)는 글을 풀지 않고 바로 그리로
            // 간다: 이미 가 있는 곳이라 그 위를 지나갈 권한은 없어도 된다.
            if magic
                && !loose
                && target.starts_with('/')
                && next.starts_with(&format!("/proc/{}/", self.process))
            {
                links += 1;
                if links > MOST_LINKS {
                    return Err(Errno::ELOOP);
                }
                if ends {
                    let status = self.status_of(&target);
                    if within && !status.is_ok_and(|status| status.kind == Kind::Directory) {
                        return Err(status.err().unwrap_or(Errno::ENOTDIR));
                    }
                    self.landed(&mut marks, 0, &target)?;
                    return Ok(Found {
                        path: target,
                        status: Some(status),
                    });
                }
                current = self.enter_all(&target, &mut links, now)?;
                rooted = self.is_rooted(&current, now);
                continue;
            }
            // 열어 둔 파일이나 프로세스의 디렉터리를 가리키는 `/proc`의 이름과 `/bin` 같은 이름은 사람이 만든 링크가 아니다.
            if !procfs::covers(&next) && merged(&next).is_none() {
                marks.push(rest.len());
            }
            links += 1;
            if links > MOST_LINKS || rules.has(Rules::NO_LINKS) {
                return Err(Errno::ELOOP);
            }
            if target.starts_with('/') {
                if rules.has(Rules::BENEATH) {
                    return Err(Errno::EXDEV);
                }
                // 커널이 만들어 보여 주는 이름(`/proc/self/root`, `/dev/fd`)이 가리키는 것은 이미 전체 경로다.
                if !scoped && (procfs::covers(&next) || merged(&next).is_some()) {
                    current.clear();
                } else {
                    current.clone_from(&floor);
                }
                rooted = !loose && self.is_rooted(&current, now);
            } else if procfs::covers(&next) {
                // 파이프나 소켓(`pipe:[3]`)은 지나갈 수 없다.
                return Err(Errno::ENOTDIR);
            }
            within |= ends && Last::of(&target) != Last::Name;
            rest.extend(steps(&target));
        }
        if current.is_empty() {
            current.push('/');
        }
        Ok(Found {
            path: current,
            status: None,
        })
    }

    /// 디렉터리 `path`(절대 경로)의, 링크를 모두 푼 경로. 최상위는 빈 글이다. 이미 와 있는 디렉터리를 다시 확인하는
    /// 것이라 지나갈 권한은 보지 않는다.
    fn enter_all(&mut self, path: &str, links: &mut usize, now: Instant) -> Result<String, Errno> {
        let path = path.trim_end_matches('/');
        if self.is_plain(path, now) {
            return Ok(path.to_string());
        }
        let before = *links;
        let mut current = String::new();
        let mut rest: Vec<String> = steps(path).collect();
        while let Some(name) = rest.pop() {
            if name == ".." {
                current.truncate(parted(&current).0.len());
                continue;
            }
            let next = format!("{current}/{name}");
            let Some(target) = self.pass_through(&next, now, false)? else {
                current = next;
                continue;
            };
            *links += 1;
            if *links > MOST_LINKS {
                return Err(Errno::ELOOP);
            }
            if target.starts_with('/') {
                current.clear();
            }
            rest.extend(steps(&target));
        }
        // 들어온 뒤에 디렉터리가 링크로 바뀌었다.
        if *links > before && self.settled {
            let place = if current.is_empty() { "/" } else { &current };
            if !procfs::covers(place) && self.host.is_guarded(place) {
                return Err(Errno::EACCES);
            }
        }
        Ok(current)
    }

    /// `path`를 지나간다. 디렉터리면 `None`을, 링크면 가리키는 곳을 준다. 둘 다 아니면 `ENOTDIR`이다. `rooted`면
    /// `path`가 든 디렉터리까지 최상위에서부터 권한을 보며 왔다.
    fn pass_through(
        &mut self,
        path: &str,
        now: Instant,
        rooted: bool,
    ) -> Result<Option<String>, Errno> {
        if let Some(known) = self.plain.get_mut(path)
            && now.duration_since(known.at) < REMEMBER
        {
            known.rooted |= rooted;
            return Ok(None);
        }
        if procfs::covers(path) {
            if path == "/proc/self" {
                return Ok(Some(format!("/proc/{}", self.process)));
            }
            // 제 프로세스의 것은 컴퓨터의 상태를 알아보지 않고 안다.
            let own = path == "/proc"
                || path
                    .strip_prefix("/proc/")
                    .map(|rest| rest.strip_suffix("/fd").unwrap_or(rest))
                    .is_some_and(|name| name == "self" || name.parse() == Ok(self.process));
            if own {
                return Ok(None);
            }
            return match self.made(path)? {
                Node::Directory(_) => Ok(None),
                Node::Link(target) if target.starts_with('/') => Ok(Some(target)),
                _ => Err(Errno::ENOTDIR),
            };
        }
        let kind = match self.status_of(path) {
            Ok(status) => status.kind,
            // Windows가 상태를 보여 주지 않는 디렉터리도 그 안의 것은 열게 해 줄 수 있다.
            Err(Errno::EACCES) => Kind::Directory,
            // `/mnt`처럼 가상 경로에만 있는 디렉터리.
            Err(_)
                if permission::world()
                    .mounts
                    .virtual_children(path, &[])
                    .is_some() =>
            {
                Kind::Directory
            }
            Err(error) => return Err(error),
        };
        if kind == Kind::Link
            && let Some(target) = self.link_at(path)?
        {
            return Ok(Some(target));
        }
        if !matches!(kind, Kind::Directory | Kind::Link) {
            return Err(Errno::ENOTDIR);
        }
        self.remember(path, now).rooted |= rooted;
        Ok(None)
    }

    /// 링크 `path`가 가리키는 곳. 가상 경로로 적을 수 없는 Windows의 링크면 `None`이다: 거기 붙은 자리로 본다.
    fn link_at(&mut self, path: &str) -> Result<Option<String>, Errno> {
        if let Some(real) = merged(path) {
            return Ok(Some(real));
        }
        if procfs::covers(path) {
            return match self.made(path)? {
                Node::Link(target) => Ok(Some(target)),
                _ => Err(Errno::EINVAL),
            };
        }
        let target = match self.host.read_link(path) {
            Err(Errno::ENOENT) if path == MOUNT_TABLE => MOUNT_TABLE_TEXT.to_string(),
            target => target?,
        };
        // 드라이브 글자가 없는 볼륨이나 네트워크로 가는 링크.
        let foreign = target.starts_with("//")
            || ["Volume{", "UNC/"]
                .iter()
                .any(|head| target.starts_with(head))
                && self
                    .host
                    .status(&format!("{}/{target}", parted(path).0), true)
                    .is_err();
        if foreign && self.host.status(path, true)?.kind == Kind::Directory {
            if self.host.is_guarded(path) {
                return Err(Errno::EACCES);
            }
            return Ok(None);
        }
        Ok(Some(target))
    }

    /// 열어 둔 파일 `number`를 가리키는 이름 `name`이 가리키는 것. 다시 찾아갈 수 있는 것이면 그 경로를,
    /// 파이프나 터미널처럼 그럴 수 없는 것이면 이름을 그대로 준다.
    fn found_open(&mut self, number: u64, name: String) -> Result<Found, Errno> {
        let (status, path) = self.status_open(number)?;
        let opened = self.opened(number)?;
        // 그사이 이름이 바뀐 파일은 바뀐 이름으로 연다. 지워진 것은 열어 둔 것에서만 다시 열 수 있다.
        let path = if status.kind == Kind::Regular && path.starts_with('/') {
            let mut opened = opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            self.whereabouts(&mut opened).unwrap_or_default()
        } else {
            path
        };
        let terminal = opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .file
            .is_terminal();
        let again = path.starts_with('/')
            && !terminal
            && (matches!(
                status.kind,
                Kind::Regular | Kind::Directory | Kind::Link | Kind::Pipe
            ) || Device::at(&path, || 0).is_some());
        Ok(Found {
            path: if again { path } else { name },
            status: Some(Ok(status)),
        })
    }

    /// 열어 둔 파일의 상태와 경로.
    pub(crate) fn status_open(&mut self, number: u64) -> Result<(Status, String), Errno> {
        let opened = self.opened(number)?;
        let mut opened = opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let path = opened.path.clone();
        if opened.flags & PATH_ONLY != 0 {
            drop(opened);
            return Ok((self.status_of(&path)?, path));
        }
        Ok((placed(&path, opened.file.status()?), path))
    }

    /// 연 파일과, 그 파일 자신에 적힌 주인과 권한.
    fn look_open(&mut self, number: u64) -> Result<(Option<Marks>, Status, String), Errno> {
        let marked = self.marks_open(number);
        if marked.is_some() {
            let opened = self.opened(number)?;
            let mut opened = opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let path = opened.path.clone();
            return Ok((marked, placed(&path, opened.file.status_but_mode()?), path));
        }
        let (status, path) = self.status_open(number)?;
        Ok((marked, status, path))
    }

    fn marks_open(&mut self, number: u64) -> Option<Marks> {
        let opened = self.opened(number).ok()?;
        let opened = opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (opened.flags & PATH_ONLY == 0)
            .then(|| opened.file.marks())
            .flatten()
    }

    /// 연 파일 자신에 주인과 권한을 적는다.
    fn mark_open(&mut self, number: u64, (user, group, mode): Marks) -> Result<(), Errno> {
        let opened = self.opened(number)?;
        let mut opened = opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(seals) = opened.file.seals()
            && seals & crate::domain::seals::EXEC != 0
            && let Some((_, _, old)) = opened.file.marks()
            && (old ^ mode) & 0o111 != 0
        {
            return Err(Errno::EPERM);
        }
        opened.file.set_marks(user, group, mode);
        Ok(())
    }

    /// 현재 디렉터리의 진짜 경로 (`getcwd`, `/proc/self/cwd`). 쉘이 링크를 지나 들어온 이름을 줄 수도 있다.
    pub(crate) fn real_directory(&mut self) -> Result<String, Errno> {
        let path = self.directory.clone();
        if !self.settled {
            let _ = self.base(HERE, ".");
            return Ok(self.directory.clone());
        }
        match self.enter_all(&path, &mut 0, Instant::now()) {
            Ok(real) if real.is_empty() => Ok("/".to_string()),
            Ok(real) => Ok(real),
            Err(Errno::ENOENT) if !path.starts_with("//") => Err(Errno::ENOENT),
            Err(_) => Ok(path),
        }
    }

    /// 전체 경로 `path`의 링크를 모두 푼 것. 풀 수 없으면 그대로다. 절대 경로가 적힌 링크는 제 최상위에서 푼다.
    pub(crate) fn real_path(&mut self, path: String) -> String {
        if let Some(inner) = self.within(&path) {
            return self.resolve(HERE, &inner).unwrap_or(path);
        }
        // 제 최상위 밖의 것이다.
        let root = std::mem::take(&mut self.root);
        let real = self.resolve(HERE, &path);
        self.root = root;
        real.unwrap_or(path)
    }

    /// 새로 만들 이름을 푼다 (`symlink`, `link`, `mknod`). 디렉터리가 아닌 것은 `/`를 붙인 이름으로 만들 수 없다.
    pub(super) fn resolve_new(&mut self, directory: u64, path: &str) -> Result<String, Errno> {
        let (path, last) = self.resolve_entry(directory, path)?;
        if last.is_place() || self.is_taken(&path) {
            return Err(Errno::EEXIST);
        }
        if last == Last::Slash {
            return Err(Errno::ENOENT);
        }
        self.may_make(&path)?;
        Ok(path)
    }

    /// 새로 만들려는 이름이 이미 있는가.
    fn is_taken(&mut self, path: &str) -> bool {
        self.status_of(path)
            .is_ok_and(|status| status.kind != Kind::Link || !self.host.drop_doubtful_link(path))
    }

    /// 없는 이름 `path`를 만들어도 되는가.
    fn may_make(&mut self, path: &str) -> Result<(), Errno> {
        if procfs::covers(path) {
            // `/proc`은 없는 이름을 끝까지 없다고 한다. `/sys`는 만들지 못하게 할 뿐이다.
            return Err(if path.starts_with("/proc") {
                Errno::ENOENT
            } else {
                self.fixed()
            });
        }
        self.may(Wish::ChangeEntry, path)
    }

    /// 만들어 보여 주는 곳(`/proc`)의 이름을 바꾸려 할 때의 오류: 권한이 없거나, `root`여도 할 수 없다.
    fn fixed(&self) -> Errno {
        if self.user == account::ROOT {
            Errno::EPERM
        } else {
            Errno::EACCES
        }
    }

    /// `path`를 풀기 시작할 디렉터리.
    fn base(&mut self, directory: u64, path: &str) -> Result<String, Errno> {
        let base = self.base_of(directory, path)?;
        self.start.clone_from(&base);
        Ok(base)
    }

    fn base_of(&mut self, directory: u64, path: &str) -> Result<String, Errno> {
        if path.starts_with('/') {
            return Ok(self.root.clone());
        }
        if path.is_empty() {
            return Err(Errno::ENOENT);
        }
        if directory as i32 == -100 {
            // 띄운 쪽이 링크를 지나 들어온 이름을 줄 수 있다. 처음 한 번 진짜 디렉터리로 푼다.
            if !self.settled {
                let path = self.directory.clone();
                if let Ok(real) = self.enter_all(&path, &mut 0, Instant::now()) {
                    self.directory = if real.is_empty() {
                        "/".to_string()
                    } else {
                        real
                    };
                }
                self.settled = true;
            }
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

    /// 루트 폴더에 `/dev`의 폴더를 만든다. 루트 폴더가 없는 배치에서는 만들지 않는다.
    fn make_standing(&mut self, path: &str) -> Result<(), Errno> {
        if permission::world().mounts.root.is_empty() {
            return Err(Errno::ENOENT);
        }
        if path.starts_with("/dev/") {
            self.status_of("/dev")?;
        }
        let mode = if path == "/dev/shm" { 0o1777 } else { 0o755 };
        let birth = Self::birth(&Identity::of(account::ROOT), path, mode, true);
        match self.host.make_directory(path, Some(birth)) {
            Ok(()) => Ok(()),
            // 다른 프로세스가 먼저 만들었다.
            Err(Errno::EEXIST) => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// 그 이름의 상태. 링크면 따라가지 않고 링크라고 답한다.
    pub(crate) fn status_of(&mut self, path: &str) -> Result<Status, Errno> {
        if let Some(status) = self.terminal_status(path) {
            return status;
        }
        if let Some(device) = Device::at(path, || 0) {
            return Ok(placed(path, device.shown()));
        }
        if procfs::covers(path) {
            return self.made_status(path);
        }
        if let Some(real) = merged(path) {
            if procfs::covers(&real) {
                return Ok(open_link(&real, procfs::number(path, self.process)));
            }
            let status = self.host.status(&real, true)?;
            return Ok(Status {
                kind: Kind::Link,
                permissions: 0o777,
                size: merged_text(&real).len() as u64,
                links: 1,
                // 가리키는 디렉터리와는 다른 것이다.
                inode: status.inode ^ 2,
                ..status
            });
        }
        let status = match self.host.status(path, false) {
            Err(Errno::ENOENT) if path == MOUNT_TABLE => {
                let mut status = open_link(MOUNT_TABLE_TEXT, procfs::number(path, self.process));
                status.device = self.host.status("/etc", true)?.device;
                return Ok(status);
            }
            // Linux에는 언제나 있는 폴더들이다.
            Err(Errno::ENOENT)
                if matches!(path, "/dev" | "/dev/pts" | "/dev/shm" | "/mnt" | "/run") =>
            {
                self.make_standing(path)?;
                self.host.status(path, false)?
            }
            status => status?,
        };
        if status.kind == Kind::Link && is_mount(path) {
            return self.host.status(path, true);
        }
        // `/dev`도 언제나 붙은 자리다. 루트 폴더의 `dev`가 Windows의 정션이어도 장치들은 여기 있다.
        if status.kind == Kind::Link && path == "/dev" && !self.host.is_guarded(path) {
            return Ok(placed(path, self.host.status(path, true)?));
        }
        Ok(placed(path, status))
    }

    pub(crate) fn open(
        &mut self,
        directory: u64,
        path: u64,
        flags: u64,
        permissions: u64,
    ) -> Outcome {
        self.open_by(directory, path, flags, permissions, Rules::default())
    }

    /// `openat2`: 깃발, 권한, 경로를 푸는 규칙을 구조체(`open_how`)로 받는다.
    pub(crate) fn open_how(&mut self, directory: u64, path: u64, how: u64, size: u64) -> Outcome {
        const SIZE: u64 = 24;
        const TEMPORARY: u64 = 0x41_0000;
        const KNOWN: u64 = 0x7f_ffc3;
        if size < SIZE {
            return Err(Errno::EINVAL);
        }
        if size > 4096 {
            return Err(Errno::E2BIG);
        }
        // 뒤에 더 있는 것은 이 커널이 모르는 항목이다. 비어 있어야 한다.
        if self
            .read_bytes(how + SIZE, (size - SIZE) as usize)?
            .iter()
            .any(|byte| *byte != 0)
        {
            return Err(Errno::E2BIG);
        }
        let (flags, permissions, rules) = (
            self.read_u64(how)?,
            self.read_u64(how + 8)?,
            Rules(self.read_u64(how + 16)?),
        );
        let makes = flags & 0x40 != 0 || flags & TEMPORARY == TEMPORARY;
        if flags & !KNOWN != 0
            || rules.0 & !0x3f != 0
            || rules.has(Rules::BENEATH) && rules.has(Rules::IN_ROOT)
            || permissions & !0o7777 != 0
            || permissions != 0 && !makes
            || flags & PATH_ONLY != 0 && flags & !(PATH_ONLY | 0xb_0000) != 0
        {
            return Err(Errno::EINVAL);
        }
        // 기억해 둔 것만으로 열어 달라는 것이다. 언제나 다시 부르게 한다.
        if rules.has(Rules::CACHED) {
            return Err(Errno::EAGAIN);
        }
        self.open_by(directory, path, flags, permissions, rules)
    }

    fn open_by(
        &mut self,
        directory: u64,
        path: u64,
        flags: u64,
        permissions: u64,
        rules: Rules,
    ) -> Outcome {
        // 한 번 여는 동안 같은 파일의 주인과 권한을 여러 번 묻는다(끈적이 디렉터리, 읽기, 쓰기). 디스크는 한 번만 본다.
        self.glance = Some(Vec::new());
        let outcome = self.open_as(directory, path, flags, permissions, rules, ROUNDS);
        self.glance = None;
        outcome
    }

    fn open_as(
        &mut self,
        directory: u64,
        path: u64,
        flags: u64,
        permissions: u64,
        rules: Rules,
        rounds: usize,
    ) -> Outcome {
        const NO_FOLLOW: u64 = 0x2_0000;
        let text_at = path;
        let text = self.read_text(path)?;
        let path_only = flags & PATH_ONLY != 0;
        // `O_PATH`면 `O_DIRECTORY`, `O_NOFOLLOW`, `O_CLOEXEC`만 뜻이 있다.
        let flags = if path_only {
            flags & (PATH_ONLY | 0xb_0000)
        } else {
            flags
        };
        let (creates, exclusive) = (flags & 0x40 != 0, flags & 0x80 != 0);
        let wants_directory = flags & 0x1_0000 != 0;
        if creates && wants_directory {
            return Err(Errno::EINVAL);
        }
        let last = Last::of(&text);
        // `/`나 `.`으로 끝나는 이름의 파일은 만들 수 없다 (`O_CREAT`). 그 이름이 있든 없든 디렉터리라고 답한다.
        if creates && last != Last::Name {
            self.walk(directory, &text, last.is_place(), rules)?;
            return Err(if last.is_place() && exclusive {
                Errno::EEXIST
            } else {
                Errno::EISDIR
            });
        }
        let follow = flags & NO_FOLLOW == 0 && !(creates && exclusive);
        let found = if rules == Rules::default() {
            self.locate(directory, &text, follow)?
        } else {
            self.walk(directory, &text, follow || last != Last::Name, rules)?
        };
        let mut status = self.status_of_found(&found);
        let mut path = found.path;
        if matches!(status, Err(Errno::ENOENT))
            && !creates
            && flags & 3 == 0
            && let Some((program, found)) = self.program_asked(&text, 0, &path, false)
        {
            (path, status) = (program, Ok(found));
        }
        let kind = status.as_ref().ok().map(|status| status.kind);
        if creates && exclusive && kind.is_some() {
            return Err(Errno::EEXIST);
        }
        if wants_directory && kind.is_some_and(|kind| kind != Kind::Directory) {
            return Err(Errno::ENOTDIR);
        }
        if kind == Some(Kind::Link) && !path_only {
            return Err(Errno::ELOOP);
        }
        if creates && kind == Some(Kind::Directory) {
            return Err(Errno::EISDIR);
        }
        if !path_only && let Some(named) = self.terminal_named(&path) {
            status?;
            return self.open_terminal(named, path, flags);
        }
        if creates
            && let Some(kind) = kind
            && !procfs::covers(&path)
            && Device::at(&path, || 0).is_none()
        {
            self.may_reuse(&path, kind)?;
        }
        // 경로로 다시 찾아갈 수 없는 것(파이프, 터미널, 지워진 파일)을 가리키는 이름(`/dev/stdin`, `/dev/fd/3`)이면 그것에서
        // 새로 연다. 경로가 있는 것은 Linux처럼 새로 연다(자리와 깃발을 나눠 쓰지 않고, 권한도 다시 본다).
        if !path_only && let Some(number) = self.descriptor_named(&path) {
            return self.open_again(number, flags);
        }
        if !path_only && let Some(number) = self.pipe_elsewhere(&path) {
            let file = self
                .host
                .open_pipe(number, flags & 3 != 1, flags & 3 != 0)?;
            return self.install_opened(file, String::new(), flags);
        }
        // 자리만 가리킨다 (`O_PATH`): 그것을 읽을 권한은 없어도 된다.
        if path_only {
            let status = status?;
            let file: Box<dyn File + Send> =
                if status.kind == Kind::Directory && !procfs::covers(&path) {
                    self.host.open(&path, Open::default(), 0)?
                } else {
                    Box::new(Place {
                        path: path.clone(),
                        status,
                    })
                };
            return self.install_opened(file, path, flags);
        }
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
        let synthetic = procfs::covers(&path);
        let exists = kind.is_some();
        if synthetic && !exists && options.create {
            self.may_make(&path)?;
        }
        if synthetic
            && (options.write
                || options.truncate
                || procfs::is_private(&path) && self.user != account::ROOT)
        {
            return Err(Errno::EACCES);
        }
        if device.is_none() && !synthetic {
            if exists {
                if options.read {
                    self.may(Wish::Read, &path)?;
                }
                if options.write || options.truncate {
                    self.may(Wish::Write, &path)?;
                }
            } else if !options.create && !self.host.makes_up(&path) {
                // 열어 보지 않는다: 그사이에 누가 만든 파일이면 권한을 보지 않은 것이 열린다.
                status?;
            }
            match kind {
                Some(Kind::Pipe) => return self.open_fifo(path, flags),
                Some(Kind::Socket) => return Err(Errno::ENXIO),
                _ => {}
            }
        }
        let file: Box<dyn File + Send> = match device {
            Some(device) => Box::new(device),
            None if synthetic => {
                let mut file = self.open_made(&path, 0)?;
                if options.directory && file.kind()? != Kind::Directory {
                    return Err(Errno::ENOTDIR);
                }
                Box::new(file)
            }
            None => {
                // 권한을 본 뒤에 그 이름이 다른 파일의 것이 되었을 수 있다. 그래서 연 것에 적힌 주인과 권한을 한 번 더 보고,
                // 비우는 것은 그다음이다. 아무것도 가리지 않는 `root`는 볼 것이 없다.
                let again = self.user != account::ROOT || options.create;
                // 있는 파일을 여는 데는 만들기가 필요 없다. 그사이에 지워졌거나 없던 것이면 따로 만든다.
                let plain = Open {
                    truncate: options.truncate && !again,
                    create: false,
                    exclusive: false,
                    ..options
                };
                let mut refused = false;
                let opened = if options.create && !exists {
                    Err(Errno::ENOENT)
                } else {
                    self.host.open(&path, plain, 0).and_then(|mut file| {
                        if again {
                            let kept = self.may_keep(&path, file.as_mut(), options);
                            refused = kept == Err(Errno::EACCES);
                            kept?;
                            if options.truncate && options.write {
                                self.shrinking(file.as_mut(), |file| file.truncate(0))?;
                            }
                        }
                        Ok(file)
                    })
                };
                match opened {
                    // 이름으로는 되는데 연 것은 안 된다: 그사이에 이름이 바뀌었다. 기억해 둔 것을 잊고 처음부터 다시 본다.
                    Err(Errno::EACCES) if refused && rounds > 0 => {
                        self.forget_directories();
                        permission::forget();
                        self.glance = Some(Vec::new());
                        return self.open_as(
                            directory,
                            text_at,
                            flags,
                            permissions,
                            rules,
                            rounds - 1,
                        );
                    }
                    Err(Errno::ENOENT) if options.create => {
                        self.may(Wish::ChangeEntry, &path)?;
                        let held = self.hold(&path, true)?;
                        let birth = self.newborn(&held.path, permissions as u32, false);
                        match self.host.create(&held.path, options, birth) {
                            // 그사이에 누가 만들었다. 이제 있는 파일이므로 처음부터 다시 본다.
                            Err(Errno::EEXIST) if !exclusive && rounds > 0 => {
                                self.glance = Some(Vec::new());
                                return self.open_as(
                                    directory,
                                    text_at,
                                    flags,
                                    permissions,
                                    rules,
                                    rounds - 1,
                                );
                            }
                            file => file?,
                        }
                    }
                    // 메모리에 붙어 있는 파일은 열면서 비우지 못한다.
                    Err(Errno::ETXTBSY) if plain.truncate => {
                        let plain = Open {
                            truncate: false,
                            ..plain
                        };
                        let mut file = self.host.open(&path, plain, 0)?;
                        self.shrinking(file.as_mut(), |file| file.truncate(0))?;
                        file
                    }
                    file => file?,
                }
            }
        };
        self.install_opened(file, path, flags)
    }

    /// 열어 둔 것 `number`를 `/proc/self/fd/번호`로 새로 연다. 경로가 있는 파일은 여기 오지 않는다(경로로 연다).
    fn open_again(&mut self, number: u64, flags: u64) -> Outcome {
        let options = Open {
            read: flags & 3 != 1,
            write: flags & 3 != 0,
            truncate: flags & 0x200 != 0,
            append: flags & 0x400 != 0,
            ..Open::default()
        };
        let opened = self.opened(number)?;
        if let Some(terminal) = terminal_in(&opened) {
            // 주인 쪽을 다시 열면 `/dev/ptmx`를 연 것과 같다: 새 터미널이 생긴다.
            let (named, path) = if terminal.is_master() {
                (Named::Master, "/dev/ptmx".to_string())
            } else {
                let number = terminal.number();
                (Named::Slave(number), format!("/dev/pts/{number}"))
            };
            return self.open_terminal(named, path, flags);
        }
        let (terminal, held, path) = {
            let opened = opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (
                opened.file.is_terminal(),
                opened.flags & 3,
                opened.path.clone(),
            )
        };
        if terminal {
            return match self.host.open(procfs::TERMINAL, options, 0) {
                Ok(file) => self.install_opened(file, procfs::TERMINAL.to_string(), flags),
                // 화면에 바로 이어지지 않은 터미널(파이프로 흉내 낸 것)은 새로 열 곳이 없다.
                Err(_) => self.duplicate(number, None, flags & 0x8_0000 != 0),
            };
        }
        let (status, _) = self.status_open(number)?;
        // 지워진 파일의 권한은 물어볼 자리가 없다: 이미 연 방식으로만 다시 열어 준다.
        if status.kind == Kind::Regular
            && self.user != account::ROOT
            && (options.read && held == 1 || options.write && held == 0)
        {
            return Err(Errno::EACCES);
        }
        // 비우는 것은 따로 한다: 메모리에 붙어 있는 파일일 수 있다.
        let plain = Open {
            truncate: false,
            ..options
        };
        let mut file = opened
            .try_lock()
            .map_err(|_| Errno::EBADF)
            .and_then(|opened| opened.file.again(plain))?;
        if options.truncate && options.write {
            self.shrinking(file.as_mut(), |file| file.truncate(0))?;
        }
        self.install_opened(file, path, flags)
    }

    /// 이름 붙은 파이프를 연다. `O_NONBLOCK`이 아니면 상대 쪽이 열릴 때까지 기다린다.
    fn open_fifo(&mut self, path: String, flags: u64) -> Outcome {
        let (read, write) = (flags & 3 != 1, flags & 3 != 0);
        let waits = flags & NON_BLOCKING == 0;
        let held = self.hold(&path, false)?;
        if self.user != account::ROOT {
            // 붙든 디렉터리의 그 이름이 아까 본 것이 아닐 수 있다. 권한을 다시 본다.
            self.glance = None;
            if read {
                self.may(Wish::Read, &held.path)?;
            }
            if write {
                self.may(Wish::Write, &held.path)?;
            }
        }
        let file = self
            .host
            .open_fifo(&held.path, read, write, !waits && write && !read)?;
        drop(held);
        if !waits || file.is_met() {
            return self.install_opened(file, path, flags);
        }
        let wake = Arc::clone(&self.current);
        self.block(Box::new(move || {
            let pause = file.pause();
            while !file.is_met() && !wake.kicked() {
                match &pause {
                    Some(pause) => pause.wait(write, FIFO_WAIT),
                    None => std::thread::sleep(FIFO_WAIT),
                }
            }
            Box::new(move |kernel: &mut Kernel| {
                if !file.is_met() {
                    return Err(Errno::ERESTARTSYS);
                }
                kernel.install_opened(file, path, flags)
            })
        }))
    }

    pub(crate) fn install_opened(
        &mut self,
        mut file: Box<dyn File + Send>,
        path: String,
        flags: u64,
    ) -> Outcome {
        if flags & SYNCHRONOUS != 0 {
            file.set_synchronous();
        }
        if path.starts_with(super::memfd::PREFIX) {
            file.mind_seals();
        }
        let descriptor = Descriptor {
            opened: Arc::new(Mutex::new(Opened {
                file,
                path,
                // Linux처럼 여는 순간에만 뜻이 있는 깃발(O_CREAT, O_EXCL, O_NOCTTY, O_TRUNC, O_CLOEXEC)은 남기지 않고,
                // 64비트 프로그램이 연 파일에는 O_LARGEFILE을 붙인다.
                flags: if flags & PATH_ONLY != 0 {
                    flags & !0x8_0000
                } else {
                    flags & !0x8_03c0 & !0x200 | 0x8000
                },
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
        if !self.locked.is_empty() {
            self.drop_locks(&opened);
        }
        self.files[number as usize] = None;
        if number < 3 {
            self.host.let_go(number as u32);
        }
        Ok(0)
    }

    /// `close_range`: 번호가 `first`부터 `last`까지인 파일을 모두 닫거나, `execve`에서 닫히게 한다.
    pub(crate) fn close_range(&mut self, first: u64, last: u64, flags: u64) -> Outcome {
        /// `CLOSE_RANGE_UNSHARE`. 파일 표를 다른 프로세스와 나눠 쓰는 일이 없으므로 하는 일이 없다.
        const UNSHARE: u32 = 2;
        const CLOSE_ON_EXEC: u32 = 4;
        let (first, last, flags) = (first as u32, last as u32, flags as u32);
        if flags & !(UNSHARE | CLOSE_ON_EXEC) != 0 || first > last {
            return Err(Errno::EINVAL);
        }
        let end = self.files.len().min(last as usize + 1);
        for number in first as usize..end {
            match &mut self.files[number] {
                Some(descriptor) if flags & CLOSE_ON_EXEC != 0 => descriptor.close_on_exec = true,
                Some(_) => {
                    self.close(number as u64)?;
                }
                None => {}
            }
        }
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
                if index < 3 {
                    self.host.let_go(index as u32);
                }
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
                opened.file.set_append(argument & 0x400 != 0);
                Ok(0)
            }
            // F_SETOWN, F_GETOWN: SIGIO를 받을 프로세스. 그 신호는 보내지 않으므로 받아만 둔다.
            8 => Ok(0),
            9 => Ok(0),
            // F_GETLK, F_SETLK, F_SETLKW와 열린 파일에 거는 것들(F_OFD_*): 파일의 한 범위를 잠근다.
            5 => self.test_lock(&descriptor.opened, argument, Family::Process),
            36 => self.test_lock(&descriptor.opened, argument, Family::Open),
            6 | 7 => self.record_lock(&descriptor.opened, argument, Family::Process, command == 7),
            37 | 38 => self.record_lock(&descriptor.opened, argument, Family::Open, command == 38),
            // F_SETPIPE_SZ, F_GETPIPE_SZ: Windows의 파이프는 만든 뒤에 크기를 바꿀 수 없다. 이미 그만큼 담으면 된 것이다.
            1031 | 1032 => {
                let opened = self.opened(number)?;
                let all = opened
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .file
                    .capacity()
                    .ok_or(Errno::EBADF)?;
                if command == 1031 && argument > u64::from(all) {
                    return Err(if argument > 1 << 31 {
                        Errno::EINVAL
                    } else {
                        Errno::EPERM
                    });
                }
                Ok(u64::from(all))
            }
            // F_ADD_SEALS, F_GET_SEALS
            1033 => self.add_seals(number, argument),
            1034 => self.seals(number),
            _ => Err(Errno::EINVAL),
        }
    }

    pub(crate) fn read(&mut self, number: u64, address: u64, length: u64) -> Outcome {
        if self.is_socket(number) {
            return self.receive(number, address, length, 0, 0, 0);
        }
        let opened = self.opened(number)?;
        // 기다리지 않는 파일(`eventfd`): 읽을 것이 없으면 생길 때까지 기다렸다가 다시 한다.
        let signals = opened.try_lock().ok().and_then(|file| file.file.signals());
        if let Some(mask) = signals {
            return self.read_signals(&opened, &mask, address, length);
        }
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
        if let Some(terminal) = terminal_in(&opened) {
            return self.read_terminal(opened, terminal, address, length);
        }
        if Self::is_slow(&opened) {
            // 이름 붙은 파이프는 스스로 기다리지 않는다: 바로 되면 바로 답한다.
            if let Ok(mut file) = opened.try_lock()
                && file.file.pause().is_some()
            {
                let mut buffer = vec![0; (length as usize).min(CHUNK)];
                let result = file.file.read(&mut buffer);
                if result != Err(Errno::EAGAIN) || file.flags & NON_BLOCKING != 0 {
                    drop(file);
                    let count = result?;
                    self.write_bytes(address, &buffer[..count])?;
                    return Ok(count as u64);
                }
            }
            // 기다리지 않기로 한 파일은 읽을 것이 있을 때만 읽는다.
            if let Ok(mut file) = opened.try_lock()
                && file.flags & NON_BLOCKING != 0
                && !file.file.ready().read
                && file.file.hang_up() == 0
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
                let result = loop {
                    let read = wake.io(|| {
                        let mut opened = opened
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        let now = opened.flags & NON_BLOCKING != 0;
                        let result = if now {
                            opened.file.read_now(&mut buffer)
                        } else {
                            opened.file.read(&mut buffer)
                        };
                        let waits = result == Err(Errno::EAGAIN) && !now;
                        (result, waits.then(|| opened.file.pause()).flatten())
                    });
                    match read {
                        None => break Err(Errno::EINTR),
                        // 파일을 놓고 기다린다. 그동안 다른 스레드가 쓸 수 있다.
                        Some((_, Some(pause))) => pause.wait(false, FIFO_WAIT),
                        Some((result, None)) => break result,
                    }
                };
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
        self.write_slow_then(opened, bytes, |_, _| {})
    }

    /// [`Kernel::write_slow`]를 하고, 쓴 만큼을 `then`에 알린다.
    pub(crate) fn write_slow_then(
        &mut self,
        opened: Arc<Mutex<Opened>>,
        bytes: Vec<u8>,
        then: impl FnOnce(&mut Kernel, u64) + Send + 'static,
    ) -> Outcome {
        let wake = Arc::clone(&self.current);
        self.block(Box::new(move || {
            let mut done = 0;
            let mut failure = None;
            let mut refused = false;
            while done < bytes.len() && failure.is_none() && !refused {
                let mut pause = None;
                {
                    let mut opened = opened
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    while done < bytes.len() {
                        let result = if opened.flags & NON_BLOCKING == 0 {
                            opened.file.write(&bytes[done..])
                        } else {
                            opened.file.write_now(&bytes[done..])
                        };
                        match result {
                            Ok(0) => {
                                // 더 받지 않는 파일이다. 쓴 만큼만 알린다.
                                refused = true;
                                break;
                            }
                            Ok(count) => done += count,
                            Err(errno) => {
                                if errno == Errno::EAGAIN && opened.flags & NON_BLOCKING == 0 {
                                    pause = opened.file.pause();
                                }
                                if pause.is_none() {
                                    failure = Some(errno);
                                }
                                break;
                            }
                        }
                    }
                }
                // 이름 붙은 파이프가 찼다. 파일을 놓고 자리가 나기를 기다린다.
                if let Some(pause) = pause {
                    if wake.kicked() {
                        failure = Some(Errno::ERESTARTSYS);
                    } else {
                        pause.wait(true, FIFO_WAIT);
                    }
                }
            }
            Box::new(move |kernel: &mut Kernel| {
                if failure == Some(Errno::EPIPE) {
                    kernel.broken_pipe();
                }
                match failure {
                    Some(errno) if done == 0 => return Err(errno),
                    _ => {}
                }
                then(kernel, done as u64);
                Ok(done as u64)
            })
        }))
    }

    pub(crate) fn is_slow(opened: &Arc<Mutex<Opened>>) -> bool {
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
        self.check_writer(&opened)?;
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
        let (info, thread) = (self.own_info(), self.current_thread);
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
        self.check_writer(&opened)?;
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
        // 덧붙이는 것은 한 번에 쓴다. 다른 프로세스가 덧붙인 것이 조각들 사이에 끼지 않는다.
        let appends = opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .flags
            & 0x400
            != 0;
        if appends {
            let parts = self.vectors(address, count)?;
            let whole = parts
                .iter()
                .fold(0u64, |sum, (_, length)| sum.saturating_add(*length));
            if whole > 0 && whole <= CHUNK as u64 {
                let mut bytes = Vec::with_capacity(whole as usize);
                for (base, length) in parts {
                    bytes.extend(self.read_bytes(base, length as usize)?);
                }
                return opened
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .file
                    .write(&bytes)
                    .map(|count| count as u64);
            }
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
            // SEEK_DATA, SEEK_HOLE.
            3 | 4 => {
                let opened = self.opened(number)?;
                let mut opened = opened
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                return opened.file.seek_extent(offset, whence == 4);
            }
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
        if (length as i64) < 0 || opened.flags & 3 == 0 || opened.file.kind()? != Kind::Regular {
            return Err(Errno::EINVAL);
        }
        self.shrinking(opened.file.as_mut(), |file| file.truncate(length))?;
        Ok(0)
    }

    /// `fallocate`. 막는 순서는 커널의 것이다.
    pub(crate) fn allocate(&mut self, number: u64, mode: u64, offset: i64, length: i64) -> Outcome {
        const KEEP: u32 = 1;
        const PUNCH: u32 = 2;
        const COLLAPSE: u32 = 8;
        const ZERO: u32 = 0x10;
        const INSERT: u32 = 0x20;
        const UNSHARE: u32 = 0x40;
        let opened = self.opened(number)?;
        let mut opened = opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mode = mode as u32;
        if offset < 0 || length <= 0 {
            return Err(Errno::EINVAL);
        }
        let how = match mode & !KEEP {
            0 => Allocate::Room,
            ZERO => Allocate::Zero,
            PUNCH if mode & KEEP != 0 => Allocate::Hole,
            COLLAPSE | INSERT if mode & KEEP != 0 => return Err(Errno::EINVAL),
            COLLAPSE => Allocate::Collapse,
            INSERT => Allocate::Insert,
            // `FALLOC_FL_UNSHARE_RANGE`: 자리를 나눠 쓰는 파일이 없는 파일 시스템의 답이다.
            _ if mode & !(KEEP | PUNCH | COLLAPSE | ZERO | INSERT | UNSHARE) != 0
                || mode & PUNCH != 0
                || mode & !KEEP == UNSHARE =>
            {
                return Err(Errno::EOPNOTSUPP);
            }
            _ => return Err(Errno::EINVAL),
        };
        if opened.flags & 3 == 0 {
            return Err(Errno::EBADF);
        }
        match opened.file.kind()? {
            Kind::Regular => {}
            Kind::Pipe => return Err(Errno::ESPIPE),
            Kind::Directory => return Err(Errno::EISDIR),
            _ => return Err(Errno::ENODEV),
        }
        let end = offset.checked_add(length).ok_or(Errno::EFBIG)?;
        opened
            .file
            .allocate(how, mode & KEEP != 0, offset as u64, end as u64)?;
        Ok(0)
    }

    pub(crate) fn fstat(&mut self, number: u64, address: u64) -> Outcome {
        // 파일 자신에 적혀 있으면 경로로 다시 찾지 않는다. 그사이에 이름이 바뀌거나 지워졌을 수도 있다.
        let (marked, status, path) = self.look_open(number)?;
        let (status, owner) = match marked {
            Some((user, group, mode)) => {
                let mut status = status;
                status.permissions = mode & 0o7777;
                (status, (user, group))
            }
            None => self.owned(status, &path),
        };
        self.write_bytes(address, &stat_bytes(&status, owner))?;
        Ok(0)
    }

    /// 지금 사용자와 그 사람이 든 그룹들.
    pub(crate) fn who(&self) -> Identity {
        Identity::of(self.user)
    }

    /// 이미 연 `file`을 지금 사용자가 그렇게 열어도 되는가. 이름이 아니라 연 파일 자신에 적힌 것을 본다.
    fn may_keep(&mut self, path: &str, file: &mut dyn File, options: Open) -> Result<(), Errno> {
        self.judge(
            path,
            file,
            permission::Intent {
                read: options.read,
                write: options.write,
                create: options.create,
                execute: false,
            },
        )
    }

    /// 이미 연 프로그램을 지금 사용자가 실행해도 되는가.
    pub(super) fn may_run(&mut self, path: &str, file: &mut dyn File) -> Result<(), Errno> {
        let execute = permission::Intent {
            execute: true,
            ..permission::Intent::default()
        };
        self.judge(path, file, execute)
    }

    fn judge(
        &mut self,
        path: &str,
        file: &mut dyn File,
        intent: permission::Intent,
    ) -> Result<(), Errno> {
        let Some((user, group, mode)) = file.recorded()? else {
            return Ok(());
        };
        let stored = permission::Stored { user, group, mode };
        let Some(facts) = permission::world().recorded(path, stored) else {
            return Ok(());
        };
        let who = self.who();
        let refused = |wish| !permission::permits(&who, &facts, wish);
        if intent.read && refused(permission::Wish::Read)
            || intent.write && refused(permission::Wish::Write)
            || intent.execute && facts.exact && refused(permission::Wish::Execute)
        {
            // 그사이에 지워진 파일은 적힌 것이 없다고 나온다.
            let gone = file.status_but_mode().is_ok_and(|status| status.links == 0);
            return Err(if gone { Errno::ENOENT } else { Errno::EACCES });
        }
        // 이름을 푼 뒤에 지나온 디렉터리가 다른 것으로 바뀌었을 수 있다.
        if let Some(disk) = file.on_disk() {
            permission::world()
                .stands(&who, &self.start, path, stored, disk)
                .map_err(|_| Errno::EACCES)?;
        }
        if intent.create && facts.user != self.user {
            self.may_reuse_of(path, |_| facts.user)?;
        }
        Ok(())
    }

    /// 방금 푼 이름 `path`로 일하는 동안 그것이 든 디렉터리를 붙들어 둔다 ([`permission::World::hold`]). `change`면 그 이름을
    /// 만들거나 바꾸는 일이다.
    pub(super) fn hold(&mut self, path: &str, change: bool) -> Result<permission::Held, Errno> {
        let start = std::mem::take(&mut self.start);
        let held = permission::world().hold(&self.who(), &start, path, change);
        self.start = start;
        held.map_err(|refusal| match refusal {
            permission::Refusal::Denied => Errno::EACCES,
            permission::Refusal::NotDirectory => Errno::ENOTDIR,
            permission::Refusal::NotPermitted => Errno::EPERM,
            permission::Refusal::Missing => Errno::ENOENT,
            permission::Refusal::Busy => Errno::EBUSY,
        })
    }

    /// [`Kernel::hold`]와 같되, `start`에서 풀기 시작한 이름이다.
    fn hold_from(
        &mut self,
        start: &str,
        path: &str,
        change: bool,
    ) -> Result<permission::Held, Errno> {
        self.start = start.to_string();
        self.hold(path, change)
    }

    /// 지금 사용자가 그 경로에 그 일을 할 수 있는가. Linux의 권한 그대로다. 거기까지 지나갈 수 있는지는 경로를 풀 때
    /// 이미 보았으므로 그것 자신(이름을 바꾸는 일이면 그것이 든 디렉터리)만 본다.
    fn may(&mut self, wish: Wish, path: &str) -> Result<(), Errno> {
        // `/proc`은 `root`도 고치지 못한다: 만들기, 지우기, 이름 바꾸기가 진짜 폴더에 닿지 않게 한다.
        if procfs::covers(path) {
            return match wish {
                Wish::Read | Wish::Execute => Ok(()),
                Wish::Write | Wish::ChangeEntry => Err(Errno::EACCES),
            };
        }
        if self.user == account::ROOT && wish != Wish::Execute {
            return Ok(());
        }
        let who = self.who();
        let wish = match wish {
            Wish::Read => permission::Wish::Read,
            Wish::Write => permission::Wish::Write,
            Wish::Execute => permission::Wish::Execute,
            Wish::ChangeEntry => return self.may_change_entry(&who, path),
        };
        match self.facts_of(path) {
            Some(facts) if !permission::permits(&who, &facts, wish) => Err(Errno::EACCES),
            _ => Ok(()),
        }
    }

    /// 그 이름을 만들거나 지우거나 바꿀 수 있는가: 든 디렉터리에 쓰고 지나갈 수 있어야 하고, 끈적이 비트가 있는
    /// 디렉터리(`/tmp`)에서는 제 것이어야 한다.
    fn may_change_entry(&mut self, who: &Identity, path: &str) -> Result<(), Errno> {
        let Some(above) = self.directory_facts(parted(path).0, Instant::now()) else {
            return Ok(());
        };
        if !permission::permits(who, &above, permission::Wish::Write)
            || !permission::permits(who, &above, permission::Wish::Execute)
        {
            return Err(Errno::EACCES);
        }
        if above.mode & permission::STICKY != 0
            && above.user != who.user
            && let Some((owner, _)) = self.own_owner(path)
            && owner != who.user
        {
            return Err(Errno::EPERM);
        }
        Ok(())
    }

    /// 파일의 주인과 권한. 이름 붙은 파이프와 소켓은 따라가서 열 수 없으므로 그 자리에 적힌 것을 본다.
    fn facts_of(&mut self, path: &str) -> Option<permission::Facts> {
        if let Some(seen) = &self.glance
            && let Some((_, facts)) = seen.iter().find(|(known, _)| known == path)
        {
            return *facts;
        }
        let world = permission::world();
        let facts = match world.facts(path) {
            Some(facts) if facts.exact || facts.directory => Some(facts),
            // 따라가 열 수 없는 것이면 적힌 것이 없다고 나온다.
            facts => world.link_facts(path).or(facts),
        };
        if let Some(seen) = &mut self.glance {
            seen.push((path.to_string(), facts));
        }
        facts
    }

    /// 그 이름 자신(링크면 링크)의 주인과 그룹. 없는 이름이면 `None`이다.
    fn own_owner(&mut self, path: &str) -> Option<Owner> {
        if let Some(owner) = self.host.link_owner(path) {
            return Some(owner);
        }
        let world = permission::world();
        if let Some(facts) = world.link_facts(path) {
            return Some((facts.user, facts.group));
        }
        // 장부에만 있는 링크.
        self.status_of(path).ok().map(|_| {
            let user = account::owner(world.mounts, path);
            (user, user)
        })
    }

    /// 지금 사용자가 `path`에 새로 만드는 것의 주인과 그룹. setgid가 있는 디렉터리 안이면 그 그룹을 물려받는다.
    pub(super) fn new_owner(&mut self, path: &str) -> Owner {
        let who = self.who();
        let group = self
            .directory_facts(parted(path).0, Instant::now())
            .filter(|above| above.mode & permission::SET_GROUP != 0)
            .map_or(who.group, |above| above.group);
        (who.user, group)
    }

    /// 이름 붙은 파이프나 소켓의 주인과 권한을 적는다. 따라가지 않고 그 자리에 적는다.
    /// 주인이나 권한을 적은 결과. 적을 수 없는 파일 시스템이면 받아만 두고, 열어 보니 남의 파일이었으면 거절한다.
    fn marked(&self, result: std::io::Result<()>) -> Result<(), Errno> {
        match result {
            Err(error) if error.raw_os_error() == Some(permission::NOT_PERMITTED) => {
                Err(Errno::EPERM)
            }
            _ => Ok(()),
        }
    }

    pub(super) fn mark_node(&self, path: &str, (user, group): Owner, mode: u32) {
        let world = permission::world();
        // 적을 수 없는 파일 시스템이면 기본값으로 보일 뿐이다.
        let _ = world
            .store
            .write(&world.mounts.to_windows(path), false, user, group, mode);
    }

    /// 링크 `link`에 `target`이라고 적으면 막은 폴더에 닿는가. 링크를 따라갈 때와 똑같이 풀되, 권한은 보지 않고 아직
    /// 없는 이름은 있는 셈 친다.
    fn leads_to_guarded(&mut self, target: &str, link: &str) -> bool {
        let above = parted(link).0.to_string();
        match self.walk_from(above, 0, target, true, Rules(Rules::LOOSE), true) {
            Ok(found) => !procfs::covers(&found.path) && self.host.is_guarded(&found.path),
            Err(error) => error == Errno::EACCES,
        }
    }

    /// 링크나 링크가 든 디렉터리 `from`을 `to`로 옮기면, 막은 폴더에 닿게 되는 링크가 생기는가.
    fn moves_to_guarded(&mut self, from: &str, to: &str, kind: Kind) -> bool {
        let links = match kind {
            Kind::Link => match self.host.read_link(from) {
                Ok(target) => vec![(from.to_string(), target)],
                Err(_) => return false,
            },
            Kind::Directory => self.host.links_below(from),
            _ => return false,
        };
        links.into_iter().any(|(link, target)| {
            // 절대 경로는 자리를 옮겨도 같은 곳이다.
            if target.starts_with('/') && kind == Kind::Directory {
                return false;
            }
            let moved = format!("{to}{}", &link[from.len()..]);
            self.leads_to_guarded(&target, &moved)
                && (kind == Kind::Link || !self.leads_to_guarded(&target, &link))
        })
    }

    /// 지금 사용자가 `path`에 권한 `wanted`로 새로 만드는 것의 주인과 권한.
    fn newborn(&self, path: &str, wanted: u32, directory: bool) -> Birth {
        let mode = permission::creation_mode(path, wanted, self.mask as u32, directory);
        Self::birth(&self.who(), path, mode, directory)
    }

    /// `path`에 새로 만드는 이름 붙은 파이프나 소켓의 주인과 `st_mode`. `kind`는 종류 비트다.
    pub(super) fn node_birth(&self, path: &str, wanted: u32, kind: u32) -> Birth {
        let mode = permission::creation_mode("", wanted, self.mask as u32, false);
        let birth = Self::birth(&self.who(), path, mode, false);
        Birth {
            mode: birth.mode & 0o7777 | kind,
            ..birth
        }
    }

    fn birth(who: &Identity, path: &str, mode: u32, directory: bool) -> Birth {
        let (group, mode) = permission::world().inherited(who, path, mode, directory);
        Birth {
            owner: (who.user, group),
            mode,
        }
    }

    /// 파일의 주인과 그룹을 정하고 권한을 입힌다: 파일에 적힌 것, 없으면 경로로 정한 것.
    /// 경로가 없는 것(파이프, 소켓)은 지금 사용자의 것이다.
    fn owned(&mut self, mut status: Status, path: &str) -> (Status, Owner) {
        if procfs::covers(path) && status.device == procfs::device(path) {
            let user = self.made_owner(path);
            return (status, (user, user));
        }
        if let Some(owner) = self.terminal_owner(path) {
            return (status, owner);
        }
        // 터미널은 그것을 쓰는 사람의 것이고, 그룹은 `tty`(5)다.
        match path {
            "/dev/tty" => return (status, (account::ROOT, 5)),
            procfs::TERMINAL => return (status, (self.user, 5)),
            _ => {}
        }
        if !path.starts_with('/') && status.device == filesystem::TERMINALS {
            return (status, (self.user, 5));
        }
        if !path.starts_with('/') {
            let who = self.who();
            return (status, (who.user, who.group));
        }
        if status.kind == Kind::Link && status.size == 0 {
            // 링크의 크기는 가리키는 글의 길이다.
            status.size = self
                .host
                .read_link(path)
                .map_or(0, |target| target.len() as u64);
        }
        if status.kind == Kind::Link
            && let Some(owner) = self.host.link_owner(path)
        {
            return (status, owner);
        }
        // 상태를 볼 때 함께 읽었다: 파일을 또 열지 않는다.
        if matches!(status.kind, Kind::Regular | Kind::Directory)
            && let Some(owner) = status.marked
            && !path.starts_with("/dev/")
        {
            return (status, owner);
        }
        let world = permission::world();
        let facts = if matches!(status.kind, Kind::Link | Kind::Pipe | Kind::Socket) {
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
    ) -> Result<(Status, Owner, String), Errno> {
        let text = if path == 0 && flags & 0x1000 != 0 {
            String::new()
        } else {
            self.read_text(path)?
        };
        if text.is_empty() {
            if flags & AT_EMPTY == 0 {
                return Err(Errno::ENOENT);
            }
            let (status, path) = if directory as i32 == -100 {
                self.existing(HERE, ".")
                    .map(|(path, status)| (status, path))?
            } else {
                self.status_open(directory)?
            };
            let (status, owner) = self.owned(status, &path);
            return Ok((status, owner, path));
        }
        let found = self.locate(directory, &text, flags & AT_NO_FOLLOW == 0)?;
        let status = match self.status_of_found(&found) {
            Err(Errno::ENOENT) => {
                let runs = self.runs.take().is_some_and(|runs| runs == text);
                let (path, status) = self
                    .program_asked(&text, path, &found.path, runs)
                    .ok_or(Errno::ENOENT)?;
                let (status, owner) = self.owned(status, &path);
                return Ok((status, owner, path));
            }
            status => status?,
        };
        let path = found.path;
        // 현재 디렉터리에서 풀었거나 절대 경로일 때만 적어 둔다 (확장 속성 호출이 푸는 방식과 같다).
        // 손님은 번호를 32비트로 주기도 한다.
        if directory as u32 as i32 == -100 || text.starts_with('/') {
            // 링크가 아니면 따라가서 본 것과 같다.
            self.seen = Some((text, status.kind != Kind::Link || flags & AT_NO_FOLLOW == 0));
        }
        let (status, owner) = self.owned(status, &path);
        Ok((status, owner, path))
    }

    pub(crate) fn stat(&mut self, directory: u64, path: u64, address: u64, flags: u64) -> Outcome {
        if flags & !STATUS_FLAGS != 0 {
            return Err(Errno::EINVAL);
        }
        let (status, owner, _) = self.status_at(directory, path, flags)?;
        self.write_bytes(address, &stat_bytes(&status, owner))?;
        Ok(0)
    }

    pub(crate) fn extended_stat(
        &mut self,
        directory: u64,
        path: u64,
        flags: u64,
        mask: u64,
        address: u64,
    ) -> Outcome {
        // 동기화 깃발 둘을 함께 주거나, 예약된 항목을 달라고 할 수는 없다.
        if flags & !STATUS_FLAGS != 0 || flags & 0x6000 == 0x6000 || mask & 0x8000_0000 != 0 {
            return Err(Errno::EINVAL);
        }
        let (status, owner, path) = self.status_at(directory, path, flags)?;
        let mount = if path.starts_with('/') {
            mounts::mount_of(&path, permission::world().mounts)
        } else {
            (status.device, false)
        };
        self.write_bytes(address, &statx_bytes(&status, owner, mount, mask))?;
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
        if flags & !(AT_NO_FOLLOW | AT_EMPTY) != 0 {
            return Err(Errno::EINVAL);
        }
        // 경로가 없으면 열린 파일 `directory` 자체다 (`futimens`). 현재 디렉터리에서 푸는 것이면 잘못된 주소다.
        let (target, status) = if path == 0 && directory as i32 != -100 {
            if flags != 0 {
                return Err(Errno::EINVAL);
            }
            let (status, path) = self.status_open(directory)?;
            if path.is_empty() {
                return Err(Errno::EINVAL);
            }
            (path, status)
        } else {
            self.pointed(directory, path, flags)?
        };
        if procfs::covers(&target) {
            return Err(Errno::EPERM);
        }
        if self.terminal_named(&target).is_some() {
            return Ok(0);
        }
        let now = self.host.real_time();
        let mut wanted = [Some(now), Some(now)];
        // 둘 다 지금으로 하는 것은 쓸 수 있기만 해도 된다. 때를 정하는 것은 주인만 한다.
        let mut touch = true;
        if times != 0 {
            for (index, slot) in wanted.iter_mut().enumerate() {
                let (first, second) = match unit {
                    2 => (self.read_u64(times + 8 * index as u64)?, 0),
                    _ => (
                        self.read_u64(times + 16 * index as u64)?,
                        self.read_u64(times + 16 * index as u64 + 8)?,
                    ),
                };
                touch &= unit == 0 && second == NOW;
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
        if wanted == [None, None] {
            return Ok(0);
        }
        let itself = matches!(status.kind, Kind::Link | Kind::Pipe | Kind::Socket);
        let who = self.who();
        if !who.is_root() && self.owner_of(&target, status.kind).0 != who.user {
            if !touch {
                return Err(Errno::EPERM);
            }
            // 링크의 권한은 언제나 다 열려 있다.
            if status.kind != Kind::Link {
                self.may(Wish::Write, &target)?;
            }
        }
        let held = self.hold(&target, false)?;
        self.host
            .set_times(&held.path, wanted[0], wanted[1], !itself)?;
        Ok(0)
    }

    /// 이미 찾은 것의 주인과 그룹. 링크면 링크 자신의 것이다.
    fn owner_of(&mut self, path: &str, kind: Kind) -> Owner {
        if let Some(owner) = self.terminal_owner(path) {
            return owner;
        }
        let owner = if kind == Kind::Link {
            self.own_owner(path)
        } else {
            self.facts_of(path).map(|facts| (facts.user, facts.group))
        };
        owner.unwrap_or_else(|| {
            let user = account::owner(permission::world().mounts, path);
            (user, user)
        })
    }

    /// `access`, `faccessat`, `faccessat2`: `mode`의 4는 읽기, 2는 쓰기, 1은 실행이다.
    pub(crate) fn access(&mut self, directory: u64, path: u64, mode: u64, flags: u64) -> Outcome {
        // `AT_EACCESS`(0x200): 실제 사용자와 실효 사용자가 늘 같으므로 달라지는 것이 없다.
        if mode as u32 & !7 != 0 || flags & !(AT_NO_FOLLOW | AT_EMPTY | 0x200) != 0 {
            return Err(Errno::EINVAL);
        }
        let (path, status) = match self.pointed(directory, path, flags) {
            Err(Errno::ENOENT) => {
                let text = self.read_text(path)?;
                let found = self.locate(directory, &text, true)?.path;
                let program = self
                    .program_asked(&text, path, &found, mode & 1 != 0)
                    .ok_or(Errno::ENOENT)?;
                if mode & 1 != 0 {
                    self.runs = Some(text);
                }
                program
            }
            found => found?,
        };
        // 링크의 권한은 언제나 다 열려 있고, 경로가 없는 것(파이프)은 이미 연 사람의 것이다.
        if status.kind == Kind::Link || !path.starts_with('/') {
            return Ok(0);
        }
        if procfs::covers(&path) {
            // 읽기만 하는 곳이다.
            let private = procfs::is_private(&path) && self.user != account::ROOT;
            return if mode & 2 != 0 || private && mode & 4 != 0 {
                Err(Errno::EACCES)
            } else {
                Ok(0)
            };
        }
        if self.terminal_named(&path).is_some() {
            if mode & 1 != 0 {
                return Err(Errno::EACCES);
            }
            return self.may_use_terminal(&path, mode as u32 & 6).map(|()| 0);
        }
        // 실행 권한은 파일에 권한이 적혀 있을 때만 따진다. 적히지 않은 파일은 Windows처럼 실행할 수 있다고 본다.
        let exact = self
            .facts_of(&path)
            .is_some_and(|facts| facts.exact || facts.directory);
        for (bit, wish) in [(2, Wish::Write), (4, Wish::Read), (1, Wish::Execute)] {
            if mode & bit != 0 && (bit != 1 || exact) {
                self.may(wish, &path)?;
            }
        }
        Ok(0)
    }

    /// 경로가 가리키는 것과 그 상태. `flags`는 `AT_SYMLINK_NOFOLLOW`와 `AT_EMPTY_PATH`다: 빈 경로면 열린 파일
    /// `directory`이고, 그것이 `AT_FDCWD`면 현재 디렉터리다.
    fn pointed(
        &mut self,
        directory: u64,
        path: u64,
        flags: u64,
    ) -> Result<(String, Status), Errno> {
        let text = self.read_text(path)?;
        if text.is_empty() && flags & AT_EMPTY != 0 {
            if directory as i32 == -100 {
                return self.existing(HERE, ".");
            }
            let (status, path) = self.status_open(directory)?;
            return Ok((path, status));
        }
        let found = self.locate(directory, &text, flags & AT_NO_FOLLOW == 0)?;
        let status = self.status_of_found(&found)?;
        Ok((found.path, status))
    }

    /// 주인이나 권한을 바꿀 것: 경로나, 경로가 없으면 열린 파일 `directory`.
    fn target(
        &mut self,
        directory: u64,
        path: Option<u64>,
        flags: u64,
    ) -> Result<(String, Status), Errno> {
        let (path, status) = match path {
            Some(path) => self.pointed(directory, path, flags)?,
            None => {
                let (status, path) = self.status_open(directory)?;
                (path, status)
            }
        };
        if !path.starts_with('/') {
            return Err(Errno::EINVAL);
        }
        Ok((path, status))
    }

    /// `chmod`와 그 친척들: 주인과 `root`만 권한을 바꾼다.
    /// `flags`는 `fchmodat2`의 것이다.
    pub(crate) fn change_mode(
        &mut self,
        directory: u64,
        path: Option<u64>,
        mode: u64,
        flags: u64,
    ) -> Outcome {
        if flags & !(AT_NO_FOLLOW | AT_EMPTY) != 0 {
            return Err(Errno::EINVAL);
        }
        // 연 파일이면 그 파일 자신에 적는다: 이름이 바뀌거나 지워졌을 수 있다.
        if path.is_none()
            && let Some((user, group, old)) = self.marks_open(directory)
        {
            if self.user != account::ROOT && user != self.user {
                return Err(Errno::EPERM);
            }
            let mode = mode as u32 & 0o7777 | old & 0o170_000;
            self.mark_open(directory, (user, group, mode))?;
            return Ok(0);
        }
        let (path, status) = self.target(directory, path, flags)?;
        // `/proc`의 권한은 바꾸지 못한다.
        if procfs::covers(&path) {
            return Err(Errno::EPERM);
        }
        // 링크에는 권한이 없다.
        if status.kind == Kind::Link {
            return Err(Errno::EOPNOTSUPP);
        }
        let owner = self.owner_of(&path, status.kind);
        if self.user != account::ROOT && owner.0 != self.user {
            return Err(Errno::EPERM);
        }
        let mode = mode as u32 & 0o7777;
        if self.mark_terminal(&path, None, None, Some(mode)) {
            return Ok(0);
        }
        if matches!(status.kind, Kind::Pipe | Kind::Socket) {
            let held = self.hold(&path, false)?;
            self.mark_node(&held.path, owner, mode | self::mode(&status) & 0o170_000);
        } else {
            // 적을 수 없는 파일 시스템이면 받아만 둔다.
            self.marked(permission::world().set_mode(&self.who(), &path, mode))?;
        }
        self.forget_directories();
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
        if flags & !(AT_NO_FOLLOW | AT_EMPTY) != 0 {
            return Err(Errno::EINVAL);
        }
        let pick = |value: u64| (value as u32 != u32::MAX).then_some(value as u32);
        let (user, group) = (pick(user), pick(group));
        if path.is_none()
            && let Some((owner, owners, mode)) = self.marks_open(directory)
        {
            let who = self.who();
            if !may_give(&who, (owner, owners), user, group) {
                return Err(Errno::EPERM);
            }
            if user.is_some() || group.is_some() {
                let mode = mode & !(permission::SET_USER | permission::SET_GROUP);
                let marks = (user.unwrap_or(owner), group.unwrap_or(owners), mode);
                self.mark_open(directory, marks)?;
            }
            return Ok(0);
        }
        let (path, status) = self.target(directory, path, flags)?;
        let follow = !matches!(status.kind, Kind::Link | Kind::Pipe | Kind::Socket);
        if procfs::covers(&path) {
            // 바꾸는 것이 없으면 된다고 한다.
            return if user.is_none() && group.is_none() {
                Ok(0)
            } else {
                Err(Errno::EPERM)
            };
        }
        let world = permission::world();
        let who = self.who();
        if !who.is_root() {
            let owner = self.owner_of(&path, status.kind);
            if !may_give(&who, owner, user, group) {
                return Err(Errno::EPERM);
            }
        }
        if self.mark_terminal(&path, user, group, None) {
            return Ok(0);
        }
        if user.is_some() || group.is_some() {
            // 링크를 대신해 놓은 것은 가리키는 파일 자신일 수 있다. 링크의 주인은 장부에 적는다.
            let listed = status.kind == Kind::Link && {
                let old = self.owner_of(&path, Kind::Link);
                let new = (user.unwrap_or(old.0), group.unwrap_or(old.1));
                self.host.set_link_owner(&path, new)
            };
            if !listed {
                self.marked(world.set_owner(&who, &path, user, group, follow))?;
            }
            self.forget_directories();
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
        if size as i32 <= 0 {
            return Err(Errno::EINVAL);
        }
        let text = self.read_text(path)?;
        let path = if text.is_empty() && directory as i32 != -100 {
            // 링크 자체를 연 파일(`O_PATH | O_NOFOLLOW`)이면 그 링크다.
            let (status, path) = self.status_open(directory)?;
            if status.kind != Kind::Link {
                return Err(Errno::ENOENT);
            }
            path
        } else {
            let found = self.locate(directory, &text, false)?;
            // 끝의 `/`가 링크를 따라가게 했다: 디렉터리다.
            if Last::of(&text) != Last::Name {
                return Err(Errno::EINVAL);
            }
            found.path
        };
        let target = if procfs::covers(&path) {
            match self.made(&path)? {
                // 커널은 이 둘을 상대 경로로 적는다.
                Node::Link(target) if path == "/proc/self" => {
                    target.trim_start_matches("/proc/").to_string()
                }
                Node::Link(_) if path == "/proc/mounts" => "self/mounts".to_string(),
                Node::Link(target) => self.shown(target),
                _ => return Err(Errno::EINVAL),
            }
        } else if let Some(real) = merged(&path) {
            merged_text(&real).to_string()
        } else {
            match self.host.read_link(&path) {
                Err(Errno::ENOENT) if path == MOUNT_TABLE => MOUNT_TABLE_TEXT.to_string(),
                Ok(target) => target,
                // Windows에 없는 장치이거나 링크가 아니다. 있는 것이면 `EINVAL`이다.
                Err(errno) => match self.status_of(&path) {
                    Ok(status) if status.kind != Kind::Link => return Err(Errno::EINVAL),
                    Err(Errno::ENOENT) if self.program_asked(&text, 0, &path, false).is_some() => {
                        return Err(Errno::EINVAL);
                    }
                    _ => return Err(errno),
                },
            }
        };
        let bytes = &target.as_bytes()[..target.len().min(size as usize)];
        self.write_bytes(address, bytes)?;
        Ok(bytes.len() as u64)
    }

    pub(crate) fn remove(&mut self, directory: u64, path: u64, flags: u64) -> Outcome {
        // `AT_REMOVEDIR`.
        const DIRECTORY: u64 = 0x200;
        if flags & !DIRECTORY != 0 {
            return Err(Errno::EINVAL);
        }
        let is_directory = flags & DIRECTORY != 0;
        let path = self.read_text(path)?;
        let (path, last) = self.resolve_entry(directory, &path)?;
        match last {
            Last::Name | Last::Slash => {}
            _ if !is_directory => return Err(Errno::EISDIR),
            Last::Here => return Err(Errno::EINVAL),
            Last::Above => return Err(Errno::ENOTEMPTY),
            Last::Root => return Err(Errno::EBUSY),
        }
        let kind = self.status_of(&path)?.kind;
        // 링크를 따라가지 않으므로, `/`가 붙은 링크는 디렉터리가 아니다.
        if !is_directory && last == Last::Slash {
            return Err(match kind {
                Kind::Directory => Errno::EISDIR,
                _ => Errno::ENOTDIR,
            });
        }
        if procfs::covers(&path) {
            return Err(self.fixed());
        }
        self.may(Wish::ChangeEntry, &path)?;
        if merged(&path).is_some() {
            return Err(Errno::EBUSY);
        }
        if is_directory && kind != Kind::Directory {
            return Err(Errno::ENOTDIR);
        }
        let held = self.hold(&path, true)?;
        if is_directory {
            self.host.remove_directory(&held.path)?;
        } else {
            self.host.unlink(&held.path)?;
        }
        self.forget_directories();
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
        if last.is_place() || self.is_taken(&path) {
            return Err(Errno::EEXIST);
        }
        self.may_make(&path)?;
        let held = self.hold(&path, true)?;
        let birth = self.newborn(&held.path, permissions as u32, true);
        self.host.make_directory(&held.path, Some(birth))?;
        Ok(0)
    }

    /// `rename`, `renameat2`. `flags`는 `RENAME_NOREPLACE`(1)와 `RENAME_EXCHANGE`(2)다. `RENAME_WHITEOUT`(4)은
    /// 지원하지 않는 파일 시스템처럼 `EINVAL`이다.
    pub(crate) fn rename(
        &mut self,
        from_directory: u64,
        from: u64,
        to_directory: u64,
        to: u64,
        flags: u64,
    ) -> Outcome {
        const KEEP: u64 = 1;
        const EXCHANGE: u64 = 2;
        if flags & !(KEEP | EXCHANGE) != 0 || flags == KEEP | EXCHANGE {
            return Err(Errno::EINVAL);
        }
        let from = self.read_text(from)?;
        let to = self.read_text(to)?;
        let (from, from_last) = self.resolve_entry(from_directory, &from)?;
        let from_start = self.start.clone();
        let (to, to_last) = self.resolve_entry(to_directory, &to)?;
        if from_last.is_place() {
            return Err(Errno::EBUSY);
        }
        if to_last.is_place() {
            return Err(if flags & KEEP != 0 {
                Errno::EEXIST
            } else {
                Errno::EBUSY
            });
        }
        let from_status = self.status_of(&from)?;
        let source = from_status.kind;
        // 이름 뒤의 `/`는 디렉터리를 옮길 때만 된다. 링크는 디렉터리가 아니다.
        if source != Kind::Directory
            && (from_last == Last::Slash || flags & EXCHANGE == 0 && to_last == Last::Slash)
        {
            return Err(Errno::ENOTDIR);
        }
        if flags != 0 || to_last == Last::Slash {
            match self.status_of(&to) {
                Ok(_) if flags & KEEP != 0 => return Err(Errno::EEXIST),
                Ok(status) if to_last == Last::Slash && status.kind != Kind::Directory => {
                    return Err(Errno::ENOTDIR);
                }
                Err(error) if flags & EXCHANGE != 0 => return Err(error),
                _ => {}
            }
        }
        if procfs::covers(&from) {
            return Err(self.fixed());
        }
        if procfs::covers(&to) && self.status_of(&to).is_err() {
            self.may_make(&to)?;
        }
        self.may(Wish::ChangeEntry, &from)?;
        self.may(Wish::ChangeEntry, &to)?;
        if let Some(real) = merged(&to)
            && flags & EXCHANGE == 0
            && source == Kind::Link
            && self
                .host
                .read_link(&from)
                .is_ok_and(|text| text == merged_text(&real))
        {
            let _held = self.hold_from(&from_start, &from, true)?;
            // 언제나 있는 링크(`/bin`)를 같은 글의 링크로 바꾸는 것이다. `rpm`이 `filesystem` 패키지를 풀 때 그렇게 한다.
            self.host.unlink(&from)?;
            self.forget_directories();
            return Ok(0);
        }
        if merged(&from).is_some() || merged(&to).is_some() {
            return Err(Errno::EBUSY);
        }
        if from == to {
            return Ok(0);
        }
        let holds = |above: &str, below: &str| {
            below
                .strip_prefix(above)
                .is_some_and(|rest| rest.starts_with('/'))
        };
        // 디렉터리를 제 안으로 옮길 수는 없다.
        if holds(&from, &to) || flags & EXCHANGE != 0 && holds(&to, &from) {
            return Err(Errno::EINVAL);
        }
        // 디렉터리와 디렉터리가 아닌 것은 서로를 덮지 못한다. Windows는 디렉터리로 파일을 덮게 해 준다.
        if flags & EXCHANGE == 0
            && let Ok(status) = self.status_of(&to)
        {
            match (source == Kind::Directory, status.kind == Kind::Directory) {
                (true, false) => return Err(Errno::ENOTDIR),
                (false, true) => return Err(Errno::EISDIR),
                _ => {}
            }
            // 한 파일의 두 이름이면 아무것도 하지 않는다. 대소문자만 바꾸는 것은 Windows에서 같은 이름이라 옮긴다.
            if source != Kind::Directory
                && status.links > 1
                && (status.device, status.inode) == (from_status.device, from_status.inode)
                && from.to_lowercase() != to.to_lowercase()
            {
                return Ok(0);
            }
        }
        // 옮긴 자리에서 막은 폴더에 닿는 링크는 만들 때와 똑같이 거절한다.
        if self.moves_to_guarded(&from, &to, source) {
            return Err(Errno::EPERM);
        }
        if flags & EXCHANGE != 0 {
            let other = self.status_of(&to)?.kind;
            if self.moves_to_guarded(&to, &from, other) {
                return Err(Errno::EPERM);
            }
        }
        let to = self.hold(&to, true)?;
        let from = self.hold_from(&from_start, &from, true)?;
        let moved = if flags & EXCHANGE != 0 {
            self.exchange(&from.path, &to.path)
        } else {
            self.host.rename(&from.path, &to.path)
        };
        self.forget_directories();
        moved.map(|()| 0)
    }

    /// 두 이름을 맞바꾼다. 한 번에 할 수 없는 곳(NTFS가 아닌 볼륨, 장부에만 있는 링크)이면 빈 이름을 거쳐 세 번 옮긴다.
    /// 도중에 막히면 되돌린다.
    fn exchange(&mut self, from: &str, to: &str) -> Result<(), Errno> {
        let mut seed = [0; 8];
        self.host.random(&mut seed);
        let aside = format!(
            "{}/.zacosh-{:016x}",
            parted(from).0,
            u64::from_le_bytes(seed)
        );
        if self.host.exchange(from, to, &aside) {
            return Ok(());
        }
        self.host.rename(from, &aside)?;
        if let Err(error) = self.host.rename(to, from) {
            let _ = self.host.rename(&aside, from);
            return Err(error);
        }
        if let Err(error) = self.host.rename(&aside, to) {
            let _ = self.host.rename(from, to);
            let _ = self.host.rename(&aside, from);
            return Err(error);
        }
        Ok(())
    }

    /// `symlink`, `symlinkat`.
    pub(crate) fn symbolic_link(&mut self, target: u64, directory: u64, link: u64) -> Outcome {
        let target = self.read_text(target)?;
        if target.is_empty() {
            return Err(Errno::ENOENT);
        }
        let link = self.read_text(link)?;
        let link = self.resolve_new(directory, &link)?;
        // Linux에는 없는 제한이다. 만들 수 없는 파일 시스템의 오류와 같은 `EPERM`이면 `ln`, `tar`, `rsync`가 그 파일만
        // 건너뛰고 까닭을 알린다. `EACCES`는 `sudo`로 하면 될 것처럼 읽힌다.
        if self.host.names_guarded(&target, &link) || self.leads_to_guarded(&target, &link) {
            return Err(Errno::EPERM);
        }
        let held = self.hold(&link, true)?;
        let owner = self.new_owner(&held.path);
        self.host.symbolic_link(&target, &held.path, owner)?;
        Ok(0)
    }

    /// `link`, `linkat`. `flags`는 `AT_SYMLINK_FOLLOW`와 `AT_EMPTY_PATH`다.
    pub(crate) fn hard_link(
        &mut self,
        from_directory: u64,
        from: u64,
        to_directory: u64,
        to: u64,
        flags: u64,
    ) -> Outcome {
        if flags & !(AT_FOLLOW | AT_EMPTY) != 0 {
            return Err(Errno::EINVAL);
        }
        // 열린 파일에 이름을 붙이는 것은 `root`만 한다. 아무나 하면 지나갈 수 없는 곳의 파일을 꺼낼 수 있다.
        if flags & AT_EMPTY != 0 && self.user != account::ROOT {
            return Err(Errno::ENOENT);
        }
        let mut looks = flags & AT_EMPTY;
        if flags & AT_FOLLOW == 0 {
            looks |= AT_NO_FOLLOW;
        }
        let (from, status) = self.pointed(from_directory, from, looks)?;
        let from_start = self.start.clone();
        let to = self.read_text(to)?;
        let to = self.resolve_new(to_directory, &to)?;
        // 디렉터리에는 이름을 더 붙일 수 없다. 경로가 없는 것(파이프)과 `/proc`은 다른 파일 시스템이다.
        if !from.starts_with('/') || procfs::covers(&from) {
            return Err(Errno::EXDEV);
        }
        if status.kind == Kind::Directory {
            return Err(Errno::EPERM);
        }
        self.may_link(&from, &status)?;
        let held = self.hold(&to, true)?;
        let to = &held.path;
        let held = self.hold_from(&from_start, &from, false)?;
        let from = &held.path;
        if status.kind == Kind::Link {
            let target = self.host.read_link(from)?;
            if self.leads_to_guarded(&target, to) {
                return Err(Errno::EPERM);
            }
            // 링크 자체에 이름을 더 붙인다.
            self.host.link_again(from, to)?;
        } else {
            self.host.hard_link(from, to)?;
        }
        Ok(0)
    }

    /// 그 파일에 이름을 더 붙여도 되는가 (`protected_hardlinks`): 남의 파일이면 읽고 쓸 수 있는 보통 파일이어야 하고,
    /// 남의 권한으로 도는 프로그램(setuid, setgid)이 아니어야 한다. Windows의 시스템 폴더에 있는 파일은 누구도 안 된다.
    fn may_link(&mut self, path: &str, status: &Status) -> Result<(), Errno> {
        if self.host.is_guarded(path) {
            return Err(Errno::EPERM);
        }
        let who = self.who();
        if who.is_root() || self.owner_of(path, status.kind).0 == who.user {
            return Ok(());
        }
        let mode = self.facts_of(path).map_or(0, |facts| facts.mode);
        let borrowed = mode & permission::SET_USER != 0
            || mode & (permission::SET_GROUP | 0o010) == permission::SET_GROUP | 0o010;
        if status.kind != Kind::Regular
            || borrowed
            || self.may(Wish::Read, path).is_err()
            || self.may(Wish::Write, path).is_err()
        {
            return Err(Errno::EPERM);
        }
        Ok(())
    }

    /// `mknod`, `mknodat`. 보통 파일, 이름 붙은 파이프, 소켓의 자리를 만든다. 장치는 Windows의 파일 시스템에 둘 수
    /// 없다: 그런 것을 지원하지 않는 파일 시스템처럼 `EPERM`이다.
    pub(crate) fn make_node(&mut self, directory: u64, path: u64, mode: u64) -> Outcome {
        let kind = mode & 0o170_000;
        match kind {
            0 | 0o100_000 | 0o010_000 | 0o140_000 | 0o020_000 | 0o060_000 => {}
            0o040_000 => return Err(Errno::EPERM),
            _ => return Err(Errno::EINVAL),
        }
        let path = self.read_text(path)?;
        let path = self.resolve_new(directory, &path)?;
        let node = match kind {
            0 | 0o100_000 => None,
            0o010_000 => Some(Kind::Pipe),
            0o140_000 => Some(Kind::Socket),
            _ => return Err(Errno::EPERM),
        };
        let held = self.hold(&path, true)?;
        let path = held.path.as_str();
        if let Some(node) = node {
            let birth = self.node_birth(path, mode as u32, kind as u32);
            self.host.make_node(path, node, birth)?;
            return Ok(0);
        }
        let options = Open {
            write: true,
            ..Open::default()
        };
        let birth = self.newborn(path, mode as u32, false);
        self.host.create(path, options, birth)?;
        Ok(0)
    }

    /// `truncate`: 경로로 가리킨 파일의 크기를 바꾼다.
    pub(crate) fn truncate_path(&mut self, path: u64, length: u64) -> Outcome {
        if (length as i64) < 0 {
            return Err(Errno::EINVAL);
        }
        let path = self.read_text(path)?;
        let (path, status) = self.existing(HERE, &path)?;
        match status.kind {
            Kind::Regular => {}
            Kind::Directory => return Err(Errno::EISDIR),
            _ => return Err(Errno::EINVAL),
        }
        self.may(Wish::Write, &path)?;
        let options = Open {
            write: true,
            ..Open::default()
        };
        let mut file = self.host.open(&path, options, 0)?;
        self.may_keep(&path, file.as_mut(), options)?;
        self.shrinking(file.as_mut(), |file| file.truncate(length))?;
        Ok(0)
    }

    /// `copy_file_range`: 두 보통 파일 사이에서 옮긴다. 자리(`offset`)를 주지 않으면 파일의 자리를 쓰고 옮긴다.
    pub(crate) fn copy_range(&mut self, a: [u64; 6]) -> Outcome {
        let [input, input_at, output, output_at, length, flags] = a;
        if flags != 0 {
            return Err(Errno::EINVAL);
        }
        let (source, target) = (self.opened(input)?, self.opened(output)?);
        fn lock(opened: &Mutex<Opened>) -> std::sync::MutexGuard<'_, Opened> {
            opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        }
        let mut places = [0, 0];
        for (index, (opened, offset)) in [(&source, input_at), (&target, output_at)]
            .into_iter()
            .enumerate()
        {
            // 터미널이나 파이프에서 멈춰 있는 스레드를 기다리지 않는다.
            if Self::is_slow(opened) {
                return Err(Errno::EINVAL);
            }
            let mut opened = lock(opened);
            match opened.file.kind()? {
                Kind::Regular => {}
                Kind::Directory => return Err(Errno::EISDIR),
                _ => return Err(Errno::EINVAL),
            }
            // 읽는 쪽은 읽게, 쓰는 쪽은 쓰게 열려 있어야 한다. 덧붙이기로 연 파일에는 자리를 정해 쓸 수 없다.
            let access = opened.flags & 3;
            if index == 0 && access == 1 || index == 1 && (access == 0 || opened.flags & 0x400 != 0)
            {
                return Err(Errno::EBADF);
            }
            places[index] = if offset == 0 {
                opened.file.seek(0, Whence::Current)?
            } else {
                self.read_u64(offset)?
            };
        }
        let mut bytes = vec![0; (length as usize).min(CHUNK)];
        let count = lock(&source).file.read_at(places[0], &mut bytes)?;
        // 같은 파일의 겹치는 범위로는 옮길 수 없다.
        let same = {
            let one = lock(&source).file.identity();
            Arc::ptr_eq(&source, &target) || one.is_some() && one == lock(&target).file.identity()
        };
        if same && places[0].abs_diff(places[1]) < length.min(count as u64) {
            return Err(Errno::EINVAL);
        }
        let mut done = 0;
        while done < count {
            done += lock(&target)
                .file
                .write_at(places[1] + done as u64, &bytes[done..count])?;
        }
        for (opened, offset, place) in [
            (&source, input_at, places[0]),
            (&target, output_at, places[1]),
        ] {
            let end = place + done as u64;
            if offset == 0 {
                lock(opened).file.seek(end as i64, Whence::Start)?;
            } else {
                self.write_bytes(offset, &end.to_le_bytes())?;
            }
        }
        Ok(done as u64)
    }

    /// `fadvise64`: 받아만 둔다. 파이프에는 뜻이 없다.
    pub(crate) fn advise(&mut self, number: u64, advice: u64) -> Outcome {
        let opened = self.opened(number)?;
        if Self::is_slow(&opened) {
            return Err(Errno::ESPIPE);
        }
        if advice > 5 {
            return Err(Errno::EINVAL);
        }
        Ok(0)
    }

    /// 자리만 가리키는 파일 번호(`O_PATH`)인가. 읽고 쓰는 시스템 콜은 그런 번호를 열린 파일로 치지 않는다.
    pub(crate) fn is_path_only(&self, number: u64) -> bool {
        self.descriptor(number).is_ok_and(|descriptor| {
            descriptor
                .opened
                .try_lock()
                .is_ok_and(|opened| opened.flags & PATH_ONLY != 0)
        })
    }

    pub(crate) fn current_directory(&mut self, address: u64, size: u64) -> Outcome {
        let directory = self.real_directory()?;
        let mut bytes = self
            .within(&directory)
            .unwrap_or_else(|| format!("(unreachable){directory}"))
            .into_bytes();
        bytes.push(0);
        if bytes.len() as u64 > size {
            return Err(Errno::ERANGE);
        }
        self.write_bytes(address, &bytes)?;
        Ok(bytes.len() as u64)
    }

    pub(crate) fn change_directory(&mut self, path: u64) -> Outcome {
        let path = self.read_text(path)?;
        let (path, status) = self.existing(HERE, &path)?;
        self.move_to(path, status)
    }

    /// `fchdir`.
    pub(crate) fn change_directory_open(&mut self, number: u64) -> Outcome {
        let (status, path) = self.status_open(number)?;
        self.move_to(path, status)
    }

    fn move_to(&mut self, path: String, status: Status) -> Outcome {
        if status.kind != Kind::Directory {
            return Err(Errno::ENOTDIR);
        }
        self.may_enter(&path)?;
        self.directory = path;
        self.settled = true;
        Ok(0)
    }

    /// 디렉터리 `path`에 들어갈 권한이 있는가.
    pub(crate) fn may_enter(&mut self, path: &str) -> Result<(), Errno> {
        self.may(Wish::Execute, path)
    }

    /// 목록의 `..`이 가상 경로의 위를 가리키게 한다.
    fn point_above(&mut self, path: &str, entries: &mut [Entry]) {
        let above = match parted(path).0 {
            _ if path == self.root => path,
            "" => "/",
            above => above,
        };
        if let Ok(status) = self.status_of(above)
            && let Some(entry) = entries.iter_mut().find(|entry| entry.name == "..")
        {
            entry.inode = status.inode;
        }
    }

    /// Windows의 목록에 Linux에서만 보이는 것들을 보탠다: 장치, `/bin` 같은 링크, 장부에 적힌 링크.
    fn with_unlisted(&mut self, path: &str, mut entries: Vec<Entry>) -> Vec<Entry> {
        if procfs::covers(path) {
            if matches!(path, "/proc" | "/sys") {
                self.point_above(path, &mut entries);
            }
            return entries;
        }
        // 장치들은 폴더에 파일로 놓여 있지 않다. Linux에서 보이는 이름으로 보탠다.
        if path == "/dev" {
            let devices = [
                ("fd", Kind::Link),
                ("console", Kind::Character),
                ("full", Kind::Character),
                ("null", Kind::Character),
                ("ptmx", Kind::Character),
                ("pts", Kind::Directory),
                ("random", Kind::Character),
                ("shm", Kind::Directory),
                ("stderr", Kind::Link),
                ("stdin", Kind::Link),
                ("stdout", Kind::Link),
                ("tty", Kind::Character),
                ("urandom", Kind::Character),
                ("zero", Kind::Character),
            ];
            for (name, kind) in devices {
                if !entries.iter().any(|entry| entry.name == name) {
                    let status = self.status_of(&format!("/dev/{name}"));
                    entries.push(Entry {
                        name: name.to_string(),
                        kind,
                        inode: status.map_or(1, |status| status.inode),
                    });
                }
            }
        }
        // 드라이브들은 `/mnt` 폴더에 들어 있지 않다. 비어 있는 드라이브는 붙어 있지 않은 것이라 보이지 않는다.
        if path == "/mnt" {
            for letter in self.mounted().iter().filter_map(Mount::letter) {
                if !entries.iter().any(|entry| entry.name == letter.to_string())
                    && let Ok(status) = self.status_of(&format!("/mnt/{letter}"))
                {
                    entries.push(Entry {
                        name: letter.to_string(),
                        kind: Kind::Directory,
                        inode: status.inode,
                    });
                }
            }
        }
        if path == "/dev/pts"
            && !entries.iter().any(|entry| entry.name == "0")
            && self.host.open(procfs::TERMINAL, Open::default(), 0).is_ok()
            && let Ok(status) = self.status_of(procfs::TERMINAL)
        {
            entries.push(Entry {
                name: "0".to_string(),
                kind: Kind::Character,
                inode: status.inode,
            });
        }
        if path == "/dev/pts" {
            entries.retain(|entry| entry.name != "ptmx");
            let numbers = self.host.terminals();
            let inodes = numbers
                .iter()
                .map(|number| (number.to_string(), u64::from(*number) + 3));
            for (name, inode) in inodes.chain([("ptmx".to_string(), 2)]) {
                entries.push(Entry {
                    name,
                    kind: Kind::Character,
                    inode,
                });
            }
        }
        // 다른 곳이 붙은 자리의 `..`은 Windows의 위 폴더가 아니라 가상 경로의 위다.
        if path == "/" || is_mount(path) {
            self.point_above(path, &mut entries);
        }
        let mut entries = self.host.complete(path, entries);
        if path == "/etc"
            && !entries.iter().any(|entry| entry.name == "mtab")
            && let Ok(status) = self.status_of(MOUNT_TABLE)
        {
            entries.push(Entry {
                name: "mtab".to_string(),
                kind: Kind::Link,
                inode: status.inode,
            });
        }
        if path != "/" {
            return entries;
        }
        let mut links = Vec::new();
        for name in [
            "bin", "lib", "lib64", "mnt", "proc", "run", "sbin", "sys", "tmp",
        ] {
            if let Ok(status) = self.status_of(&format!("/{name}"))
                && (status.kind == Kind::Link
                    || matches!(name, "mnt" | "proc" | "run" | "sys" | "tmp"))
            {
                links.push(Entry {
                    name: name.to_string(),
                    kind: status.kind,
                    inode: status.inode,
                });
            }
        }
        let places: HashMap<String, usize> = entries
            .iter()
            .enumerate()
            .map(|(at, entry)| (entry.name.clone(), at))
            .collect();
        for link in links {
            match places.get(&link.name) {
                Some(at) => entries[*at] = link,
                None => entries.push(link),
            }
        }
        entries
    }

    /// `getdents64`: 디렉터리 항목을 `linux_dirent64` 꼴로 채운다.
    pub(crate) fn directory_entries(&mut self, number: u64, address: u64, size: u64) -> Outcome {
        let opened = self.opened(number)?;
        let place = {
            let mut opened = opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match opened.entries {
                None => Some((opened.path.clone(), opened.file.entries()?)),
                Some(_) => None,
            }
        };
        let entries = place.map(|(path, entries)| self.with_unlisted(&path, entries));
        let mut out = Vec::new();
        {
            let mut opened = opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(entries) = entries {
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
            // 파이프는 들어 있는 바이트 수, 보통 파일은 지금 위치부터 끝까지의 길이.
            0x541B if terminal_in(&opened).is_none() => {
                let count = {
                    let mut opened = opened
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let file = &mut opened.file;
                    if !file.is_terminal() && file.kind()? == Kind::Regular {
                        let at = file.seek(0, Whence::Current)?;
                        Some(file.status()?.size.wrapping_sub(at) as u32)
                    } else if file.is_terminal() {
                        None
                    } else {
                        Some(file.unread()?)
                    }
                };
                if let Some(count) = count {
                    self.write_bytes(address, &count.to_le_bytes())?;
                    return Ok(0);
                }
            }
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
        if let Some(terminal) = terminal_in(&opened) {
            return self.control_terminal(terminal, request, address);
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
                    .map_or(self.member().group, |front| front.0);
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
                // 다른 세션의 그룹은 앞에 세우지 못한다. 명부에 없는 그룹은 쉘의 것일 수 있다.
                let session = self.courier.session_of(group);
                if session.is_some_and(|session| session != self.member().session) {
                    return Err(Errno::EPERM);
                }
                // 쉘이 띄운 자식도 제 그룹을 앞에 세우려고 부른다. 그때 작업을 다루는 쉘은 그 부모다.
                let shell = if group == self.member().group && self.courier.signal(self.parent, 0) {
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
    fn names_have_a_longest_length_in_bytes() {
        let long = "n".repeat(255);
        assert!(!overlong(&long));
        assert!(overlong(&format!("{long}n")));
        // 한글은 한 글자가 세 바이트다.
        assert!(!overlong(&"가".repeat(85)));
        assert!(overlong(&"가".repeat(86)));
        // UTF-8이 아닌 이름 100바이트.
        assert!(!overlong(&String::from_utf8_lossy(&[0xb0; 100])));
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
            size: 5000,
            room: 5000,
            special: device_number(1, 3),
            modified: (100, 5),
            accessed: (200, 6),
            changed: (300, 7),
            born: Some((50, 4)),
            marked: None,
            ..Status::plain(Kind::Regular, 0o644, 7, 0x1234)
        };
        let u64_at =
            |bytes: &[u8], at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
        let u32_at =
            |bytes: &[u8], at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        let bytes = stat_bytes(&status, (1000, 1000));
        assert_eq!(u64::from_le_bytes(bytes[8..16].try_into().unwrap()), 7);
        assert_eq!(
            u32::from_le_bytes(bytes[24..28].try_into().unwrap()),
            0o100_644
        );
        assert_eq!(u32::from_le_bytes(bytes[28..32].try_into().unwrap()), 1000);
        assert_eq!(u64_at(&bytes, 40), 0x103);
        assert_eq!(u64_at(&bytes, 48), 5000);
        assert_eq!(u64_at(&bytes, 64), 16);
        assert_eq!(u64_at(&bytes, 88), 100);
        let bytes = statx_bytes(&status, (1000, 1000), (21, true), 0xfff);
        assert_eq!(
            u16::from_le_bytes(bytes[28..30].try_into().unwrap()),
            0o100_644
        );
        assert_eq!(u32_at(&bytes, 0), 0x1fff);
        assert_eq!(u64_at(&bytes, 8), 0x2000);
        assert_eq!(u64_at(&bytes, 40), 5000);
        assert_eq!(u64_at(&bytes, 48), 16);
        assert_eq!(u64_at(&bytes, 80), 50);
        assert_eq!(u64_at(&bytes, 96), 300);
        assert_eq!(u64_at(&bytes, 112), 100);
        assert_eq!((u32_at(&bytes, 128), u32_at(&bytes, 132)), (1, 3));
        assert_eq!((u32_at(&bytes, 136), u32_at(&bytes, 140)), (0x12, 0x34));
        assert_eq!(u64_at(&bytes, 144), 21);
        // 달라고 하지 않은 만들어진 때는 주지 않는다.
        let bytes = statx_bytes(&status, (1000, 1000), (21, true), 0x7ff);
        assert_eq!((u32_at(&bytes, 0), u64_at(&bytes, 80)), (0x17ff, 0));
    }
}
