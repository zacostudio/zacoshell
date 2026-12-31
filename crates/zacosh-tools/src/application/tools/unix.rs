//! Windows의 파일을 유닉스의 눈으로 보기: 권한, 소유자, 아이노드 번호.
//!
//! Windows에는 유닉스 권한이 없다. `ls -l`과 같은 규칙으로 지어낸다: 읽기 전용이 아니면 주인이 쓸 수 있고,
//! 디렉터리와 실행 파일(`PATHEXT`의 확장자)은 실행할 수 있다. 사용자는 쉘을 쓰는 사람(번호 1000)과 `root`다.
//! 파일이 누구 것인가는 경로로 정한다 (`zacosh_kernel::domain::account`).

use std::io;
use std::time::SystemTime;

use zacosh_kernel::domain::account::Identity;
use zacosh_kernel::domain::mounts::{self, Room};
use zacosh_kernel::domain::{account, devices, links, permission, vpath};

use super::realpath::{Existence, Links, canonicalize};
use crate::application::ToolContext;
use crate::domain::port::{Kind, Metadata};

pub(crate) const REGULAR: u32 = 0o100_000;
pub(crate) const DIRECTORY: u32 = 0o040_000;
pub(crate) const LINK: u32 = 0o120_000;
pub(crate) const CHARACTER: u32 = 0o020_000;
const PIPE: u32 = 0o010_000;
const SOCKET: u32 = 0o140_000;

/// 글자 장치의 번호 (큰 번호, 작은 번호). Linux의 것 그대로다.
pub(crate) fn device_numbers(path: &str) -> (u32, u32) {
    devices::reached(path).map_or((1, 3), |device| (device.major, device.minor))
}

/// 실행 파일로 보는 확장자들 (소문자, 점 포함).
pub(crate) fn extensions(context: &ToolContext<'_>) -> Vec<String> {
    context
        .variable("PATHEXT")
        .unwrap_or(".COM;.EXE;.BAT;.CMD")
        .split(';')
        .filter(|extension| !extension.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// 쉘을 쓰는 사람(번호 1000)의 이름. 그 사람만 든 그룹의 이름도 같다.
pub(crate) fn login(context: &ToolContext<'_>) -> String {
    match context.variable("USERNAME") {
        Some(name) if !name.is_empty() => name.replace(' ', "_"),
        _ => vpath::mounts().user_name().to_string(),
    }
}

/// 지금 누구로 도는가: 보통은 쉘을 쓰는 사람이고 `sudo` 아래에서는 `root`다.
pub(crate) fn current(context: &ToolContext<'_>) -> u32 {
    account::effective(context.environment)
}

/// 지금 사용자와 그 사람이 든 그룹들.
pub(crate) fn identity(context: &ToolContext<'_>) -> Identity {
    Identity::of(current(context))
}

/// 새 파일의 권한에서 뺄 비트들.
pub(crate) fn mask(context: &ToolContext<'_>) -> u32 {
    permission::mask(context.environment)
}

/// 지금 사용자의 이름.
pub(crate) fn user(context: &ToolContext<'_>) -> String {
    user_name(context, current(context))
}

/// 쉘을 쓰는 사람의 이름이 장부에 처음 적힌 그대로인가. 그렇다면 환경의 이름을 쓴다 (시험에서 바꿔 준다).
fn own(context: &ToolContext<'_>, name: &str) -> String {
    if name == vpath::mounts().user_name() {
        login(context)
    } else {
        name.to_string()
    }
}

pub(crate) fn user_name(context: &ToolContext<'_>, id: u32) -> String {
    let name = account::user_name(vpath::mounts(), id);
    if id == account::USER {
        own(context, &name)
    } else {
        name
    }
}

pub(crate) fn group_name(context: &ToolContext<'_>, id: u32) -> String {
    let name = account::group_name(vpath::mounts(), id);
    if id == account::USER {
        own(context, &name)
    } else {
        name
    }
}

/// 이름이나 숫자(`#1000`)로 적은 사용자의 번호.
pub(crate) fn find_user(context: &ToolContext<'_>, text: &str) -> Option<u32> {
    if let Some(found) = account::accounts().find_user(text) {
        return Some(found.id);
    }
    // 쉘을 쓰는 사람의 이름은 환경이 정한 대로도 받는다.
    (text == login(context)).then_some(account::USER)
}

/// 파일의 소유자, 그룹, `st_mode`.
pub(crate) struct Seen {
    pub user: u32,
    pub group: u32,
    pub mode: u32,
}

/// 파일을 유닉스의 눈으로 본다. 권한이 파일에 적혀 있으면 그것을, 아니면 Windows의 속성에서 지어낸 값을 쓴다.
pub(crate) fn seen(path: &str, metadata: &Metadata, name: &str, extensions: &[String]) -> Seen {
    let plain = mode(metadata, name, extensions);
    let there = links::beyond(path, metadata.kind != Kind::Link);
    let path = there.as_deref().unwrap_or(path);
    // 장치는 `root`의 것이다.
    if metadata.kind == Kind::Character {
        let device = devices::reached(path);
        return Seen {
            user: device.map_or(account::ROOT, |device| device.user),
            group: device.map_or(account::ROOT, |device| device.group),
            mode: device.map_or(plain, |device| CHARACTER | device.mode),
        };
    }
    // 이름 없는 파이프의 권한은 적혀 있는 곳이 없다.
    if metadata.kind == Kind::Pipe
        && zacosh_kernel::domain::descriptor::number(path, true).is_some()
    {
        return Seen {
            user: account::ROOT,
            group: account::ROOT,
            mode: (plain & 0o170_000) | 0o600,
        };
    }
    // 링크를 따라가서 본 것이면 권한과 주인도 링크가 아니라 가리키는 것의 것이다.
    let facts = if metadata.kind == Kind::Link {
        permission::world().link_facts(path)
    } else {
        permission::world().facts(path)
    };
    let user = facts.map_or_else(|| account::owner(vpath::mounts(), path), |facts| facts.user);
    let group = facts.map_or(
        if user == account::ROOT {
            account::ROOT
        } else {
            account::USER
        },
        |facts| facts.group,
    );
    let mode = match facts {
        _ if matches!(metadata.kind, Kind::Link | Kind::Character) => plain,
        Some(facts) if facts.exact => (plain & 0o170_000) | facts.mode,
        _ => match account::fixed_mode(vpath::mounts(), path) {
            Some(fixed) => (plain & 0o170_000) | fixed,
            None => plain,
        },
    };
    Seen { user, group, mode }
}

/// 파일 종류와 권한을 합친 값 (`st_mode`).
pub(crate) fn mode(metadata: &Metadata, name: &str, extensions: &[String]) -> u32 {
    if metadata.kind == Kind::Link {
        return LINK | 0o777;
    }
    if metadata.kind == Kind::Character {
        return CHARACTER | 0o666;
    }
    let directory = metadata.kind == Kind::Directory;
    let lower = name.to_lowercase();
    let executable = directory
        || extensions
            .iter()
            .any(|extension| lower.ends_with(extension));
    let mut permissions = 0o444;
    if !metadata.readonly {
        permissions |= 0o200;
    }
    if executable {
        permissions |= 0o111;
    }
    permissions
        | match metadata.kind {
            Kind::Directory => DIRECTORY,
            Kind::Pipe => PIPE,
            Kind::Socket => SOCKET,
            _ => REGULAR,
        }
}

/// `-rwxr-xr-x`.
pub(crate) fn mode_text(mode: u32) -> String {
    let mut text = String::from(match mode & 0o170_000 {
        DIRECTORY => "d",
        LINK => "l",
        CHARACTER => "c",
        PIPE => "p",
        SOCKET => "s",
        _ => "-",
    });
    for shift in [6, 3, 0] {
        let bits = mode >> shift;
        text.push(if bits & 4 != 0 { 'r' } else { '-' });
        text.push(if bits & 2 != 0 { 'w' } else { '-' });
        text.push(if bits & 1 != 0 { 'x' } else { '-' });
    }
    text
}

/// `drwxrwxrwt`: setuid, setgid, sticky를 실행 자리에 적는다 (`ls -l`).
pub(crate) fn mode_text_marked(mode: u32) -> String {
    let mut text: Vec<char> = mode_text(mode).chars().collect();
    for (at, special, mark) in [(3, 0o4000, 's'), (6, 0o2000, 's'), (9, 0o1000, 't')] {
        if mode & special != 0 {
            text[at] = if text[at] == 'x' {
                mark
            } else {
                mark.to_ascii_uppercase()
            };
        }
    }
    text.into_iter().collect()
}

/// `ls -i`, `stat`, `find`가 함께 쓰는 아이노드 번호: Linux 프로그램이 보는 것과 같은 파일 번호다. 번호가 없는 것(만들어
/// 보여 주는 것)은 경로에서 지어낸다. `metadata`가 링크면 링크 자신의 번호다.
pub(super) fn inode_of(context: &ToolContext<'_>, path: &str, metadata: &Metadata) -> u64 {
    if let Some(marks) = metadata.marks {
        return marks.identity.file;
    }
    match context.files.identity(path, !metadata.is_link()) {
        Ok(found) => found.file,
        Err(_) => inode(&context.files.canonical(path).unwrap_or(path.to_string())),
    }
}

/// 상태가 바뀐 시각. 파일 시스템이 적지 않으면 수정 시각이다. `metadata`가 링크면 링크 자신의 것이다.
pub(super) fn changed_of(context: &ToolContext<'_>, path: &str, metadata: &Metadata) -> SystemTime {
    if let Some(marks) = metadata.marks {
        return marks.changed.unwrap_or(metadata.modified);
    }
    let follow = !metadata.is_link();
    context
        .files
        .change_time(path, follow)
        .unwrap_or(metadata.modified)
}

/// 이름(하드 링크)의 수. 파일과 링크만 센다. 디렉터리는 Linux 프로그램에도 하나로 보인다.
pub(super) fn links_of(context: &ToolContext<'_>, path: &str, metadata: &Metadata) -> u64 {
    if matches!(metadata.kind, Kind::Directory | Kind::Character) {
        return 1;
    }
    if metadata.marks.is_some_and(|marks| marks.names <= 1) {
        return 1;
    }
    let follow = !metadata.is_link();
    context.files.links(path, follow).unwrap_or(1)
}

/// 도구가 받은 이름의 정보를 Linux처럼 본다: 끝에 `/`가 붙은 이름은 디렉터리(링크면 따라가서)여야 하고,
/// 파일을 디렉터리처럼 적은 이름(`파일/x`)의 오류는 "없다"가 아니라 "디렉터리가 아니다"다.
pub(crate) fn look(
    context: &ToolContext<'_>,
    name: &str,
    follow: bool,
) -> std::io::Result<Metadata> {
    let path = context.resolve(name);
    let slash = name.len() > 1 && name.ends_with('/');
    let found = if follow || slash {
        context.files.metadata(&path)
    } else {
        context.files.link_metadata(&path)
    };
    match found {
        Ok(metadata) if slash && !metadata.is_directory() => {
            Err(std::io::ErrorKind::NotADirectory.into())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut parent = path.as_str();
            while let Some((above, _)) = parent.rsplit_once('/')
                && !above.is_empty()
            {
                if let Ok(metadata) = context.files.metadata(above) {
                    if metadata.is_directory() {
                        break;
                    }
                    return Err(std::io::ErrorKind::NotADirectory.into());
                }
                parent = above;
            }
            Err(error)
        }
        found => found,
    }
}

/// 경로에서 지어낸 아이노드 번호. 같은 파일이면 같은 번호다 (대소문자를 가리지 않는다).
pub(crate) fn inode(path: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in path.bytes() {
        let byte = if byte == b'\\' {
            b'/'
        } else {
            byte.to_ascii_lowercase()
        };
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    (hash >> 16) | 1
}

/// 파일이 있는 파일 시스템의 번호 (`st_dev`). `metadata`가 링크면 링크 자신의 것이다.
pub(super) fn device_of(context: &ToolContext<'_>, path: &str, metadata: &Metadata) -> u64 {
    if let Some(marks) = metadata.marks {
        return marks.identity.device;
    }
    let found = context.files.identity(path, !metadata.is_link());
    found.map_or(0, |found| found.device)
}

/// 링크를 모두 푼 이름. 어느 파일 시스템에 있는지는 이것으로 안다. 풀 수 없으면 준 그대로다.
pub(super) fn whole(context: &ToolContext<'_>, path: &str) -> String {
    canonicalize(context, path, Existence::All, Links::Resolve).unwrap_or_else(|_| path.to_string())
}

/// `path`가 있는 파일 시스템의 자리 (`statfs`).
pub(super) fn room(context: &ToolContext<'_>, path: &str) -> io::Result<Room> {
    let whole = whole(context, path);
    context.files.metadata(&whole)?;
    Ok(mounts::room(&whole, || {
        let space = context.files.space(&whole).ok()?;
        Some((space.total, space.free, space.available))
    }))
}

/// 유닉스 시간의 초와 나노초.
pub(crate) fn epoch(time: SystemTime) -> (i64, u32) {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(since) => (since.as_secs() as i64, since.subsec_nanos()),
        Err(before) => {
            // 1970년보다 앞이다. 나노초는 늘 0 이상이므로 초를 아래로 내린다.
            let before = before.duration();
            match before.subsec_nanos() {
                0 => (-(before.as_secs() as i64), 0),
                nanos => (-(before.as_secs() as i64) - 1, 1_000_000_000 - nanos),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_follow_the_windows_attributes() {
        let mut metadata = Metadata {
            kind: Kind::File,
            size: 0,
            room: 0,
            marks: None,
            modified: SystemTime::UNIX_EPOCH,
            accessed: SystemTime::UNIX_EPOCH,
            created: SystemTime::UNIX_EPOCH,
            readonly: false,
            directory_link: false,
        };
        let extensions = [".exe".to_string()];
        assert_eq!(mode(&metadata, "a.txt", &extensions), 0o100_644);
        assert_eq!(mode(&metadata, "A.EXE", &extensions), 0o100_755);
        metadata.readonly = true;
        assert_eq!(mode(&metadata, "a.txt", &extensions), 0o100_444);
        metadata.kind = Kind::Directory;
        assert_eq!(mode_text(mode(&metadata, "d", &extensions)), "dr-xr-xr-x");
        assert_eq!(mode_text_marked(DIRECTORY | 0o1777), "drwxrwxrwt");
        metadata.kind = Kind::Link;
        assert_eq!(mode_text(mode(&metadata, "l", &extensions)), "lrwxrwxrwx");
        assert_eq!(inode("C:/Users/A"), inode("c:\\users\\a"));
    }
}
