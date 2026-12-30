//! 사용자와 권한: Red Hat 계열 Linux처럼 보통 사용자 하나와 `root`가 있다.
//!
//! Windows에는 유닉스의 사용자 번호도 파일의 소유자도 없다. 그래서 파일이 누구 것인가는 경로가 어디인가로 정한다.
//!
//! | 경로 | 소유자 |
//! |---|---|
//! | 자기 홈(`/home/이름`)과 그 아래 | 사용자 |
//! | `/tmp`, `/var/tmp`의 아래 | 사용자 (그 두 폴더는 `root`의 것이고 누구나 쓴다) |
//! | 드라이브 (`/c/…`, `/mnt/c/…`), 네트워크 경로 | 사용자 (실제로 쓸 수 있는가는 Windows가 정한다) |
//! | 그 밖의 `/…` (`/usr`, `/etc`, `/var`, `/opt`, 남의 홈 …) | `root` |
//!
//! 사용자는 자기 것만 고칠 수 있고 `root`는 무엇이든 고친다. `sudo`가 명령을 `root`로 실행한다.
//! 누구로 도는가는 환경 변수 [`VARIABLE`]로 자식에게 전한다.
//!
//! 경로를 문자열로만 다루고 파일 시스템은 보지 않는다.

use std::sync::{Arc, OnceLock};

use crate::domain::vpath::{self, Mounts};

/// `root`의 번호.
pub const ROOT: u32 = 0;
/// 쉘을 쓰는 사람의 사용자 번호이자 그 사람만 든 그룹의 번호.
pub const USER: u32 = 1000;
/// `sudo`를 쓸 수 있는 사람들의 그룹. 사용자는 여기에도 들어 있다.
pub const WHEEL: u32 = 10;
/// 누구로 도는가를 자식 프로세스에게 알리는 환경 변수. 값이 `0`이면 `root`다.
pub const VARIABLE: &str = "ZACOSH_EUID";

/// [`VARIABLE`]의 값이 뜻하는 사용자 번호.
pub fn from_variable(value: Option<&str>) -> u32 {
    value
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(USER)
}

/// 환경 변수 목록이 뜻하는 사용자 번호.
pub fn effective(environment: &[(String, String)]) -> u32 {
    from_variable(
        environment
            .iter()
            .find(|(name, _)| name == VARIABLE)
            .map(|(_, value)| value.as_str()),
    )
}

/// 환경 변수 목록에 사용자 번호를 적는다. 전에 적힌 것은 갈아 끼운다.
pub fn mark(environment: &mut Vec<(String, String)>, user: u32) {
    environment.retain(|(name, _)| name != VARIABLE);
    if user != USER {
        environment.push((VARIABLE.to_string(), user.to_string()));
    }
}

impl Mounts {
    /// 번호 1000인 사용자의 이름.
    pub fn user_name(&self) -> &str {
        if self.user.is_empty() {
            "user"
        } else {
            &self.user
        }
    }

    /// 자기 홈의 가상 경로. 알 수 없으면 `None`이다.
    pub fn own_home_path(&self) -> Option<String> {
        (!self.own_home.is_empty()).then(|| format!("/home/{}", self.own_home))
    }
}

/// 계정 하나 (`/etc/passwd`의 한 줄).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub name: String,
    pub id: u32,
    /// 기본 그룹.
    pub group: u32,
    pub comment: String,
    pub home: String,
    pub shell: String,
}

/// 그룹 하나 (`/etc/group`의 한 줄).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub id: u32,
    /// 이 그룹을 덧붙여 가진 사용자들의 이름.
    pub members: Vec<String>,
}

/// 계정 장부: `/etc/passwd`와 `/etc/group`에서 읽은 것.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Accounts {
    pub users: Vec<User>,
    pub groups: Vec<Group>,
}

impl Accounts {
    /// 두 파일의 내용을 읽는다. 꼴이 틀린 줄은 건너뛴다.
    pub fn parse(passwd: &str, group: &str) -> Self {
        let mut accounts = Self::default();
        for line in passwd.lines() {
            let fields: Vec<&str> = line.trim_end_matches('\r').split(':').collect();
            if let [name, _, id, group, comment, home, shell] = fields.as_slice()
                && !name.is_empty()
                && !name.starts_with(['#', '+', '-'])
                && let (Ok(id), Ok(group)) = (id.parse(), group.parse())
                && accounts.user(name).is_none()
            {
                accounts.users.push(User {
                    name: (*name).to_string(),
                    id,
                    group,
                    comment: (*comment).to_string(),
                    home: (*home).to_string(),
                    shell: (*shell).to_string(),
                });
            }
        }
        for line in group.lines() {
            let fields: Vec<&str> = line.trim_end_matches('\r').split(':').collect();
            if let [name, _, id, members] = fields.as_slice()
                && !name.is_empty()
                && !name.starts_with(['#', '+', '-'])
                && let Ok(id) = id.parse()
                && accounts.group(name).is_none()
            {
                accounts.groups.push(Group {
                    name: (*name).to_string(),
                    id,
                    members: members
                        .split(',')
                        .filter(|member| !member.is_empty())
                        .map(str::to_string)
                        .collect(),
                });
            }
        }
        accounts
    }

    /// 어떤 장부에도 있어야 하는 계정들을 채운다: `root`, 쉘을 쓰는 사람, `wheel`.
    pub fn with_defaults(mut self, mounts: &Mounts) -> Self {
        let name = mounts.user_name().to_string();
        if self.user_by_id(ROOT).is_none() {
            self.users.insert(
                0,
                User {
                    name: "root".to_string(),
                    id: ROOT,
                    group: ROOT,
                    comment: "root".to_string(),
                    home: "/root".to_string(),
                    shell: "/bin/bash".to_string(),
                },
            );
        }
        if self.user_by_id(USER).is_none() && self.user(&name).is_none() {
            self.users.push(User {
                name: name.clone(),
                id: USER,
                group: USER,
                comment: String::new(),
                home: mounts
                    .own_home_path()
                    .unwrap_or_else(|| format!("/home/{name}")),
                shell: "/bin/bash".to_string(),
            });
        }
        // 쉘을 쓰는 사람의 홈은 배치가 정한 곳이다. 계정 파일에 다른 곳이 적혀 있어도 그렇다.
        if let Some(home) = mounts.own_home_path()
            && let Some(own) = self.users.iter_mut().find(|user| user.id == USER)
        {
            own.home = home;
        }
        if self.group_by_id(ROOT).is_none() {
            self.groups.insert(
                0,
                Group {
                    name: "root".to_string(),
                    id: ROOT,
                    members: Vec::new(),
                },
            );
        }
        if self.group_by_id(WHEEL).is_none() && self.group("wheel").is_none() {
            self.groups.push(Group {
                name: "wheel".to_string(),
                id: WHEEL,
                members: vec![name.clone()],
            });
        }
        if self.group_by_id(USER).is_none() && self.group(&name).is_none() {
            self.groups.push(Group {
                name,
                id: USER,
                members: Vec::new(),
            });
        }
        self
    }

    /// `/etc/passwd`의 내용으로 적는다.
    pub fn passwd_text(&self) -> String {
        let mut text = String::new();
        for user in &self.users {
            text.push_str(&format!(
                "{}:x:{}:{}:{}:{}:{}\n",
                user.name, user.id, user.group, user.comment, user.home, user.shell
            ));
        }
        text
    }

    /// `/etc/group`의 내용으로 적는다.
    pub fn group_text(&self) -> String {
        let mut text = String::new();
        for group in &self.groups {
            text.push_str(&format!(
                "{}:x:{}:{}\n",
                group.name,
                group.id,
                group.members.join(",")
            ));
        }
        text
    }

    /// 아직 쓰지 않은 번호. 보통 계정은 1000부터 위로, 시스템 계정(`system`)은 999부터 아래로 준다
    /// (RHEL의 `/etc/login.defs`).
    fn free_id(used: impl Fn(u32) -> bool + Copy, taken: Vec<u32>, system: bool) -> u32 {
        if system {
            let lowest = taken
                .iter()
                .copied()
                .filter(|id| (201..=999).contains(id))
                .min()
                .unwrap_or(1000);
            let mut id = lowest - 1;
            while id > 201 && used(id) {
                id -= 1;
            }
            id
        } else {
            let highest = taken
                .iter()
                .copied()
                .filter(|id| (1000..=60000).contains(id))
                .max()
                .unwrap_or(999);
            let mut id = highest + 1;
            while used(id) {
                id += 1;
            }
            id
        }
    }

    pub fn free_user_id(&self, system: bool) -> u32 {
        Self::free_id(
            |id| self.user_by_id(id).is_some(),
            self.users.iter().map(|user| user.id).collect(),
            system,
        )
    }

    pub fn free_group_id(&self, system: bool) -> u32 {
        Self::free_id(
            |id| self.group_by_id(id).is_some(),
            self.groups.iter().map(|group| group.id).collect(),
            system,
        )
    }

    pub fn user(&self, name: &str) -> Option<&User> {
        self.users.iter().find(|user| user.name == name)
    }

    pub fn user_by_id(&self, id: u32) -> Option<&User> {
        self.users.iter().find(|user| user.id == id)
    }

    pub fn group(&self, name: &str) -> Option<&Group> {
        self.groups.iter().find(|group| group.name == name)
    }

    pub fn group_by_id(&self, id: u32) -> Option<&Group> {
        self.groups.iter().find(|group| group.id == id)
    }

    /// 사용자가 든 그룹들. 첫째가 기본 그룹이다.
    pub fn groups_of(&self, user: u32) -> Vec<u32> {
        let Some(found) = self.user_by_id(user) else {
            return vec![user];
        };
        let mut all = vec![found.group];
        for group in &self.groups {
            if group.members.contains(&found.name) && !all.contains(&group.id) {
                all.push(group.id);
            }
        }
        all
    }

    /// 이름이나 숫자(`#1000`, `1000`)로 적은 사용자.
    pub fn find_user(&self, text: &str) -> Option<&User> {
        if let Some(found) = self.user(text) {
            return Some(found);
        }
        let number = text.strip_prefix('#').unwrap_or(text);
        self.user_by_id(number.parse().ok()?)
    }

    /// 이름이나 숫자로 적은 그룹.
    pub fn find_group(&self, text: &str) -> Option<&Group> {
        if let Some(found) = self.group(text) {
            return Some(found);
        }
        let number = text.strip_prefix('#').unwrap_or(text);
        self.group_by_id(number.parse().ok()?)
    }
}

static CHANGES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 계정 파일을 고쳤다고 알린다. 다음에 장부를 물으면 다시 읽는다.
pub fn changed() {
    CHANGES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// 이 프로세스가 계정 파일을 고친 횟수. 장부를 읽어 두는 쪽이 낡았는지 볼 때 쓴다.
pub fn changes() -> u64 {
    CHANGES.load(std::sync::atomic::Ordering::Relaxed)
}

type Loader = Box<dyn Fn() -> Arc<Accounts> + Send + Sync>;

static LOADER: OnceLock<Loader> = OnceLock::new();

/// 계정 장부를 읽어 오는 방법을 정한다. 한 번만 정할 수 있다.
pub fn install_accounts(loader: Loader) {
    let _ = LOADER.set(loader);
}

/// 지금의 계정 장부. 읽어 오는 방법이 없으면 `root`와 쉘을 쓰는 사람만 있다.
pub fn accounts() -> Arc<Accounts> {
    match LOADER.get() {
        Some(loader) => loader(),
        None => Arc::new(Accounts::default().with_defaults(vpath::mounts())),
    }
}

/// 사용자 번호의 이름. 모르는 번호는 숫자 그대로다.
pub fn user_name(mounts: &Mounts, id: u32) -> String {
    let _ = mounts;
    match accounts().user_by_id(id) {
        Some(user) => user.name.clone(),
        None => id.to_string(),
    }
}

/// 그룹 번호의 이름.
pub fn group_name(mounts: &Mounts, id: u32) -> String {
    let _ = mounts;
    match accounts().group_by_id(id) {
        Some(group) => group.name.clone(),
        None => id.to_string(),
    }
}

/// 이름이나 숫자로 적은 사용자의 번호. 그런 사용자가 없으면 `None`이다.
pub fn user_id(mounts: &Mounts, name: &str) -> Option<u32> {
    let _ = mounts;
    accounts().find_user(name).map(|user| user.id)
}

/// 사용자가 든 그룹들. 첫째가 기본 그룹이다.
pub fn groups(user: u32) -> Vec<u32> {
    accounts().groups_of(user)
}

/// 홈 디렉터리.
pub fn home(mounts: &Mounts, user: u32) -> String {
    let _ = mounts;
    match accounts().user_by_id(user) {
        Some(found) => found.home.clone(),
        None => "/".to_string(),
    }
}

/// 가상 경로의 요소들. `None`이면 가상 경로 밖(네트워크 경로, 상대 경로)이다.
///
/// Windows 꼴(`C:/…`)은 가상 경로로 바꾸고, `.`과 `..`을 접고, `/bin` 같은 링크와 `/mnt/c`를 풀어 둔다.
pub(crate) fn parts(mounts: &Mounts, path: &str) -> Option<Vec<String>> {
    let path = if vpath::has_drive(path) {
        mounts.to_virtual(path)
    } else {
        path.replace('\\', "/")
    };
    if !vpath::is_virtual(&path) {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other.to_string()),
        }
    }
    let is_drive = |name: &str| name.len() == 1 && name.as_bytes()[0].is_ascii_alphabetic();
    if parts.first().is_some_and(|first| first == "mnt")
        && parts.get(1).is_some_and(|d| is_drive(d))
    {
        parts.remove(0);
    }
    // 드라이브 꼴(`/c/…`)로 적은 경로가 루트 폴더나 임시 폴더 안이면 거기의 이름으로 본다: 같은 파일이다.
    if parts.first().is_some_and(|first| is_drive(first)) {
        let windows = format!(
            "{}:/{}",
            parts[0].to_ascii_uppercase(),
            parts[1..].join("/")
        );
        let shown = mounts.to_virtual(&windows);
        let again: Vec<String> = shown
            .split('/')
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect();
        if !again.first().is_some_and(|first| is_drive(first)) {
            parts = again;
        }
    }
    // NTFS는 대소문자를 가리지 않는다. 규칙이 이름으로 가리키는 곳(`/etc/shadow`, `/root`)은 어떻게 적든
    // 같은 곳이다.
    const SYSTEM: [&str; 24] = [
        "bin",
        "db",
        "dev",
        "etc",
        "fd",
        "gshadow",
        "home",
        "lectured",
        "lib",
        "lib64",
        "pts",
        "root",
        "run",
        "sbin",
        "shadow",
        "shm",
        "sudo",
        "sudoers",
        "sudoers.d",
        "sudoers.tmp",
        "tmp",
        "ts",
        "usr",
        "var",
    ];
    for part in parts.iter_mut().take(4) {
        if let Some(name) = SYSTEM.iter().find(|name| part.eq_ignore_ascii_case(name)) {
            *part = (*name).to_string();
        }
    }
    if parts
        .first()
        .is_some_and(|first| matches!(first.as_str(), "bin" | "sbin" | "lib" | "lib64"))
    {
        parts.insert(0, "usr".to_string());
    }
    Some(parts)
}

fn names(parts: &[String]) -> Vec<&str> {
    parts.iter().map(String::as_str).collect()
}

/// 파일의 소유자. 그룹도 같은 번호다.
pub fn owner(mounts: &Mounts, path: &str) -> u32 {
    let Some(parts) = parts(mounts, path) else {
        return USER;
    };
    match names(&parts).as_slice() {
        [drive, ..] if drive.len() == 1 && drive.as_bytes()[0].is_ascii_alphabetic() => USER,
        ["home", name, ..] if name.eq_ignore_ascii_case(&mounts.own_home) => USER,
        ["tmp", _, ..] | ["var", "tmp", _, ..] => USER,
        _ => ROOT,
    }
}

/// 누구나 쓸 수 있는 곳인가: 임시 폴더와 장치 파일.
fn open_to_all(parts: &[String]) -> bool {
    match names(parts).as_slice() {
        ["tmp"] | ["var", "tmp"] | ["dev", "shm"] => true,
        ["dev", "pts" | "fd", ..] => true,
        ["dev", name] => matches!(
            *name,
            "null"
                | "zero"
                | "full"
                | "tty"
                | "random"
                | "urandom"
                | "stdin"
                | "stdout"
                | "stderr"
                | "ptmx"
        ),
        _ => false,
    }
}

/// `root`만 읽는 곳인가: `/root`와 암호 파일들.
fn closed_to_others(parts: &[String]) -> bool {
    match names(parts).as_slice() {
        ["root", ..] => true,
        ["etc", name, ..] => matches!(*name, "shadow" | "gshadow" | "sudoers" | "sudoers.d"),
        _ => false,
    }
}

/// 경로만 보아 누구나 쓸 수 있는 곳인가 (장치 파일과 임시 폴더).
pub(crate) fn may_write_by_place(mounts: &Mounts, path: &str) -> bool {
    parts(mounts, path).is_some_and(|parts| open_to_all(&parts))
}

/// 누구로 도는가: 사용자 번호, 기본 그룹, 든 그룹들.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub user: u32,
    pub group: u32,
    pub groups: Vec<u32>,
}

impl Identity {
    pub fn root() -> Self {
        Self::of(ROOT)
    }

    /// 그 번호의 사용자. 그룹은 계정 장부에서 찾는다.
    pub fn of(user: u32) -> Self {
        let groups = groups(user);
        Self {
            user,
            group: groups[0],
            groups,
        }
    }

    pub fn is_root(&self) -> bool {
        self.user == ROOT
    }
}

/// 그 파일의 내용이나 속성을 고칠 수 있는가. 디렉터리면 그 안에 만들고 지울 수 있는가다.
pub fn may_write(mounts: &Mounts, user: u32, path: &str) -> bool {
    if user == ROOT {
        return true;
    }
    match parts(mounts, path) {
        Some(parts) => open_to_all(&parts) || owner(mounts, path) == user,
        None => true,
    }
}

/// 그 이름을 만들거나 지우거나 바꿀 수 있는가: 그것이 든 디렉터리에 쓸 수 있어야 한다.
pub fn may_change_entry(mounts: &Mounts, user: u32, path: &str) -> bool {
    if user == ROOT {
        return true;
    }
    let Some(mut parts) = parts(mounts, path) else {
        return true;
    };
    if parts.pop().is_none() {
        return false;
    }
    may_write(mounts, user, &format!("/{}", parts.join("/")))
}

/// 그 파일을 읽거나 그 디렉터리를 들여다볼 수 있는가.
pub fn may_read(mounts: &Mounts, user: u32, path: &str) -> bool {
    user == ROOT || !parts(mounts, path).is_some_and(|parts| closed_to_others(&parts))
}

/// 경로만으로 정해지는 권한 비트 (`ls -l`). 없으면 파일의 속성에서 지어낸 값을 쓴다.
pub fn fixed_mode(mounts: &Mounts, path: &str) -> Option<u32> {
    let parts = parts(mounts, path)?;
    match names(&parts).as_slice() {
        [] => Some(0o555),
        ["root"] => Some(0o550),
        ["tmp"] | ["var", "tmp"] | ["dev", "shm"] => Some(0o1777),
        ["home", name] if name.eq_ignore_ascii_case(&mounts.own_home) => Some(0o700),
        ["etc", "shadow" | "gshadow"] => Some(0),
        // `visudo`가 고치는 동안의 사본과 `sudoers.d`의 파일들도 `sudoers`와 같다.
        ["etc", "sudoers" | "sudoers.tmp"] | ["etc", "sudoers.d", _] => Some(0o440),
        ["etc", "sudoers.d"] => Some(0o750),
        // `sudo`가 암호를 확인한 때와 처음 쓴 사람을 적어 두는 곳. `root`만 들여다본다.
        ["run", "sudo"] | ["var", "db", "sudo"] => Some(0o711),
        ["run", "sudo", "ts"] | ["var", "db", "sudo", "lectured"] => Some(0o700),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mounts() -> Mounts {
        Mounts {
            home: "C:/Users".to_string(),
            temp: "C:/Users/me/AppData/Local/Temp".to_string(),
            tools: "D:/apps/zacosh/bin".to_string(),
            root: "C:/Users/me/AppData/Local/zacosh/root".to_string(),
            tool_names: Vec::new(),
            user: "kim".to_string(),
            own_home: "me".to_string(),
        }
    }

    #[test]
    fn the_place_decides_the_owner() {
        let m = mounts();
        for (path, expected) in [
            ("/", ROOT),
            ("/etc/passwd", ROOT),
            ("/usr/bin/python3", ROOT),
            ("/bin/../etc", ROOT),
            ("/home", ROOT),
            ("/home/me", USER),
            ("/home/ME/docs/a.txt", USER),
            ("/home/other/a.txt", ROOT),
            ("/tmp", ROOT),
            ("/tmp/a", USER),
            ("/var/tmp/dnf-kim/x", USER),
            ("/c/Windows", USER),
            ("/mnt/d/x", USER),
            ("/mnt", ROOT),
            ("C:/Users/me/AppData/Local/zacosh/root/etc/hosts", ROOT),
            ("C:\\Users\\me\\notes.txt", USER),
            ("//server/share/x", USER),
        ] {
            assert_eq!(owner(&m, path), expected, "{path}");
        }
    }

    #[test]
    fn a_user_changes_only_what_is_theirs() {
        let m = mounts();
        assert!(!may_write(&m, USER, "/etc/hosts"));
        assert!(may_write(&m, ROOT, "/etc/hosts"));
        assert!(may_write(&m, USER, "/home/me/a"));
        assert!(may_write(&m, USER, "/tmp"));
        assert!(may_write(&m, USER, "/dev/null"));
        assert!(!may_write(&m, USER, "/dev/sda"));
        assert!(may_change_entry(&m, USER, "/tmp/new"));
        assert!(may_change_entry(&m, USER, "/home/me/new"));
        assert!(!may_change_entry(&m, USER, "/home/me"));
        assert!(!may_change_entry(&m, USER, "/usr/local/bin/tool"));
        assert!(!may_change_entry(&m, USER, "/"));
        assert!(may_change_entry(&m, ROOT, "/usr/local/bin/tool"));
        assert!(!may_read(&m, USER, "/root/.bashrc"));
        assert!(!may_read(&m, USER, "/etc/shadow"));
        assert!(may_read(&m, USER, "/etc/passwd"));
        assert!(may_read(&m, ROOT, "/root"));
    }

    #[test]
    fn identities_have_names_and_travel_in_the_environment() {
        let m = mounts();
        // 장부가 비어 있어도 root, 쉘을 쓰는 사람, wheel은 있다.
        let bare = Accounts::default().with_defaults(&m);
        assert_eq!(bare.user_by_id(ROOT).unwrap().name, "root");
        assert_eq!(bare.user_by_id(USER).unwrap().name, "kim");
        assert_eq!(bare.user_by_id(USER).unwrap().home, "/home/me");
        assert_eq!(bare.groups_of(USER), [USER, WHEEL]);
        assert_eq!(bare.groups_of(ROOT), [ROOT]);
        assert_eq!(bare.find_user("#0").unwrap().name, "root");
        assert!(bare.find_user("nobody").is_none());
        let book = Accounts::parse(
            "root:x:0:0:root:/root:/bin/bash\nkim:x:1000:1000::/home/me:/bin/bash\n\
             bob:x:1001:1001:Bob:/home/bob:/bin/sh\nbroken line\n",
            "root:x:0:\nwheel:x:10:kim,bob\nkim:x:1000:\nbob:x:1001:\ndevs:x:2000:bob\n",
        )
        .with_defaults(&m);
        assert_eq!(book.users.len(), 3);
        assert_eq!(book.user("bob").unwrap().id, 1001);
        assert_eq!(book.groups_of(1001), [1001, 10, 2000]);
        assert_eq!(book.find_group("2000").unwrap().name, "devs");
        assert_eq!(book.groups_of(4242), [4242]);
        assert_eq!(fixed_mode(&m, "/tmp"), Some(0o1777));
        assert_eq!(fixed_mode(&m, "/usr"), None);
        let mut environment = vec![(VARIABLE.to_string(), "x".to_string())];
        assert_eq!(effective(&environment), USER);
        mark(&mut environment, 1001);
        assert_eq!(effective(&environment), 1001);
        mark(&mut environment, ROOT);
        assert_eq!(effective(&environment), ROOT);
        mark(&mut environment, USER);
        assert!(environment.is_empty());
    }
}
