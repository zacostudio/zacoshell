//! RPM 패키지 파일의 머리 읽기.
//!
//! 파일은 차례로 이렇게 되어 있다: 옛 머리(lead, 96바이트), 서명 머리, 본 머리, 내용(눌린 cpio 묶음).
//! 두 머리는 같은 꼴이다: 색인(꼬리표, 자료형, 자리, 개수)들과 값이 모인 저장소.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::io::{self, Read};

fn corrupt(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("rpm: {what}"))
}

/// 머리 하나: 꼬리표마다의 (자료형, 개수, 값이 저장소에서 시작하는 자리).
struct Header {
    index: HashMap<u32, (u32, usize, usize)>,
    store: Vec<u8>,
}

/// 머리의 크기 한도 (rpm과 같다).
const MAX_ENTRIES: usize = 65_536;
const MAX_STORE: usize = 256 << 20;

impl Header {
    /// 머리 하나를 읽는다. 읽은 바이트 수도 돌려준다.
    fn read(reader: &mut dyn Read) -> io::Result<(Self, usize)> {
        let mut intro = [0u8; 16];
        reader.read_exact(&mut intro)?;
        if intro[..3] != [0x8E, 0xAD, 0xE8] {
            return Err(corrupt("a header does not start with its magic number"));
        }
        let count = u32::from_be_bytes([intro[8], intro[9], intro[10], intro[11]]) as usize;
        let size = u32::from_be_bytes([intro[12], intro[13], intro[14], intro[15]]) as usize;
        if count > MAX_ENTRIES || size > MAX_STORE {
            return Err(corrupt("a header is impossibly large"));
        }
        let mut entries = vec![0u8; count * 16];
        reader.read_exact(&mut entries)?;
        let mut store = vec![0u8; size];
        reader.read_exact(&mut store)?;
        let mut index = HashMap::with_capacity(count);
        for entry in entries.as_chunks::<16>().0 {
            let word = |at: usize| {
                u32::from_be_bytes([entry[at], entry[at + 1], entry[at + 2], entry[at + 3]])
            };
            index.insert(word(0), (word(4), word(12) as usize, word(8) as usize));
        }
        Ok((Self { index, store }, 16 + count * 16 + size))
    }

    /// 0으로 끝나는 글 하나. 끝난 다음 자리도 돌려준다.
    /// 바이트열로 적은 값 (자료형 7).
    fn binary(&self, tag: u32) -> Option<&[u8]> {
        let (kind, count, at) = *self.index.get(&tag)?;
        if kind != 7 {
            return None;
        }
        self.store.get(at..at.checked_add(count)?)
    }

    fn text_at(&self, at: usize) -> Option<(String, usize)> {
        let rest = self.store.get(at..)?;
        let end = rest.iter().position(|byte| *byte == 0)?;
        Some((
            String::from_utf8_lossy(&rest[..end]).into_owned(),
            at + end + 1,
        ))
    }

    fn text(&self, tag: u32) -> Option<String> {
        let (kind, _, at) = *self.index.get(&tag)?;
        // STRING, STRING_ARRAY, I18NSTRING.
        matches!(kind, 6 | 8 | 9)
            .then(|| self.text_at(at))?
            .map(|(text, _)| text)
    }

    fn texts(&self, tag: u32) -> Vec<String> {
        let Some((kind, count, mut at)) = self.index.get(&tag).copied() else {
            return Vec::new();
        };
        if !matches!(kind, 6 | 8 | 9) {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(count.min(MAX_ENTRIES));
        for _ in 0..count {
            let Some((text, next)) = self.text_at(at) else {
                break;
            };
            out.push(text);
            at = next;
        }
        out
    }

    /// 정수들 (INT16, INT32, INT64).
    fn numbers(&self, tag: u32) -> Vec<u64> {
        let Some((kind, count, at)) = self.index.get(&tag).copied() else {
            return Vec::new();
        };
        let width = match kind {
            3 => 2,
            4 => 4,
            5 => 8,
            _ => return Vec::new(),
        };
        let Some(bytes) = count
            .checked_mul(width)
            .and_then(|size| self.store.get(at..at.checked_add(size)?))
        else {
            return Vec::new();
        };
        bytes
            .chunks_exact(width)
            .map(|chunk| {
                chunk
                    .iter()
                    .fold(0u64, |value, byte| (value << 8) | u64::from(*byte))
            })
            .collect()
    }
}

/// 패키지에 든 파일 하나.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct File {
    /// `/`로 시작하는 절대 경로.
    pub path: String,
    /// 종류와 권한 (`st_mode`).
    pub mode: u32,
    pub size: u64,
    /// 심벌릭 링크면 가리키는 곳.
    pub link: String,
    pub user: String,
    pub group: String,
    pub modified: u64,
    /// `RPMFILE_*` 깃발: 1은 설정 파일, 2는 문서, 64는 `%ghost`(내용 없이 이름만).
    pub flags: u32,
    /// 내용의 해시 (16진수). 디렉터리와 링크는 비어 있다.
    pub digest: String,
}

impl File {
    pub fn is_directory(&self) -> bool {
        self.mode & 0o170_000 == 0o040_000
    }

    pub fn is_link(&self) -> bool {
        self.mode & 0o170_000 == 0o120_000
    }

    /// 패키지에는 이름만 있고 내용은 없는 파일.
    pub fn is_ghost(&self) -> bool {
        self.flags & 64 != 0
    }
}

/// 패키지의 서명을 확인하는 데 쓰는 것.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signed {
    /// 본 머리에 한 서명 (OpenPGP 서명 패킷). 서명하지 않은 패키지에는 없다.
    pub signature: Option<Vec<u8>>,
    /// 서명된 바이트: 파일에 적힌 그대로의 본 머리.
    ///
    /// 본 머리에는 내용의 요약값이 들어 있고 설치할 때 그것을 확인하므로, 이 서명이 맞으면 패키지 전체를 믿을 수 있다.
    pub header: Vec<u8>,
}

/// 파일의 처음부터 읽어 서명과 서명된 바이트를 꺼낸다.
pub fn read_signed(reader: &mut dyn Read) -> io::Result<Signed> {
    let mut lead = [0u8; 96];
    reader
        .read_exact(&mut lead)
        .map_err(|_| corrupt("not an RPM package"))?;
    if lead[..4] != [0xED, 0xAB, 0xEE, 0xDB] {
        return Err(corrupt("not an RPM package"));
    }
    let (signatures, used) = Header::read(reader)?;
    let padding = used.next_multiple_of(8) - used;
    reader.read_exact(&mut [0u8; 8][..padding])?;
    let mut header = vec![0u8; 16];
    reader.read_exact(&mut header)?;
    if header[..3] != [0x8E, 0xAD, 0xE8] {
        return Err(corrupt("a header does not start with its magic number"));
    }
    let word = |at: usize| {
        u32::from_be_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]]) as usize
    };
    let (count, size) = (word(8), word(12));
    if count > MAX_ENTRIES || size > MAX_STORE {
        return Err(corrupt("a header is impossibly large"));
    }
    header.resize(16 + count * 16 + size, 0);
    reader.read_exact(&mut header[16..])?;
    Ok(Signed {
        // 268: 머리에만 한 RSA 서명 (RPMSIGTAG_RSA).
        signature: signatures.binary(268).map(<[u8]>::to_vec),
        header,
    })
}

/// 설치와 삭제 때 실행하는 쉘 스크립트.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Scripts {
    pub before_install: Option<String>,
    pub after_install: Option<String>,
    pub before_remove: Option<String>,
    pub after_remove: Option<String>,
    /// 스크립트를 실행할 프로그램 (`/bin/sh`, `<lua>`, `/sbin/ldconfig` 등). 순서는 위 넷과 같다.
    /// 없으면 `/bin/sh`다.
    pub programs: [Option<String>; 4],
}

/// 패키지의 머리에 적힌 것.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Package {
    pub name: String,
    pub epoch: Option<u64>,
    pub version: String,
    pub release: String,
    pub architecture: String,
    pub summary: String,
    pub description: String,
    pub license: String,
    pub url: String,
    pub group: String,
    pub source: String,
    pub vendor: String,
    pub packager: String,
    pub build_host: String,
    pub build_time: Option<u64>,
    /// 설치했을 때의 크기.
    pub size: u64,
    pub files: Vec<File>,
    pub requires: Vec<String>,
    pub provides: Vec<String>,
    /// `requires`와 나란한 판 조건: (비교 깃발, 판). 조건이 없으면 깃발이 0이다.
    pub require_versions: Vec<(u64, String)>,
    /// `provides`와 나란한 판 조건.
    pub provide_versions: Vec<(u64, String)>,
    pub scripts: Scripts,
    /// 내용을 누른 방식 (`zstd`, `xz`, `gzip`).
    pub compressor: String,
    /// 눌린 내용의 SHA-256 (16진수).
    pub payload_digest: Option<String>,
}

impl Package {
    /// `이름-판-릴리스.아키텍처`.
    pub fn full_name(&self) -> String {
        format!(
            "{}-{}-{}.{}",
            self.name, self.version, self.release, self.architecture
        )
    }

    /// 파일의 처음부터 머리들을 읽는다. 읽고 나면 `reader`는 눌린 내용의 첫머리에 있다.
    pub fn read(reader: &mut dyn Read) -> io::Result<Self> {
        let mut lead = [0u8; 96];
        reader
            .read_exact(&mut lead)
            .map_err(|_| corrupt("not an RPM package"))?;
        if lead[..4] != [0xED, 0xAB, 0xEE, 0xDB] {
            return Err(corrupt("not an RPM package"));
        }
        // 서명 머리는 8바이트 단위로 채워져 있다. 그 안의 것(서명, 크기)은 여기서 쓰지 않는다.
        let (_, used) = Header::read(reader)?;
        let padding = used.next_multiple_of(8) - used;
        reader.read_exact(&mut [0u8; 8][..padding])?;
        let (header, _) = Header::read(reader)?;

        let text = |tag: u32| header.text(tag).unwrap_or_default();
        let first = |tag: u32| header.numbers(tag).first().copied();
        let directories = header.texts(1118);
        let directory_of = header.numbers(1116);
        let names = header.texts(1117);
        let modes = header.numbers(1030);
        // 4GiB가 넘는 파일이 있으면 크기를 64비트로 따로 적는다.
        let mut sizes = header.numbers(5008);
        if sizes.is_empty() {
            sizes = header.numbers(1028);
        }
        let links = header.texts(1036);
        let users = header.texts(1039);
        let groups = header.texts(1040);
        let times = header.numbers(1034);
        let flags = header.numbers(1037);
        let digests = header.texts(1035);
        let mut files = Vec::with_capacity(names.len());
        for (index, name) in names.iter().enumerate() {
            let directory = directory_of
                .get(index)
                .and_then(|at| directories.get(*at as usize))
                .ok_or_else(|| corrupt("a file names a directory that is not listed"))?;
            let path = format!("{directory}{name}");
            // 밖으로 나가는 경로는 받지 않는다.
            if !path.starts_with('/') || path.split('/').any(|part| part == "..") {
                return Err(corrupt("a file path leaves the root"));
            }
            files.push(File {
                path,
                mode: modes.get(index).copied().unwrap_or(0o100_644) as u32,
                size: sizes.get(index).copied().unwrap_or(0),
                link: links.get(index).cloned().unwrap_or_default(),
                user: users.get(index).cloned().unwrap_or_default(),
                group: groups.get(index).cloned().unwrap_or_default(),
                modified: times.get(index).copied().unwrap_or(0),
                flags: flags.get(index).copied().unwrap_or(0) as u32,
                digest: digests.get(index).cloned().unwrap_or_default(),
            });
        }
        let name = text(1000);
        if name.is_empty() || name.contains(['/', '\\']) {
            return Err(corrupt("the package has no usable name"));
        }
        let format = text(1124);
        if !format.is_empty() && format != "cpio" {
            return Err(corrupt("the payload is not a cpio archive"));
        }
        Ok(Self {
            name,
            epoch: first(1003),
            version: text(1001),
            release: text(1002),
            architecture: text(1022),
            summary: text(1004),
            description: text(1005),
            license: text(1014),
            url: text(1020),
            group: text(1016),
            source: text(1044),
            vendor: text(1011),
            packager: text(1015),
            build_host: text(1007),
            build_time: first(1006),
            size: first(5009).or(first(1009)).unwrap_or(0),
            files,
            requires: header.texts(1049),
            provides: header.texts(1047),
            require_versions: header
                .numbers(1048)
                .into_iter()
                .zip(header.texts(1050))
                .collect(),
            provide_versions: header
                .numbers(1112)
                .into_iter()
                .zip(header.texts(1113))
                .collect(),
            scripts: Scripts {
                before_install: header.text(1023),
                after_install: header.text(1024),
                before_remove: header.text(1025),
                after_remove: header.text(1026),
                programs: [1085, 1086, 1087, 1088].map(|tag| {
                    header
                        .texts(tag)
                        .into_iter()
                        .next()
                        .or_else(|| header.text(tag))
                }),
            },
            compressor: header.text(1125).unwrap_or_else(|| "gzip".to_string()),
            payload_digest: header.texts(5092).into_iter().next(),
        })
    }
}

impl Package {
    /// 판이 `other`보다 새것인가, 같은가, 옛것인가 (epoch, 판, 릴리스의 순서로 본다).
    pub fn compare(&self, other: &Self) -> Ordering {
        self.epoch
            .unwrap_or(0)
            .cmp(&other.epoch.unwrap_or(0))
            .then_with(|| compare_versions(&self.version, &other.version))
            .then_with(|| compare_versions(&self.release, &other.release))
    }

    /// 조회할 때 적는 이름과 맞는가: `이름`, `이름-판`, `이름-판-릴리스`, 거기에 `.아키텍처`를 붙인 것.
    pub fn matches(&self, label: &str) -> bool {
        let (name, version, release, architecture) =
            (&self.name, &self.version, &self.release, &self.architecture);
        label == name
            || label == format!("{name}.{architecture}")
            || label == format!("{name}-{version}")
            || label == format!("{name}-{version}-{release}")
            || label == format!("{name}-{version}-{release}.{architecture}")
    }
}

/// 판 문자열을 rpm의 규칙으로 견준다: 숫자 토막은 수로, 글자 토막은 글자로, 숫자가 글자보다 새것이다.
/// `~`는 무엇보다도 옛것이고(`1.0~rc1` < `1.0`), `^`는 끝보다 새것이다(`1.0^git1` > `1.0`).
pub fn compare_versions(first: &str, second: &str) -> Ordering {
    let (mut a, mut b) = (first.as_bytes(), second.as_bytes());
    let plain = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'~' || *byte == b'^';
    loop {
        while a.first().is_some_and(|byte| !plain(byte)) {
            a = &a[1..];
        }
        while b.first().is_some_and(|byte| !plain(byte)) {
            b = &b[1..];
        }
        match (a.first() == Some(&b'~'), b.first() == Some(&b'~')) {
            (true, true) => {
                (a, b) = (&a[1..], &b[1..]);
                continue;
            }
            (true, false) => return Ordering::Less,
            (false, true) => return Ordering::Greater,
            _ => {}
        }
        match (a.first() == Some(&b'^'), b.first() == Some(&b'^')) {
            (true, true) => {
                (a, b) = (&a[1..], &b[1..]);
                continue;
            }
            (true, false) if b.is_empty() => return Ordering::Greater,
            (true, false) => return Ordering::Less,
            (false, true) if a.is_empty() => return Ordering::Less,
            (false, true) => return Ordering::Greater,
            _ => {}
        }
        if a.is_empty() || b.is_empty() {
            return a.len().cmp(&b.len());
        }
        let numeric = a[0].is_ascii_digit();
        let take = |text: &[u8]| {
            text.iter()
                .take_while(|byte| {
                    if numeric {
                        byte.is_ascii_digit()
                    } else {
                        byte.is_ascii_alphabetic()
                    }
                })
                .count()
        };
        let (a_length, b_length) = (take(a), take(b));
        if b_length == 0 {
            return if numeric {
                Ordering::Greater
            } else {
                Ordering::Less
            };
        }
        let (a_part, b_part) = (&a[..a_length], &b[..b_length]);
        let order = if numeric {
            let strip = |part: &[u8]| {
                part.iter()
                    .skip_while(|byte| **byte == b'0')
                    .copied()
                    .collect::<Vec<u8>>()
            };
            let (a_part, b_part) = (strip(a_part), strip(b_part));
            a_part
                .len()
                .cmp(&b_part.len())
                .then_with(|| a_part.cmp(&b_part))
        } else {
            a_part.cmp(b_part)
        };
        if order != Ordering::Equal {
            return order;
        }
        (a, b) = (&a[a_length..], &b[b_length..]);
    }
}

/// 값 하나를 머리에 넣을 꼴로 적는다 (시험에서 패키지를 지어낼 때 쓴다).
pub enum Value<'a> {
    Text(&'a str),
    Texts(&'a [&'a str]),
    Words(&'a [u16]),
    Numbers(&'a [u32]),
}

/// 꼬리표와 값들로 머리 하나를 만든다.
pub fn build_header(tags: &[(u32, Value<'_>)]) -> Vec<u8> {
    let mut index = Vec::new();
    let mut store: Vec<u8> = Vec::new();
    for (tag, value) in tags {
        let (kind, count): (u32, usize) = match value {
            Value::Text(_) => (6, 1),
            Value::Texts(texts) => (8, texts.len()),
            Value::Words(words) => (3, words.len()),
            Value::Numbers(numbers) => (4, numbers.len()),
        };
        // 수는 제 크기의 배수 자리에 놓는다.
        let align = match value {
            Value::Words(_) => 2,
            Value::Numbers(_) => 4,
            _ => 1,
        };
        store.resize(store.len().next_multiple_of(align), 0);
        let at = store.len();
        match value {
            Value::Text(text) => {
                store.extend_from_slice(text.as_bytes());
                store.push(0);
            }
            Value::Texts(texts) => {
                for text in *texts {
                    store.extend_from_slice(text.as_bytes());
                    store.push(0);
                }
            }
            Value::Words(words) => words
                .iter()
                .for_each(|word| store.extend_from_slice(&word.to_be_bytes())),
            Value::Numbers(numbers) => numbers
                .iter()
                .for_each(|number| store.extend_from_slice(&number.to_be_bytes())),
        }
        for word in [*tag, kind, at as u32, count as u32] {
            index.extend_from_slice(&word.to_be_bytes());
        }
    }
    let mut out = vec![0x8E, 0xAD, 0xE8, 0x01, 0, 0, 0, 0];
    out.extend_from_slice(&(tags.len() as u32).to_be_bytes());
    out.extend_from_slice(&(store.len() as u32).to_be_bytes());
    out.extend_from_slice(&index);
    out.extend_from_slice(&store);
    out
}

/// 본 머리와 (눌린) 내용으로 패키지 파일을 만든다.
pub fn build_package(header: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut out = vec![0xED, 0xAB, 0xEE, 0xDB, 3, 0];
    out.resize(96, 0);
    let signature = build_header(&[]);
    out.extend_from_slice(&signature);
    out.resize(out.len().next_multiple_of(8), 0);
    out.extend_from_slice(header);
    out.extend_from_slice(payload);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        let header = build_header(&[
            (1000, Value::Text("demo")),
            (1001, Value::Text("1.2")),
            (1002, Value::Text("3.el9")),
            (1022, Value::Text("x86_64")),
            (1004, Value::Text("A demo package")),
            (1009, Value::Numbers(&[1234])),
            (1024, Value::Text("echo installed")),
            (1028, Value::Numbers(&[0, 18, 4])),
            (1030, Value::Words(&[0o040755, 0o100755, 0o120777])),
            (1036, Value::Texts(&["", "", "tool"])),
            (1037, Value::Numbers(&[0, 0, 0])),
            (1047, Value::Texts(&["demo", "demo(x86-64)"])),
            (1049, Value::Texts(&["libc.so.6()(64bit)"])),
            (1116, Value::Numbers(&[0, 1, 1])),
            (1117, Value::Texts(&["demo", "tool", "link"])),
            (1118, Value::Texts(&["/usr/share/", "/usr/bin/"])),
            (1124, Value::Text("cpio")),
            (1125, Value::Text("zstd")),
        ]);
        build_package(&header, b"PAYLOAD")
    }

    #[test]
    fn a_package_header_is_read() {
        let bytes = sample();
        let mut reader = bytes.as_slice();
        let package = Package::read(&mut reader).unwrap();
        assert_eq!(package.full_name(), "demo-1.2-3.el9.x86_64");
        assert_eq!(package.summary, "A demo package");
        assert_eq!(package.size, 1234);
        assert_eq!(package.compressor, "zstd");
        assert_eq!(package.provides, ["demo", "demo(x86-64)"]);
        assert_eq!(package.requires, ["libc.so.6()(64bit)"]);
        assert_eq!(
            package.scripts.after_install.as_deref(),
            Some("echo installed")
        );
        assert_eq!(package.scripts.before_install, None);
        let paths: Vec<&str> = package
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(paths, ["/usr/share/demo", "/usr/bin/tool", "/usr/bin/link"]);
        assert!(package.files[0].is_directory());
        assert_eq!(
            (package.files[1].mode, package.files[1].size),
            (0o100755, 18)
        );
        assert!(package.files[2].is_link());
        assert_eq!(package.files[2].link, "tool");
        // 머리를 읽고 나면 내용의 첫머리다.
        assert_eq!(reader, b"PAYLOAD");
    }

    #[test]
    fn the_signed_part_is_the_header_as_stored() {
        let header = build_header(&[(1000, Value::Text("demo"))]);
        let package = build_package(&header, b"payload");
        let signed = read_signed(&mut &package[..]).unwrap();
        // 시험용 패키지에는 서명이 없다.
        assert_eq!(signed.signature, None);
        assert_eq!(signed.header, header);
        assert_eq!(signed.header[..4], [0x8E, 0xAD, 0xE8, 0x01]);
        assert!(read_signed(&mut &b"not a package"[..]).is_err());
    }

    #[test]
    fn versions_compare_the_way_rpm_does() {
        use Ordering::{Equal, Greater, Less};
        for (first, second, expected) in [
            ("1.0", "1.0", Equal),
            ("1.0", "2.0", Less),
            ("2.0.1", "2.0", Greater),
            ("1.10", "1.9", Greater),
            ("1.05", "1.5", Equal),
            ("1.0a", "1.0", Greater),
            ("1.a", "1.1", Less),
            ("5.5p10", "5.5p2", Greater),
            ("30.el9_6", "30.el9", Greater),
            ("1.0~rc1", "1.0", Less),
            ("1.0~rc1", "1.0~rc2", Less),
            ("1.0^git1", "1.0", Greater),
            ("1.0^git1", "1.0.1", Less),
            ("1_0", "1.0", Equal),
            ("fc4", "fc.4", Equal),
            ("", "", Equal),
        ] {
            assert_eq!(
                compare_versions(first, second),
                expected,
                "{first} vs {second}"
            );
            assert_eq!(
                compare_versions(second, first),
                expected.reverse(),
                "{second} vs {first}"
            );
        }
        let mut old = Package::read(&mut sample().as_slice()).unwrap();
        let new = Package {
            epoch: Some(1),
            version: "0.1".to_string(),
            ..old.clone()
        };
        assert_eq!(new.compare(&old), Greater);
        old.release = "10.el9".to_string();
        assert!(
            old.matches("demo")
                && old.matches("demo-1.2-10.el9.x86_64")
                && old.matches("demo.x86_64")
        );
        assert!(!old.matches("dem") && !old.matches("demo-1.2-3.el9"));
    }

    #[test]
    fn bad_packages_are_refused() {
        assert!(Package::read(&mut b"MZ not an rpm".as_slice()).is_err());
        let bytes = sample();
        assert!(Package::read(&mut &bytes[..120]).is_err());
        // 루트 밖을 가리키는 경로.
        let header = build_header(&[
            (1000, Value::Text("evil")),
            (1116, Value::Numbers(&[0])),
            (1117, Value::Texts(&["passwd"])),
            (1118, Value::Texts(&["/usr/../../etc/"])),
        ]);
        assert!(Package::read(&mut build_package(&header, b"").as_slice()).is_err());
        // 이름에 경로가 든 패키지.
        let header = build_header(&[(1000, Value::Text("../x"))]);
        assert!(Package::read(&mut build_package(&header, b"").as_slice()).is_err());
    }
}
