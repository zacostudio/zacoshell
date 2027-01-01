//! 파일의 소유자와 권한 비트, 그리고 그것으로 하는 검사. Linux의 규칙 그대로다.
//!
//! 소유자와 권한은 파일에 적혀 있다 ([`Attributes`]가 읽고 쓴다. Windows에서는 NTFS의 확장 속성이다).
//! 적힌 것이 없는 파일(Windows 프로그램이 만든 것)은 경로로 정한 기본값을 쓴다 ([`account::owner`]).
//!
//! 검사는 Linux와 같다: 경로의 디렉터리마다 지나갈 권한(`x`)이 있어야 하고, 주인이면 주인의 비트를,
//! 그룹에 들었으면 그룹의 비트를, 아니면 나머지의 비트를 본다. `root`는 다 된다.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use crate::domain::account::{self, Identity, ROOT, USER};
use crate::domain::coarse_clock;
use crate::domain::links;
use crate::domain::vpath::{self, Mounts, Spelling};

/// `st_mode`에서 파일 종류를 적는 비트들.
pub const TYPE: u32 = 0o170_000;
pub const REGULAR: u32 = 0o100_000;
pub const DIRECTORY: u32 = 0o040_000;
pub const SET_USER: u32 = 0o4000;
pub const SET_GROUP: u32 = 0o2000;
pub const STICKY: u32 = 0o1000;

/// 파일에 적힌 것. 적히지 않은 것은 `None`이다.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stored {
    pub user: Option<u32>,
    pub group: Option<u32>,
    /// `st_mode` 전체 (종류 비트 포함).
    pub mode: Option<u32>,
}

/// 연 파일에 적힌 것과 그 파일을 보고 그것을 써도 되는지 답하는 것 ([`World::judge`]).
pub type Judge<'a> = &'a dyn Fn(Stored, Option<&File>) -> io::Result<()>;

/// 연 파일로 하려는 일.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Intent {
    pub read: bool,
    pub write: bool,
    /// 없으면 만들라고 연 것이다 (`O_CREAT`). 남이 누구나 쓰는 폴더에 놓은 것에는 쓰지 않는다.
    pub create: bool,
    pub execute: bool,
}

impl Intent {
    pub const READ: Self = Self {
        read: true,
        write: false,
        create: false,
        execute: false,
    };
    pub const WRITE: Self = Self {
        read: false,
        write: true,
        create: false,
        execute: false,
    };
    pub const CREATE: Self = Self {
        read: false,
        write: true,
        create: true,
        execute: false,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lookup {
    /// 파일 시스템을 볼 수 없다 (저장소가 없다). 경로만으로 정한다.
    Unknown,
    /// 그런 파일이 없거나 열어 볼 수 없다.
    Missing,
    Found {
        directory: bool,
        /// Windows의 읽기 전용 속성.
        readonly: bool,
        stored: Stored,
        /// 물은 이름은 Windows의 링크이고, 나머지는 그것을 따라가 본 것이다.
        link: bool,
    },
}

/// 새로 만들 것.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum New {
    /// 빈 파일. 돌려받은 것으로 읽고 쓸 수 있는가.
    File {
        read: bool,
        write: bool,
    },
    Directory,
}

/// 파일에 적힌 소유자와 권한을 읽고 쓰는 포트. 경로는 Windows 경로다.
pub trait Attributes: Send + Sync {
    /// `follow`가 거짓이면 링크 자신을 본다.
    fn read(&self, path: &str, follow: bool) -> Lookup;
    fn write(&self, path: &str, follow: bool, user: u32, group: u32, mode: u32) -> io::Result<()>;
    /// 빈 파일이나 디렉터리를 그 소유자와 권한이 적힌 채로 새로 만든다. 있으면 [`io::ErrorKind::AlreadyExists`]다. 한 번에
    /// 적을 수 없는 곳이면 아무것도 만들지 않고 [`io::ErrorKind::Unsupported`]다.
    fn create(
        &self,
        _path: &str,
        _new: New,
        _user: u32,
        _group: u32,
        _mode: u32,
    ) -> io::Result<File> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// 연 파일이 지금 있는 곳의 가상 경로. 지워졌거나 알 수 없는 볼륨이면 `None`이다. 거의 언제나 연 이름 `asked` 그대로다.
    fn real(&self, _file: &File, _asked: &str) -> Option<String> {
        None
    }
    /// 가상 경로 `real`이 지금도 연 `file`의 이름인가. [`Attributes::real`]은 이름이 바뀌는 중인 디렉터리에 든 것이면 옛
    /// 이름을 준다.
    fn leads(&self, _file: &File, _real: &str) -> bool {
        true
    }
    /// 디렉터리를 연다. 쥐고 있는 동안 그것과 그 위의 디렉터리들은 이름이 바뀌지도 지워지지도 않는다. 적힌 것도 준다.
    /// 그럴 수 없는 저장소면 `None`이다.
    fn hold(&self, _folder: &str) -> io::Result<Option<(File, Stored)>> {
        Ok(None)
    }
    /// [`Attributes::hold`]가 준 것이 그 디렉터리의 이름을 정말로 붙들고 있는가. 그 위의 것만 붙들었을 수도 있다.
    fn is_firm(&self, _folder: &File) -> bool {
        false
    }
    /// 붙들어 둔 디렉터리에 지금 적힌 것. 읽을 수 없으면 `None`이다.
    fn held_now(&self, _folder: &File) -> Option<Stored> {
        None
    }
    /// 링크가 아닌 디렉터리에 지금 적힌 것. 기억해 둔 것을 쓰지 않는다.
    fn read_now(&self, folder: &str) -> Lookup {
        self.read(folder, false)
    }
    /// 파일을 한 번 열어, 적힌 것을 `change`에 보이고 그것이 준 것(주인, 그룹, `st_mode`)을 그 파일에 적는다. 그사이에
    /// 이름이 다른 파일의 것이 되어도 본 파일에만 적는다. `change`는 그 파일이 정말 있는 곳의 가상 경로도 받는다.
    fn amend(&self, path: &str, follow: bool, change: Change<'_>) -> io::Result<()> {
        let (user, group, mode) = change(self.read(path, follow), None)?;
        self.write(path, follow, user, group, mode)
    }
}

/// [`Attributes::amend`]가 본 것에서 새로 적을 것을 정한다.
pub type Change<'a> = &'a dyn Fn(Lookup, Option<String>) -> io::Result<(u32, u32, u32)>;

/// 이름으로 하는 일(지우기, 옮기기, 만들기)이 끝날 때까지 그 이름이 든 디렉터리를 붙들어 둔 것 ([`World::hold`]).
pub struct Held {
    _folder: Option<Arc<File>>,
    /// 붙든 디렉터리의 진짜 경로. 붙들지 않았거나 알 수 없으면 `None`이다.
    real: Option<String>,
    /// 그 일을 할 경로.
    pub path: String,
}

/// 한 디렉터리의 이름들로 잇달아 일하는 동안(`rm -r`, `cp -r`) 놓지 않고 두는 디렉터리들 ([`World::hold_on`]).
///
/// 쥐고 있는 동안 그것과 그 위의 디렉터리들은 이름이 바뀌지 않으므로, 그 이름이 어느 디렉터리의 것인지는 한 번만 확인하면
/// 된다. 권한은 그동안에도 바뀔 수 있어 번번이 다시 읽는다.
#[derive(Default)]
pub struct Kept(Vec<Keep>);

struct Keep {
    folder: Arc<File>,
    /// 연 이름 (Windows 경로).
    native: String,
    real: String,
    /// `real`에 든 이름은 모두 이 디렉터리에 있다. `/usr/bin`은 여러 디렉터리를 겹쳐 보인다.
    whole: bool,
}

impl Kept {
    /// 옮기는 일은 두 디렉터리를 번갈아 쓴다. 더 쥐지 않으므로 깊은 디렉터리에서도 핸들이 늘지 않는다.
    const MOST: usize = 2;

    /// `held`들의 이름을 지우거나 옮기기 전에, 그 이름들까지 가는 길에 있지 않은 것을 모두 놓는다. 쥐고 있는 디렉터리는 (그
    /// 안의 것을 쥐고 있어도) 지우지도 옮기지도 못한다.
    pub fn leave(&mut self, held: &[&Held]) {
        let leads = |above: &str, below: &str| {
            below
                .strip_prefix(above.trim_end_matches('/'))
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        self.0.retain(|keep| {
            held.iter()
                .filter_map(|held| held.real.as_deref())
                .any(|folder| leads(&keep.real, folder))
        });
    }
}

struct Nothing;

impl Attributes for Nothing {
    fn read(&self, _path: &str, _follow: bool) -> Lookup {
        Lookup::Unknown
    }

    fn write(&self, _: &str, _: bool, _: u32, _: u32, _: u32) -> io::Result<()> {
        Ok(())
    }
}

static STORE: OnceLock<Box<dyn Attributes>> = OnceLock::new();

/// 프로세스가 쓸 저장소를 정한다. 한 번만 정할 수 있다.
pub fn install(store: Box<dyn Attributes>) {
    let _ = STORE.set(store);
}

/// 이 프로세스의 파일 세계: 설치된 저장소와 경로 배치.
pub fn world() -> World<'static> {
    World {
        store: STORE.get().map_or(&Nothing, |store| store.as_ref()),
        mounts: vpath::mounts(),
        cached: true,
    }
}

/// 파일 하나의 소유자와 권한.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Facts {
    pub user: u32,
    pub group: u32,
    /// 권한 비트 12개 (`rwxrwxrwx`와 setuid, setgid, sticky).
    pub mode: u32,
    pub directory: bool,
    /// 권한이 파일에 적혀 있었는가. 아니면 기본값이다.
    pub exact: bool,
}

impl Facts {
    /// `st_mode`: 종류 비트를 붙인 값.
    pub fn full_mode(&self) -> u32 {
        self.mode | if self.directory { DIRECTORY } else { REGULAR }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wish {
    Read,
    Write,
    /// 파일이면 실행, 디렉터리면 지나가기.
    Execute,
}

/// 거절의 까닭.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// `EACCES`, "Permission denied".
    Denied,
    /// `ENOTDIR`, "Not a directory": 디렉터리가 아닌 것을 지나가는 경로다.
    NotDirectory,
    /// `EPERM`, "Operation not permitted": 주인이나 `root`만 하는 일이다.
    NotPermitted,
    /// `ENOENT`: 그 이름이 들 디렉터리가 없다.
    Missing,
    /// `EBUSY`: 다른 프로그램이 그 디렉터리를 혼자 쓰고 있다.
    Busy,
}

/// [`Refusal::NotPermitted`]를 알리는 오류 번호. Windows의 `ERROR_PRIVILEGE_NOT_HELD`이고, 도구들이 "Operation not
/// permitted"로 적는다.
pub const NOT_PERMITTED: i32 = 1314;

impl From<Refusal> for io::Error {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Denied => io::ErrorKind::PermissionDenied.into(),
            Refusal::NotDirectory => io::ErrorKind::NotADirectory.into(),
            Refusal::NotPermitted => io::Error::from_raw_os_error(NOT_PERMITTED),
            Refusal::Missing => io::ErrorKind::NotFound.into(),
            Refusal::Busy => io::ErrorKind::ResourceBusy.into(),
        }
    }
}

/// 그 사람이 그 파일에 그 일을 할 수 있는가. 경로는 보지 않는다.
pub fn permits(who: &Identity, facts: &Facts, wish: Wish) -> bool {
    if who.user == ROOT {
        // `root`도 실행 비트가 하나도 없는 파일은 실행하지 못한다.
        return wish != Wish::Execute || facts.directory || facts.mode & 0o111 != 0;
    }
    let shift = if facts.user == who.user {
        6
    } else if who.group == facts.group || who.groups.contains(&facts.group) {
        3
    } else {
        0
    };
    let bit = match wish {
        Wish::Read => 4,
        Wish::Write => 2,
        Wish::Execute => 1,
    };
    (facts.mode >> shift) & bit != 0
}

/// 새 파일을 만드는 권한을 자식 프로세스에게 알리는 환경 변수 (`umask`의 값, 8진수). 없으면 `022`다.
pub const MASK_VARIABLE: &str = "ZACOSH_UMASK";

/// 환경 변수 목록이 뜻하는 `umask`.
pub fn mask(environment: &[(String, String)]) -> u32 {
    environment
        .iter()
        .find(|(name, _)| name == MASK_VARIABLE)
        .and_then(|(_, value)| u32::from_str_radix(value.trim(), 8).ok())
        .map_or(0o022, |mask| mask & 0o777)
}

/// 환경 변수 목록에 `umask`를 적는다. 기본값이면 적지 않는다.
pub fn mark_mask(environment: &mut Vec<(String, String)>, mask: u32) {
    environment.retain(|(name, _)| name != MASK_VARIABLE);
    if mask & 0o777 != 0o022 {
        environment.push((MASK_VARIABLE.to_string(), format!("{:o}", mask & 0o777)));
    }
}

/// 새로 만드는 파일의 권한: 바란 값에서 `umask`를 뺀다.
///
/// Windows가 이름만 보고 실행하는 파일(`.exe`, `.cmd` 등)은 실행 비트를 켜서 만든다. Linux에서라면
/// 컴파일러나 설치 프로그램이 켰을 비트다.
pub fn creation_mode(path: &str, wanted: u32, mask: u32, directory: bool) -> u32 {
    let mut wanted = wanted & 0o7777;
    if !directory && runs_by_name(path) {
        wanted |= 0o111;
    }
    wanted & !(mask & 0o777)
}

/// Windows가 이름만 보고 실행하는 파일인가.
pub fn runs_by_name(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        ["exe", "com", "bat", "cmd"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// 지나가는 디렉터리의 권한과, 그것이 링크면 가리키는 곳.
type Passed = (Option<Facts>, Option<Arc<str>>);
type Cache = Mutex<HashMap<String, (Duration, Passed)>>;

fn cache() -> &'static Cache {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    CACHE.get_or_init(Cache::default)
}

/// 기억해 둔 디렉터리의 권한을 잊는다. 권한을 바꿨거나 다른 프로세스가 바꿨을 수 있을 때 부른다.
pub fn forget() {
    if let Ok(mut cache) = cache().lock() {
        cache.clear();
    }
}

/// 지나가는 디렉터리의 권한을 기억해 두는 시간. 같은 디렉터리를 잇달아 지날 때 파일을 다시 열지 않으려는 것이다.
const REMEMBER: Duration = Duration::from_millis(300);

pub struct World<'a> {
    pub store: &'a dyn Attributes,
    pub mounts: &'a Mounts,
    /// 지나가는 디렉터리의 권한을 기억해 둘 것인가.
    pub cached: bool,
}

/// 가상 경로를 한 가지 꼴로: `.`과 `..`을 접고 `/bin`은 `/usr/bin`으로. 가상 경로가 아니면 `None`이다.
fn normal(mounts: &Mounts, path: &str) -> Option<Vec<String>> {
    account::parts(mounts, path)
}

/// 공유 폴더 `//컴퓨터/공유`에서 그 안의 이름이 시작되는 자리.
fn share_root(path: &str) -> usize {
    path.match_indices('/')
        .nth(3)
        .map_or(path.len(), |(at, _)| at)
}

/// 여럿이 쓰는 폴더 `above`(누구나 쓰고 끈적이 비트가 있는 `/tmp` 같은 곳)에 `owner`가 놓은 것을 `who`가 믿으면 안
/// 되는가. 커널의 `protected_symlinks`, `protected_regular`, `protected_fifos`가 모두 이 규칙이다: 제 것이거나 그 폴더
/// 주인의 것이어야 한다. `root`도 마찬가지다. 앞의 것은 링크를 따라갈 때, 뒤의 둘은 이미 있는 보통 파일이나 파이프를
/// `O_CREAT`로 열 때 본다.
pub fn is_planted(above: &Facts, owner: u32, who: u32) -> bool {
    is_shared(above) && owner != who && owner != above.user
}

/// 누구나 쓰고 끈적이 비트가 있는 폴더인가.
fn is_shared(folder: &Facts) -> bool {
    const SHARED: u32 = STICKY | 0o002;
    folder.mode & SHARED == SHARED
}

/// `root`가 아닌 사람도 그 안의 이름을 바꿀 수 있는 폴더인가.
fn is_loose(folder: &Facts) -> bool {
    folder.user != ROOT || folder.mode & 0o022 != 0
}

fn joined(parts: &[String]) -> String {
    format!("/{}", parts.join("/"))
}

impl World<'_> {
    /// Windows 꼴로 적은 경로(`C:/…`, `//?/C:/…`, `//localhost/c$/…`)를 가상 경로로 바꾼다. 바꿀 수 없는 것은 그대로다.
    fn plain<'p>(&self, path: &'p str) -> Cow<'p, str> {
        if vpath::is_virtual(path) {
            return path.into();
        }
        match vpath::spelling(path) {
            Spelling::Ordinary(path) if vpath::is_absolute(&path) => {
                self.mounts.to_virtual(&path).into()
            }
            Spelling::Share(path) => path.into(),
            _ => path.into(),
        }
    }

    /// 가상 경로가 아닌 `path`까지 갈 수 있는가. 공유 폴더면 폴더마다 적힌 권한을 보고, 이 컴퓨터의 어느 폴더인지 알 수
    /// 없는 이름이면 `root`만 지나간다.
    fn reach_outside(&self, who: &Identity, path: &str) -> Result<(), Refusal> {
        if who.user == ROOT {
            return Ok(());
        }
        match vpath::spelling(path) {
            Spelling::Hidden => Err(Refusal::Denied),
            Spelling::Share(path) => {
                let now = coarse_clock::now();
                let root = share_root(&path);
                let closed = path[root..].match_indices('/').any(|(at, _)| {
                    self.directory(&path[..root + at], now)
                        .is_some_and(|facts| {
                            facts.directory && !permits(who, &facts, Wish::Execute)
                        })
                });
                if closed { Err(Refusal::Denied) } else { Ok(()) }
            }
            _ => Ok(()),
        }
    }

    /// 가상 경로 `path`까지 지나가고, 끝이 링크면 그것을 따라가 닿는 경로를 준다. 여럿이 쓰는 폴더에 남이 놓은 링크는
    /// 따라가지 않는다 ([`is_planted`]).
    fn visited<'p>(&self, who: &Identity, path: &'p str) -> Result<Cow<'p, str>, Refusal> {
        /// Linux의 `MAXSYMLINKS`.
        const MOST: usize = 40;
        let above = self.walk(who, path)?;
        if self.is_planted_link(who, path, above) {
            return Err(Refusal::Denied);
        }
        // 도는 링크는 여는 쪽이 알린다.
        let target = links::followed(path).unwrap_or(path.into());
        if *target == *path {
            return Ok(target);
        }
        // 링크면 가리키는 곳까지도 갈 수 있어야 한다. 사이에 거치는 링크들도 본다.
        let mut at = Cow::Borrowed(path);
        for _ in 0..MOST {
            let Some(next) = links::leads_to(&at) else {
                break;
            };
            at = next.into();
            let above = self.walk(who, &at)?;
            if self.is_planted_link(who, &at, above) {
                return Err(Refusal::Denied);
            }
        }
        if *at != *target {
            self.walk(who, &target)?;
        }
        Ok(target)
    }

    /// 여럿이 쓰는 폴더 `above`에 남이 놓은 링크인가. 거의 모든 폴더는 그런 곳이 아니라 바로 답한다.
    fn is_planted_link(&self, who: &Identity, path: &str, above: Option<Facts>) -> bool {
        above.is_some_and(|above| {
            is_shared(&above)
                && self
                    .link_facts(path)
                    .is_some_and(|own| is_planted(&above, own.user, who.user))
                && links::is_link(path)
        })
    }

    /// `path`를 따라가서 보아도 되는가 (`stat`): 거기까지 갈 수 있고, 남이 놓은 링크가 아니다.
    ///
    /// `there`는 따라가서 닿는 것이 있는가이다. 없으면 여럿이 쓰는 폴더의 끊어진 링크만 가린다: 새로 만들 이름을 물을 때마다
    /// 장부에서 찾는 것은 비싸다.
    pub fn visit(&self, who: &Identity, path: &str, there: bool) -> Result<(), Refusal> {
        let path = self.plain(path);
        if !there && !self.walk(who, &path)?.as_ref().is_some_and(is_shared) {
            return Ok(());
        }
        self.visited(who, &path).map(|_| ())
    }

    /// 이미 있는 `path`를 `O_CREAT`로 열어도 되는가 ([`is_planted`]). 없는 것이나 보통 파일과 파이프가 아닌 것이면 된다.
    pub fn reuse(&self, who: &Identity, path: &str) -> Result<(), Refusal> {
        let path = self.plain(path);
        let target = links::followed(&path).unwrap_or(Cow::Borrowed(&path));
        let Some(above) = self.walk(who, &target)?.filter(is_shared) else {
            return Ok(());
        };
        match self.link_facts(&target) {
            Some(own)
                if !own.directory
                    && !target.starts_with("/dev/")
                    && is_planted(&above, own.user, who.user) =>
            {
                Err(Refusal::Denied)
            }
            _ => Ok(()),
        }
    }

    /// 읽으려고 여는 `path`가 정말 닿는 곳. 읽을 수 없으면 거절한다. 부르는 쪽은 여기서 받은 경로를 연다.
    pub fn readable(&self, who: &Identity, path: &str) -> Result<String, Refusal> {
        self.access(who, path, Wish::Read)?;
        Ok(self.landing(path))
    }

    /// 이름으로 쓰려고 여는(`O_CREAT`) `path`가 정말 닿는 곳과, 거기에 이미 있는가. 허락되지 않으면 거절한다.
    ///
    /// 링크는 끝까지 따라간다: 가리키는 것이 아직 없으면 새 파일은 링크가 든 폴더가 아니라 그곳에 생긴다. 부르는 쪽은
    /// 여기서 받은 경로를 열고, 새로 만들었으면 [`World::created`]에도 그것을 준다.
    pub fn writable(&self, who: &Identity, path: &str) -> Result<(String, bool), Refusal> {
        self.access(who, path, Wish::Write)?;
        self.reuse(who, path)?;
        let target = self.landing(path);
        let exists = self.facts(&target).is_some();
        if !exists {
            self.entry(who, &target)?;
        }
        Ok((target, exists))
    }

    /// [`World::writable`]과 같되, 거기에 아무것도 없는 것을 부르는 쪽이 이미 안다.
    pub fn creatable(&self, who: &Identity, path: &str) -> Result<String, Refusal> {
        self.visit(who, path, true)?;
        let target = self.landing(path);
        self.entry(who, &target)?;
        Ok(target)
    }

    /// `path`가 닿는 파일에 주인도 권한도 적혀 있지 않은가 (이 쉘이 적어 두기 전의 판이나 Windows 프로그램이 만든 것).
    pub fn is_unrecorded(&self, path: &str) -> bool {
        matches!(
            self.store.read(&self.windows(&self.landing(path)), true),
            Lookup::Found { directory: false, stored, .. } if stored == Stored::default()
        )
    }

    /// 링크를 끝까지 따라간 경로. 도는 링크는 여는 쪽이 알리므로 준 그대로다.
    fn landing(&self, path: &str) -> String {
        let path = self.plain(path);
        links::followed(&path).map_or_else(|_| path.to_string(), Cow::into_owned)
    }

    /// `path`를 열어 보니 적혀 있던 것으로 본 소유자와 권한. 이름으로 다시 찾지 않는다.
    pub fn recorded(&self, path: &str, stored: Stored) -> Option<Facts> {
        self.found(
            path,
            Lookup::Found {
                directory: false,
                readonly: false,
                stored,
                link: false,
            },
        )
    }

    /// 이미 연 파일을 `who`가 그렇게 써도 되는가. 이름으로 검사한 뒤에 그 이름이 다른 파일의 것이 되었을 수 있으므로, 연
    /// 것에 적힌 `stored`를 한 번 더 본다. `file`을 주면 그것이 정말 있는 곳까지 갈 수 있는지도 본다 ([`World::stands`]).
    pub fn judge(
        &self,
        who: &Identity,
        path: &str,
        stored: Stored,
        file: Option<&File>,
        intent: Intent,
    ) -> Result<(), Refusal> {
        if who.user == ROOT && !intent.create && !intent.execute {
            return Ok(());
        }
        let path = self.landing(path);
        if let Some(file) = file {
            self.stands(who, "", &path, stored, file)?;
        }
        let Some(facts) = self.recorded(&path, stored) else {
            return Ok(());
        };
        let refused = |wish| !permits(who, &facts, wish);
        // 실행 권한은 적혀 있을 때만 따진다. 적히지 않은 것은 Windows처럼 실행할 수 있다고 본다.
        if intent.read && refused(Wish::Read)
            || intent.write && refused(Wish::Write)
            || intent.execute && facts.exact && refused(Wish::Execute)
        {
            return Err(Refusal::Denied);
        }
        if intent.create
            && facts.user != who.user
            && self
                .walk(who, &path)?
                .filter(is_shared)
                .is_some_and(|above| is_planted(&above, facts.user, who.user))
        {
            return Err(Refusal::Denied);
        }
        Ok(())
    }

    /// 이름으로 연 `file`이 정말 있는 곳까지 `who`가 지나갈 수 있는가. 이름을 푼 뒤에 지나온 디렉터리가 다른 것으로
    /// 바뀌었으면 지나갈 수 없는 곳의 파일이 열렸을 수 있다.
    ///
    /// 제 파일이면 어디에 있든 된다. `start`는 `asked`를 풀기 시작한 디렉터리다 (맨 위에서부터면 빈 글).
    pub fn stands(
        &self,
        who: &Identity,
        start: &str,
        asked: &str,
        stored: Stored,
        file: &File,
    ) -> Result<(), Refusal> {
        if who.user == ROOT || stored.user == Some(who.user) {
            return Ok(());
        }
        if self.is_settled(asked) {
            return Ok(());
        }
        // 지워진 파일이 아니라 경로로 적을 수 없는 볼륨의 것이면 이름으로 검사한 것이 전부다.
        let Some(real) = self.store.real(file, asked) else {
            return self.still(file, asked);
        };
        if stored.user.is_none() && account::owner(self.mounts, &real) == who.user {
            return Ok(());
        }
        self.clear(who, start, asked, &real)?;
        self.still(file, &real)
    }

    /// `real`이라는 이름으로 검사한 것이 연 `file`의 것이었는가. 열려 있는 것이 든 디렉터리는 이름을 바꿀 수 없지만, 열기
    /// 전에 시작된 일은 연 뒤에 끝난다. 그사이에 그 이름은 다른 디렉터리의 것일 수 있다.
    fn still(&self, file: &File, real: &str) -> Result<(), Refusal> {
        if normal(self.mounts, real).is_some() && !self.store.leads(file, real) {
            return Err(Refusal::Denied);
        }
        Ok(())
    }

    /// `path`가 `root`만 고칠 수 있는 디렉터리들만 지나는가. 그런 이름은 남이 다른 것으로 바꾸지 못한다 (`/usr` 아래 같은 곳).
    fn is_settled(&self, path: &str) -> bool {
        let Some(parts) = normal(self.mounts, path) else {
            return false;
        };
        let now = coarse_clock::now();
        (0..parts.len()).all(|depth| {
            let (facts, target) = self.passed(&joined(&parts[..depth]), now);
            target.is_none() && facts.is_some_and(|facts| !is_loose(&facts))
        })
    }

    /// 링크가 없는 경로 `real`의 디렉터리를 모두 지나갈 수 있는가.
    ///
    /// Linux는 상대 경로가 시작하는 디렉터리의 위를 보지 않는다. 그래서 `start`와 `asked`가 모두 그 안에 있는 디렉터리는
    /// 닫혀 있어도 된다.
    fn clear(&self, who: &Identity, start: &str, asked: &str, real: &str) -> Result<(), Refusal> {
        let Some(parts) = normal(self.mounts, real) else {
            return self.reach_outside(who, real);
        };
        // 대소문자만 다른 이름은 다른 디렉터리일 수 있다.
        let whole = |path: &str| normal(self.mounts, path).map(|parts| joined(&parts));
        let (start, asked) = (whole(start), whole(asked));
        let holds = |above: &str, below: &Option<String>| {
            below.as_ref().is_some_and(|below| {
                below.len() > above.len()
                    && below.starts_with(above)
                    && (above == "/" || below.as_bytes()[above.len()] == b'/')
            })
        };
        let now = coarse_clock::now();
        // `root`만 고칠 수 있는 디렉터리에 든 이름은 남이 바꾸지 못하므로 기억해 둔 것을 믿는다. 그 밖의 것은 다시 본다.
        let mut loose = false;
        for depth in 0..parts.len() {
            let folder = joined(&parts[..depth]);
            let facts = if loose && folder.starts_with("/dev") {
                self.look(&folder, true)
            } else if loose {
                let native = self.mounts.to_windows(&folder);
                self.found(&folder, self.store.read_now(&native))
            } else {
                self.directory(&folder, now)
            };
            let facts = match facts {
                Some(facts) => facts,
                // 방금 그 안에 있던 것을 보았는데 없다: 이름이 바뀌는 중이다.
                None if loose => return Err(Refusal::Denied),
                None => continue,
            };
            if !permits(who, &facts, Wish::Execute)
                && (!holds(&folder, &start) || !holds(&folder, &asked))
            {
                return Err(Refusal::Denied);
            }
            loose |= is_loose(&facts);
        }
        Ok(())
    }

    /// `path`라는 이름으로 일하는 동안 그것이 든 디렉터리를 붙들어 둔다. 그 디렉터리까지 지나갈 수 있는지, `change`면 그
    /// 안의 이름을 바꿀 수 있는지를 붙든 것으로 다시 본다: 이름으로 검사한 뒤에 지나온 디렉터리가 다른 것으로 바뀌었을 수
    /// 있다. 부르는 쪽은 돌려받은 경로로 일하고, 일이 끝날 때까지 이것을 놓지 않는다.
    ///
    /// `start`는 [`World::stands`]의 것과 같다.
    pub fn hold(
        &self,
        who: &Identity,
        start: &str,
        path: &str,
        change: bool,
    ) -> Result<Held, Refusal> {
        self.hold_on(who, start, path, change, None)
    }

    /// [`World::hold`]와 같되, 붙든 디렉터리를 `kept`에도 두어 다음에 다시 열지 않는다. `kept`에 있으면 그것이 그 이름의
    /// 디렉터리인지는 다시 확인하지 않고, 권한은 똑같이 다시 본다.
    pub fn hold_on(
        &self,
        who: &Identity,
        start: &str,
        path: &str,
        change: bool,
        kept: Option<&mut Kept>,
    ) -> Result<Held, Refusal> {
        let free = |path: &str| Held {
            _folder: None,
            real: None,
            path: path.to_string(),
        };
        let asked = &*self.plain(path);
        let Some(parts) = normal(self.mounts, asked).filter(|parts| !parts.is_empty()) else {
            return Ok(free(path));
        };
        if who.user == ROOT || matches!(parts[0].as_str(), "proc" | "sys") {
            return Ok(free(path));
        }
        if !change && self.is_settled(asked) {
            return Ok(free(path));
        }
        let above = joined(&parts[..parts.len() - 1]);
        let name = &parts[parts.len() - 1];
        let reuse = |fits: &dyn Fn(&Keep) -> bool| {
            let keep = kept.as_ref()?.0.iter().find(|keep| fits(keep))?;
            let stored = self.store.held_now(&keep.folder)?;
            Some((keep.folder.clone(), stored, keep.real.clone()))
        };
        // 진짜 이름으로 붙들려 있는 것까지 가는 길에는 링크가 없고, 그동안 생길 수도 없다.
        let mut known = reuse(&|keep| keep.whole && keep.real == above);
        let mut native = String::new();
        if known.is_none() {
            // 지나가는 디렉터리가 장부에만 있는 링크일 수도 있다.
            let there = links::beyond(&above, true);
            let folder = links::followed(there.as_deref().unwrap_or(&above))
                .map_or_else(|_| above.clone(), Cow::into_owned);
            native = self
                .mounts
                .to_windows(&format!("{}/{name}", folder.trim_end_matches('/')));
            native = match native.rsplit_once('/') {
                Some((drive, _)) if drive.ends_with(':') => format!("{drive}/"),
                Some((folder, _)) => folder.to_string(),
                None => return Ok(free(path)),
            };
            known = reuse(&|keep| keep.native == native);
        }
        let fresh = known.is_none();
        let (file, stored, real) = if let Some(known) = known {
            known
        } else {
            let (file, stored) = match self.store.hold(&native) {
                Ok(Some(held)) => held,
                Ok(None) => return Ok(free(path)),
                Err(error) => {
                    return Err(match error.kind() {
                        io::ErrorKind::PermissionDenied => Refusal::Denied,
                        io::ErrorKind::ResourceBusy => Refusal::Busy,
                        _ => Refusal::Missing,
                    });
                }
            };
            // 경로로 적을 수 없는 볼륨이면 이름으로 검사한 것이 전부다.
            let Some(real) = self.store.real(&file, &above) else {
                self.still(&file, &above)?;
                return Ok(Held {
                    _folder: Some(Arc::new(file)),
                    real: None,
                    path: path.to_string(),
                });
            };
            (Arc::new(file), stored, real)
        };
        let facts = if real.starts_with("/dev/") {
            self.look(&real, true)
        } else {
            self.found(
                &real,
                Lookup::Found {
                    directory: true,
                    readonly: false,
                    stored,
                    link: false,
                },
            )
        };
        // 대소문자만 다른 이름은 다른 디렉터리일 수 있다.
        let same = real == above;
        let path = if same {
            path.to_string()
        } else {
            format!("{}/{name}", real.trim_end_matches('/'))
        };
        if let Some(facts) = facts {
            if !permits(who, &facts, Wish::Execute) || change && !permits(who, &facts, Wish::Write)
            {
                return Err(Refusal::Denied);
            }
            if change
                && facts.mode & STICKY != 0
                && facts.user != who.user
                && self
                    .link_facts(&path)
                    .is_some_and(|target| target.user != who.user)
            {
                return Err(Refusal::NotPermitted);
            }
            if facts.user != who.user {
                self.clear(who, start, &above, &real)?;
            }
        }
        if fresh {
            self.still(&file, &real)?;
            if let Some(Kept(kept)) = kept
                && self.store.is_firm(&file)
            {
                kept.retain(|keep| keep.native != native);
                kept.truncate(Kept::MOST - 1);
                let (folder, real) = (file.clone(), real.clone());
                let whole = self.mounts.overlay(&real).is_none();
                kept.insert(
                    0,
                    Keep {
                        folder,
                        native,
                        real,
                        whole,
                    },
                );
            }
        }
        Ok(Held {
            _folder: Some(file),
            real: Some(real),
            path,
        })
    }

    fn found(&self, path: &str, lookup: Lookup) -> Option<Facts> {
        let (directory, readonly, stored) = match lookup {
            Lookup::Missing => return None,
            Lookup::Unknown => (false, false, Stored::default()),
            Lookup::Found {
                directory,
                readonly,
                stored,
                ..
            } => (directory, readonly, stored),
        };
        let user = stored
            .user
            .unwrap_or_else(|| account::owner(self.mounts, path));
        let group = stored
            .group
            .unwrap_or(if user == ROOT { ROOT } else { USER });
        let mut mode = match stored.mode {
            Some(mode) => mode & 0o7777,
            None => account::fixed_mode(self.mounts, path).unwrap_or(0o755),
        };
        if readonly && !directory {
            mode &= !0o222;
        }
        Some(Facts {
            user,
            group,
            mode,
            directory,
            exact: stored.mode.is_some(),
        })
    }

    fn look(&self, path: &str, follow: bool) -> Option<Facts> {
        let Some(parts) = normal(self.mounts, path) else {
            // 네트워크 경로: 파일에 적힌 것만 본다.
            return self.found(path, self.store.read(path, follow));
        };
        let path = joined(&parts);
        // 장치 파일은 쉘이 흉내 내는 것이라 파일 시스템에 없다.
        if parts.first().is_some_and(|first| first == "dev") && parts.len() > 1 {
            let directory = matches!(parts[1].as_str(), "shm" | "pts" | "fd") && parts.len() == 2;
            let open = account::may_write_by_place(self.mounts, &path);
            let on_disk = parts[1] == "shm" && parts.len() > 2;
            if !on_disk {
                return Some(Facts {
                    user: ROOT,
                    group: ROOT,
                    mode: match (directory, open) {
                        (true, true) => 0o1777,
                        (true, false) => 0o755,
                        (false, true) => 0o666,
                        (false, false) => 0o600,
                    },
                    directory,
                    exact: false,
                });
            }
        }
        let windows = self.mounts.to_windows(&path);
        let found = self.store.read(&windows, follow);
        // 장부에 없는 진짜 링크는 우리 규칙으로 따라간다. Windows는 다른 곳에 닿을 수 있다.
        if matches!(found, Lookup::Found { link: true, .. }) && links::adopt(&path) {
            return self.look(&links::followed(&path).ok()?, follow);
        }
        let mut facts = self.found(&path, found)?;
        if parts.is_empty() {
            facts.directory = true;
        }
        Some(facts)
    }

    /// 파일의 소유자와 권한. 링크면 가리키는 것을 본다. 없으면 `None`이다.
    pub fn facts(&self, path: &str) -> Option<Facts> {
        self.seen(path).0
    }

    /// [`World::facts`]와, `path`가 링크를 거치지 않는 이름인가.
    fn seen(&self, path: &str) -> (Option<Facts>, bool) {
        let path = &*self.plain(path);
        let there = links::beyond(path, true);
        let path = there.as_deref().unwrap_or(path);
        let Ok(reached) = links::followed(path) else {
            return (None, false);
        };
        let straight = there.is_none() && *reached == *path;
        (self.look(&reached, true), straight)
    }

    /// 링크 자신의 소유자와 권한.
    pub fn link_facts(&self, path: &str) -> Option<Facts> {
        let path = &*self.plain(path);
        let there = links::beyond(path, false);
        let path = there.as_deref().unwrap_or(path);
        if let Some(link) = links::entry(path) {
            // 예전에 적은 링크에는 주인이 없다. `root`의 것으로 본다.
            let (user, group) = links::owner_of(&link.path)
                .flatten()
                .unwrap_or((ROOT, ROOT));
            return Some(Facts {
                user,
                group,
                mode: 0o777,
                directory: false,
                exact: true,
            });
        }
        self.look(path, false)
    }

    /// `now`는 이 검사를 시작한 때다.
    fn directory(&self, path: &str, now: Duration) -> Option<Facts> {
        self.passed(path, now).0
    }

    fn passed(&self, path: &str, now: Duration) -> Passed {
        let look = || {
            let met = links::meetings();
            let (facts, straight) = self.seen(path);
            // 거의 모든 폴더는 링크가 아니다. 아무것도 없는 곳으로 가는 링크는 여는 쪽이 알린다.
            let target = facts
                .filter(|_| !straight || links::meetings() != met)
                .and_then(|_| links::leads_to(path));
            (facts, target.map(Arc::from))
        };
        if !self.cached {
            return look();
        }
        if let Ok(cache) = cache().lock()
            && let Some((at, passed)) = cache.get(path)
            && now.saturating_sub(*at) < REMEMBER
        {
            return passed.clone();
        }
        let passed = look();
        if let Ok(mut cache) = cache().lock() {
            if cache.len() > 4096 {
                cache.clear();
            }
            cache.insert(path.to_string(), (now, passed.clone()));
        }
        passed
    }

    /// 디렉터리가 아닌 것이 틀림없는가. 기억해 둔 것은 그 사이에 바뀌었을 수 있어 다시 읽는다.
    fn is_file(&self, path: &str) -> bool {
        let windows = self.mounts.to_windows(path);
        let found = self.store.read(&windows, true);
        matches!(
            found,
            Lookup::Found {
                directory: false,
                ..
            }
        )
    }

    /// 그 경로까지 갈 수 있는가: 위의 디렉터리마다 지나갈 권한이 있어야 한다.
    /// 파일을 지나가는 경로는 `root`에게도 없는 길이다.
    pub fn reach(&self, who: &Identity, path: &str) -> Result<(), Refusal> {
        self.walk(who, &self.plain(path)).map(|_| ())
    }

    /// [`World::reach`]와 같고, 그것이 든 디렉터리의 주인과 권한을 준다.
    fn walk(&self, who: &Identity, path: &str) -> Result<Option<Facts>, Refusal> {
        self.walk_through(who, path, false, &mut 0)
    }

    /// `whole`이면 `path` 자신도 지나가는 디렉터리다. `links`는 지금까지 따라간 링크의 수다.
    fn walk_through(
        &self,
        who: &Identity,
        path: &str,
        whole: bool,
        links: &mut usize,
    ) -> Result<Option<Facts>, Refusal> {
        /// Linux의 `MAXSYMLINKS`.
        const MOST: usize = 40;
        let Some(parts) = normal(self.mounts, path) else {
            return self.reach_outside(who, path).map(|()| None);
        };
        let mut last = None;
        let now = coarse_clock::now();
        let path = joined(&parts);
        let mut end = 0;
        for depth in 0..parts.len() + usize::from(whole) {
            if depth > 0 {
                end += 1 + parts[depth - 1].len();
            }
            // 없는 디렉터리는 그냥 지난다. 하려던 일이 "그런 파일이 없다"로 실패할 것이다.
            let above = &path[..end.max(1)];
            let (facts, target) = self.passed(above, now);
            last = facts;
            // 지나가는 링크가 가리키는 곳까지도 갈 수 있어야 한다.
            if let Some(target) = target {
                *links += 1;
                if *links > MOST {
                    return Err(Refusal::Denied);
                }
                self.walk_through(who, &target, true, links)?;
            }
            if let Some(facts) = last {
                // 커널은 실행 권한보다 이것을 먼저 본다.
                if !facts.directory && self.is_file(above) {
                    return Err(Refusal::NotDirectory);
                }
                if !permits(who, &facts, Wish::Execute) {
                    return Err(Refusal::Denied);
                }
            }
        }
        Ok(last)
    }

    /// 그 파일을 읽거나, 고치거나, 실행(디렉터리면 지나가기)할 수 있는가. 없는 파일이면 된다고 답한다.
    pub fn access(&self, who: &Identity, path: &str, wish: Wish) -> Result<(), Refusal> {
        let path = self.plain(path);
        let path = &*self.visited(who, &path)?;
        if who.user == ROOT && wish != Wish::Execute {
            return Ok(());
        }
        let met = links::meetings();
        let facts = self.look(path, true);
        if links::meetings() != met {
            // 보고 나서야 장부에 없는 진짜 링크인 줄 알았다. 가리키는 곳까지 갈 수 있는지 본다.
            return self.access(who, path, wish);
        }
        match facts {
            Some(facts) if !permits(who, &facts, wish) => Err(Refusal::Denied),
            _ => Ok(()),
        }
    }

    /// 그 이름을 만들거나 지우거나 바꿀 수 있는가: 그것이 든 디렉터리에 쓰고 지나갈 수 있어야 한다.
    /// 끈적이 비트(`/tmp`)가 있는 디렉터리에서는 남의 것을 지우지 못한다.
    pub fn entry(&self, who: &Identity, path: &str) -> Result<(), Refusal> {
        if who.user == ROOT {
            return self.reach(who, path);
        }
        let path = &*self.plain(path);
        let parent = match normal(self.mounts, path) {
            Some(mut parts) => {
                if parts.pop().is_none() {
                    return Err(Refusal::Denied);
                }
                joined(&parts)
            }
            None => {
                self.reach_outside(who, path)?;
                let trimmed = path.trim_end_matches('/');
                match (vpath::spelling(path), trimmed.rfind('/')) {
                    (Spelling::Share(_), Some(at)) if at >= share_root(trimmed) => {
                        trimmed[..at].to_string()
                    }
                    _ => return Ok(()),
                }
            }
        };
        self.reach(who, &parent)?;
        // 그 디렉터리는 방금 지나온 것들처럼 잠깐 기억해 둔 것을 쓴다: 한 디렉터리에 파일을 여럿 만들거나
        // 지울 때 디렉터리를 번번이 다시 열지 않는다.
        let Some(above) = self.directory(&parent, coarse_clock::now()) else {
            return Ok(());
        };
        if !permits(who, &above, Wish::Write) || !permits(who, &above, Wish::Execute) {
            return Err(Refusal::Denied);
        }
        if above.mode & STICKY != 0
            && who.user != above.user
            && let Some(target) = self.link_facts(path)
            && target.user != who.user
        {
            return Err(Refusal::NotPermitted);
        }
        Ok(())
    }

    /// 주인이나 `root`만 하는 일(권한 바꾸기)을 할 수 있는가.
    pub fn owned(&self, who: &Identity, path: &str) -> Result<(), Refusal> {
        let path = &*self.plain(path);
        if who.user == ROOT {
            return Ok(());
        }
        self.reach(who, path)?;
        match self.facts(path) {
            Some(facts) if facts.user != who.user => Err(Refusal::NotPermitted),
            _ => Ok(()),
        }
    }

    fn windows(&self, path: &str) -> String {
        let path = &*self.plain(path);
        match normal(self.mounts, path) {
            Some(parts) => self.mounts.to_windows(&joined(&parts)),
            None => path.to_string(),
        }
    }

    /// 방금 만든 파일에 주인과 권한을 적는다. `mode`는 umask를 이미 뺀 값이다.
    ///
    /// 그룹은 만든 사람의 그룹이다. 디렉터리에 setgid가 있으면 그 디렉터리의 그룹을 물려받는다.
    pub fn created(&self, who: &Identity, path: &str, mode: u32, directory: bool) {
        let path = &*self.plain(path);
        let (group, mode) = self.inherited(who, path, mode, directory);
        // 적을 수 없는 파일 시스템(FAT 등)이면 기본값으로 보일 뿐이다.
        let _ = self
            .store
            .write(&self.windows(path), true, who.user, group, mode);
        if directory {
            forget();
        }
    }

    /// 빈 파일을 새로 만든다. 주인과 권한 없이 있는 때가 없어서, 만드는 사이에 남이 열 수 없다.
    ///
    /// `path`는 [`World::creatable`]이 준 것이다. 그럴 수 없는 파일 시스템이면 [`io::ErrorKind::Unsupported`]이고, 그때는
    /// 만든 다음에 [`World::created`]로 적는다.
    pub fn create(&self, who: &Identity, path: &str, mode: u32) -> io::Result<()> {
        let path = &*self.plain(path);
        // 도는 링크는 장부에만 있어서, 그 자리에 파일이 만들어질 수 있다.
        links::followed(path)?;
        let (group, mode) = self.inherited(who, path, mode, false);
        let new = New::File {
            read: false,
            write: true,
        };
        let held = self.hold(who, "", path, true)?;
        self.place(&held.path, new, (who.user, group), mode)
            .map(drop)
    }

    /// 빈 파일이나 디렉터리를 주인과 `st_mode`가 적힌 채로 `path`에 새로 만든다. [`World::create`]와 달리 둘을 그대로 받는다.
    pub fn place(
        &self,
        path: &str,
        new: New,
        (user, group): (u32, u32),
        mode: u32,
    ) -> io::Result<File> {
        let made = self
            .store
            .create(&self.windows(path), new, user, group, mode);
        if new == New::Directory {
            forget();
        }
        made
    }

    /// `who`가 `path`에 새로 만드는 것의 그룹과 `st_mode`(종류 비트 포함). `mode`는 umask를 이미 뺀 값이다.
    pub fn inherited(&self, who: &Identity, path: &str, mode: u32, directory: bool) -> (u32, u32) {
        let mut mode = mode & 0o7777;
        let mut group = who.group;
        if let Some(mut parts) = normal(self.mounts, path)
            && parts.pop().is_some()
            && let Some(above) = self.directory(&joined(&parts), coarse_clock::now())
            && above.mode & SET_GROUP != 0
        {
            group = above.group;
            if directory {
                mode |= SET_GROUP;
            }
        }
        (group, mode | if directory { DIRECTORY } else { REGULAR })
    }

    /// 주인, 그룹, `st_mode`를 한 번에 적는다 (패키지를 풀 때).
    pub fn assign(&self, path: &str, user: u32, group: u32, mode: u32) -> io::Result<()> {
        let result = self
            .store
            .write(&self.windows(path), true, user, group, mode);
        if mode & TYPE == DIRECTORY {
            forget();
        }
        result
    }

    /// `who`가 `path`에 적힌 것을 바꾼다. 제 것이 아니면 거절한다: 이름으로 검사한 뒤에 그 이름이 다른 파일의 것이 되었을 수
    /// 있으므로 적을 바로 그 파일을 열어 본다.
    fn amend(
        &self,
        who: &Identity,
        path: &str,
        follow: bool,
        change: &dyn Fn(&Facts) -> (u32, u32, u32),
    ) -> io::Result<()> {
        let result = self
            .store
            .amend(&self.windows(path), follow, &|found, real| {
                let facts = self
                    .found(real.as_deref().unwrap_or(path), found)
                    .ok_or(io::ErrorKind::NotFound)?;
                if who.user != ROOT && facts.user != who.user {
                    return Err(Refusal::NotPermitted.into());
                }
                Ok(change(&facts))
            });
        forget();
        result
    }

    /// 권한 비트를 바꾼다 (`chmod`). 주인은 그대로다. `root`가 아니면 제 파일만 바꾼다.
    pub fn set_mode(&self, who: &Identity, path: &str, mode: u32) -> io::Result<()> {
        // 먼저 본다: 진짜 링크인 것은 보면서 안다.
        let facts = self
            .facts(path)
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let path = &*links::followed(path)?;
        if who.user != ROOT {
            return self.amend(who, path, true, &|facts| {
                let kind = facts.full_mode() & TYPE;
                (facts.user, facts.group, (mode & 0o7777) | kind)
            });
        }
        let kind = if facts.directory { DIRECTORY } else { REGULAR };
        let result = self.store.write(
            &self.windows(path),
            true,
            facts.user,
            facts.group,
            (mode & 0o7777) | kind,
        );
        forget();
        result
    }

    /// 주인이나 그룹을 바꾼다 (`chown`). `None`은 그대로 둔다는 뜻이다. Linux처럼 setuid와 setgid 비트는 지운다.
    /// `root`가 아니면 제 파일만 바꾼다.
    pub fn set_owner(
        &self,
        who: &Identity,
        path: &str,
        user: Option<u32>,
        group: Option<u32>,
        follow: bool,
    ) -> io::Result<()> {
        if !follow && let Some(link) = links::entry(path) {
            let (old_user, old_group) = links::owner_of(&link.path)
                .flatten()
                .unwrap_or((ROOT, ROOT));
            let owner = (user.unwrap_or(old_user), group.unwrap_or(old_group));
            links::amend(&link.path, Some(owner), None, None);
            return Ok(());
        }
        let facts = if follow {
            self.facts(path)
        } else {
            self.look(path, false)
        };
        let facts = facts.ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let path = &*if follow {
            links::followed(path)?
        } else {
            path.into()
        };
        if who.user != ROOT {
            return self.amend(who, path, follow, &|facts| {
                let mut mode = facts.full_mode();
                if !facts.directory {
                    mode &= !(SET_USER | SET_GROUP);
                }
                (
                    user.unwrap_or(facts.user),
                    group.unwrap_or(facts.group),
                    mode,
                )
            });
        }
        let mut mode = facts.mode;
        if !facts.directory {
            mode &= !(SET_USER | SET_GROUP);
        }
        let kind = if facts.directory { DIRECTORY } else { REGULAR };
        let result = self.store.write(
            &self.windows(path),
            follow,
            user.unwrap_or(facts.user),
            group.unwrap_or(facts.group),
            mode | kind,
        );
        forget();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 메모리에 든 파일 시스템: Windows 경로 → (디렉터리인가, 적힌 것).
    #[derive(Default)]
    struct Memory(Mutex<HashMap<String, (bool, Stored)>>);

    impl Memory {
        fn add(&self, path: &str, directory: bool) {
            self.0
                .lock()
                .unwrap()
                .insert(path.to_string(), (directory, Stored::default()));
        }
    }

    impl Attributes for Memory {
        fn read(&self, path: &str, _follow: bool) -> Lookup {
            match self.0.lock().unwrap().get(path) {
                Some((directory, stored)) => Lookup::Found {
                    directory: *directory,
                    readonly: false,
                    stored: *stored,
                    link: false,
                },
                None => Lookup::Missing,
            }
        }

        fn write(&self, path: &str, _: bool, user: u32, group: u32, mode: u32) -> io::Result<()> {
            let mut files = self.0.lock().unwrap();
            let entry = files
                .get_mut(path)
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
            entry.1 = Stored {
                user: Some(user),
                group: Some(group),
                mode: Some(mode),
            };
            Ok(())
        }
    }

    fn mounts() -> Mounts {
        Mounts {
            home: "C:/Users".to_string(),
            temp: "C:/Temp".to_string(),
            tools: "D:/zacosh/bin".to_string(),
            root: "C:/root".to_string(),
            tool_names: Vec::new(),
            user: "kim".to_string(),
            own_home: "me".to_string(),
        }
    }

    fn files() -> Memory {
        let memory = Memory::default();
        for directory in [
            "C:/root",
            "C:/root/etc",
            "C:/root/root",
            "C:/root/srv",
            "C:/Users",
            "C:/Users/me",
            "C:/Temp",
        ] {
            memory.add(directory, true);
        }
        for file in [
            "C:/root/etc/hosts",
            "C:/root/etc/shadow",
            "C:/Users/me/a",
            "C:/Temp/t",
        ] {
            memory.add(file, false);
        }
        memory
    }

    const ME: u32 = 1000;

    fn identity(user: u32, groups: &[u32]) -> Identity {
        Identity {
            user,
            group: user,
            groups: groups.to_vec(),
        }
    }

    #[test]
    fn a_path_through_a_file_is_not_a_directory() {
        let (store, mounts) = (files(), mounts());
        let world = World {
            store: &store,
            mounts: &mounts,
            cached: false,
        };
        for who in [identity(ME, &[]), identity(ROOT, &[])] {
            let refused = Err(Refusal::NotDirectory);
            assert_eq!(world.reach(&who, "/etc/hosts/x"), refused);
            assert_eq!(world.access(&who, "/etc/hosts/x", Wish::Read), refused);
            assert_eq!(world.entry(&who, "/etc/hosts/x/y"), refused);
            assert_eq!(world.reach(&who, "/etc/hosts"), Ok(()));
            assert_eq!(world.reach(&who, "/etc/none/x"), Ok(()));
        }
    }

    #[test]
    fn unmarked_files_follow_the_place() {
        let (memory, mounts) = (files(), mounts());
        let world = World {
            store: &memory,
            mounts: &mounts,
            cached: false,
        };
        let me = identity(ME, &[ME, 10]);
        assert_eq!(world.facts("/etc/hosts").unwrap().user, ROOT);
        assert_eq!(world.facts("/home/me/a").unwrap().user, ME);
        assert_eq!(world.facts("/tmp").unwrap().mode, 0o1777);
        assert_eq!(world.facts("/etc/none"), None);
        assert_eq!(world.access(&me, "/etc/hosts", Wish::Read), Ok(()));
        assert_eq!(
            world.access(&me, "/etc/hosts", Wish::Write),
            Err(Refusal::Denied)
        );
        assert_eq!(
            world.access(&me, "/etc/shadow", Wish::Read),
            Err(Refusal::Denied)
        );
        assert_eq!(
            world.access(&me, "/root/x", Wish::Read),
            Err(Refusal::Denied)
        );
        assert_eq!(world.access(&me, "/home/me/a", Wish::Write), Ok(()));
        assert_eq!(world.entry(&me, "/etc/new"), Err(Refusal::Denied));
        assert_eq!(world.entry(&me, "/tmp/new"), Ok(()));
        assert_eq!(world.entry(&me, "/home/me/new"), Ok(()));
        assert_eq!(world.entry(&me, "/"), Err(Refusal::Denied));
        assert_eq!(world.access(&me, "/dev/null", Wish::Write), Ok(()));
        assert_eq!(
            world.access(&me, "/dev/sda", Wish::Write),
            Err(Refusal::Denied)
        );
        let root = Identity::root();
        assert_eq!(world.access(&root, "/etc/shadow", Wish::Write), Ok(()));
        assert_eq!(world.entry(&root, "/etc/new"), Ok(()));
    }

    #[test]
    fn every_spelling_of_a_path_meets_the_same_folders() {
        let (memory, mounts) = (files(), mounts());
        memory.add("C:/root/priv", true);
        memory.add("C:/root/priv/s", false);
        memory.add("C:/root/open", true);
        memory.add("C:/root/open/s", false);
        memory.add("C:/root/open/own", false);
        for folder in ["//nas/c$/p", "//localhost/share/p"] {
            memory.add(folder, true);
            memory.add(&format!("{folder}/s"), false);
        }
        let world = World {
            store: &memory,
            mounts: &mounts,
            cached: false,
        };
        world.assign("/priv", 0, 0, DIRECTORY | 0o700).unwrap();
        world.assign("/priv/s", 0, 0, REGULAR | 0o666).unwrap();
        world.assign("/open", 0, 0, DIRECTORY | 0o777).unwrap();
        world.assign("/open/s", 0, 0, REGULAR | 0o666).unwrap();
        world.assign("/open/own", 0, 0, REGULAR | 0o600).unwrap();
        for folder in ["//nas/c$/p", "//localhost/share/p"] {
            world.assign(folder, 0, 0, DIRECTORY | 0o700).unwrap();
        }
        let (me, root) = (identity(ME, &[]), Identity::root());
        let spellings = [
            "C:/root",
            "c:\\root",
            "//?/C:/root",
            r"\\?\C:\root",
            "//./C:/root",
            "//localhost/c$/root",
            r"\\127.0.0.1\C$\root",
            "//?/UNC/localhost/c$/root",
        ];
        for top in spellings {
            let private = format!("{top}/priv/s");
            for wish in [Wish::Read, Wish::Write] {
                let refused = Err(Refusal::Denied);
                assert_eq!(world.access(&me, &private, wish), refused, "{private}");
                let own = format!("{top}/open/own");
                assert_eq!(world.access(&me, &own, wish), refused, "{own}");
                let stream = format!("{top}/open/own::$DATA");
                assert_eq!(world.access(&me, &stream, wish), refused, "{stream}");
                let open = format!("{top}/open/s");
                assert_eq!(world.access(&me, &open, wish), Ok(()), "{open}");
                let stream = format!("{top}/open/s:x");
                assert_eq!(world.access(&me, &stream, wish), Ok(()), "{stream}");
            }
            assert_eq!(world.entry(&me, &private), Err(Refusal::Denied));
            assert_eq!(world.entry(&me, &format!("{top}/open/new")), Ok(()));
            assert_eq!(world.access(&root, &private, Wish::Read), Ok(()));
        }
        // Windows가 버리는 끝의 점과, 디렉터리의 스트림 이름.
        for path in [
            "C:/root/priv./s",
            "C:/root/priv /s",
            "C:/root/priv::$INDEX_ALLOCATION/s",
            "C:/root/open/own.",
            // 어느 폴더인지 알 수 없는 이 컴퓨터의 디스크.
            "//?/C:/root/priv./s",
            "//?/Volume{0a}/root/open/s",
            "//?/GLOBALROOT/Device/HarddiskVolume3/root/open/s",
            "//./PhysicalDrive0",
            // 공유 폴더는 폴더마다 적힌 것을 본다.
            "//nas/c$/p/s",
            "//localhost/share/p/s",
        ] {
            let refused = Err(Refusal::Denied);
            assert_eq!(world.access(&me, path, Wish::Read), refused, "{path}");
            // 누구나 쓰는 폴더에 든 것은 읽지 못해도 바꿔 놓을 수는 있다.
            if !path.contains("C:/root/open/own.") {
                assert_eq!(world.entry(&me, path), refused, "{path}");
            }
            assert_eq!(world.access(&root, path, Wish::Read), Ok(()), "{path}");
        }
        // 다른 컴퓨터의 공유와 장치는 전과 같다.
        for path in ["//nas/share/p/s", "//./pipe/x", "//./NUL", "//?/COM3"] {
            assert_eq!(world.access(&me, path, Wish::Write), Ok(()), "{path}");
        }
    }

    #[test]
    fn what_others_put_in_a_shared_folder_is_not_trusted() {
        let (memory, mounts) = (files(), mounts());
        memory.add("C:/root/shared", true);
        memory.add("C:/root/shared/f", false);
        memory.add("C:/root/shared/d", true);
        let world = World {
            store: &memory,
            mounts: &mounts,
            cached: false,
        };
        let (me, root) = (identity(ME, &[]), Identity::root());
        let (dir, file) = (DIRECTORY | 0o777, REGULAR | 0o666);
        for (folder, owner, mine, theirs) in [
            // (폴더의 권한, 파일의 주인, 내가 다시 써도 되는가, root가 다시 써도 되는가)
            (dir | STICKY, 1500, false, false),
            (dir | STICKY, ME, true, false),
            (dir | STICKY, 7, true, true),
            (dir, 1500, true, true),
            (DIRECTORY | 0o1775, 1500, true, true),
        ] {
            // 폴더의 주인은 7번이다.
            world.assign("/shared", 7, 7, folder).unwrap();
            world.assign("/shared/f", owner, owner, file).unwrap();
            let case = format!("{folder:o} {owner}");
            assert_eq!(world.reuse(&me, "/shared/f").is_ok(), mine, "{case}");
            assert_eq!(world.reuse(&root, "/shared/f").is_ok(), theirs, "{case}");
            // 읽고, 만들지 않고 쓰는 것은 막지 않는다.
            assert_eq!(world.access(&me, "/shared/f", Wish::Write), Ok(()));
        }
        world.assign("/shared", 7, 7, dir | STICKY).unwrap();
        world.assign("/shared/d", 1500, 1500, dir).unwrap();
        assert_eq!(world.reuse(&me, "/shared/d"), Ok(()));
        assert_eq!(world.reuse(&me, "/shared/none"), Ok(()));
    }

    #[test]
    fn what_is_written_on_the_file_decides() {
        let (memory, mounts) = (files(), mounts());
        let world = World {
            store: &memory,
            mounts: &mounts,
            cached: false,
        };
        let me = identity(ME, &[ME, 10]);
        let other = identity(1001, &[1001]);
        // root가 사용자의 홈에 만든 파일은 root의 것이다.
        memory.add("C:/Users/me/made", false);
        world.created(&Identity::root(), "/home/me/made", 0o644, false);
        let facts = world.facts("/home/me/made").unwrap();
        assert_eq!(
            (facts.user, facts.group, facts.mode, facts.exact),
            (0, 0, 0o644, true)
        );
        assert_eq!(
            world.access(&me, "/home/me/made", Wish::Write),
            Err(Refusal::Denied)
        );
        assert_eq!(
            world.owned(&me, "/home/me/made"),
            Err(Refusal::NotPermitted)
        );
        // 디렉터리가 자기 것이니 지울 수는 있다.
        assert_eq!(world.entry(&me, "/home/me/made"), Ok(()));
        // 주인을 바꾸면 그 사람 것이 된다. 그룹 비트도 본다.
        world
            .set_owner(&Identity::root(), "/etc/hosts", Some(ME), Some(10), true)
            .unwrap();
        world
            .set_mode(&Identity::root(), "/etc/hosts", 0o460)
            .unwrap();
        assert_eq!(
            world.access(&me, "/etc/hosts", Wish::Write),
            Err(Refusal::Denied)
        );
        assert_eq!(world.access(&me, "/etc/hosts", Wish::Read), Ok(()));
        let friend = identity(1002, &[1002, 10]);
        assert_eq!(world.access(&friend, "/etc/hosts", Wish::Write), Ok(()));
        assert_eq!(
            world.access(&other, "/etc/hosts", Wish::Read),
            Err(Refusal::Denied)
        );
        // 지나갈 권한이 없는 디렉터리 안은 닿지 못한다.
        world
            .set_mode(&Identity::root(), "/home/me", 0o700)
            .unwrap();
        assert_eq!(
            world.access(&other, "/home/me/a", Wish::Read),
            Err(Refusal::Denied)
        );
        assert_eq!(world.access(&me, "/home/me/a", Wish::Read), Ok(()));
        // 끈적이 비트: 남의 것은 지우지 못한다.
        world.created(&me, "/tmp/t", 0o666, false);
        assert_eq!(world.entry(&other, "/tmp/t"), Err(Refusal::NotPermitted));
        assert_eq!(world.entry(&me, "/tmp/t"), Ok(()));
        assert_eq!(world.access(&other, "/tmp/t", Wish::Write), Ok(()));
        // setgid 디렉터리는 그룹을 물려준다.
        world
            .set_owner(&Identity::root(), "/srv", None, Some(10), true)
            .unwrap();
        world.set_mode(&Identity::root(), "/srv", 0o2775).unwrap();
        memory.add("C:/root/srv/sub", true);
        world.created(&me, "/srv/sub", 0o755, true);
        let sub = world.facts("/srv/sub").unwrap();
        assert_eq!((sub.user, sub.group, sub.mode), (ME, 10, 0o2755));
        // 실행 비트가 없는 파일은 root도 실행하지 못한다.
        assert_eq!(
            world.access(&Identity::root(), "/home/me/made", Wish::Execute),
            Err(Refusal::Denied)
        );
    }

    /// 연 것과 붙든 것이 물은 이름이 아니라 `.1`에 있는 저장소.
    ///
    /// `.1`을 `가|나`로 적으면 이름이 바뀌는 중이다: 연 것은 `가`에 있다고 하지만 그것으로 가는 이름은 `나`다.
    struct Moved(Memory, String);

    impl Attributes for Moved {
        fn read(&self, path: &str, follow: bool) -> Lookup {
            self.0.read(path, follow)
        }

        fn write(&self, path: &str, follow: bool, a: u32, b: u32, c: u32) -> io::Result<()> {
            self.0.write(path, follow, a, b, c)
        }

        fn real(&self, _: &File, _: &str) -> Option<String> {
            self.1.split('|').next().map(str::to_string)
        }

        fn leads(&self, _: &File, real: &str) -> bool {
            self.1.split('|').next_back() == Some(real)
        }

        fn hold(&self, _: &str) -> io::Result<Option<(File, Stored)>> {
            let Lookup::Found { stored, .. } = self.0.read(
                &mounts().to_windows(self.1.split('|').next().unwrap()),
                true,
            ) else {
                return Err(io::ErrorKind::NotFound.into());
            };
            Ok(Some((File::open(std::env::current_exe()?)?, stored)))
        }
    }

    /// 이름을 푼 뒤에 폴더가 바뀌어 닫힌 폴더의 것이 열리거나 붙들렸으면 거절한다.
    #[test]
    fn what_was_opened_is_judged_by_where_it_is() {
        let memory = Memory::default();
        for (folder, user, mode) in [
            ("", ROOT, 0o755),
            ("/work", ROOT, 0o777),
            ("/work/shut", ROOT, 0o700),
            ("/work/shut/in", ROOT, 0o777),
            ("/work/mine", ME, 0o755),
            ("/work/readable", ROOT, 0o755),
            ("/sys1", ROOT, 0o755),
        ] {
            let path = format!("C:/root{folder}");
            memory.add(&path, true);
            memory.write(&path, true, user, user, mode).unwrap();
        }
        let mounts = mounts();
        let mut store = Moved(memory, String::new());
        let me = identity(ME, &[ME]);
        let file = File::open(std::env::current_exe().unwrap()).unwrap();
        let owned = |user| Stored {
            user: Some(user),
            group: Some(user),
            mode: Some(0o100_666),
        };
        let mut stands = |real: &str, start: &str, asked: &str, user: u32| {
            store.1 = real.to_string();
            let world = World {
                store: &store,
                mounts: &mounts,
                cached: false,
            };
            world.stands(&me, start, asked, owned(user), &file)
        };
        assert_eq!(
            stands("/work/shut/f", "", "/work/mine/f", ROOT),
            Err(Refusal::Denied)
        );
        // 이름은 그대로인데 폴더가 다른 것이 되었다.
        assert_eq!(
            stands("/work/shut/f", "", "/work/shut/f", ROOT),
            Err(Refusal::Denied)
        );
        assert_eq!(stands("/work/readable/f", "", "/work/mine/f", ROOT), Ok(()));
        // 여는 사이에 시작된 일이 아직 끝나지 않았다: 보던 이름이 없어졌거나 다른 폴더의 것이 되었다.
        for passing in ["/work/gone/f", "/work/mine/f", "/work/readable/f"] {
            let moving = format!("{passing}|/work/shut/f");
            assert_eq!(
                stands(&moving, "", "/work/mine/f", ROOT),
                Err(Refusal::Denied)
            );
        }
        assert_eq!(
            stands("/work/gone/f", "", "/work/gone/f", ROOT),
            Err(Refusal::Denied)
        );
        assert_eq!(stands("/work/shut/f", "", "/work/mine/f", ME), Ok(()));
        // 닫힌 폴더의 아래에서 시작한 상대 경로.
        assert_eq!(
            stands("/work/shut/in/f", "/work/shut/in", "/work/shut/in/f", ROOT),
            Ok(())
        );
        assert_eq!(
            stands("/work/shut/in/f", "/work/Shut/in", "/work/Shut/in/f", ROOT),
            Err(Refusal::Denied)
        );
        // 시작한 폴더 자신이 닫혀 있거나, 물은 이름이 그 안의 것이 아니면 안 된다.
        assert_eq!(
            stands("/work/shut/f", "/work/shut", "/work/shut/f", ROOT),
            Err(Refusal::Denied)
        );
        assert_eq!(
            stands("/work/shut/f", "/work/shut/in", "/work/mine/f", ROOT),
            Err(Refusal::Denied)
        );
        let mut hold = |real: &str, path: &str, change: bool| {
            store.1 = real.to_string();
            let world = World {
                store: &store,
                mounts: &mounts,
                cached: false,
            };
            world.hold(&me, "", path, change).map(|held| held.path)
        };
        let held = |path: &str| Ok(path.to_string());
        assert_eq!(
            hold("/work/mine", "/work/mine/f", true),
            held("/work/mine/f")
        );
        // 대소문자만 다른 폴더도 다른 폴더다.
        assert_eq!(
            hold("/work/mine", "/work/Mine/f", true),
            held("/work/mine/f")
        );
        // 붙든 것이 더는 그 이름이 아니면 그 이름으로 일하지 않는다.
        assert_eq!(
            hold("/work/mine|/work/shut", "/work/mine/f", true),
            Err(Refusal::Denied)
        );
        // 다른 폴더가 붙들렸으면 그 폴더의 이름으로 일한다.
        assert_eq!(
            hold("/work/mine", "/work/other/f", true),
            held("/work/mine/f")
        );
        assert_eq!(
            hold("/work/shut", "/work/mine/f", true),
            Err(Refusal::Denied)
        );
        assert_eq!(
            hold("/work/shut/in", "/work/mine/f", true),
            Err(Refusal::Denied)
        );
        assert_eq!(
            hold("/work/readable", "/work/mine/f", true),
            Err(Refusal::Denied)
        );
        assert_eq!(
            hold("/work/readable", "/work/mine/f", false),
            held("/work/readable/f")
        );
        assert_eq!(
            hold("/work/gone", "/work/mine/f", true),
            Err(Refusal::Missing)
        );
    }

    /// 있는 그대로 답하고, 디렉터리를 연 횟수를 세는 저장소.
    struct Counting(Memory, Mutex<Vec<String>>, Mutex<String>);

    impl Attributes for Counting {
        fn read(&self, path: &str, follow: bool) -> Lookup {
            self.0.read(path, follow)
        }

        fn write(&self, path: &str, follow: bool, a: u32, b: u32, c: u32) -> io::Result<()> {
            self.0.write(path, follow, a, b, c)
        }

        fn real(&self, _: &File, asked: &str) -> Option<String> {
            Some(asked.to_string())
        }

        fn hold(&self, folder: &str) -> io::Result<Option<(File, Stored)>> {
            self.1.lock().unwrap().push(folder.to_string());
            *self.2.lock().unwrap() = folder.to_string();
            let file = File::open(std::env::current_exe()?)?;
            let stored = self.held_now(&file).ok_or(io::ErrorKind::NotFound)?;
            Ok(Some((file, stored)))
        }

        fn is_firm(&self, _: &File) -> bool {
            true
        }

        fn held_now(&self, _: &File) -> Option<Stored> {
            match self.0.read(&self.2.lock().unwrap(), true) {
                Lookup::Found { stored, .. } => Some(stored),
                _ => None,
            }
        }
    }

    /// 놓지 않고 둔 디렉터리는 다시 열지 않되 권한은 다시 보고, 그것을 지우거나 옮기기 전에는 놓는다.
    #[test]
    fn a_kept_folder_is_opened_once_and_judged_each_time() {
        let memory = Memory::default();
        for folder in ["", "/top", "/top/in", "/top/inner"] {
            let path = format!("C:/root{folder}");
            memory.add(&path, true);
            memory.write(&path, true, ME, ME, 0o755).unwrap();
        }
        let (store, mounts) = (
            Counting(memory, Mutex::default(), Mutex::default()),
            mounts(),
        );
        let world = World {
            store: &store,
            mounts: &mounts,
            cached: false,
        };
        let me = identity(ME, &[ME]);
        let mut kept = Kept::default();
        let mut hold = |path: &str, leave: bool| {
            let held = world.hold_on(&me, "", path, true, Some(&mut kept));
            if leave {
                kept.leave(&[held.as_ref().unwrap()]);
            }
            let opened = std::mem::take(&mut *store.1.lock().unwrap()).len();
            (held.map(|held| held.path), opened)
        };
        let held = |path: &str| Ok(path.to_string());
        assert_eq!(hold("/top/in/1", false), (held("/top/in/1"), 1));
        assert_eq!(hold("/top/in/2", false), (held("/top/in/2"), 0));
        // 그사이에 권한이 바뀌었다.
        let change = |mode| store.write("C:/root/top/in", true, ME, ME, mode).unwrap();
        change(0o555);
        assert_eq!(hold("/top/in/3", false), (Err(Refusal::Denied), 0));
        change(0o755);
        assert_eq!(hold("/top/in/3", false), (held("/top/in/3"), 0));
        // `/top/in`을 지우려면 그것은 놓고, 그것이 든 `/top`은 쥔다.
        assert_eq!(hold("/top/in", true), (held("/top/in"), 1));
        assert_eq!(hold("/top/x", false), (held("/top/x"), 0));
        assert_eq!(hold("/top/in/4", false), (held("/top/in/4"), 1));
        // 이름의 앞부분만 같은 것은 그 위의 디렉터리가 아니다.
        assert_eq!(hold("/top/inner/1", true), (held("/top/inner/1"), 1));
        assert_eq!(hold("/top/in/5", false), (held("/top/in/5"), 1));
        // 둘까지만 둔다.
        assert_eq!(hold("/top/inner/2", false), (held("/top/inner/2"), 0));
        assert_eq!(hold("/top/y", false), (held("/top/y"), 1));
        assert_eq!(hold("/top/in/6", false), (held("/top/in/6"), 0));
        assert_eq!(hold("/top/inner/3", false), (held("/top/inner/3"), 1));
    }
}
