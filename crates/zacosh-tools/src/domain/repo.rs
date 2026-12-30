//! 패키지 저장소: 설정 파일, 목록(`repomd.xml`, `primary.xml`), 의존성 풀이.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::{self, BufRead, Read, Write};

use super::rpm::compare_versions;
use super::xml::{Event, Reader};

fn corrupt(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("repository: {what}"))
}

// ---- 판과 조건 ----

/// 판: epoch, 판, 릴리스.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Evr {
    pub epoch: u64,
    pub version: String,
    pub release: String,
}

impl Evr {
    pub fn new(epoch: u64, version: &str, release: &str) -> Self {
        Self {
            epoch,
            version: version.to_string(),
            release: release.to_string(),
        }
    }

    /// `[epoch:]판[-릴리스]`.
    pub fn parse(text: &str) -> Self {
        let (epoch, rest) = match text.split_once(':') {
            Some((epoch, rest)) if epoch.bytes().all(|byte| byte.is_ascii_digit()) => {
                (epoch.parse().unwrap_or(0), rest)
            }
            _ => (0, text),
        };
        let (version, release) = rest.rsplit_once('-').unwrap_or((rest, ""));
        Self::new(epoch, version, release)
    }

    /// 견준다. 한쪽에 릴리스가 없으면 릴리스는 보지 않는다 (`>= 1.2`는 `1.2-5`에 맞는다).
    pub fn compare(&self, other: &Self) -> Ordering {
        self.epoch
            .cmp(&other.epoch)
            .then_with(|| compare_versions(&self.version, &other.version))
            .then_with(|| {
                if self.release.is_empty() || other.release.is_empty() {
                    Ordering::Equal
                } else {
                    compare_versions(&self.release, &other.release)
                }
            })
    }
}

impl fmt::Display for Evr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.epoch != 0 {
            write!(f, "{}:", self.epoch)?;
        }
        write!(f, "{}", self.version)?;
        if !self.release.is_empty() {
            write!(f, "-{}", self.release)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation {
    Less,
    LessEqual,
    Equal,
    GreaterEqual,
    Greater,
}

impl Relation {
    fn from_flags(flags: &str) -> Option<Self> {
        Some(match flags {
            "LT" => Self::Less,
            "LE" => Self::LessEqual,
            "EQ" => Self::Equal,
            "GE" => Self::GreaterEqual,
            "GT" => Self::Greater,
            _ => return None,
        })
    }

    fn flags(self) -> &'static str {
        match self {
            Self::Less => "LT",
            Self::LessEqual => "LE",
            Self::Equal => "EQ",
            Self::GreaterEqual => "GE",
            Self::Greater => "GT",
        }
    }

    fn sign(self) -> &'static str {
        match self {
            Self::Less => "<",
            Self::LessEqual => "<=",
            Self::Equal => "=",
            Self::GreaterEqual => ">=",
            Self::Greater => ">",
        }
    }

    fn allows(self, order: Ordering) -> bool {
        match self {
            Self::Less => order.is_lt(),
            Self::LessEqual => order.is_le(),
            Self::Equal => order.is_eq(),
            Self::GreaterEqual => order.is_ge(),
            Self::Greater => order.is_gt(),
        }
    }
}

/// 패키지가 내놓거나 필요로 하는 것: 이름과, 있으면 판 조건.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capability {
    pub name: String,
    pub relation: Option<(Relation, Evr)>,
}

impl Capability {
    pub fn named(name: &str) -> Self {
        Self {
            name: name.to_string(),
            relation: None,
        }
    }

    pub fn exactly(name: &str, evr: Evr) -> Self {
        Self {
            name: name.to_string(),
            relation: Some((Relation::Equal, evr)),
        }
    }

    /// 패키지 머리에 적힌 의존성: 이름, 비교 깃발(`RPMSENSE_LESS` 2, `GREATER` 4, `EQUAL` 8), 판.
    pub fn from_header(name: &str, flags: u64, version: &str) -> Self {
        let relation = match flags & 0xE {
            2 => Some(Relation::Less),
            10 => Some(Relation::LessEqual),
            8 => Some(Relation::Equal),
            12 => Some(Relation::GreaterEqual),
            4 => Some(Relation::Greater),
            _ => None,
        };
        // `rpmlib(…)`은 rpm 자신의 기능이고, 괄호로 시작하는 것은 조건부 의존성이다. 이름으로만 다룬다.
        match relation {
            Some(relation)
                if !version.is_empty()
                    && !name.starts_with("rpmlib(")
                    && !name.starts_with('(') =>
            {
                Self {
                    name: name.to_string(),
                    relation: Some((relation, Evr::parse(version))),
                }
            }
            _ => Self::named(name),
        }
    }

    /// `provided`가 이 요구를 채우는가.
    pub fn satisfied_by(&self, provided: &Self) -> bool {
        if self.name != provided.name {
            return false;
        }
        match (&self.relation, &provided.relation) {
            (Some((wanted, need)), Some((Relation::Equal, have))) => {
                wanted.allows(have.compare(need))
            }
            // 판을 적지 않은 쪽이 있으면 이름만 본다.
            _ => true,
        }
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.name)?;
        if let Some((relation, evr)) = &self.relation {
            write!(f, " {} {evr}", relation.sign())?;
        }
        Ok(())
    }
}

/// 괄호로 묶은 조건부 의존성 (`(A if B)`, `(A or B)`). rpm 4.13부터 있다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rich {
    Plain(Capability),
    And(Box<Rich>, Box<Rich>),
    Or(Box<Rich>, Box<Rich>),
    /// `A if B [else C]`: B가 있으면 A가, 없으면 C가 필요하다.
    If(Box<Rich>, Box<Rich>, Option<Box<Rich>>),
    /// `A unless B [else C]`: B가 없으면 A가, 있으면 C가 필요하다.
    Unless(Box<Rich>, Box<Rich>, Option<Box<Rich>>),
}

impl Rich {
    /// 의존성의 이름 칸에 적힌 글을 읽는다. 괄호로 시작하지 않으면 보통의 의존성이다.
    pub fn parse(text: &str) -> Option<Self> {
        if !text.starts_with('(') {
            return None;
        }
        // 낱말로 나눈다. 묶음을 여닫는 괄호는 따로 떼고, 이름에 든 괄호(`libc.so.6()(64bit)`)는 그대로 둔다.
        let mut tokens: Vec<String> = Vec::new();
        for word in text.split_whitespace() {
            let mut word = word;
            while let Some(rest) = word.strip_prefix('(') {
                tokens.push("(".to_string());
                word = rest;
            }
            let mut closing = 0;
            while word.matches(')').count() > word.matches('(').count() {
                word = &word[..word.len() - 1];
                closing += 1;
            }
            if !word.is_empty() {
                tokens.push(word.to_string());
            }
            tokens.extend(std::iter::repeat_n(")".to_string(), closing));
        }
        let mut at = 0;
        let found = Self::group(&tokens, &mut at)?;
        (at == tokens.len()).then_some(found)
    }

    fn is_operator(word: &str) -> bool {
        matches!(
            word,
            "and" | "or" | "if" | "unless" | "else" | "with" | "without"
        )
    }

    fn term(tokens: &[String], at: &mut usize) -> Option<Self> {
        if tokens.get(*at)? == "(" {
            return Self::group(tokens, at);
        }
        let start = *at;
        while tokens
            .get(*at)
            .is_some_and(|word| word != ")" && !Self::is_operator(word))
        {
            *at += 1;
        }
        let words = &tokens[start..*at];
        let relation = match words {
            [_] => None,
            [_, sign, evr] => {
                let relation = match sign.as_str() {
                    "<" => Relation::Less,
                    "<=" => Relation::LessEqual,
                    "=" | "==" => Relation::Equal,
                    ">=" => Relation::GreaterEqual,
                    ">" => Relation::Greater,
                    _ => return None,
                };
                Some((relation, Evr::parse(evr)))
            }
            _ => return None,
        };
        Some(Self::Plain(Capability {
            name: words[0].clone(),
            relation,
        }))
    }

    fn group(tokens: &[String], at: &mut usize) -> Option<Self> {
        if tokens.get(*at)? != "(" {
            return None;
        }
        *at += 1;
        let mut left = Self::term(tokens, at)?;
        loop {
            let operator = tokens.get(*at)?.clone();
            *at += 1;
            if operator == ")" {
                return Some(left);
            }
            let right = Self::term(tokens, at)?;
            left = match operator.as_str() {
                "and" => Self::And(Box::new(left), Box::new(right)),
                "or" => Self::Or(Box::new(left), Box::new(right)),
                // `with`와 `without`은 같은 패키지가 둘 다 채우라는 뜻이다. 앞의 것만 본다.
                "with" | "without" => left,
                "if" | "unless" => {
                    let otherwise = if tokens.get(*at).is_some_and(|word| word == "else") {
                        *at += 1;
                        Some(Box::new(Self::term(tokens, at)?))
                    } else {
                        None
                    };
                    if operator == "if" {
                        Self::If(Box::new(left), Box::new(right), otherwise)
                    } else {
                        Self::Unless(Box::new(left), Box::new(right), otherwise)
                    }
                }
                _ => return None,
            };
        }
    }

    /// 아직 채워지지 않아 더 설치해야 하는 것들. `met`은 지금 그 요구가 채워져 있는지 답한다.
    pub fn missing(&self, met: &dyn Fn(&Capability) -> bool) -> Vec<Capability> {
        match self {
            Self::Plain(found) => {
                if met(found) {
                    Vec::new()
                } else {
                    vec![found.clone()]
                }
            }
            Self::And(left, right) => {
                let mut all = left.missing(met);
                all.extend(right.missing(met));
                all
            }
            Self::Or(left, right) => {
                let first = left.missing(met);
                if first.is_empty() || right.missing(met).is_empty() {
                    Vec::new()
                } else {
                    first
                }
            }
            Self::If(wanted, condition, otherwise) => {
                if condition.missing(met).is_empty() {
                    wanted.missing(met)
                } else {
                    otherwise
                        .as_ref()
                        .map_or(Vec::new(), |other| other.missing(met))
                }
            }
            Self::Unless(wanted, condition, otherwise) => {
                if condition.missing(met).is_empty() {
                    otherwise
                        .as_ref()
                        .map_or(Vec::new(), |other| other.missing(met))
                } else {
                    wanted.missing(met)
                }
            }
        }
    }
}

// ---- 저장소에 있는 패키지 ----

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Available {
    pub name: String,
    pub evr: Evr,
    pub architecture: String,
    /// 저장소 주소에 붙이는 파일 경로.
    pub location: String,
    /// 패키지 파일의 SHA-256 (16진수).
    pub checksum: String,
    pub size: u64,
    pub installed_size: u64,
    pub summary: String,
    pub provides: Vec<Capability>,
    pub requires: Vec<Capability>,
    /// 목록에 적힌 파일들 (실행 파일과 설정 파일뿐이다).
    pub files: Vec<String>,
    /// 어느 저장소의 것인가 (부르는 쪽이 매긴 번호).
    pub repository: usize,
}

impl Available {
    /// `이름-판-릴리스.아키텍처` (epoch은 적지 않는다).
    pub fn full_name(&self) -> String {
        format!(
            "{}-{}-{}.{}",
            self.name, self.evr.version, self.evr.release, self.architecture
        )
    }
}

/// `repomd.xml`이 가리키는 파일 하나.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Metadata {
    pub kind: String,
    pub location: String,
    /// (알고리즘, 16진수).
    pub checksum: (String, String),
    pub size: u64,
}

pub fn parse_index(source: impl Read) -> io::Result<Vec<Metadata>> {
    let mut reader = Reader::new(source);
    let mut found = Vec::new();
    let mut current: Option<Metadata> = None;
    // 지금 글을 받을 칸: 1은 검사합, 2는 크기.
    let mut field = 0;
    while let Some(event) = reader.next()? {
        match &event {
            Event::Start { name, .. } => match name.as_str() {
                "data" => {
                    current = Some(Metadata {
                        kind: event.attribute("type").unwrap_or_default().to_string(),
                        ..Metadata::default()
                    });
                }
                "location" => {
                    if let Some(data) = &mut current {
                        data.location = event.attribute("href").unwrap_or_default().to_string();
                    }
                }
                "checksum" => {
                    if let Some(data) = &mut current {
                        data.checksum.0 = event.attribute("type").unwrap_or_default().to_string();
                        field = 1;
                    }
                }
                "size" => field = 2,
                _ => {}
            },
            Event::Text(text) => {
                if let Some(data) = &mut current {
                    match field {
                        1 => data.checksum.1 = text.trim().to_string(),
                        2 => data.size = text.trim().parse().unwrap_or(0),
                        _ => {}
                    }
                }
            }
            Event::End(name) => {
                field = 0;
                if name == "data"
                    && let Some(data) = current.take()
                {
                    found.push(data);
                }
            }
        }
    }
    if found.is_empty() {
        return Err(corrupt("repomd.xml lists nothing"));
    }
    Ok(found)
}

fn capability(event: &Event) -> Option<Capability> {
    let name = event.attribute("name")?;
    let relation = event
        .attribute("flags")
        .and_then(Relation::from_flags)
        .map(|relation| {
            let evr = Evr::new(
                event
                    .attribute("epoch")
                    .and_then(|epoch| epoch.parse().ok())
                    .unwrap_or(0),
                event.attribute("ver").unwrap_or_default(),
                event.attribute("rel").unwrap_or_default(),
            );
            (relation, evr)
        });
    Some(Capability {
        name: name.to_string(),
        relation,
    })
}

/// `primary.xml`을 읽는다. 이 컴퓨터에서 쓸 수 있는 아키텍처(`x86_64`, `noarch`)의 것만, 이름마다 가장 새 판만 남긴다.
/// 모듈에 딸린 패키지(릴리스에 `.module+`가 든 것)는 뺀다.
pub fn parse_primary(source: impl Read) -> io::Result<Vec<Available>> {
    let mut reader = Reader::new(source);
    let mut newest: HashMap<(String, String), Available> = HashMap::new();
    let mut current: Option<Available> = None;
    // 지금 든 구역: 1은 provides, 2는 requires, 0은 그 밖.
    let mut section = 0;
    let mut field = "";
    while let Some(event) = reader.next()? {
        match &event {
            Event::Start { name, empty, .. } => {
                let name = name.as_str();
                if name == "package" {
                    current = Some(Available::default());
                    continue;
                }
                let Some(package) = &mut current else {
                    continue;
                };
                match name {
                    "name" => field = "name",
                    "arch" => field = "arch",
                    "summary" => field = "summary",
                    // 디렉터리(`type="dir"`)와 설치 뒤에 생기는 파일(`type="ghost"`)도 그 패키지가 내놓는 것이다.
                    // 다른 패키지가 그 경로를 필요하다고 적을 수 있다.
                    "file" => field = "file",
                    "checksum" if event.attribute("type") == Some("sha256") => field = "checksum",
                    "version" => {
                        package.evr = Evr::new(
                            event
                                .attribute("epoch")
                                .and_then(|epoch| epoch.parse().ok())
                                .unwrap_or(0),
                            event.attribute("ver").unwrap_or_default(),
                            event.attribute("rel").unwrap_or_default(),
                        );
                    }
                    "size" => {
                        let number = |key: &str| {
                            event
                                .attribute(key)
                                .and_then(|value| value.parse().ok())
                                .unwrap_or(0)
                        };
                        package.size = number("package");
                        package.installed_size = number("installed");
                    }
                    "location" => {
                        package.location = event.attribute("href").unwrap_or_default().to_string();
                    }
                    "rpm:provides" => section = 1,
                    "rpm:requires" => section = 2,
                    "rpm:entry" => {
                        if let Some(found) = capability(&event) {
                            match section {
                                1 => package.provides.push(found),
                                2 => package.requires.push(found),
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
                if *empty {
                    field = "";
                }
            }
            Event::Text(text) => {
                if let Some(package) = &mut current {
                    match field {
                        "name" => package.name = text.trim().to_string(),
                        "arch" => package.architecture = text.trim().to_string(),
                        "summary" => package.summary = text.trim().replace(['\t', '\n'], " "),
                        "checksum" => package.checksum = text.trim().to_string(),
                        "file" => package.files.push(text.trim().to_string()),
                        _ => {}
                    }
                }
            }
            Event::End(name) => {
                field = "";
                match name.as_str() {
                    "rpm:provides" | "rpm:requires" => section = 0,
                    "package" => {
                        let Some(package) = current.take() else {
                            continue;
                        };
                        if !matches!(package.architecture.as_str(), "x86_64" | "noarch")
                            || package.evr.release.contains(".module+")
                            || package.name.is_empty()
                        {
                            continue;
                        }
                        let key = (package.name.clone(), package.architecture.clone());
                        match newest.get(&key) {
                            Some(old) if old.evr.compare(&package.evr).is_ge() => {}
                            _ => {
                                newest.insert(key, package);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    let mut packages: Vec<Available> = newest.into_values().collect();
    packages.sort_by(|a, b| (&a.name, &a.architecture).cmp(&(&b.name, &b.architecture)));
    Ok(packages)
}

// ---- 읽어 둔 목록을 빨리 다시 읽는 꼴 ----

fn write_capability(out: &mut dyn Write, mark: char, found: &Capability) -> io::Result<()> {
    match &found.relation {
        Some((relation, evr)) => writeln!(
            out,
            "{mark}\t{}\t{}\t{}\t{}\t{}",
            found.name,
            relation.flags(),
            evr.epoch,
            evr.version,
            evr.release
        ),
        None => writeln!(out, "{mark}\t{}", found.name),
    }
}

/// 패키지 목록을 줄마다 탭으로 나눈 글로 적는다.
pub fn write_cache(out: &mut dyn Write, packages: &[Available]) -> io::Result<()> {
    writeln!(out, "zacosh-repository-cache 2")?;
    for package in packages {
        writeln!(
            out,
            "P\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            package.name,
            package.evr.epoch,
            package.evr.version,
            package.evr.release,
            package.architecture,
            package.size,
            package.installed_size,
            package.location,
            package.checksum,
            package.summary
        )?;
        for found in &package.provides {
            write_capability(out, 'p', found)?;
        }
        for found in &package.requires {
            write_capability(out, 'r', found)?;
        }
        for file in &package.files {
            writeln!(out, "f\t{file}")?;
        }
    }
    Ok(())
}

pub fn read_cache(source: impl BufRead, repository: usize) -> io::Result<Vec<Available>> {
    let mut lines = source.lines();
    if lines.next().transpose()?.as_deref() != Some("zacosh-repository-cache 2") {
        return Err(corrupt("the cache is from another version"));
    }
    let mut packages: Vec<Available> = Vec::new();
    for line in lines {
        let line = line?;
        let mut parts = line.split('\t');
        let mark = parts.next().unwrap_or_default();
        let mut text = || parts.next().unwrap_or_default().to_string();
        if mark == "P" {
            let name = text();
            let epoch = text().parse().unwrap_or(0);
            let (version, release) = (text(), text());
            packages.push(Available {
                name,
                evr: Evr::new(epoch, &version, &release),
                architecture: text(),
                size: text().parse().unwrap_or(0),
                installed_size: text().parse().unwrap_or(0),
                location: text(),
                checksum: text(),
                summary: text(),
                repository,
                ..Available::default()
            });
            continue;
        }
        let Some(package) = packages.last_mut() else {
            return Err(corrupt("the cache is damaged"));
        };
        match mark {
            "p" | "r" => {
                let name = text();
                let relation = Relation::from_flags(&text()).map(|relation| {
                    let epoch = text().parse().unwrap_or(0);
                    let (version, release) = (text(), text());
                    (relation, Evr::new(epoch, &version, &release))
                });
                let found = Capability { name, relation };
                if mark == "p" {
                    package.provides.push(found);
                } else {
                    package.requires.push(found);
                }
            }
            "f" => package.files.push(text()),
            _ => return Err(corrupt("the cache is damaged")),
        }
    }
    Ok(packages)
}

// ---- 설정 파일 ----

/// `/etc/yum.repos.d/*.repo`의 한 구역.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Repository {
    pub id: String,
    pub name: String,
    /// `/`로 끝나는 주소. 설정에 거울 목록만 있으면 비어 있고, 목록을 받아 본 뒤에 채운다.
    pub base: String,
    /// 거울 목록(`mirrorlist`, `metalink`)의 주소.
    pub mirrors: String,
    pub enabled: bool,
    /// 패키지의 서명을 확인한다 (`gpgcheck=1`).
    pub check_signatures: bool,
    /// 서명을 확인할 공개 키들의 주소 (`gpgkey`). `file://`이나 `https://`다.
    pub keys: Vec<String>,
}

/// 거울 목록의 답에서 쓸 주소들을 고른다. https인 것이 앞에 오고, 그 안에서는 적힌 순서다.
///
/// `mirrorlist`의 답은 줄마다 주소 하나이고, `metalink`의 답은 `repomd.xml`의 주소들이 든 XML이다.
pub fn pick_mirrors(text: &str) -> Vec<String> {
    let mut candidates: Vec<String> = Vec::new();
    if text.trim_start().starts_with('<') {
        let mut reader = Reader::new(text.as_bytes());
        let mut inside = false;
        while let Ok(Some(event)) = reader.next() {
            match event {
                Event::Start { ref name, .. } => inside = name == "url",
                Event::Text(text) if inside => {
                    if let Some(base) = text.trim().strip_suffix("repodata/repomd.xml") {
                        candidates.push(base.to_string());
                    }
                }
                _ => inside = false,
            }
        }
    } else {
        candidates.extend(
            text.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with('#'))
                .map(|line| format!("{}/", line.trim_end_matches('/'))),
        );
    }
    let mut ordered: Vec<String> = Vec::new();
    for scheme in ["https://", "http://"] {
        for url in &candidates {
            if url.starts_with(scheme) && !ordered.contains(url) {
                ordered.push(url.clone());
            }
        }
    }
    ordered
}

/// 설정 파일을 읽는다. `variables`는 `$releasever` 같은 것에 넣을 값이다.
pub fn parse_configuration(text: &str, variables: &[(&str, &str)]) -> Vec<Repository> {
    let mut found: Vec<Repository> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(id) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            found.push(Repository {
                id: id.trim().to_string(),
                enabled: true,
                ..Repository::default()
            });
            continue;
        }
        let (Some(repository), Some((key, value))) = (found.last_mut(), line.split_once('='))
        else {
            continue;
        };
        let mut value = value.trim().to_string();
        for (name, replacement) in variables {
            value = value.replace(&format!("${name}"), replacement);
        }
        match key.trim() {
            "name" => repository.name = value,
            "baseurl" => {
                // 여럿을 적었으면 첫째를 쓴다.
                let first = value.split_whitespace().next().unwrap_or_default();
                repository.base = format!("{}/", first.trim_end_matches('/'));
            }
            "mirrorlist" | "metalink" => repository.mirrors = value,
            "enabled" => repository.enabled = matches!(value.as_str(), "1" | "true" | "yes"),
            "gpgcheck" => {
                repository.check_signatures = matches!(value.as_str(), "1" | "true" | "yes");
            }
            "gpgkey" => {
                repository.keys = value
                    .split([' ', '\t', ','])
                    .filter(|url| !url.is_empty())
                    .map(str::to_string)
                    .collect();
            }
            _ => {}
        }
    }
    found.retain(|repository| {
        !repository.id.is_empty() && !(repository.base.is_empty() && repository.mirrors.is_empty())
    });
    // 같은 이름이 여러 파일에 있으면 먼저 읽은 것을 쓴다.
    let mut seen: HashSet<String> = HashSet::new();
    found.retain(|repository| seen.insert(repository.id.clone()));
    found
}

// ---- 의존성 풀이 ----

/// 풀이의 결과.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// 설치할 것들의 번호: (패키지 번호, 달라고 한 것인가).
    pub install: Vec<(usize, bool)>,
    /// 달라고 했지만 이미 그 판이나 더 새 판이 있는 것들.
    pub present: Vec<String>,
}

/// 풀이가 물어보는 것: 지금 설치되어 있는 것.
pub trait Installed {
    /// 설치된 것(과 쉘이 스스로 내놓는 것)이 이 요구를 채우는가.
    fn satisfies(&self, wanted: &Capability) -> bool;
    /// 그 이름의 패키지가 설치되어 있으면 그 판.
    fn version(&self, name: &str, architecture: &str) -> Option<Evr>;
}

/// 모든 저장소의 패키지를 모아 찾기 쉽게 한 것.
pub struct Universe<'a> {
    pub packages: &'a [Available],
    by_name: HashMap<&'a str, Vec<usize>>,
    by_provide: HashMap<&'a str, Vec<usize>>,
    by_file: HashMap<&'a str, Vec<usize>>,
}

impl<'a> Universe<'a> {
    pub fn new(packages: &'a [Available]) -> Self {
        let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut by_provide: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut by_file: HashMap<&str, Vec<usize>> = HashMap::new();
        for (index, package) in packages.iter().enumerate() {
            by_name.entry(&package.name).or_default().push(index);
            for found in &package.provides {
                by_provide.entry(&found.name).or_default().push(index);
            }
            for file in &package.files {
                by_file.entry(file).or_default().push(index);
            }
        }
        Self {
            packages,
            by_name,
            by_provide,
            by_file,
        }
    }

    fn offers(&self, index: usize, wanted: &Capability) -> bool {
        let package = &self.packages[index];
        package
            .provides
            .iter()
            .any(|found| wanted.satisfied_by(found))
            || (wanted.name == package.name
                && wanted.satisfied_by(&Capability::exactly(&package.name, package.evr.clone())))
            || (wanted.name.starts_with('/') && package.files.contains(&wanted.name))
    }

    /// 이 요구를 채우는 패키지들. 좋은 것이 앞에 온다.
    pub fn providers(&self, wanted: &Capability) -> Vec<usize> {
        let mut found: Vec<usize> = Vec::new();
        for map in [&self.by_name, &self.by_provide, &self.by_file] {
            for index in map.get(wanted.name.as_str()).into_iter().flatten() {
                if !found.contains(index) && self.offers(*index, wanted) {
                    found.push(*index);
                }
            }
        }
        // 이름이 같은 것, 새 판, 앞선 저장소, 짧은 이름의 순서로 고른다.
        // 언어 묶음은 dnf가 컨테이너에서 하듯 가장 작은 것을 고른다.
        let preferred = match wanted.name.as_str() {
            "glibc-langpack" => "glibc-minimal-langpack",
            name => name,
        };
        found.sort_by(|a, b| {
            let (a, b) = (&self.packages[*a], &self.packages[*b]);
            (a.name != preferred)
                .cmp(&(b.name != preferred))
                .then_with(|| {
                    if a.name == b.name {
                        b.evr.compare(&a.evr)
                    } else {
                        Ordering::Equal
                    }
                })
                .then_with(|| a.repository.cmp(&b.repository))
                .then_with(|| a.name.len().cmp(&b.name.len()))
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| b.architecture.cmp(&a.architecture))
        });
        found
    }

    /// 달라고 한 것들과 그것들이 필요로 하는 것을 모두 찾는다. 못 찾은 것이 있으면 그 까닭들을 돌려준다.
    pub fn resolve(
        &self,
        wanted: &[String],
        installed: &dyn Installed,
    ) -> Result<Plan, Vec<String>> {
        let mut plan = Plan::default();
        let mut problems: Vec<String> = Vec::new();
        let mut chosen: HashSet<usize> = HashSet::new();
        let mut queue: Vec<usize> = Vec::new();
        for text in wanted {
            // `이름`, `이름.아키텍처`, 내놓는 것의 이름, 파일 경로.
            let mut candidates = self.providers(&Capability::named(text));
            if candidates.is_empty()
                && let Some((name, architecture)) = text.rsplit_once('.')
            {
                candidates = self.providers(&Capability::named(name));
                candidates.retain(|index| self.packages[*index].architecture == architecture);
            }
            let Some(index) = candidates.first().copied() else {
                problems.push(format!("No match for argument: {text}"));
                continue;
            };
            let package = &self.packages[index];
            if installed
                .version(&package.name, &package.architecture)
                .is_some_and(|have| have.compare(&package.evr).is_ge())
            {
                plan.present.push(package.full_name());
                continue;
            }
            if chosen.insert(index) {
                plan.install.push((index, true));
                queue.push(index);
            }
        }
        while let Some(index) = queue.pop() {
            let package = &self.packages[index];
            for need in &package.requires {
                let met = |need: &Capability| {
                    need.name.starts_with("rpmlib(")
                        || self.offers(index, need)
                        || chosen.iter().any(|other| self.offers(*other, need))
                        || installed.satisfies(need)
                };
                // 조건부 의존성은 지금 형편에서 정말 필요한 것만 남긴다.
                let needs = match Rich::parse(&need.name) {
                    Some(rich) => rich.missing(&met),
                    None if met(need) => Vec::new(),
                    None => vec![need.clone()],
                };
                for need in &needs {
                    match self.providers(need).first().copied() {
                        Some(found) => {
                            if chosen.insert(found) {
                                plan.install.push((found, false));
                                queue.push(found);
                            }
                        }
                        None => {
                            let line = format!(
                                "nothing provides {need} needed by {}",
                                package.full_name()
                            );
                            if !problems.contains(&line) {
                                problems.push(line);
                            }
                        }
                    }
                }
            }
        }
        if !problems.is_empty() {
            return Err(problems);
        }
        // 보여 줄 순서: 달라고 한 것 먼저, 그 안에서는 이름 순서.
        plan.install.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| self.packages[a.0].name.cmp(&self.packages[b.0].name))
        });
        Ok(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRIMARY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<metadata xmlns="http://linux.duke.edu/metadata/common" xmlns:rpm="http://linux.duke.edu/metadata/rpm" packages="5">
<package type="rpm"><name>app</name><arch>x86_64</arch><version epoch="0" ver="1.0" rel="1.el9"/>
  <checksum type="sha256" pkgid="YES">aa11</checksum><summary>An app &amp; more</summary><description>d</description>
  <size package="1000" installed="3000" archive="3100"/><location href="Packages/a/app-1.0-1.el9.x86_64.rpm"/>
  <format><rpm:provides><rpm:entry name="app" flags="EQ" epoch="0" ver="1.0" rel="1.el9"/></rpm:provides>
  <rpm:requires><rpm:entry name="libthing.so.1()(64bit)"/><rpm:entry name="/usr/bin/helper"/>
  <rpm:entry name="base" flags="GE" epoch="0" ver="2.0"/><rpm:entry name="rpmlib(PayloadIsZstd)" flags="LE" epoch="0" ver="5.4.18" rel="1"/></rpm:requires>
  <file>/usr/bin/app</file><file type="dir">/etc/app</file></format></package>
<package type="rpm"><name>app</name><arch>x86_64</arch><version epoch="0" ver="0.9" rel="1.el9"/>
  <checksum type="sha256" pkgid="YES">aa00</checksum><summary>old</summary><size package="1" installed="1"/>
  <location href="Packages/a/app-0.9-1.el9.x86_64.rpm"/><format/></package>
<package type="rpm"><name>libthing</name><arch>x86_64</arch><version epoch="1" ver="3" rel="2.el9"/>
  <checksum type="sha256" pkgid="YES">bb22</checksum><summary>lib</summary><size package="500" installed="900"/>
  <location href="Packages/l/libthing-3-2.el9.x86_64.rpm"/>
  <format><rpm:provides><rpm:entry name="libthing.so.1()(64bit)"/></rpm:provides>
  <rpm:requires><rpm:entry name="base" flags="GE" epoch="0" ver="2.0"/></rpm:requires></format></package>
<package type="rpm"><name>libthing</name><arch>i686</arch><version epoch="1" ver="3" rel="2.el9"/>
  <checksum type="sha256" pkgid="YES">cc</checksum><location href="x"/><format/></package>
<package type="rpm"><name>helper-tools</name><arch>noarch</arch><version epoch="0" ver="5" rel="1.el9"/>
  <checksum type="sha256" pkgid="YES">dd44</checksum><summary>helper</summary><size package="10" installed="20"/>
  <location href="Packages/h/helper-tools-5-1.el9.noarch.rpm"/><format><file>/usr/bin/helper</file></format></package>
<package type="rpm"><name>base</name><arch>noarch</arch><version epoch="0" ver="2.1" rel="1.el9"/>
  <checksum type="sha256" pkgid="YES">ee55</checksum><summary>base</summary><size package="10" installed="20"/>
  <location href="Packages/b/base-2.1-1.el9.noarch.rpm"/><format/></package>
<package type="rpm"><name>modular</name><arch>x86_64</arch><version epoch="0" ver="1" rel="1.module+el9.1+abc"/>
  <checksum type="sha256" pkgid="YES">ff</checksum><location href="x"/><format/></package>
</metadata>"#;

    struct Nothing;
    impl Installed for Nothing {
        fn satisfies(&self, _: &Capability) -> bool {
            false
        }
        fn version(&self, _: &str, _: &str) -> Option<Evr> {
            None
        }
    }

    struct Has(Vec<(&'static str, Evr)>);
    impl Installed for Has {
        fn satisfies(&self, wanted: &Capability) -> bool {
            self.0
                .iter()
                .any(|(name, evr)| wanted.satisfied_by(&Capability::exactly(name, evr.clone())))
        }
        fn version(&self, wanted: &str, _: &str) -> Option<Evr> {
            self.0
                .iter()
                .find(|(name, _)| *name == wanted)
                .map(|(_, evr)| evr.clone())
        }
    }

    #[test]
    fn versions_and_conditions_compare() {
        assert_eq!(Evr::parse("1:2.3-4.el9"), Evr::new(1, "2.3", "4.el9"));
        assert_eq!(Evr::parse("2.3"), Evr::new(0, "2.3", ""));
        assert_eq!(Evr::parse("1:2.3-4.el9").to_string(), "1:2.3-4.el9");
        let have = Capability::exactly("x", Evr::parse("2.3-4"));
        let need = |relation, evr: &str| Capability {
            name: "x".to_string(),
            relation: Some((relation, Evr::parse(evr))),
        };
        assert!(need(Relation::GreaterEqual, "2.3").satisfied_by(&have));
        assert!(need(Relation::Equal, "2.3").satisfied_by(&have));
        assert!(!need(Relation::Equal, "2.3-5").satisfied_by(&have));
        assert!(need(Relation::Less, "2.3-5").satisfied_by(&have));
        assert!(!need(Relation::Greater, "1:1.0").satisfied_by(&have));
        assert!(need(Relation::Greater, "9").satisfied_by(&Capability::named("x")));
        assert!(!Capability::named("y").satisfied_by(&have));
        assert_eq!(need(Relation::GreaterEqual, "2.3").to_string(), "x >= 2.3");
    }

    #[test]
    fn the_package_list_is_read_and_cached() {
        let packages = parse_primary(PRIMARY.as_bytes()).unwrap();
        let names: Vec<String> = packages.iter().map(Available::full_name).collect();
        assert_eq!(
            names,
            [
                "app-1.0-1.el9.x86_64",
                "base-2.1-1.el9.noarch",
                "helper-tools-5-1.el9.noarch",
                "libthing-3-2.el9.x86_64"
            ]
        );
        let app = &packages[0];
        assert_eq!((app.size, app.installed_size), (1000, 3000));
        assert_eq!(app.summary, "An app & more");
        assert_eq!(app.checksum, "aa11");
        assert_eq!(app.location, "Packages/a/app-1.0-1.el9.x86_64.rpm");
        assert_eq!(app.files, ["/usr/bin/app", "/etc/app"]);
        assert_eq!(app.requires.len(), 4);
        assert_eq!(app.requires[2].to_string(), "base >= 2.0");
        assert_eq!(packages[3].evr.epoch, 1);

        let mut cache = Vec::new();
        write_cache(&mut cache, &packages).unwrap();
        assert_eq!(read_cache(cache.as_slice(), 0).unwrap(), packages);
        assert!(read_cache(b"something else\n".as_slice(), 0).is_err());
    }

    #[test]
    fn dependencies_are_followed() {
        let packages = parse_primary(PRIMARY.as_bytes()).unwrap();
        let universe = Universe::new(&packages);
        let names = |plan: &Plan| -> Vec<(String, bool)> {
            plan.install
                .iter()
                .map(|(index, asked)| (packages[*index].name.clone(), *asked))
                .collect()
        };
        let plan = universe.resolve(&["app".to_string()], &Nothing).unwrap();
        assert_eq!(
            names(&plan),
            [
                ("app".to_string(), true),
                ("base".to_string(), false),
                ("helper-tools".to_string(), false),
                ("libthing".to_string(), false)
            ]
        );
        // 이미 있는 것은 다시 넣지 않는다. 판이 모자라면 넣는다.
        let plan = universe
            .resolve(
                &["app".to_string()],
                &Has(vec![("base", Evr::parse("2.5-1"))]),
            )
            .unwrap();
        assert!(names(&plan).iter().all(|(name, _)| name != "base"));
        let plan = universe
            .resolve(
                &["app".to_string()],
                &Has(vec![("base", Evr::parse("1.0-1"))]),
            )
            .unwrap();
        assert!(names(&plan).iter().any(|(name, _)| name == "base"));
        // 파일 경로나 내놓는 이름으로도 달라고 할 수 있다.
        let plan = universe
            .resolve(
                &["/usr/bin/helper".to_string(), "libthing.x86_64".to_string()],
                &Nothing,
            )
            .unwrap();
        assert_eq!(names(&plan).len(), 3);
        let plan = universe
            .resolve(
                &["app".to_string()],
                &Has(vec![("app", Evr::parse("1.0-1.el9"))]),
            )
            .unwrap();
        assert_eq!(
            (plan.install.len(), plan.present.as_slice()),
            (0, ["app-1.0-1.el9.x86_64".to_string()].as_slice())
        );
        assert_eq!(
            universe.resolve(&["nope".to_string()], &Nothing),
            Err(vec!["No match for argument: nope".to_string()])
        );
    }

    #[test]
    fn conditional_dependencies_are_weighed() {
        let have = |names: &'static [&'static str]| {
            move |wanted: &Capability| names.contains(&wanted.name.as_str())
        };
        let missing = |text: &str, names: &'static [&'static str]| -> Vec<String> {
            Rich::parse(text)
                .unwrap()
                .missing(&have(names))
                .iter()
                .map(Capability::to_string)
                .collect()
        };
        let conditional = "(glibc-gconv-extra(x86-64) = 2.34-290.el9 if redhat-rpm-config)";
        assert!(missing(conditional, &[]).is_empty());
        assert_eq!(
            missing(conditional, &["redhat-rpm-config"]),
            ["glibc-gconv-extra(x86-64) = 2.34-290.el9"]
        );
        assert_eq!(missing("(a or b)", &[]), ["a"]);
        assert!(missing("(a or b)", &["b"]).is_empty());
        assert_eq!(missing("(a and (b or c))", &["c"]), ["a"]);
        assert_eq!(missing("(a if b else c)", &[]), ["c"]);
        assert_eq!(missing("(a unless b)", &[]), ["a"]);
        assert!(missing("(a unless b)", &["b"]).is_empty());
        assert_eq!(
            missing("(libx.so.1()(64bit) with y >= 2)", &[]),
            ["libx.so.1()(64bit)"]
        );
        assert_eq!(Rich::parse("plain"), None);
        assert_eq!(Rich::parse("(a nonsense b)"), None);
        assert_eq!(Rich::parse("(a or b"), None);
    }

    #[test]
    fn a_missing_dependency_is_reported() {
        let mut packages = parse_primary(PRIMARY.as_bytes()).unwrap();
        packages.retain(|package| package.name != "base");
        let universe = Universe::new(&packages);
        assert_eq!(
            universe.resolve(&["libthing".to_string()], &Nothing),
            Err(vec![
                "nothing provides base >= 2.0 needed by libthing-3-2.el9.x86_64".to_string()
            ])
        );
    }

    #[test]
    fn the_index_and_configuration_are_read() {
        let index = parse_index(
            r#"<repomd><revision>1</revision><data type="primary">
<checksum type="sha256">abcd</checksum><open-checksum type="sha256">ef</open-checksum>
<location href="repodata/abcd-primary.xml.gz"/><timestamp>1</timestamp><size>123</size><open-size>456</open-size></data>
<data type="filelists"><checksum type="sha256">99</checksum><location href="repodata/f.xml.gz"/><size>5</size></data></repomd>"#
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(index.len(), 2);
        assert_eq!(index[0].kind, "primary");
        assert_eq!(index[0].location, "repodata/abcd-primary.xml.gz");
        assert_eq!(
            index[0].checksum,
            ("sha256".to_string(), "abcd".to_string())
        );
        assert_eq!(index[0].size, 123);
        assert!(parse_index("<repomd/>".as_bytes()).is_err());

        let found = parse_configuration(
            "# comment\n[baseos]\nname=Rocky $releasever - BaseOS\nbaseurl = https://example.org/$releasever/BaseOS/$basearch/os\n\
             enabled=1\ngpgcheck=1\ngpgkey=file:///etc/pki/key-$releasever https://example.org/key2\n\n[extras]\nname=Extras\nbaseurl=https://example.org/extras/\nenabled=0\n[broken]\nname=no url\n",
            &[("releasever", "9"), ("basearch", "x86_64")],
        );
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].id, "baseos");
        assert_eq!(found[0].name, "Rocky 9 - BaseOS");
        assert!(found[0].check_signatures);
        assert_eq!(
            found[0].keys,
            ["file:///etc/pki/key-9", "https://example.org/key2"]
        );
        assert!(!found[1].check_signatures);
        assert_eq!(found[0].base, "https://example.org/9/BaseOS/x86_64/os/");
        assert!(found[0].enabled && !found[1].enabled);

        let found = parse_configuration(
            "[a]\nmirrorlist=https://mirrors.example.org/list?repo=BaseOS-$releasever$rltype\n#baseurl=http://x/\n[a]\nbaseurl=http://second/\n",
            &[("releasever", "9"), ("rltype", "")],
        );
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].base.as_str(), found[0].mirrors.as_str()),
            ("", "https://mirrors.example.org/list?repo=BaseOS-9")
        );
        assert_eq!(
            pick_mirrors(
                "# comment\nhttp://plain.example/os/\nhttps://safe.example/os\nftp://old.example/os\n"
            ),
            ["https://safe.example/os/", "http://plain.example/os/"]
        );
        assert_eq!(
            pick_mirrors(
                "<metalink><files><file name=\"repomd.xml\"><resources>\
                <url protocol=\"rsync\">rsync://r.example/9/repodata/repomd.xml</url>\
                <url protocol=\"https\" type=\"https\">https://m.example/9/repodata/repomd.xml</url>\
                </resources></file></files></metalink>"
            ),
            ["https://m.example/9/"]
        );
        assert!(pick_mirrors("# nothing\n").is_empty());
    }
}
