//! 가상 경로: 쉘 안에서는 Linux처럼 보이는 경로를 쓰고, Windows를 부를 때만 실제 경로로 바꾼다.
//!
//! | 가상 경로 | 실제 위치 |
//! |---|---|
//! | `/c/…`, `/mnt/c/…` | 드라이브 `C:/…` |
//! | `/home/…` | 사용자 프로필들이 있는 폴더 (`C:/Users/…`) |
//! | `/tmp/…` | 임시 폴더 |
//! | `/usr/bin/도구` | 쉘의 도구 폴더 |
//! | `/usr/bin/그 밖의 이름` | 쉘의 루트 폴더 아래 (설치한 Linux 패키지의 프로그램) |
//! | `/bin`, `/sbin`, `/lib`, `/lib64` | `/usr` 아래의 같은 이름 (Linux 배포판과 같다) |
//! | 그 밖의 `/…` | 쉘의 루트 폴더 아래 |
//!
//! Windows 경로(`C:/x`, `C:\x`, `//server/share`)는 입력으로 그대로 받는다.
//! 경로를 문자열로만 다루고 파일 시스템은 보지 않는다.

use std::borrow::Cow;
use std::sync::OnceLock;

/// 가상 경로의 뿌리들이 실제로 가리키는 곳. 모두 `/`로 적은 Windows 절대 경로이고 끝에 `/`가 없다.
/// 빈 값은 그 뿌리가 없다는 뜻이다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Mounts {
    /// `/home`이 가리키는 Windows 폴더 (`C:/Users`). 루트 폴더가 있으면 비워 둔다: 그때 `/home`은 루트 폴더
    /// 안에 있고, 쉘이 만드는 파일이 Windows의 사용자 폴더에 섞이지 않는다.
    pub home: String,
    /// `/tmp`.
    pub temp: String,
    /// `/bin`과 `/usr/bin`.
    pub tools: String,
    /// 그 밖의 `/…`.
    pub root: String,
    /// 도구 폴더에 있는 프로그램의 이름들 (확장자 없이, 소문자). `/usr/bin`의 이 이름들만 도구 폴더로 가고
    /// 나머지는 루트 폴더의 `usr/bin`으로 간다. 비어 있으면 `/usr/bin` 전체가 도구 폴더다.
    pub tool_names: Vec<String>,
    /// 쉘을 쓰는 사람의 이름 (번호 1000인 사용자). 비어 있으면 `user`다.
    pub user: String,
    /// 그 사람의 홈이 `/home` 아래에서 가진 이름.
    pub own_home: String,
}

/// `/dev` 바로 아래에서 쉘이 장치로 여는 이름인가. 나머지 이름은 루트 폴더 안의 보통 파일이다.
fn is_device(name: &str) -> bool {
    matches!(name, "stdin" | "stdout" | "stderr" | "fd")
        || super::devices::names().any(|device| device == name)
}

impl Mounts {
    /// `/home`이 루트 폴더 안에 있는가: 그 안에 쉘을 쓰는 사람의 홈(Windows 프로필)만 따로 끼워 보인다.
    /// 루트 폴더가 없으면 예전처럼 `/home`이 프로필들의 폴더(`C:/Users`)다.
    pub fn keeps_homes(&self) -> bool {
        !self.root.is_empty() && !self.home.is_empty() && !self.own_home.is_empty()
    }

    /// `/usr/bin`(과 `/bin`)이면, 도구 폴더와 함께 보여 줄 루트 폴더 쪽 `usr/bin`의 실제 경로.
    pub fn overlay(&self, path: &str) -> Option<String> {
        if self.tool_names.is_empty() || self.root.is_empty() || self.tools.is_empty() {
            return None;
        }
        (is_virtual(path) && self.to_windows(path) == self.tools)
            .then(|| format!("{}/usr/bin", self.root))
    }

    /// 쉘이 스스로 가진 명령의 이름인가 (도구들과 `sh`, `bash`, `zacosh`).
    pub fn names_tool(&self, name: &str) -> bool {
        self.tool_names.iter().any(|tool| tool == name)
    }

    /// `/usr/bin/name`이 도구 폴더의 것인가.
    fn is_tool(&self, name: &str) -> bool {
        if self.tool_names.is_empty() || self.root.is_empty() {
            return true;
        }
        let name = name.to_ascii_lowercase();
        let name = name.strip_suffix(".exe").unwrap_or(&name);
        self.tool_names.iter().any(|tool| tool == name)
    }
}

static MOUNTS: OnceLock<Mounts> = OnceLock::new();

/// 프로세스가 쓸 배치를 정한다. 쉘이 시작할 때 한 번 부른다. 이미 정해져 있으면 바꾸지 않는다.
pub fn install(mounts: Mounts) {
    let _ = MOUNTS.set(mounts);
}

/// 프로세스의 배치. 정한 적이 없으면 드라이브(`/c/…`)만 아는 배치다.
pub fn mounts() -> &'static Mounts {
    static BARE: Mounts = Mounts {
        home: String::new(),
        temp: String::new(),
        tools: String::new(),
        root: String::new(),
        tool_names: Vec::new(),
        user: String::new(),
        own_home: String::new(),
    };
    MOUNTS.get().unwrap_or(&BARE)
}

/// Windows가 파일 이름에 받지 않는 글자인가 (`"` `*` `:` `<` `>` `?` `|`와 제어 문자).
fn is_forbidden(c: char) -> bool {
    matches!(c, '"' | '*' | ':' | '<' | '>' | '?' | '|') || ('\u{1}'..='\u{1f}').contains(&c)
}

/// 가상 경로의 이름 하나를 Windows에 둘 이름으로 바꾼다.
///
/// Windows가 받지 않는 글자는 유니코드의 사용자 영역(U+F000 + 글자)으로 옮긴다. WSL과 Cygwin이 쓰는 방식과 같아서
/// 그쪽에서 만든 파일과도 이름이 맞는다. 끝의 점과 빈칸도 Windows가 잘라 버리므로 옮긴다.
pub fn stored_name(name: &str) -> String {
    if name == "." || name == ".." {
        return name.to_string();
    }
    let shift = |c: char| char::from_u32(0xF000 + c as u32).unwrap_or(c);
    let last = name.chars().count().saturating_sub(1);
    name.chars()
        .enumerate()
        .map(|(index, c)| {
            if is_forbidden(c) || (index == last && matches!(c, '.' | ' ')) {
                shift(c)
            } else {
                c
            }
        })
        .collect()
}

/// [`stored_name`]의 반대: Windows에 있는 이름을 쉘 안에서 보일 이름으로 바꾼다.
pub fn shown_name(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '\u{f001}'..='\u{f07f}' => char::from_u32(c as u32 - 0xF000).unwrap_or(c),
            _ => c,
        })
        .collect()
}

fn is_separator(byte: u8) -> bool {
    byte == b'/' || byte == b'\\'
}

/// `C:` 로 시작하는가.
pub fn has_drive(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// `//server/share`처럼 구분자 둘로 시작하는가.
fn is_unc(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && is_separator(bytes[0]) && is_separator(bytes[1])
}

/// 구분자 하나로 시작하는 가상 절대 경로인가.
pub fn is_virtual(path: &str) -> bool {
    path.as_bytes().first().is_some_and(|byte| *byte == b'/') && !is_unc(path)
}

/// 가상 경로든 Windows 경로든 절대 경로인가.
pub fn is_absolute(path: &str) -> bool {
    is_virtual(path)
        || is_unc(path)
        || (has_drive(path) && path.len() > 2 && is_separator(path.as_bytes()[2]))
}

/// 같은 파일을 Windows가 받는 여러 꼴 가운데 어떻게 적었는가. 권한은 폴더마다 경로를 따라가며 보므로, 가상 경로로 바꿀
/// 수 있는 것은 먼저 바꾼다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spelling<'p> {
    /// 가상 경로나 보통의 Windows 경로(`C:/…`).
    Ordinary(Cow<'p, str>),
    /// 이 컴퓨터의 공유 폴더이거나 어느 컴퓨터의 관리용 공유(`//컴퓨터/c$`). 드라이브의 어디인지는 모르지만 폴더마다
    /// 적힌 권한은 볼 수 있다.
    Share(String),
    /// 다른 컴퓨터의 공유와 디스크가 아닌 장치.
    Elsewhere,
    /// 이 컴퓨터의 디스크를 가리키지만 어느 폴더인지 글자로 알 수 없다 (`//?/Volume{…}/x`).
    Hidden,
}

static HOST_NAME: OnceLock<fn() -> Option<String>> = OnceLock::new();

/// 이 컴퓨터의 이름을 아는 길을 잇는다. `//이름/c$`이 자기 드라이브임을 알아보는 데 쓴다.
pub fn install_host_name(name: fn() -> Option<String>) {
    let _ = HOST_NAME.set(name);
}

/// 네트워크 경로의 컴퓨터가 이 컴퓨터인가.
fn is_this_computer(server: &str) -> bool {
    static NAME: OnceLock<String> = OnceLock::new();
    let server = server.to_lowercase();
    let server = server.trim_end_matches('.');
    if server == "localhost" || server.starts_with("127.") || server == "--1.ipv6-literal.net" {
        return true;
    }
    let own = NAME.get_or_init(|| {
        let name = HOST_NAME.get().and_then(|name| name());
        name.unwrap_or_default().to_lowercase()
    });
    // NetBIOS의 이름은 15글자까지다. 뒤에 도메인을 붙여 적기도 한다.
    let first = server.split('.').next().unwrap_or_default();
    !own.is_empty() && (first == own || own.chars().take(15).eq(first.chars()))
}

/// Windows 꼴 경로의 이름들에서 Windows가 보지 않는 것을 뺀다: 끝의 점과 빈칸, `:` 뒤의 스트림 이름
/// (`own::$DATA`는 `own`이다). `from` 앞의 드라이브 이름은 그대로 둔다.
fn without_extras(path: &str, from: usize) -> Cow<'_, str> {
    let plain = |name: &str| {
        matches!(name, "." | "..") || !name.contains(':') && !name.ends_with(['.', ' '])
    };
    let (head, rest) = path.split_at(from);
    if rest.split(['/', '\\']).all(plain) {
        return path.into();
    }
    let names: Vec<&str> = rest
        .split(['/', '\\'])
        .map(|name| {
            if matches!(name, "." | "..") {
                return name;
            }
            let name = name.split(':').next().unwrap_or_default();
            name.trim_end_matches(['.', ' '])
        })
        .collect();
    format!("{head}{}", names.join("/")).into()
}

/// 경로를 어떻게 적었는지 가린다. 파일 시스템은 보지 않는다.
pub fn spelling(path: &str) -> Spelling<'_> {
    if has_drive(path) {
        return Spelling::Ordinary(without_extras(path, 2));
    }
    // 거의 모든 경로는 여기서 돌아간다.
    if !is_unc(path) {
        return Spelling::Ordinary(path.into());
    }
    let text = path.replace('\\', "/");
    let rest = text.trim_start_matches('/');
    let Some(device) = rest.strip_prefix("?/").or_else(|| rest.strip_prefix("./")) else {
        return shared(rest);
    };
    let device = device.trim_start_matches('/');
    let lower = device.to_lowercase();
    if has_drive(device) && device[2..].starts_with('/') {
        // 이 꼴은 이름 끝의 점과 빈칸까지 그대로 읽히기도 한다. 어느 파일인지 모른다.
        let literal = |name: &str| !matches!(name, "." | "..") && name.ends_with(['.', ' ']);
        return if device.split('/').any(literal) {
            Spelling::Hidden
        } else {
            Spelling::Ordinary(without_extras(device, 2).into_owned().into())
        };
    }
    if lower.starts_with("unc/") {
        return shared(&device[4..]);
    }
    const PLAIN_DEVICES: [&str; 7] = ["nul", "con", "conin$", "conout$", "aux", "prn", "pipe"];
    let first = lower.split('/').next().unwrap_or_default();
    let port = |name: &str| {
        ["com", "lpt"].iter().any(|kind| {
            name.strip_prefix(kind).is_some_and(|number| {
                !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())
            })
        })
    };
    if PLAIN_DEVICES.contains(&first) || first == "mailslot" || port(first) {
        Spelling::Elsewhere
    } else {
        Spelling::Hidden
    }
}

/// `컴퓨터/공유/…`.
fn shared(rest: &str) -> Spelling<'static> {
    let mut names = rest.splitn(3, '/');
    let server = names.next().unwrap_or_default();
    let share = names.next().unwrap_or_default();
    let inside = names.next().unwrap_or_default();
    let own = is_this_computer(server);
    let drive = share
        .strip_suffix('$')
        .filter(|drive| drive.len() == 1 && drive.as_bytes()[0].is_ascii_alphabetic());
    let clean = without_extras(inside, 0);
    match drive {
        Some(drive) if own => Spelling::Ordinary(format!("{drive}:/{clean}").into()),
        _ if drive.is_some() || share.eq_ignore_ascii_case("admin$") || own => {
            if matches!(
                share.to_lowercase().as_str(),
                "pipe" | "ipc$" | "mailslot" | ""
            ) {
                return Spelling::Elsewhere;
            }
            Spelling::Share(format!("//{server}/{share}/{clean}"))
        }
        _ => Spelling::Elsewhere,
    }
}

/// 대소문자를 가리지 않고 `prefix`가 `path`의 앞쪽 경로 요소들이면 그 뒤의 나머지를 돌려준다.
/// 나머지는 비었거나 `/`로 시작한다.
fn strip_folder<'p>(path: &'p str, prefix: &str) -> Option<&'p str> {
    if prefix.is_empty() || path.len() < prefix.len() || !path.is_char_boundary(prefix.len()) {
        return None;
    }
    let (head, rest) = path.split_at(prefix.len());
    let same = head
        .chars()
        .map(|c| c.to_lowercase().to_string())
        .eq(prefix.chars().map(|c| c.to_lowercase().to_string()));
    (same && (rest.is_empty() || rest.starts_with('/'))).then_some(rest)
}

impl Mounts {
    /// 가상 경로를 Windows 경로로 바꾼다. 구분자는 `/`다. 가상 절대 경로가 아니면 그대로 돌려준다.
    pub fn to_windows(&self, path: &str) -> String {
        if !is_virtual(path) {
            return path.to_string();
        }
        let path = path.replace('\\', "/");
        // `.`과 `..`은 글자 그대로 접는다. 가상 뿌리를 넘나드는 `/tmp/../etc`를 바르게 풀기 위해서다.
        let mut folded: Vec<&str> = Vec::new();
        for part in path.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    folded.pop();
                }
                _ => folded.push(part),
            }
        }
        // 장치 이름(`/dev/…`)은 그대로 두고, 나머지는 Windows가 받는 이름으로 바꾼다.
        let stored: Vec<String> = folded.iter().map(|part| stored_name(part)).collect();
        // `/dev` 안의 다른 이름(`/dev/shm/a:b`)은 보통 파일이므로 바꾼다.
        let device = folded.first() == Some(&"dev")
            && (self.root.is_empty() || folded.get(1).is_some_and(|name| is_device(name)));
        if !device {
            folded = stored.iter().map(String::as_str).collect();
        }
        let Some((first, rest)) = folded.split_first() else {
            return self.root.clone();
        };
        let (mut first, mut rest) = (*first, rest.to_vec());
        // Linux 배포판에서 이 넷은 `/usr` 아래를 가리키는 링크다.
        if matches!(first, "bin" | "sbin" | "lib" | "lib64")
            && (first != "bin" || !self.tools.is_empty())
            && (first == "bin" || !self.root.is_empty())
        {
            rest.insert(0, first);
            first = "usr";
        }
        let join = |base: &str, rest: &[&str]| {
            if rest.is_empty() {
                base.to_string()
            } else {
                format!("{base}/{}", rest.join("/"))
            }
        };
        let drive = |name: &str, rest: &[&str]| -> Option<String> {
            let letter = name.chars().next().filter(|c| c.is_ascii_alphabetic())?;
            (name.len() == 1)
                .then(|| format!("{}:/{}", letter.to_ascii_uppercase(), rest.join("/")))
        };
        if let Some(found) = drive(first, &rest) {
            return found;
        }
        match first {
            "mnt" => {
                if let Some(found) = rest.first().and_then(|name| drive(name, &rest[1..])) {
                    return found;
                }
            }
            // 쉘을 쓰는 사람의 홈만 Windows 프로필이다. `/home` 자체와 다른 사용자(`useradd`로 만든)의 홈은
            // 루트 폴더 안에 있다.
            "home"
                if !self.home.is_empty()
                    && (!self.keeps_homes()
                        || rest
                            .first()
                            .is_some_and(|name| name.eq_ignore_ascii_case(&self.own_home))) =>
            {
                return join(&self.home, &rest);
            }
            "tmp" if !self.temp.is_empty() => return join(&self.temp, &rest),
            "usr"
                if !self.tools.is_empty()
                    && rest.first() == Some(&"bin")
                    && rest.get(1).is_none_or(|name| self.is_tool(name)) =>
            {
                // 쉘의 도구는 `.exe`로 놓여 있다. Linux에서처럼 확장자 없는 이름으로도 가리킬 수 있다.
                if let [_, name] = rest.as_slice()
                    && self.tool_names.iter().any(|tool| tool == name)
                {
                    return format!("{}/{name}.exe", self.tools);
                }
                return join(&self.tools, &rest[1..]);
            }
            "dev" => {
                // 장치 이름은 여는 쪽이 따로 다룬다. 흔한 것만 Windows 이름으로 바꾼다.
                if rest == ["null"] {
                    return "NUL".to_string();
                }
                // `/dev` 자체와 그 안의 폴더(`/dev/shm`)는 루트 폴더 안에 있다. 그래야 거기로 옮겨 가서도
                // 프로그램을 띄울 수 있다.
                let device = rest.first().is_some_and(|name| is_device(name));
                if device || self.root.is_empty() {
                    return path;
                }
            }
            _ => {}
        }
        if self.root.is_empty() {
            return path;
        }
        let mut all = vec![first];
        all.extend(rest);
        join(&self.root, &all)
    }

    /// Windows 절대 경로를 가상 경로로 바꾼다. 가장 길게 맞는 뿌리를 쓴다.
    /// Windows 절대 경로가 아니거나 UNC 경로면 구분자만 `/`로 바꿔 돌려준다.
    pub fn to_virtual(&self, path: &str) -> String {
        let path = shown_name(&path.replace('\\', "/"));
        let path = path.strip_prefix("//?/").unwrap_or(&path).to_string();
        if !has_drive(&path) || path.len() < 3 || path.as_bytes()[2] != b'/' {
            return path;
        }
        let trimmed = if path.len() > 3 {
            path.trim_end_matches('/')
        } else {
            &path
        };
        let mut best: Option<(usize, String)> = None;
        let mut consider = |folder: &str, shown: &str| {
            if let Some(rest) = strip_folder(trimmed, folder)
                && best
                    .as_ref()
                    .is_none_or(|(length, _)| folder.len() > *length)
            {
                let rest = rest.trim_start_matches('/');
                let shown = match (shown, rest.is_empty()) {
                    ("/", _) => format!("/{rest}"),
                    (_, true) => shown.to_string(),
                    (_, false) => format!("{shown}/{rest}"),
                };
                best = Some((folder.len(), shown));
            }
        };
        consider(&self.root, "/");
        if self.keeps_homes() {
            consider(
                &format!("{}/{}", self.home, self.own_home),
                &format!("/home/{}", self.own_home),
            );
        } else {
            consider(&self.home, "/home");
        }
        consider(&self.temp, "/tmp");
        consider(&self.tools, "/usr/bin");
        if let Some((_, shown)) = best {
            return shown;
        }
        let letter = (trimmed.as_bytes()[0] as char).to_ascii_lowercase();
        let rest = trimmed[2..].trim_matches('/');
        if rest.is_empty() {
            format!("/{letter}")
        } else {
            format!("/{letter}/{rest}")
        }
    }

    /// 가상 뿌리 폴더가 품은 것으로 보여 줄 이름들 (`/`, `/usr`, `/mnt`). 그런 폴더가 아니면 `None`이다.
    ///
    /// `drives`는 지금 붙어 있는(비어 있지 않은) 드라이브 글자들이다.
    pub fn virtual_children(&self, path: &str, drives: &[char]) -> Option<Vec<String>> {
        if !is_virtual(path) {
            return None;
        }
        let mut parts: Vec<&str> = Vec::new();
        for part in path.split(['/', '\\']) {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                _ => parts.push(part),
            }
        }
        match parts.as_slice() {
            // 드라이브(`/c`)는 이름을 대면 열리지만 목록에는 없다: Linux의 최상위와 같아야 한다. `/mnt`에는 보인다.
            // 쉘의 루트가 있으면 다른 폴더들은 거기에 있다.
            [] => {
                let mut names = vec!["dev".to_string(), "proc".to_string(), "sys".to_string()];
                if !self.root.is_empty() {
                    names.extend((!self.temp.is_empty()).then(|| "tmp".to_string()));
                    return Some(names);
                }
                names.push("mnt".to_string());
                if !self.home.is_empty() {
                    names.push("home".to_string());
                }
                if !self.temp.is_empty() {
                    names.push("tmp".to_string());
                }
                if !self.tools.is_empty() {
                    names.push("bin".to_string());
                    names.push("usr".to_string());
                }
                Some(names)
            }
            ["mnt"] => Some(
                drives
                    .iter()
                    .map(|drive| drive.to_ascii_lowercase().to_string())
                    .collect(),
            ),
            ["home"] if self.keeps_homes() => Some(vec![self.own_home.clone()]),
            ["usr"] if !self.tools.is_empty() => Some(vec!["bin".to_string()]),
            ["dev"] => {
                // Linux 프로그램에 보이는 차례와 같게 (`find /dev`).
                let mut names: Vec<&str> = super::devices::names().collect();
                names.extend(["stderr", "stdin", "stdout"]);
                names.sort_unstable();
                names.insert(0, "fd");
                Some(names.into_iter().map(str::to_string).collect())
            }
            _ => None,
        }
    }

    /// `PATH`처럼 경로를 늘어놓은 값을 Windows 꼴(`;`로 구분)에서 가상 꼴(`:`로 구분)로 바꾼다.
    pub fn list_to_virtual(&self, list: &str) -> String {
        split_list(list)
            .iter()
            .map(|entry| self.to_virtual(entry))
            .collect::<Vec<_>>()
            .join(":")
    }

    /// 경로를 늘어놓은 값을 Windows 꼴(`;`로 구분, `\`로 적은 경로)로 바꾼다.
    pub fn list_to_windows(&self, list: &str) -> String {
        split_list(list)
            .iter()
            .map(|entry| self.to_windows(entry).replace('/', "\\"))
            .collect::<Vec<_>>()
            .join(";")
    }

    /// Windows 프로그램에 넘길 인자가 가상 경로면 Windows 경로(`\`로 적은 것)로 바꾼다.
    ///
    /// 인자 전체, 또는 `--이름=` 뒤가 가상 뿌리로 시작하는 절대 경로일 때만 바꾼다.
    /// `/c`, `/?`, `/all`처럼 Windows 프로그램의 옵션일 수 있는 것은 건드리지 않는다.
    pub fn argument_to_windows(&self, argument: &str) -> Option<String> {
        if let Some((name, value)) = argument.split_once('=')
            && name.starts_with('-')
            && !name.contains('/')
        {
            return self
                .path_argument(value)
                .map(|converted| format!("{name}={converted}"));
        }
        self.path_argument(argument)
    }

    /// Windows 프로그램에 넘길 인자들을 바꾼다. 첫 인자(프로그램 이름)는 그대로 둔다.
    pub fn arguments_to_windows(&self, arguments: &[String]) -> Vec<String> {
        arguments
            .iter()
            .enumerate()
            .map(
                |(index, argument)| match self.argument_to_windows(argument) {
                    Some(converted) if index > 0 => converted,
                    _ => argument.clone(),
                },
            )
            .collect()
    }

    /// Windows 프로그램에 넘길 환경 변수들을 바꾼다.
    ///
    /// `PATH`는 언제나 Windows 꼴(`;`로 구분)로 바꾼다. Windows가 프로그램과 DLL을 찾을 때 쓰기 때문이다.
    /// 그 밖의 변수는 값 전체가 가상 경로일 때만 바꾸며, `convert_values`가 거짓이면 그대로 둔다.
    pub fn environment_to_windows(
        &self,
        environment: &[(String, String)],
        convert_values: bool,
    ) -> Vec<(String, String)> {
        environment
            .iter()
            .map(|(name, value)| {
                let value = if name.eq_ignore_ascii_case("PATH") {
                    self.list_to_windows(value)
                } else if name == "HOME"
                    && self.home.is_empty()
                    && self.own_home_path().as_deref() == Some(value.trim_end_matches('/'))
                    && let Some((_, profile)) = environment
                        .iter()
                        .find(|(name, _)| name.eq_ignore_ascii_case("USERPROFILE"))
                {
                    // 쉘의 홈은 루트 폴더 안에 있다. Windows 프로그램(git 등)은 자기 설정을 Windows의 사용자
                    // 폴더에서 찾아야 하므로, 홈으로 그 폴더를 알려 준다.
                    profile.replace('/', "\\")
                } else if name == "HOME" || convert_values {
                    self.path_argument(value).unwrap_or_else(|| value.clone())
                } else {
                    value.clone()
                };
                (name.clone(), value)
            })
            .collect()
    }

    fn path_argument(&self, argument: &str) -> Option<String> {
        if !is_virtual(argument) || argument.contains(['\n', '\r']) {
            return None;
        }
        let mut parts = argument.split('/').filter(|part| !part.is_empty());
        let first = parts.next()?;
        let more = parts.next().is_some();
        let known = match first {
            // 드라이브는 그 아래의 이름까지 있어야 경로로 본다. `/c`는 `cmd /c`의 옵션일 수 있다.
            name if name.len() == 1 && name.as_bytes()[0].is_ascii_alphabetic() => more,
            "mnt" => more,
            "home" | "root" => !self.home.is_empty() || !self.root.is_empty(),
            "tmp" => !self.temp.is_empty(),
            "bin" | "usr" => !self.tools.is_empty() && more,
            "etc" | "opt" | "var" => !self.root.is_empty(),
            "dev" => argument == "/dev/null",
            _ => false,
        };
        known.then(|| self.to_windows(argument).replace('/', "\\"))
    }
}

/// 경로를 늘어놓은 값을 나눈다. `;`가 있으면 Windows 꼴로 보고 `;`로만 나눈다.
/// 아니면 `:`로 나누되 `C:/x`, `C:\x`의 `:`는 드라이브 표시로 보고 나누지 않는다.
pub fn split_list(list: &str) -> Vec<String> {
    if list.contains(';') {
        return list.split(';').map(str::to_string).collect();
    }
    let bytes = list.as_bytes();
    let mut entries = Vec::new();
    let mut start = 0;
    for (index, byte) in bytes.iter().enumerate() {
        if *byte != b':' {
            continue;
        }
        let drive = index == start + 1
            && bytes[start].is_ascii_alphabetic()
            && bytes.get(index + 1).is_some_and(|next| is_separator(*next));
        if drive {
            continue;
        }
        entries.push(list[start..index].to_string());
        start = index + 1;
    }
    entries.push(list[start..].to_string());
    entries
}

/// 경로를 늘어놓은 값이 Windows 꼴인가: `;`로 나누었거나, `/`로 시작하는 것 없이 드라이브로 시작하는 것만 있다.
pub fn is_windows_list(list: &str) -> bool {
    if list.contains(';') {
        return true;
    }
    let entries = split_list(list);
    entries.iter().any(|entry| has_drive(entry))
        && !entries.iter().any(|entry| entry.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_of_windows_is_told_from_a_list_of_the_shell() {
        for list in ["C:\\a;C:\\b", "C:\\a", "C:/a", "/usr/bin;C:\\a"] {
            assert!(is_windows_list(list), "{list}");
        }
        for list in [
            "/usr/bin:/c/a",
            "/usr/bin",
            "/usr/bin:C:/a",
            ".:/usr/bin",
            "bin",
            "",
        ] {
            assert!(!is_windows_list(list), "{list}");
        }
    }

    fn mounts() -> Mounts {
        Mounts {
            home: "C:/Users".to_string(),
            temp: "C:/Users/me/AppData/Local/Temp".to_string(),
            tools: "D:/apps/zacosh/bin".to_string(),
            root: "C:/Users/me/AppData/Local/zacosh/root".to_string(),
            tool_names: Vec::new(),
            user: "me".to_string(),
            own_home: "me".to_string(),
        }
    }

    #[test]
    fn names_windows_refuses_are_stored_under_other_characters() {
        let m = mounts();
        let root = "C:/Users/me/AppData/Local/zacosh/root";
        assert_eq!(stored_name("a:b?.txt"), "a\u{f03a}b\u{f03f}.txt");
        assert_eq!(stored_name("ends."), "ends\u{f02e}");
        assert_eq!(stored_name("ends "), "ends\u{f020}");
        assert_eq!(stored_name(".."), "..");
        assert_eq!(stored_name("plain.name"), "plain.name");
        assert_eq!(shown_name(&stored_name("x<y>|\"*\t.")), "x<y>|\"*\t.");
        assert_eq!(
            m.to_windows("/usr/share/man/std::string.3"),
            format!("{root}/usr/share/man/std\u{f03a}\u{f03a}string.3")
        );
        assert_eq!(m.to_windows("/c/dir/what?"), "C:/dir/what\u{f03f}");
        assert_eq!(m.to_virtual("C:/dir/what\u{f03f}"), "/c/dir/what?");
        // Windows 꼴로 적은 경로와 장치 이름은 건드리지 않는다.
        assert_eq!(m.to_windows("C:/dir/x"), "C:/dir/x");
        assert_eq!(m.to_windows("/dev/null"), "NUL");
    }

    #[test]
    fn installed_programs_share_usr_bin_with_the_tools() {
        let mut m = mounts();
        m.tool_names = vec!["ls".to_string(), "sh".to_string()];
        let root = "C:/Users/me/AppData/Local/zacosh/root";
        assert_eq!(m.to_windows("/usr/bin"), "D:/apps/zacosh/bin");
        assert_eq!(m.to_windows("/usr/bin/ls"), "D:/apps/zacosh/bin/ls.exe");
        assert_eq!(m.to_windows("/bin/LS.EXE"), "D:/apps/zacosh/bin/LS.EXE");
        assert_eq!(m.to_windows("/bin/sh"), "D:/apps/zacosh/bin/sh.exe");
        assert_eq!(
            m.to_windows("/usr/bin/python3"),
            format!("{root}/usr/bin/python3")
        );
        assert_eq!(
            m.to_windows("/bin/python3"),
            format!("{root}/usr/bin/python3")
        );
        assert_eq!(
            m.to_virtual(&format!("{root}/usr/bin/python3")),
            "/usr/bin/python3"
        );
        // Linux 배포판처럼 이 폴더들은 `/usr` 아래를 가리킨다.
        assert_eq!(
            m.to_windows("/lib64/ld-linux-x86-64.so.2"),
            format!("{root}/usr/lib64/ld-linux-x86-64.so.2")
        );
        assert_eq!(m.to_windows("/lib/x"), format!("{root}/usr/lib/x"));
        assert_eq!(m.to_windows("/sbin"), format!("{root}/usr/sbin"));
        assert_eq!(
            m.to_windows("/usr/lib64/libc.so.6"),
            format!("{root}/usr/lib64/libc.so.6")
        );
    }

    #[test]
    fn virtual_paths_map_to_windows() {
        let m = mounts();
        assert_eq!(m.to_windows("/c/Users/me"), "C:/Users/me");
        assert_eq!(m.to_windows("/c"), "C:/");
        assert_eq!(m.to_windows("/D/x"), "D:/x");
        assert_eq!(m.to_windows("/mnt/e/data"), "E:/data");
        assert_eq!(m.to_windows("/home/me/a b"), "C:/Users/me/a b");
        assert_eq!(
            m.to_windows("/home"),
            "C:/Users/me/AppData/Local/zacosh/root/home"
        );
        assert_eq!(
            m.to_windows("/home/bob/x"),
            "C:/Users/me/AppData/Local/zacosh/root/home/bob/x"
        );
        assert_eq!(
            m.to_windows("/tmp/x.txt"),
            "C:/Users/me/AppData/Local/Temp/x.txt"
        );
        assert_eq!(m.to_windows("/bin/ls.exe"), "D:/apps/zacosh/bin/ls.exe");
        assert_eq!(m.to_windows("/usr/bin/env"), "D:/apps/zacosh/bin/env");
        assert_eq!(
            m.to_windows("/etc/profile"),
            "C:/Users/me/AppData/Local/zacosh/root/etc/profile"
        );
        assert_eq!(
            m.to_windows("/usr/local"),
            "C:/Users/me/AppData/Local/zacosh/root/usr/local"
        );
        assert_eq!(m.to_windows("/"), "C:/Users/me/AppData/Local/zacosh/root");
        assert_eq!(m.to_windows("/dev/null"), "NUL");
        assert_eq!(
            m.to_windows("/tmp/../etc/./x"),
            "C:/Users/me/AppData/Local/zacosh/root/etc/x"
        );
        assert_eq!(m.to_windows("/c/a/../b/"), "C:/b");
        assert_eq!(
            m.to_windows("/../.."),
            "C:/Users/me/AppData/Local/zacosh/root"
        );
    }

    #[test]
    fn windows_and_relative_paths_pass_through() {
        let m = mounts();
        assert_eq!(m.to_windows("C:/x"), "C:/x");
        assert_eq!(m.to_windows("C:\\x"), "C:\\x");
        assert_eq!(m.to_windows("//server/share/x"), "//server/share/x");
        assert_eq!(m.to_windows("relative/x"), "relative/x");
        assert_eq!(m.to_windows(""), "");
    }

    #[test]
    fn windows_paths_show_the_longest_matching_root() {
        let m = mounts();
        assert_eq!(m.to_virtual("C:\\Users\\me\\Projects"), "/home/me/Projects");
        assert_eq!(m.to_virtual("c:/users/ME"), "/home/me");
        assert_eq!(
            m.to_virtual("C:/Users/me/AppData/Local/zacosh/root/home/bob"),
            "/home/bob"
        );
        assert_eq!(m.to_virtual("C:/Users"), "/c/Users");
        assert_eq!(m.to_virtual("C:/Users/me/AppData/Local/Temp/a"), "/tmp/a");
        assert_eq!(
            m.to_virtual("C:/Users/me/AppData/Local/zacosh/root/etc"),
            "/etc"
        );
        assert_eq!(m.to_virtual("C:/Users/me/AppData/Local/zacosh/root"), "/");
        assert_eq!(m.to_virtual("D:/apps/zacosh/bin/ls.exe"), "/usr/bin/ls.exe");
        assert_eq!(m.to_virtual("C:/Windows/System32"), "/c/Windows/System32");
        assert_eq!(m.to_virtual("C:/"), "/c");
        assert_eq!(m.to_virtual("D:\\"), "/d");
        assert_eq!(m.to_virtual("C:/Usersx"), "/c/Usersx");
        assert_eq!(m.to_virtual("\\\\server\\share\\x"), "//server/share/x");
        assert_eq!(m.to_virtual("relative\\x"), "relative/x");
        assert_eq!(m.to_virtual("/home/me"), "/home/me");
    }

    #[test]
    fn paths_survive_a_round_trip() {
        let m = mounts();
        for path in [
            "/home/me/x",
            "/tmp/a/b",
            "/c/Windows",
            "/etc/profile",
            "/usr/bin/ls.exe",
            "/d",
        ] {
            assert_eq!(m.to_virtual(&m.to_windows(path)), path);
        }
    }

    #[test]
    fn path_lists_change_separators() {
        let m = mounts();
        assert_eq!(
            m.list_to_virtual("C:\\Windows;C:\\Users\\me\\bin;D:\\apps\\zacosh\\bin"),
            "/c/Windows:/home/me/bin:/usr/bin"
        );
        assert_eq!(
            m.list_to_windows("/c/Windows:/home/me/bin:C:/x:relative"),
            "C:\\Windows;C:\\Users\\me\\bin;C:\\x;relative"
        );
        assert_eq!(split_list("C:/a:D:\\b:/c/x"), ["C:/a", "D:\\b", "/c/x"]);
        assert_eq!(split_list("a;b:c"), ["a", "b:c"]);
        assert_eq!(split_list(""), [""]);
    }

    #[test]
    fn only_real_looking_paths_are_converted_for_windows_programs() {
        let m = mounts();
        let convert = |argument: &str| m.argument_to_windows(argument);
        assert_eq!(
            convert("/home/me/x.txt").as_deref(),
            Some("C:\\Users\\me\\x.txt")
        );
        assert_eq!(convert("/c/Users").as_deref(), Some("C:\\Users"));
        assert_eq!(
            convert("/tmp").as_deref(),
            Some("C:\\Users\\me\\AppData\\Local\\Temp")
        );
        assert_eq!(
            convert("--out=/tmp/a").as_deref(),
            Some("--out=C:\\Users\\me\\AppData\\Local\\Temp\\a")
        );
        assert_eq!(convert("/dev/null").as_deref(), Some("NUL"));
        // Windows 프로그램의 옵션일 수 있는 것.
        assert_eq!(convert("/c"), None);
        assert_eq!(convert("/?"), None);
        assert_eq!(convert("/all"), None);
        assert_eq!(convert("/api/v1/users"), None);
        assert_eq!(convert("relative/home"), None);
        assert_eq!(convert("C:/x"), None);
        assert_eq!(convert("//server/share"), None);
        assert_eq!(convert("s/a/b/"), None);
    }

    #[test]
    fn environments_for_windows_programs() {
        let m = mounts();
        let environment: Vec<(String, String)> = [
            ("Path", "/usr/bin:/c/Windows"),
            ("HOME", "/home/me"),
            ("TMPDIR", "/tmp"),
            ("URL", "/api/v1"),
        ]
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .to_vec();
        let value = |list: &[(String, String)], name: &str| {
            list.iter().find(|(n, _)| n == name).unwrap().1.clone()
        };
        let converted = m.environment_to_windows(&environment, true);
        assert_eq!(
            value(&converted, "Path"),
            "D:\\apps\\zacosh\\bin;C:\\Windows"
        );
        assert_eq!(value(&converted, "HOME"), "C:\\Users\\me");
        assert_eq!(
            value(&converted, "TMPDIR"),
            "C:\\Users\\me\\AppData\\Local\\Temp"
        );
        assert_eq!(value(&converted, "URL"), "/api/v1");
        let kept = m.environment_to_windows(&environment, false);
        assert_eq!(value(&kept, "Path"), "D:\\apps\\zacosh\\bin;C:\\Windows");
        assert_eq!(value(&kept, "HOME"), "C:\\Users\\me");
        assert_eq!(value(&kept, "TMPDIR"), "/tmp");
        let arguments = ["/c/x".to_string(), "/c/x".to_string(), "-n".to_string()];
        assert_eq!(m.arguments_to_windows(&arguments), ["/c/x", "C:\\x", "-n"]);
    }

    #[test]
    fn virtual_folders_list_their_roots() {
        let m = mounts();
        let root = m.virtual_children("/", &['C', 'D']).unwrap();
        // 나머지(`home`, `usr`)는 루트 폴더에 정말로 있다.
        assert_eq!(root, ["dev", "proc", "sys", "tmp"]);
        let bare = Mounts {
            root: String::new(),
            ..mounts()
        };
        let root = bare.virtual_children("/", &['C', 'D']).unwrap();
        for name in ["home", "tmp", "bin", "usr", "mnt", "dev"] {
            assert!(root.contains(&name.to_string()), "{name}");
        }
        assert!(!root.contains(&"c".to_string()));
        assert_eq!(m.virtual_children("/mnt", &['C']).unwrap(), ["c"]);
        assert_eq!(m.virtual_children("/./mnt/x/..", &['C']).unwrap(), ["c"]);
        assert_eq!(m.virtual_children("/usr", &[]).unwrap(), ["bin"]);
        assert_eq!(m.virtual_children("/home", &[]).unwrap(), ["me"]);
        assert!(m.virtual_children("C:/", &[]).is_none());
    }
}
