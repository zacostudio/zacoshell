//! 파일의 소유자와 권한 비트, 그리고 그것으로 하는 검사. Linux의 규칙 그대로다.
//!
//! 소유자와 권한은 파일에 적혀 있다 ([`Attributes`]가 읽고 쓴다. Windows에서는 NTFS의 확장 속성이다).
//! 적힌 것이 없는 파일(Windows 프로그램이 만든 것)은 경로로 정한 기본값을 쓴다 ([`account::owner`]).
//!
//! 검사는 Linux와 같다: 경로의 디렉터리마다 지나갈 권한(`x`)이 있어야 하고, 주인이면 주인의 비트를,
//! 그룹에 들었으면 그룹의 비트를, 아니면 나머지의 비트를 본다. `root`는 다 된다.

use std::collections::HashMap;
use std::io;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use crate::domain::account::{self, Identity, ROOT, USER};
use crate::domain::coarse_clock;
use crate::domain::links;
use crate::domain::vpath::{self, Mounts};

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
    },
}

/// 파일에 적힌 소유자와 권한을 읽고 쓰는 포트. 경로는 Windows 경로다.
pub trait Attributes: Send + Sync {
    /// `follow`가 거짓이면 링크 자신을 본다.
    fn read(&self, path: &str, follow: bool) -> Lookup;
    fn write(&self, path: &str, follow: bool, user: u32, group: u32, mode: u32) -> io::Result<()>;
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
}

impl From<Refusal> for io::Error {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Denied => io::ErrorKind::PermissionDenied.into(),
            Refusal::NotDirectory => io::ErrorKind::NotADirectory.into(),
            // Windows의 `ERROR_PRIVILEGE_NOT_HELD`. 도구들이 "Operation not permitted"로 적는다.
            Refusal::NotPermitted => io::Error::from_raw_os_error(1314),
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

type Cache = Mutex<HashMap<String, (Duration, Option<Facts>)>>;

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

fn joined(parts: &[String]) -> String {
    format!("/{}", parts.join("/"))
}

impl World<'_> {
    fn found(&self, path: &str, lookup: Lookup) -> Option<Facts> {
        let (directory, readonly, stored) = match lookup {
            Lookup::Missing => return None,
            Lookup::Unknown => (false, false, Stored::default()),
            Lookup::Found {
                directory,
                readonly,
                stored,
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
        let mut facts = self.found(&path, self.store.read(&windows, follow))?;
        if parts.is_empty() {
            facts.directory = true;
        }
        Some(facts)
    }

    /// 파일의 소유자와 권한. 링크면 가리키는 것을 본다. 없으면 `None`이다.
    pub fn facts(&self, path: &str) -> Option<Facts> {
        let there = links::beyond(path, true);
        let path = there.as_deref().unwrap_or(path);
        self.look(&links::followed(path).ok()?, true)
    }

    /// 링크 자신의 소유자와 권한.
    pub fn link_facts(&self, path: &str) -> Option<Facts> {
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
        if !self.cached {
            return self.facts(path);
        }
        if let Ok(cache) = cache().lock()
            && let Some((at, facts)) = cache.get(path)
            && now.saturating_sub(*at) < REMEMBER
        {
            return *facts;
        }
        let facts = self.facts(path);
        if let Ok(mut cache) = cache().lock() {
            if cache.len() > 4096 {
                cache.clear();
            }
            cache.insert(path.to_string(), (now, facts));
        }
        facts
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
        let Some(parts) = normal(self.mounts, path) else {
            return Ok(());
        };
        let now = coarse_clock::now();
        for depth in 0..parts.len() {
            // 없는 디렉터리는 그냥 지난다. 하려던 일이 "그런 파일이 없다"로 실패할 것이다.
            let above = joined(&parts[..depth]);
            if let Some(facts) = self.directory(&above, now) {
                // 커널은 실행 권한보다 이것을 먼저 본다.
                if !facts.directory && self.is_file(&above) {
                    return Err(Refusal::NotDirectory);
                }
                if !permits(who, &facts, Wish::Execute) {
                    return Err(Refusal::Denied);
                }
            }
        }
        Ok(())
    }

    /// 그 파일을 읽거나, 고치거나, 실행(디렉터리면 지나가기)할 수 있는가. 없는 파일이면 된다고 답한다.
    pub fn access(&self, who: &Identity, path: &str, wish: Wish) -> Result<(), Refusal> {
        self.reach(who, path)?;
        // 링크면 가리키는 곳까지도 갈 수 있어야 한다. 도는 링크는 여는 쪽이 알린다.
        let target = links::followed(path).unwrap_or(path.into());
        if *target != *path {
            self.reach(who, &target)?;
        }
        let path = &*target;
        if who.user == ROOT && wish != Wish::Execute {
            return Ok(());
        }
        match self.look(path, true) {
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
        let Some(mut parts) = normal(self.mounts, path) else {
            return Ok(());
        };
        if parts.pop().is_none() {
            return Err(Refusal::Denied);
        }
        let parent = joined(&parts);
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
        match normal(self.mounts, path) {
            Some(parts) => self.mounts.to_windows(&joined(&parts)),
            None => path.to_string(),
        }
    }

    /// 방금 만든 파일에 주인과 권한을 적는다. `mode`는 umask를 이미 뺀 값이다.
    ///
    /// 그룹은 만든 사람의 그룹이다. 디렉터리에 setgid가 있으면 그 디렉터리의 그룹을 물려받는다.
    pub fn created(&self, who: &Identity, path: &str, mode: u32, directory: bool) {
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
        let kind = if directory { DIRECTORY } else { REGULAR };
        // 적을 수 없는 파일 시스템(FAT 등)이면 기본값으로 보일 뿐이다.
        let _ = self
            .store
            .write(&self.windows(path), true, who.user, group, mode | kind);
        if directory {
            forget();
        }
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

    /// 권한 비트를 바꾼다 (`chmod`). 주인은 그대로다.
    pub fn set_mode(&self, path: &str, mode: u32) -> io::Result<()> {
        let path = &*links::followed(path)?;
        let facts = self
            .facts(path)
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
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
    pub fn set_owner(
        &self,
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
        let path = &*if follow {
            links::followed(path)?
        } else {
            path.into()
        };
        let facts = self
            .look(path, follow)
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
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
            .set_owner("/etc/hosts", Some(ME), Some(10), true)
            .unwrap();
        world.set_mode("/etc/hosts", 0o460).unwrap();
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
        world.set_mode("/home/me", 0o700).unwrap();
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
        world.set_owner("/srv", None, Some(10), true).unwrap();
        world.set_mode("/srv", 0o2775).unwrap();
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
}
