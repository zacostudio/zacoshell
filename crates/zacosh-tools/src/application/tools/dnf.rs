//! `dnf`, `yum`: 패키지 저장소에서 RedHat 계열 패키지를 내려받아 쉘의 루트 폴더에 설치한다.
//!
//! 저장소 설정은 `/etc/yum.repos.d/*.repo`, 받아 둔 목록과 패키지는 `/var/cache/dnf/저장소`에 둔다.
//! 파일을 푸는 일은 `rpm` 도구의 것을 그대로 쓴다.

use std::cell::RefCell;
use std::io::{self, BufReader, Read, Write};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::{ExitStatus, account};

use super::rpm::{self, Installed};
use super::unix;
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::comps::{self, Comps, Level};
use crate::domain::digest::{Algorithm, Digest};
use crate::domain::options::{Mode, Parsed, Spec};
use crate::domain::port::{Create, Files};
use crate::domain::repo::{
    self, Available, Capability, Evr, Plan, Repository, Universe, parse_configuration,
};
use crate::domain::{inflate, openpgp, xz, zstd};

const HELP: &str = "\
Usage: dnf [options] COMMAND

List of Main Commands:

install                   install a package or packages on your system
remove                    remove a package or packages from your system
upgrade                   upgrade a package or packages on your system
group                     display, or use, the groups information
list                      list a package or groups of packages
info                      display details about a package or group of packages
search                    search package details for the given string
provides                  find what package provides the given value
repolist                  display the configured software repositories
makecache                 generate the metadata cache
clean                     remove cached data

General DNF options:
  -y, --assumeyes       automatically answer yes for all questions
      --assumeno        automatically answer no for all questions
  -q, --quiet           quiet operation
  -C, --cacheonly       run entirely from system cache, don't update cache
      --refresh         set metadata as expired before running the command
      --downloadonly    only download packages
      --with-optional   also install the optional packages of a group
      --enablerepo=ID   enable an additional repository
      --disablerepo=ID  disable a repository
      --help        display this help and exit
      --version     output version information and exit

Packages are installed into the shell's root folder. Repositories are listed in
/etc/yum.repos.d. Scriptlets run in this shell (--noscripts skips them).
Package signatures are checked against the repository's gpgkey when it sets
gpgcheck=1 (--nogpgcheck skips that); downloads are also verified against the
checksums in the repository metadata.
";

pub(crate) const TOOL: Tool = Tool {
    name: "dnf",
    run,
    help: HELP,
    usage_status: 1,
};

pub(crate) const YUM: Tool = Tool {
    name: "yum",
    run,
    help: HELP,
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("y", "assumeyes"),
    Spec::long("assumeno"),
    Spec::new("q", "quiet"),
    Spec::new("C", "cacheonly"),
    Spec::new("v", "verbose"),
    Spec::long("refresh"),
    Spec::long("downloadonly"),
    Spec::long("nogpgcheck"),
    Spec::long("noscripts"),
    Spec::long("best"),
    Spec::long("nobest"),
    Spec::long("allowerasing"),
    Spec::long("with-optional"),
    Spec::long("hidden"),
    Spec::long("ids"),
    Spec::long("installed"),
    Spec::long("available"),
    Spec::long("skip-broken"),
    Spec::long("enablerepo").value(),
    Spec::long("disablerepo").value(),
    Spec::long("setopt").value(),
    Spec::long("releasever").value(),
];

const CONFIGURATION: &str = "/etc/yum.repos.d";
const CACHE: &str = "/var/cache/dnf";
/// 받아 둔 목록을 이만큼 지나면 다시 받는다 (dnf의 기본값과 같다).
const EXPIRES: Duration = Duration::from_secs(48 * 3600);

/// 저장소 설정이 하나도 없을 때 만들어 두는 것.
const DEFAULT_CONFIGURATION: &str = "\
# zacosh가 만든 기본 저장소 설정이다. 고쳐 써도 된다.
[baseos]
name=Rocky Linux $releasever - BaseOS
baseurl=https://dl.rockylinux.org/pub/rocky/$releasever/BaseOS/$basearch/os/
enabled=1
gpgcheck=1
gpgkey=https://dl.rockylinux.org/pub/rocky/RPM-GPG-KEY-Rocky-$releasever

[appstream]
name=Rocky Linux $releasever - AppStream
baseurl=https://dl.rockylinux.org/pub/rocky/$releasever/AppStream/$basearch/os/
enabled=1
gpgcheck=1
gpgkey=https://dl.rockylinux.org/pub/rocky/RPM-GPG-KEY-Rocky-$releasever
";

/// EPEL의 기본 설정. Rocky의 것과 다른 파일에 둔다: 패키지 `rocky-repos`가 `rocky.repo`를 자기 것으로
/// 바꿔 놓아도 남는다. 패키지 `epel-release`를 깔면 그 패키지의 `epel.repo`가 이 파일을 대신한다.
const EPEL_CONFIGURATION: &str = "\
# zacosh가 만든 기본 저장소 설정이다. 고쳐 써도 된다. 끄려면 enabled=0으로 바꾼다.
[epel]
name=Extra Packages for Enterprise Linux $releasever - $basearch
baseurl=https://dl.fedoraproject.org/pub/epel/$releasever/Everything/$basearch/
enabled=1
gpgcheck=1
gpgkey=https://dl.fedoraproject.org/pub/epel/RPM-GPG-KEY-EPEL-$releasever
";

/// 0.1.15까지의 기본 설정: EPEL이 `rocky.repo` 안에 함께 있었다.
const JOINED_CONFIGURATION: &str = "\
# zacosh가 만든 기본 저장소 설정이다. 고쳐 써도 된다.
[baseos]
name=Rocky Linux $releasever - BaseOS
baseurl=https://dl.rockylinux.org/pub/rocky/$releasever/BaseOS/$basearch/os/
enabled=1
gpgcheck=1
gpgkey=https://dl.rockylinux.org/pub/rocky/RPM-GPG-KEY-Rocky-$releasever

[appstream]
name=Rocky Linux $releasever - AppStream
baseurl=https://dl.rockylinux.org/pub/rocky/$releasever/AppStream/$basearch/os/
enabled=1
gpgcheck=1
gpgkey=https://dl.rockylinux.org/pub/rocky/RPM-GPG-KEY-Rocky-$releasever

[epel]
name=Extra Packages for Enterprise Linux $releasever - $basearch
baseurl=https://dl.fedoraproject.org/pub/epel/$releasever/Everything/$basearch/
enabled=1
gpgcheck=1
gpgkey=https://dl.fedoraproject.org/pub/epel/RPM-GPG-KEY-EPEL-$releasever
";

/// 서명 확인을 넣기 전에 만들어 두던 기본 설정. 고치지 않은 채 남아 있으면 새것으로 바꾼다.
const OLD_DEFAULT_CONFIGURATION: &str = "\
# zacosh가 만든 기본 저장소 설정이다. 고쳐 써도 된다.
[baseos]
name=Rocky Linux $releasever - BaseOS
baseurl=https://dl.rockylinux.org/pub/rocky/$releasever/BaseOS/$basearch/os/
enabled=1

[appstream]
name=Rocky Linux $releasever - AppStream
baseurl=https://dl.rockylinux.org/pub/rocky/$releasever/AppStream/$basearch/os/
enabled=1
";

/// 받아 둔 목록과 패키지를 두는 곳. `root`가 아니면 dnf처럼 자기 것을 `/var/tmp` 아래에 따로 둔다.
fn cache(context: &ToolContext<'_>) -> String {
    if unix::current(context) == account::ROOT {
        CACHE.to_string()
    } else {
        format!("/var/tmp/dnf-{}", unix::login(context))
    }
}

/// 패키지를 설치하고 지우는 일은 `root`만 한다. 아니면 dnf와 같은 말로 알리고 `false`를 돌려준다.
fn is_root(context: &mut ToolContext<'_>) -> bool {
    if unix::current(context) == account::ROOT {
        return true;
    }
    fail(
        context,
        format_args!(
            "This command has to be run with superuser privileges (under the root user on most systems)."
        ),
    );
    false
}

fn fail(context: &mut ToolContext<'_>, message: std::fmt::Arguments<'_>) {
    let _ = writeln!(context.stderr, "Error: {message}");
}

/// 저장소의 공개 키들을 읽는다. 받아 온 키는 캐시에 둔다.
fn load_keys(
    context: &mut ToolContext<'_>,
    repository: &Repository,
) -> io::Result<Vec<openpgp::PublicKey>> {
    let files = context.files;
    let cache = cache(context);
    let mut keys = Vec::new();
    for url in &repository.keys {
        let bytes = if let Some(path) = url.strip_prefix("file://") {
            let mut bytes = Vec::new();
            match files.open(path) {
                Ok(mut file) => file.read_to_end(&mut bytes)?,
                // 그 키를 설치하는 패키지가 아직 없을 수 있다.
                Err(_) => continue,
            };
            bytes
        } else {
            let name = url.rsplit('/').next().unwrap_or("key");
            let folder = format!("{cache}/{}/keys", repository.id);
            let path = format!("{folder}/{name}");
            let mut bytes = Vec::new();
            match files.open(&path) {
                Ok(mut file) => {
                    file.read_to_end(&mut bytes)?;
                }
                Err(_) => {
                    context.network.get(url)?.body.read_to_end(&mut bytes)?;
                    rpm::make_directories(files, &folder)?;
                    write_file(files, &path, &bytes)?;
                }
            }
            bytes
        };
        // 글로 싼 것이 보통이지만 날것도 받는다.
        let binary = std::str::from_utf8(&bytes)
            .ok()
            .and_then(openpgp::dearmor)
            .unwrap_or(bytes);
        let found = openpgp::public_keys(&binary);
        for key in &found {
            writeln!(
                context.stdout,
                "Importing GPG key 0x{:08X}:\n From       : {url}",
                key.id & 0xFFFF_FFFF
            )?;
        }
        keys.extend(found);
    }
    Ok(keys)
}

/// 받은 패키지들의 서명을 확인한다. `wanted`는 (저장소 번호, 패키지 파일의 경로)들이다.
///
/// 서명은 패키지의 머리에 한 것이다. 머리에는 내용의 요약값이 들어 있고 설치할 때 그것을 확인한다.
fn signatures_hold(
    context: &mut ToolContext<'_>,
    repositories: &[Repository],
    wanted: &[(usize, &str)],
) -> io::Result<bool> {
    let mut loaded: Vec<Option<Vec<openpgp::PublicKey>>> = vec![None; repositories.len()];
    let mut problems: Vec<String> = Vec::new();
    for (number, path) in wanted {
        context.check()?;
        let repository = &repositories[*number];
        if !repository.check_signatures {
            continue;
        }
        if loaded[*number].is_none() {
            let keys = match load_keys(context, repository) {
                Ok(keys) => keys,
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => return Err(error),
                Err(error) => {
                    problems.push(format!(
                        "cannot read the GPG keys of repo '{}': {}",
                        repository.id,
                        describe(&error)
                    ));
                    Vec::new()
                }
            };
            loaded[*number] = Some(keys);
        }
        let keys = loaded[*number].as_deref().unwrap_or_default();
        let file = path.rsplit('/').next().unwrap_or(path);
        let signed = match context
            .files
            .open(path)
            .and_then(|mut reader| crate::domain::rpm::read_signed(&mut *reader))
        {
            Ok(signed) => signed,
            Err(error) => {
                problems.push(format!("{file}: {}", describe(&error)));
                continue;
            }
        };
        let Some(blob) = signed.signature else {
            problems.push(format!("Package {file} is not signed"));
            continue;
        };
        let signature = match openpgp::signature(&blob) {
            Ok(signature) => signature,
            Err(openpgp::Problem::Unsupported(what)) => {
                problems.push(format!("{file}: unsupported signature ({what})"));
                continue;
            }
            Err(_) => {
                problems.push(format!("{file}: the signature cannot be read"));
                continue;
            }
        };
        // 서명한 키가 적혀 있으면 그 키로, 아니면 가진 키를 모두 대 본다.
        let candidates: Vec<&openpgp::PublicKey> = keys
            .iter()
            .filter(|key| signature.issuer.is_none_or(|issuer| issuer == key.id))
            .collect();
        if candidates.is_empty() {
            problems.push(format!("Public key for {file} is not installed"));
            continue;
        }
        if !candidates
            .iter()
            .any(|key| openpgp::verify(&signature, key, &[&signed.header]).is_ok())
        {
            problems.push(format!("{file}: BAD signature"));
        }
    }
    for problem in &problems {
        let _ = writeln!(context.stderr, "{problem}");
    }
    Ok(problems.is_empty())
}

/// dnf가 쓰는 크기 표기: `55 k`, `2.0 M`.
fn size_text(bytes: u64) -> String {
    let mut value = bytes as f64;
    let mut unit = "";
    for next in ["k", "M", "G", "T"] {
        if value < 1024.0 {
            break;
        }
        value /= 1024.0;
        unit = next;
    }
    if unit.is_empty() {
        format!("{bytes}  ")
    } else if value < 10.0 {
        format!("{value:.1} {unit}")
    } else {
        format!("{value:.0} {unit}")
    }
}

/// `*`와 `?`가 든 무늬에 맞는가.
fn wildcard(pattern: &str, text: &str) -> bool {
    let (pattern, text): (Vec<char>, Vec<char>) =
        (pattern.chars().collect(), text.chars().collect());
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, t));
            p += 1;
        } else if let Some((star_p, star_t)) = star {
            p = star_p + 1;
            t = star_t + 1;
            star = Some((star_p, star_t + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

fn is_pattern(text: &str) -> bool {
    text.contains(['*', '?'])
}

fn read_text(files: &dyn Files, path: &str) -> io::Result<String> {
    let mut text = String::new();
    files.open(path)?.read_to_string(&mut text)?;
    Ok(text)
}

fn write_file(files: &dyn Files, path: &str, bytes: &[u8]) -> io::Result<()> {
    let _ = files.remove_file(path);
    let mut out = files.create(path, Create::Truncate)?;
    out.write_all(bytes)?;
    out.flush()
}

/// 쓸 저장소들. 설정이 하나도 없으면 기본 설정을 만들어 둔다.
fn repositories(context: &mut ToolContext<'_>, parsed: &Parsed) -> io::Result<Vec<Repository>> {
    // 기본 설정은 쉘이 스스로 놓는 파일이다. 누가 처음 불렀든 놓는다.
    let files = context.all_files;
    let listed = |files: &dyn Files| -> Vec<String> {
        let mut names: Vec<String> = files
            .read_directory(CONFIGURATION)
            .unwrap_or_default()
            .into_iter()
            .map(|entry| entry.name)
            .filter(|name| name.ends_with(".repo"))
            .collect();
        names.sort();
        names
    };
    let mut names = listed(files);
    if names.is_empty() && rpm::inside_root(CONFIGURATION) {
        rpm::make_directories(files, CONFIGURATION)?;
        write_file(
            files,
            &format!("{CONFIGURATION}/rocky.repo"),
            DEFAULT_CONFIGURATION.as_bytes(),
        )?;
        names = listed(files);
    }
    // EPEL은 따로 둔다. 한 번만 놓는다: 놓았다는 표시가 있으면 사람이 지운 것이므로 다시 만들지 않는다.
    let marker = format!("{CONFIGURATION}/.zacosh-epel");
    // Rocky의 저장소를 쓰는 설정(쉘의 기본 설정이나 패키지 `rocky-repos`)일 때만이다.
    if rpm::inside_root(CONFIGURATION)
        && names.iter().any(|name| name == "rocky.repo")
        && files.metadata(&marker).is_err()
    {
        // 예전 기본 설정을 고치지 않고 쓰는 중이면 그 안에 EPEL이 이미 있다. 둘로 나눈다.
        let joined = format!("{CONFIGURATION}/rocky.repo");
        if read_text(files, &joined).is_ok_and(|text| text == JOINED_CONFIGURATION) {
            write_file(files, &joined, DEFAULT_CONFIGURATION.as_bytes())?;
        }
        if !names.iter().any(|name| name == "epel.repo") {
            write_file(
                files,
                &format!("{CONFIGURATION}/epel.repo"),
                EPEL_CONFIGURATION.as_bytes(),
            )?;
        }
        write_file(files, &marker, b"")?;
        names = listed(files);
    }
    let release = parsed.value("releasever").unwrap_or("9");
    let variables = [
        ("releasever", release),
        ("basearch", "x86_64"),
        ("sigcontentdir", "pub/sig"),
        ("contentdir", "pub/rocky"),
        ("rltype", ""),
    ];
    let mut found: Vec<Repository> = Vec::new();
    for name in names {
        let path = format!("{CONFIGURATION}/{name}");
        let mut text = read_text(files, &path)?;
        if text == OLD_DEFAULT_CONFIGURATION && rpm::inside_root(CONFIGURATION) {
            write_file(files, &path, DEFAULT_CONFIGURATION.as_bytes())?;
            text = DEFAULT_CONFIGURATION.to_string();
        }
        found.extend(parse_configuration(&text, &variables));
    }
    for (key, value) in &parsed.options {
        let Some(value) = value else { continue };
        for repository in &mut found {
            if value.split(',').any(|id| wildcard(id, &repository.id)) {
                match *key {
                    "enablerepo" => repository.enabled = true,
                    "disablerepo" => repository.enabled = false,
                    _ => {}
                }
            }
        }
    }
    found.retain(|repository| repository.enabled);
    Ok(found)
}

/// 읽은 것의 해시를 함께 셈하는 읽개.
struct Hashing {
    inner: Box<dyn Read>,
    digest: Rc<RefCell<Digest>>,
}

impl Read for Hashing {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buffer)?;
        self.digest.borrow_mut().update(&buffer[..count]);
        Ok(count)
    }
}

fn hashing(inner: Box<dyn Read>) -> (Hashing, Rc<RefCell<Digest>>) {
    let digest = Rc::new(RefCell::new(Digest::new(Algorithm::Sha256)));
    (
        Hashing {
            inner,
            digest: Rc::clone(&digest),
        },
        digest,
    )
}

fn finish(digest: &Rc<RefCell<Digest>>) -> String {
    digest.replace(Digest::new(Algorithm::Sha256)).finish()
}

/// 저장소의 주소가 될 수 있는 것들: 설정에 적힌 주소, 아니면 지난번에 쓴 거울, 아니면 거울 목록을 받아서.
fn candidates(
    context: &mut ToolContext<'_>,
    repository: &Repository,
    parsed: &Parsed,
    offline: bool,
) -> io::Result<Vec<String>> {
    if !repository.base.is_empty() {
        return Ok(vec![repository.base.clone()]);
    }
    let cache = cache(context);
    let saved = read_text(context.files, &format!("{cache}/{}/mirror", repository.id))
        .map(|text| text.trim().to_string())
        .unwrap_or_default();
    if offline {
        return Ok(vec![saved]);
    }
    let mut text = String::new();
    context
        .network
        .get(&repository.mirrors)?
        .body
        .take(4 << 20)
        .read_to_string(&mut text)?;
    let mut found = repo::pick_mirrors(&text);
    if found.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the mirror list names no usable server",
        ));
    }
    // 지난번에 잘 되던 거울을 먼저 쓴다.
    if !parsed.has("refresh")
        && let Some(at) = found.iter().position(|base| *base == saved)
    {
        found.swap(0, at);
    }
    Ok(found)
}

/// 패키지를 받아 올 주소를 정한다. 거울 목록을 쓰는 저장소는 지난번 거울이 답하는지 보고, 아니면 다른 거울을 찾는다.
fn settle(
    context: &mut ToolContext<'_>,
    repository: &mut Repository,
    parsed: &Parsed,
) -> io::Result<()> {
    if !repository.base.is_empty() {
        return Ok(());
    }
    let files = context.files;
    let folder = format!("{}/{}", cache(context), repository.id);
    let mut last_error = io::Error::new(io::ErrorKind::InvalidData, "no mirror answered");
    for base in candidates(context, repository, parsed, false)?
        .into_iter()
        .take(8)
    {
        let probe = context
            .network
            .get(&format!("{base}repodata/repomd.xml"))
            .and_then(|download| io::copy(&mut download.body.take(16 << 20), &mut io::sink()));
        match probe {
            Ok(_) => {
                rpm::make_directories(files, &folder)?;
                write_file(files, &format!("{folder}/mirror"), base.as_bytes())?;
                repository.base = base;
                return Ok(());
            }
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

/// 저장소 하나의 패키지 목록을 얻는다: 받아 둔 것이 새것이면 그것을, 아니면 내려받아서.
fn load(
    context: &mut ToolContext<'_>,
    repository: &mut Repository,
    number: usize,
    parsed: &Parsed,
) -> io::Result<Vec<Available>> {
    let files = context.files;
    let folder = format!("{}/{}", cache(context), repository.id);
    let (index_path, cache_path, mark_path) = (
        format!("{folder}/repomd.xml"),
        format!("{folder}/packages.cache"),
        format!("{folder}/primary.checksum"),
    );
    let cached = |files: &dyn Files| -> io::Result<Vec<Available>> {
        repo::read_cache(BufReader::new(files.open(&cache_path)?), number)
    };
    let fresh = files.metadata(&index_path).is_ok_and(|metadata| {
        SystemTime::now()
            .duration_since(metadata.modified)
            .is_ok_and(|age| age < EXPIRES)
    });
    if parsed.has("cacheonly") || (fresh && !parsed.has("refresh")) {
        match cached(files) {
            Ok(packages) => {
                // 주소는 패키지를 받을 때 정한다 (`settle`).
                return Ok(packages);
            }
            Err(error) if parsed.has("cacheonly") => {
                return Err(io::Error::new(
                    error.kind(),
                    format!("Cache-only enabled but no cache for '{}'", repository.id),
                ));
            }
            Err(_) => {}
        }
    }
    rpm::make_directories(files, &folder)?;
    // 거울이 여럿이면 답하는 것을 찾을 때까지 차례로 물어본다.
    let mut index_bytes = Vec::new();
    let mut last_error = None;
    for base in candidates(context, repository, parsed, false)?
        .into_iter()
        .take(8)
    {
        index_bytes.clear();
        let fetched = context
            .network
            .get(&format!("{base}repodata/repomd.xml"))
            .and_then(|download| download.body.take(16 << 20).read_to_end(&mut index_bytes));
        match fetched {
            Ok(_) => {
                if !repository.mirrors.is_empty() && repository.base.is_empty() {
                    write_file(files, &format!("{folder}/mirror"), base.as_bytes())?;
                }
                repository.base = base;
                last_error = None;
                break;
            }
            Err(error) => last_error = Some(error),
        }
    }
    if let Some(error) = last_error {
        return Err(error);
    }
    let repository = &*repository;
    let index = repo::parse_index(index_bytes.as_slice())?;
    let primary = index
        .iter()
        .find(|data| data.kind == "primary")
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "the repository has no package list",
            )
        })?;
    // 목록이 그대로면 받아 둔 것을 쓴다.
    if read_text(files, &mark_path).is_ok_and(|mark| mark.trim() == primary.checksum.1)
        && let Ok(packages) = cached(files)
    {
        write_file(files, &index_path, &index_bytes)?;
        return Ok(packages);
    }
    if primary.checksum.0 != "sha256" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "the package list uses an unsupported checksum ({})",
                primary.checksum.0
            ),
        ));
    }
    let started = SystemTime::now();
    let download = context
        .network
        .get(&format!("{}{}", repository.base, primary.location))?;
    let (body, digest) = hashing(download.body);
    let mut packages = if primary.location.ends_with(".gz") {
        repo::parse_primary(inflate::Decoder::new(body))?
    } else if primary.location.ends_with(".zst") {
        repo::parse_primary(zstd::Decoder::new(body))?
    } else if primary.location.ends_with(".xz") {
        repo::parse_primary(xz::Decoder::new(body))?
    } else if primary.location.ends_with(".xml") {
        repo::parse_primary(body)?
    } else {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "the package list is compressed in a way that is not supported yet ({})",
                primary.location.rsplit('.').next().unwrap_or_default()
            ),
        ));
    };
    if !finish(&digest).eq_ignore_ascii_case(&primary.checksum.1) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the package list does not match its checksum",
        ));
    }
    for package in &mut packages {
        package.repository = number;
    }
    let mut text = Vec::new();
    repo::write_cache(&mut text, &packages)?;
    write_file(files, &cache_path, &text)?;
    write_file(files, &mark_path, primary.checksum.1.as_bytes())?;
    write_file(files, &index_path, &index_bytes)?;
    if !parsed.has("quiet") {
        let seconds = started.elapsed().map_or(0, |elapsed| elapsed.as_secs());
        writeln!(
            context.stdout,
            "{:<52.52} {:>7}     {:02}:{:02}",
            repository.name,
            size_text(primary.size),
            seconds / 60,
            seconds % 60
        )?;
    }
    Ok(packages)
}

/// 모든 저장소의 목록을 모은다.
fn load_all(
    context: &mut ToolContext<'_>,
    repositories: &mut [Repository],
    parsed: &Parsed,
) -> io::Result<Vec<Available>> {
    let mut all = Vec::new();
    for (number, repository) in repositories.iter_mut().enumerate() {
        context.check()?;
        match load(context, repository, number, parsed) {
            Ok(packages) => all.extend(packages),
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => return Err(error),
            Err(error) => {
                let why = if error.raw_os_error().is_some() {
                    describe(&error)
                } else {
                    error.to_string()
                };
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "Failed to download metadata for repo '{}': {why}",
                        repository.id
                    ),
                ));
            }
        }
    }
    Ok(all)
}

fn evr_of(installed: &Installed) -> Evr {
    Evr::new(
        installed.package.epoch.unwrap_or(0),
        &installed.package.version,
        &installed.package.release,
    )
}

/// 지금 설치되어 있는 것과 쉘이 스스로 내놓는 것.
struct System<'a> {
    installed: &'a [Installed],
    files: &'a dyn Files,
}

impl repo::Installed for System<'_> {
    fn satisfies(&self, wanted: &Capability) -> bool {
        let name = wanted.name.as_str();
        // 쉘과 쉘에 든 도구는 그 자리에 있는 것으로 친다.
        let own = name
            .strip_prefix("/usr/bin/")
            .or_else(|| name.strip_prefix("/bin/"))
            .is_some_and(|tool| {
                matches!(tool, "sh" | "bash") || crate::application::find(tool).is_some()
            });
        own || self.installed.iter().any(|found| {
            let package = &found.package;
            if package.name == name {
                return wanted.satisfied_by(&Capability::exactly(name, evr_of(found)));
            }
            package.provides.iter().any(|provided| provided == name)
                || (name.starts_with('/') && package.files.iter().any(|file| file.path == name))
        }) || (name.starts_with('/') && self.files.metadata(name).is_ok())
    }

    fn version(&self, name: &str, architecture: &str) -> Option<Evr> {
        self.installed
            .iter()
            .find(|found| found.package.name == name && found.package.architecture == architecture)
            .map(evr_of)
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let Some((command, rest)) = parsed.operands.split_first() else {
        context.stdout.write_all(HELP.as_bytes())?;
        return Ok(FAILURE);
    };
    let prefixed = |first: &str| -> Vec<String> {
        std::iter::once(first.to_string())
            .chain(rest.iter().cloned())
            .collect()
    };
    let result = match command.as_str() {
        "install" | "upgrade" | "update" => {
            if !is_root(context) {
                return Ok(FAILURE);
            }
            transaction(context, &parsed, command != "install", rest)
        }
        "remove" | "erase" => {
            if !is_root(context) {
                return Ok(FAILURE);
            }
            remove(context, &parsed, rest)
        }
        "group" | "groups" | "grp" => group(context, &parsed, rest),
        "groupinstall" => group(context, &parsed, &prefixed("install")),
        "groupupdate" | "groupupgrade" => group(context, &parsed, &prefixed("upgrade")),
        "groupremove" | "grouperase" => group(context, &parsed, &prefixed("remove")),
        "grouplist" => group(context, &parsed, &prefixed("list")),
        "groupinfo" => group(context, &parsed, &prefixed("info")),
        "list" => list(context, &parsed, rest),
        "info" => info(context, &parsed, rest),
        "search" => search(context, &parsed, rest),
        "provides" | "whatprovides" => provides(context, &parsed, rest),
        "repolist" => {
            let found = repositories(context, &parsed)?;
            writeln!(context.stdout, "{:<40} repo name", "repo id")?;
            for repository in found {
                writeln!(context.stdout, "{:<40} {}", repository.id, repository.name)?;
            }
            Ok(ExitStatus::SUCCESS)
        }
        "makecache" => makecache(context, &parsed),
        "clean" => clean(context, &parsed),
        other => {
            let _ = writeln!(
                context.stderr,
                "No such command: {other}. Please use {} --help",
                context.tool.name
            );
            Ok(FAILURE)
        }
    };
    match result {
        Err(error)
            if error.kind() == io::ErrorKind::InvalidData
                || error.kind() == io::ErrorKind::Unsupported =>
        {
            fail(context, format_args!("{error}"));
            Ok(FAILURE)
        }
        result => result,
    }
}

/// 저장소 목록과 설치된 것을 함께 읽는다.
fn gather(
    context: &mut ToolContext<'_>,
    parsed: &Parsed,
) -> io::Result<(Vec<Repository>, Vec<Available>, Vec<Installed>)> {
    let mut found = repositories(context, parsed)?;
    if found.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("There are no enabled repositories in \"{CONFIGURATION}\"."),
        ));
    }
    let packages = load_all(context, &mut found, parsed)?;
    let installed = rpm::database(context);
    Ok((found, packages, installed))
}

/// 명령줄에 직접 준 패키지 파일들이 속한 저장소의 이름 (dnf와 같다).
const COMMAND_LINE: &str = "@commandline";
/// 직접 준 패키지 파일을 가리키는 이름의 앞머리 (`@commandline:경로`).
const LOCAL: &str = "@commandline:";

/// "예"라고 답했는가.
fn agreed(context: &mut ToolContext<'_>, parsed: &Parsed) -> io::Result<bool> {
    if parsed.has("assumeyes") {
        return Ok(true);
    }
    if parsed.has("assumeno") {
        return Ok(false);
    }
    write!(context.stdout, "Is this ok [y/N]: ")?;
    context.stdout.flush()?;
    let mut answer = Vec::new();
    let mut byte = [0u8; 1];
    while context.stdin.read(&mut byte)? == 1 && byte[0] != b'\n' {
        answer.push(byte[0]);
    }
    let answer = String::from_utf8_lossy(&answer).trim().to_ascii_lowercase();
    Ok(matches!(answer.as_str(), "y" | "yes"))
}

const RULE: &str =
    "================================================================================";

/// 받아 둔 패키지 목록이 낡았다: 목록에 있는 파일이 저장소에는 이미 없다.
#[derive(Debug)]
struct Stale {
    repository: String,
    message: String,
}

impl std::fmt::Display for Stale {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for Stale {}

/// 설치나 올리기를 한다. 받아 둔 목록이 낡아서 패키지를 받지 못했으면 목록을 새로 받아 한 번 더 한다.
///
/// 저장소는 패키지의 새 판을 올리면서 옛 파일을 지운다. 목록은 이틀 동안 받아 둔 것을 쓰므로, 그 사이에
/// 바뀐 패키지는 "서버에 그런 파일이 없다"(404)로 끝났다. 새 목록에서는 판이 달라졌을 수 있어 처음부터 다시
/// 푼다 (물음도 다시 한다).
fn transaction(
    context: &mut ToolContext<'_>,
    parsed: &Parsed,
    upgrade: bool,
    names: &[String],
) -> io::Result<ExitStatus> {
    let stale = match transaction_once(context, parsed, upgrade, names) {
        Err(error) if error.get_ref().is_some_and(|inner| inner.is::<Stale>()) => error,
        other => return other,
    };
    let repository = stale
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<Stale>())
        .map(|stale| stale.repository.clone())
        .unwrap_or_default();
    writeln!(
        context.stdout,
        "The package list of repo '{repository}' was out of date. Getting the new list and starting again."
    )?;
    match transaction_once(context, parsed, upgrade, names) {
        Err(error) if error.get_ref().is_some_and(|inner| inner.is::<Stale>()) => {
            fail(context, format_args!("{error}"));
            Ok(FAILURE)
        }
        other => other,
    }
}

fn transaction_once(
    context: &mut ToolContext<'_>,
    parsed: &Parsed,
    upgrade: bool,
    names: &[String],
) -> io::Result<ExitStatus> {
    if !upgrade && names.is_empty() {
        fail(
            context,
            format_args!("Need to pass a list of pkgs to install"),
        );
        return Ok(FAILURE);
    }
    let (mut repositories, mut packages, installed) = gather(context, parsed)?;
    // 패키지 파일을 직접 준 것(`dnf install ./파일.rpm`): 그 파일을 `@commandline`이라는 저장소의 패키지로
    // 넣는다. 그 패키지가 필요로 하는 것은 다른 저장소에서 찾는다.
    let mut names = names.to_vec();
    {
        for name in &mut names {
            if !name.ends_with(".rpm") {
                continue;
            }
            if name.contains("://") {
                fail(
                    context,
                    format_args!(
                        "{name}: package URLs are not supported; download the file and give its path"
                    ),
                );
                return Ok(FAILURE);
            }
            let path = context.resolve(name);
            let read = context.files.open(&path).and_then(|mut file| {
                let package = crate::domain::rpm::Package::read(&mut *file)?;
                Ok((
                    package,
                    context.files.metadata(&path).map_or(0, |found| found.size),
                ))
            });
            let (package, size) = match read {
                Ok(read) => read,
                Err(error) => {
                    fail(
                        context,
                        format_args!("Can not load RPM file: {name}: {}", describe(&error)),
                    );
                    return Ok(FAILURE);
                }
            };
            let number = match repositories
                .iter()
                .position(|found| found.id == COMMAND_LINE)
            {
                Some(number) => number,
                None => {
                    repositories.push(Repository {
                        id: COMMAND_LINE.to_string(),
                        name: COMMAND_LINE.to_string(),
                        base: String::new(),
                        mirrors: String::new(),
                        enabled: true,
                        // dnf의 기본값(`localpkg_gpgcheck=0`)처럼 직접 준 파일의 서명은 묻지 않는다.
                        check_signatures: false,
                        keys: Vec::new(),
                    });
                    repositories.len() - 1
                }
            };
            let evr = Evr::new(
                package.epoch.unwrap_or(0),
                &package.version,
                &package.release,
            );
            // 이 파일만 가리키는 이름. 저장소에 같은 이름의 패키지가 있어도 이 파일을 고르게 한다.
            let marker = format!("{COMMAND_LINE}:{path}");
            let mut provides = vec![
                Capability::exactly(&package.name, evr.clone()),
                Capability::named(&marker),
            ];
            let versions = |list: &[(u64, String)], index: usize| {
                list.get(index)
                    .map_or((0, String::new()), |(flags, version)| {
                        (*flags, version.clone())
                    })
            };
            provides.extend(package.provides.iter().enumerate().map(|(index, name)| {
                let (flags, version) = versions(&package.provide_versions, index);
                Capability::from_header(name, flags, &version)
            }));
            packages.push(Available {
                name: package.name.clone(),
                evr,
                architecture: package.architecture.clone(),
                location: path,
                checksum: String::new(),
                size,
                installed_size: package.size,
                summary: package.summary.clone(),
                provides,
                requires: package
                    .requires
                    .iter()
                    .enumerate()
                    .map(|(index, name)| {
                        let (flags, version) = versions(&package.require_versions, index);
                        Capability::from_header(name, flags, &version)
                    })
                    .collect(),
                files: package.files.iter().map(|file| file.path.clone()).collect(),
                repository: number,
            });
            *name = marker;
        }
    }
    let names = &names[..];
    let universe = Universe::new(&packages);
    let system = System {
        installed: &installed,
        files: context.files,
    };
    // 고른 그룹들: (id, 이름, 그 그룹에서 설치할 패키지들).
    let mut chosen: Vec<(String, String, Vec<String>)> = Vec::new();
    let mut known_groups: Option<Comps> = None;
    let mut missing_groups = false;
    // 달라고 한 이름들: 무늬는 풀고, `upgrade`에 이름이 없으면 설치된 것 전부다.
    let mut wanted: Vec<String> = Vec::new();
    if upgrade {
        // 직접 준 패키지 파일은 그대로 고른다.
        wanted.extend(names.iter().filter(|name| name.starts_with(LOCAL)).cloned());
        for found in &installed {
            let package = &found.package;
            if !names.is_empty()
                && !names
                    .iter()
                    .any(|name| wildcard(name, &package.name) || package.matches(name))
            {
                continue;
            }
            let newer = packages.iter().any(|available| {
                available.name == package.name
                    && available.architecture == package.architecture
                    && available.evr.compare(&evr_of(found)).is_gt()
            });
            if newer {
                wanted.push(format!("{}.{}", package.name, package.architecture));
            }
        }
    } else {
        for name in names {
            // `@그룹`과 `@^환경 그룹`은 그 그룹의 패키지들이다.
            if let Some(spec) = name.strip_prefix('@').filter(|_| !name.starts_with(LOCAL)) {
                let known = match &known_groups {
                    Some(known) => known,
                    None => known_groups.insert(load_groups(context, &mut repositories, parsed)?),
                };
                let picked = pick_groups(known, &[spec.to_string()], true);
                if picked.is_empty() {
                    let _ = writeln!(context.stderr, "Module or Group '{spec}' is not available.");
                    missing_groups = true;
                    continue;
                }
                for id in picked {
                    let Some(found) = known.group(&id) else {
                        continue;
                    };
                    let mut members = Vec::new();
                    for member in &found.packages {
                        let take = match member.level {
                            Level::Mandatory | Level::Default => true,
                            Level::Optional => parsed.has("with-optional"),
                            Level::Conditional => installed
                                .iter()
                                .any(|have| have.package.name == member.requires),
                        };
                        // 저장소에 없는 패키지는 dnf처럼 말없이 건너뛴다.
                        if !take || !packages.iter().any(|have| have.name == member.name) {
                            continue;
                        }
                        // 이미 있던 패키지는 그룹의 것으로 적지 않는다. 그룹을 지울 때 함께 지우지 않으려는 것이다.
                        let have = installed
                            .iter()
                            .any(|have| have.package.name == member.name);
                        if have {
                            continue;
                        }
                        members.push(member.name.clone());
                        if !wanted.contains(&member.name) {
                            wanted.push(member.name.clone());
                        }
                    }
                    if !chosen.iter().any(|(known, _, _)| *known == id) {
                        chosen.push((id, found.name.clone(), members));
                    }
                }
                continue;
            }
            if name.starts_with(LOCAL) {
                wanted.push(name.clone());
            } else if is_pattern(name) {
                let before = wanted.len();
                for available in &packages {
                    if wildcard(name, &available.name) && !wanted.contains(&available.name) {
                        wanted.push(available.name.clone());
                    }
                }
                if wanted.len() == before {
                    wanted.push(name.clone());
                }
            } else {
                wanted.push(name.clone());
            }
        }
    }
    if missing_groups && wanted.is_empty() && chosen.is_empty() {
        fail(context, format_args!("Nothing to do."));
        return Ok(FAILURE);
    }
    let plan = match universe.resolve(&wanted, &system) {
        Ok(plan) => plan,
        Err(problems) => {
            let missing: Vec<&str> = problems
                .iter()
                .filter_map(|problem| problem.strip_prefix("No match for argument: "))
                .collect();
            if !missing.is_empty() {
                for name in &missing {
                    let _ = writeln!(context.stderr, "No match for argument: {name}");
                }
                fail(
                    context,
                    format_args!("Unable to find a match: {}", missing.join(" ")),
                );
            } else {
                let _ = writeln!(context.stderr, "Error: ");
                for problem in problems {
                    let _ = writeln!(context.stderr, " Problem: {problem}");
                }
            }
            return Ok(FAILURE);
        }
    };
    for name in &plan.present {
        writeln!(context.stdout, "Package {name} is already installed.")?;
    }
    writeln!(context.stdout, "Dependencies resolved.")?;
    let group_names: Vec<&str> = chosen.iter().map(|(_, name, _)| name.as_str()).collect();
    if plan.install.is_empty() {
        // 패키지가 이미 다 있어도 그룹은 설치한 것으로 적어 둔다.
        mark_groups(context, &chosen)?;
        writeln!(context.stdout, "Nothing to do.\nComplete!")?;
        return Ok(ExitStatus::SUCCESS);
    }
    show_plan(
        context,
        &plan,
        &packages,
        &repositories,
        &system,
        &group_names,
    )?;
    if !agreed(context, parsed)? {
        writeln!(context.stdout, "Operation aborted.")?;
        return Ok(FAILURE);
    }

    // 내려받기.
    for (index, _) in &plan.install {
        let repository = &mut repositories[packages[*index].repository];
        if repository.id == COMMAND_LINE {
            continue;
        }
        if let Err(error) = settle(context, repository, parsed) {
            fail(
                context,
                format_args!(
                    "Cannot find a working mirror for repo '{}': {error}",
                    repository.id
                ),
            );
            return Ok(FAILURE);
        }
    }
    writeln!(context.stdout, "Downloading Packages:")?;
    let total = plan.install.len();
    let mut paths: Vec<String> = Vec::new();
    for (count, (index, _)) in plan.install.iter().enumerate() {
        context.check()?;
        let package = &packages[*index];
        let repository = &repositories[package.repository];
        // 직접 준 파일은 받을 것이 없다. 그 자리의 파일을 그대로 쓴다.
        if repository.id == COMMAND_LINE {
            paths.push(package.location.clone());
            continue;
        }
        let file = package
            .location
            .rsplit('/')
            .next()
            .unwrap_or(&package.location);
        let folder = format!("{}/{}/packages", cache(context), repository.id);
        let path = format!("{folder}/{file}");
        match fetch(
            context,
            &format!("{}{}", repository.base, package.location),
            &folder,
            &path,
            &package.checksum,
        ) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => return Err(error),
            Err(error) => {
                let why = if error.raw_os_error().is_some() {
                    describe(&error)
                } else {
                    error.to_string()
                };
                let message = format!("Error downloading packages:\n  {file}: {why}");
                // 서버에 그 파일이 없다: 받아 둔 목록이 낡았다. 목록을 버리고 부른 쪽이 다시 하게 한다.
                let index = format!("{}/{}/repomd.xml", cache(context), repository.id);
                if error.kind() == io::ErrorKind::NotFound
                    && !parsed.has("cacheonly")
                    && context.files.remove_file(&index).is_ok()
                {
                    // 낡은 목록을 준 거울일 수 있다. 다음에는 거울도 다시 고른다.
                    let _ = context.files.remove_file(&format!(
                        "{}/{}/mirror",
                        cache(context),
                        repository.id
                    ));
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        Stale {
                            repository: repository.id.clone(),
                            message,
                        },
                    ));
                }
                fail(context, format_args!("{message}"));
                return Ok(FAILURE);
            }
        }
        writeln!(
            context.stdout,
            "({}/{total}): {:<58.58} {:>7}",
            count + 1,
            file,
            size_text(package.size)
        )?;
        paths.push(path);
    }
    if !parsed.has("nogpgcheck") {
        let wanted: Vec<(usize, &str)> = plan
            .install
            .iter()
            .zip(&paths)
            .map(|((index, _), path)| (packages[*index].repository, path.as_str()))
            .collect();
        if !signatures_hold(context, &repositories, &wanted)? {
            fail(context, format_args!("GPG check FAILED"));
            return Ok(FAILURE);
        }
    }
    if parsed.has("downloadonly") {
        writeln!(
            context.stdout,
            "Complete!\nThe downloaded packages were saved in cache until the next successful transaction."
        )?;
        return Ok(ExitStatus::SUCCESS);
    }
    // 직접 준 파일은 저장소의 키로 확인하지 않았다. `rpm -i`가 하듯 확인한다: 틀린 서명이면 설치하지 않고,
    // 키가 없으면 경고만 하고, 서명이 없으면 그대로 둔다.
    if !parsed.has("nogpgcheck") {
        let given: Vec<String> = plan
            .install
            .iter()
            .zip(&paths)
            .filter(|((index, _), _)| repositories[packages[*index].repository].id == COMMAND_LINE)
            .map(|(_, path)| path.clone())
            .collect();
        if !given.is_empty() && !rpm::local_signatures_hold(context, &given) {
            fail(context, format_args!("GPG check FAILED"));
            return Ok(FAILURE);
        }
    }
    writeln!(context.stdout, "Running transaction")?;
    let noscripts = parsed.has("noscripts");
    let status = rpm::install(context, &paths, &|key| {
        matches!(key, "upgrade" | "nodeps" | "dnf" | "replacepkgs")
            || (key == "noscripts" && noscripts)
    })?;
    if status != ExitStatus::SUCCESS {
        fail(context, format_args!("Transaction failed"));
        return Ok(status);
    }
    // 설치하고 나면 받아 둔 패키지 파일은 지운다. 직접 준 파일은 그대로 둔다.
    let given: Vec<&str> = packages
        .iter()
        .filter(|package| repositories[package.repository].id == COMMAND_LINE)
        .map(|package| package.location.as_str())
        .collect();
    for path in &paths {
        if !given.contains(&path.as_str()) {
            let _ = context.files.remove_file(path);
        }
    }
    mark_groups(context, &chosen)?;
    for (title, upgraded) in [("Upgraded:", true), ("Installed:", false)] {
        let names: Vec<String> = plan
            .install
            .iter()
            .map(|(index, _)| &packages[*index])
            .filter(|package| {
                repo::Installed::version(&system, &package.name, &package.architecture).is_some()
                    == upgraded
            })
            .map(Available::full_name)
            .collect();
        if !names.is_empty() {
            writeln!(context.stdout, "\n{title}")?;
            for name in names {
                writeln!(context.stdout, "  {name}")?;
            }
        }
    }
    writeln!(context.stdout, "\nComplete!")?;
    Ok(ExitStatus::SUCCESS)
}

/// 패키지 하나를 받아 둔다. 이미 받아 둔 것이 온전하면 다시 받지 않는다.
fn fetch(
    context: &mut ToolContext<'_>,
    url: &str,
    folder: &str,
    path: &str,
    checksum: &str,
) -> io::Result<()> {
    let files = context.files;
    let matches = |files: &dyn Files, path: &str| -> io::Result<bool> {
        let (mut body, digest) = hashing(files.open(path)?);
        io::copy(&mut body, &mut io::sink())?;
        Ok(finish(&digest).eq_ignore_ascii_case(checksum))
    };
    if matches(files, path).unwrap_or(false) {
        return Ok(());
    }
    rpm::make_directories(files, folder)?;
    let partial = format!("{path}.part");
    let _ = files.remove_file(&partial);
    let download = context.network.get(url)?;
    let (mut body, digest) = hashing(download.body);
    let copied = (|| -> io::Result<()> {
        let mut out = files.create(&partial, Create::Truncate)?;
        let mut buffer = vec![0u8; 1 << 16];
        loop {
            context.check()?;
            let count = body.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            out.write_all(&buffer[..count])?;
        }
        out.flush()
    })();
    if let Err(error) = copied {
        let _ = files.remove_file(&partial);
        return Err(error);
    }
    if !finish(&digest).eq_ignore_ascii_case(checksum) {
        let _ = files.remove_file(&partial);
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the downloaded package does not match its checksum",
        ));
    }
    let _ = files.remove_file(path);
    files.rename(&partial, path)
}

fn show_plan(
    context: &mut ToolContext<'_>,
    plan: &Plan,
    packages: &[Available],
    repositories: &[Repository],
    system: &System<'_>,
    group_names: &[&str],
) -> io::Result<()> {
    let out = &mut context.stdout;
    writeln!(out, "{RULE}")?;
    writeln!(
        out,
        " {:<28} {:<10} {:<24} {:<10} {:>5}",
        "Package", "Arch", "Version", "Repository", "Size"
    )?;
    writeln!(out, "{RULE}")?;
    let is_upgrade = |package: &Available| {
        repo::Installed::version(system, &package.name, &package.architecture).is_some()
    };
    type Belongs<'a> = &'a dyn Fn(&Available, bool) -> bool;
    let groups: [(&str, Belongs<'_>); 3] = [
        ("Installing:", &|package, asked| {
            asked && !is_upgrade(package)
        }),
        ("Upgrading:", &|package, _| is_upgrade(package)),
        ("Installing dependencies:", &|package, asked| {
            !asked && !is_upgrade(package)
        }),
    ];
    let (mut installs, mut upgrades, mut download, mut space) = (0, 0, 0u64, 0u64);
    for (title, belongs) in groups {
        let mut first = true;
        for (index, asked) in &plan.install {
            let package = &packages[*index];
            if !belongs(package, *asked) {
                continue;
            }
            if first {
                writeln!(out, "{title}")?;
                first = false;
            }
            writeln!(
                out,
                " {:<28} {:<10} {:<24} {:<10} {:>5}",
                package.name,
                package.architecture,
                package.evr.to_string(),
                repositories[package.repository].id,
                size_text(package.size)
            )?;
            if is_upgrade(package) {
                upgrades += 1;
            } else {
                installs += 1;
            }
            download += package.size;
            space += package.installed_size;
        }
    }
    if !group_names.is_empty() {
        writeln!(out, "Installing Groups:")?;
        for name in group_names {
            writeln!(out, " {name}")?;
        }
    }
    writeln!(out, "\nTransaction Summary\n{RULE}")?;
    let plural = |count: usize| if count == 1 { "Package" } else { "Packages" };
    if installs > 0 {
        writeln!(out, "Install  {installs} {}", plural(installs))?;
    }
    if upgrades > 0 {
        writeln!(out, "Upgrade  {upgrades} {}", plural(upgrades))?;
    }
    writeln!(out, "\nTotal download size: {}", size_text(download))?;
    writeln!(out, "Installed size: {}", size_text(space))
}

fn remove(
    context: &mut ToolContext<'_>,
    parsed: &Parsed,
    names: &[String],
) -> io::Result<ExitStatus> {
    if names.is_empty() {
        fail(
            context,
            format_args!("Need to pass a list of pkgs to remove"),
        );
        return Ok(FAILURE);
    }
    let installed = rpm::database(context);
    let mut doomed: Vec<String> = Vec::new();
    for name in names {
        let before = doomed.len();
        for found in &installed {
            let package = &found.package;
            if (package.matches(name) || wildcard(name, &package.name))
                && !doomed.contains(&package.full_name())
            {
                doomed.push(package.full_name());
            }
        }
        if doomed.len() == before {
            let _ = writeln!(context.stderr, "No match for argument: {name}");
        }
    }
    if doomed.is_empty() {
        let _ = writeln!(context.stderr, "No packages marked for removal.");
        writeln!(
            context.stdout,
            "Dependencies resolved.\nNothing to do.\nComplete!"
        )?;
        return Ok(ExitStatus::SUCCESS);
    }
    writeln!(context.stdout, "Dependencies resolved.\n{RULE}\nRemoving:")?;
    for name in &doomed {
        writeln!(context.stdout, " {name}")?;
    }
    writeln!(
        context.stdout,
        "\nTransaction Summary\n{RULE}\nRemove  {} {}\n",
        doomed.len(),
        if doomed.len() == 1 {
            "Package"
        } else {
            "Packages"
        }
    )?;
    if !agreed(context, parsed)? {
        writeln!(context.stdout, "Operation aborted.")?;
        return Ok(FAILURE);
    }
    writeln!(context.stdout, "Running transaction")?;
    let noscripts = parsed.has("noscripts");
    let status = rpm::erase(context, &doomed, &|key| {
        key == "dnf" || (key == "noscripts" && noscripts)
    })?;
    if status != ExitStatus::SUCCESS {
        return Ok(status);
    }
    writeln!(context.stdout, "\nRemoved:")?;
    for name in &doomed {
        writeln!(context.stdout, "  {name}")?;
    }
    writeln!(context.stdout, "\nComplete!")?;
    Ok(ExitStatus::SUCCESS)
}

fn list(
    context: &mut ToolContext<'_>,
    parsed: &Parsed,
    arguments: &[String],
) -> io::Result<ExitStatus> {
    let (scope, patterns) = match arguments.split_first() {
        Some((first, rest)) if matches!(first.as_str(), "installed" | "available" | "all") => {
            (first.as_str(), rest)
        }
        _ => ("all", arguments),
    };
    let wanted = |name: &str, architecture: &str| {
        patterns.is_empty()
            || patterns.iter().any(|pattern| {
                wildcard(pattern, name) || wildcard(pattern, &format!("{name}.{architecture}"))
            })
    };
    let installed = rpm::database(context);
    let mut shown = false;
    if scope != "available" {
        let mut first = true;
        for found in &installed {
            let package = &found.package;
            if !wanted(&package.name, &package.architecture) {
                continue;
            }
            if first {
                writeln!(context.stdout, "Installed Packages")?;
                first = false;
            }
            writeln!(
                context.stdout,
                "{:<44} {:<26} @System",
                format!("{}.{}", package.name, package.architecture),
                evr_of(found).to_string()
            )?;
            shown = true;
        }
    }
    if scope != "installed" {
        let (repositories, packages, _) = gather(context, parsed)?;
        let mut first = true;
        for package in &packages {
            context.check()?;
            let have = installed.iter().any(|found| {
                found.package.name == package.name
                    && found.package.architecture == package.architecture
                    && evr_of(found).compare(&package.evr).is_ge()
            });
            if have || !wanted(&package.name, &package.architecture) {
                continue;
            }
            if first {
                writeln!(context.stdout, "Available Packages")?;
                first = false;
            }
            writeln!(
                context.stdout,
                "{:<44} {:<26} {}",
                format!("{}.{}", package.name, package.architecture),
                package.evr.to_string(),
                repositories[package.repository].id
            )?;
            shown = true;
        }
    }
    if !shown {
        fail(context, format_args!("No matching Packages to list"));
        return Ok(FAILURE);
    }
    Ok(ExitStatus::SUCCESS)
}

fn info(
    context: &mut ToolContext<'_>,
    parsed: &Parsed,
    patterns: &[String],
) -> io::Result<ExitStatus> {
    if patterns.is_empty() {
        fail(context, format_args!("Need to pass a package name"));
        return Ok(FAILURE);
    }
    let (repositories, packages, installed) = gather(context, parsed)?;
    let wanted = |name: &str| patterns.iter().any(|pattern| wildcard(pattern, name));
    let mut shown = false;
    let mut first = true;
    for found in installed.iter().filter(|found| wanted(&found.package.name)) {
        let package = &found.package;
        if first {
            writeln!(context.stdout, "Installed Packages")?;
            first = false;
        }
        let lines = [
            ("Name", package.name.clone()),
            ("Version", package.version.clone()),
            ("Release", package.release.clone()),
            ("Architecture", package.architecture.clone()),
            ("Size", size_text(package.size)),
            ("Source", package.source.clone()),
            ("Repository", "@System".to_string()),
            ("Summary", package.summary.clone()),
            ("URL", package.url.clone()),
            ("License", package.license.clone()),
        ];
        for (label, value) in lines {
            writeln!(context.stdout, "{label:<12} : {value}")?;
        }
        writeln!(context.stdout)?;
        shown = true;
    }
    first = true;
    for package in packages.iter().filter(|package| wanted(&package.name)) {
        if installed.iter().any(|found| {
            found.package.name == package.name && evr_of(found).compare(&package.evr).is_ge()
        }) {
            continue;
        }
        if first {
            writeln!(context.stdout, "Available Packages")?;
            first = false;
        }
        let lines = [
            ("Name", package.name.clone()),
            ("Version", package.evr.version.clone()),
            ("Release", package.evr.release.clone()),
            ("Architecture", package.architecture.clone()),
            ("Size", size_text(package.size)),
            ("Repository", repositories[package.repository].id.clone()),
            ("Summary", package.summary.clone()),
        ];
        for (label, value) in lines {
            writeln!(context.stdout, "{label:<12} : {value}")?;
        }
        writeln!(context.stdout)?;
        shown = true;
    }
    if !shown {
        fail(context, format_args!("No matching Packages to list"));
        return Ok(FAILURE);
    }
    Ok(ExitStatus::SUCCESS)
}

fn search(
    context: &mut ToolContext<'_>,
    parsed: &Parsed,
    terms: &[String],
) -> io::Result<ExitStatus> {
    if terms.is_empty() {
        fail(context, format_args!("Need to pass a search term"));
        return Ok(FAILURE);
    }
    let (_, packages, _) = gather(context, parsed)?;
    let terms: Vec<String> = terms.iter().map(|term| term.to_lowercase()).collect();
    let mut first = true;
    for package in &packages {
        context.check()?;
        let (name, summary) = (package.name.to_lowercase(), package.summary.to_lowercase());
        if !terms
            .iter()
            .all(|term| name.contains(term) || summary.contains(term))
        {
            continue;
        }
        if first {
            writeln!(
                context.stdout,
                "================ Name & Summary Matched: {} ================",
                terms.join(", ")
            )?;
            first = false;
        }
        writeln!(
            context.stdout,
            "{}.{} : {}",
            package.name, package.architecture, package.summary
        )?;
    }
    if first {
        writeln!(context.stdout, "No matches found.")?;
    }
    Ok(ExitStatus::SUCCESS)
}

fn provides(
    context: &mut ToolContext<'_>,
    parsed: &Parsed,
    wanted: &[String],
) -> io::Result<ExitStatus> {
    if wanted.is_empty() {
        fail(context, format_args!("Need to pass a file or capability"));
        return Ok(FAILURE);
    }
    let (repositories, packages, _) = gather(context, parsed)?;
    let universe = Universe::new(&packages);
    let mut shown = false;
    for name in wanted {
        // 경로 없이 적은 프로그램 이름은 `/usr/bin`에서도 찾는다.
        let mut found = universe.providers(&Capability::named(name));
        if !name.starts_with('/') {
            for index in universe.providers(&Capability::named(&format!("/usr/bin/{name}"))) {
                if !found.contains(&index) {
                    found.push(index);
                }
            }
        }
        for index in found {
            let package = &packages[index];
            writeln!(
                context.stdout,
                "{}-{}.{} : {}\nRepo        : {}\nMatched from:\nProvide    : {name}\n",
                package.name,
                package.evr,
                package.architecture,
                package.summary,
                repositories[package.repository].id
            )?;
            shown = true;
        }
    }
    if !shown {
        fail(context, format_args!("No matches found."));
        return Ok(FAILURE);
    }
    Ok(ExitStatus::SUCCESS)
}

// ---- 그룹 ----

/// 설치한 그룹을 적어 두는 곳. 한 줄이 `그룹 id<TAB>그 그룹으로 설치한 패키지들`이다.
const GROUP_STATE: &str = "/var/lib/dnf/zacosh-groups";

fn installed_groups(context: &ToolContext<'_>) -> Vec<(String, Vec<String>)> {
    read_text(context.files, GROUP_STATE)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let (id, packages) = line.split_once('\t').unwrap_or((line, ""));
            (!id.is_empty()).then(|| {
                (
                    id.to_string(),
                    packages.split_whitespace().map(str::to_string).collect(),
                )
            })
        })
        .collect()
}

fn save_groups(context: &ToolContext<'_>, groups: &[(String, Vec<String>)]) -> io::Result<()> {
    let mut text = String::new();
    for (id, packages) in groups {
        text.push_str(&format!("{id}\t{}\n", packages.join(" ")));
    }
    rpm::make_directories(context.files, "/var/lib/dnf")?;
    write_file(context.files, GROUP_STATE, text.as_bytes())
}

/// 그룹들을 설치한 것으로 적는다.
fn mark_groups(
    context: &ToolContext<'_>,
    chosen: &[(String, String, Vec<String>)],
) -> io::Result<()> {
    if chosen.is_empty() {
        return Ok(());
    }
    let mut groups = installed_groups(context);
    for (id, _, packages) in chosen {
        match groups.iter_mut().find(|(known, _)| known == id) {
            Some((_, have)) => {
                for package in packages {
                    if !have.contains(package) {
                        have.push(package.clone());
                    }
                }
            }
            None => groups.push((id.clone(), packages.clone())),
        }
    }
    save_groups(context, &groups)
}

/// 저장소들의 그룹 목록(`comps.xml`)을 모은다. 저장소의 목록을 읽은 뒤에 부른다.
fn load_groups(
    context: &mut ToolContext<'_>,
    repositories: &mut [Repository],
    parsed: &Parsed,
) -> io::Result<Comps> {
    let files = context.files;
    let cache = cache(context);
    let mut all = Comps::default();
    for repository in repositories.iter_mut() {
        context.check()?;
        let folder = format!("{cache}/{}", repository.id);
        let (text_path, mark_path) = (
            format!("{folder}/comps.xml"),
            format!("{folder}/comps.checksum"),
        );
        let mut index_bytes = Vec::new();
        if files
            .open(&format!("{folder}/repomd.xml"))
            .and_then(|mut file| file.read_to_end(&mut index_bytes))
            .is_err()
        {
            continue;
        }
        let index = repo::parse_index(index_bytes.as_slice())?;
        // 눌러 둔 것을 먼저 고른다. 풀 줄 아는 꼴이어야 한다.
        let supported = |location: &str| {
            [".xml", ".gz", ".xz", ".zst"]
                .iter()
                .any(|suffix| location.ends_with(suffix))
        };
        let Some(data) = ["group_xz", "group_gz", "group"].iter().find_map(|kind| {
            index
                .iter()
                .find(|data| data.kind == *kind && supported(&data.location))
        }) else {
            continue;
        };
        let cached =
            || -> io::Result<Comps> { comps::parse(BufReader::new(files.open(&text_path)?)) };
        if read_text(files, &mark_path).is_ok_and(|mark| mark.trim() == data.checksum.1)
            && let Ok(found) = cached()
        {
            all.merge(found);
            continue;
        }
        if parsed.has("cacheonly") {
            continue;
        }
        settle(context, repository, parsed)?;
        // 풀린 크기에 한도를 둔다.
        const LIMIT: u64 = 256 << 20;
        let url = format!("{}{}", repository.base, data.location);
        let fetch = |context: &mut ToolContext<'_>| -> io::Result<(Vec<u8>, String)> {
            let download = context.network.get(&url)?;
            let (body, digest) = hashing(download.body);
            let mut text = Vec::new();
            if data.location.ends_with(".gz") {
                inflate::Decoder::new(body)
                    .take(LIMIT)
                    .read_to_end(&mut text)?;
            } else if data.location.ends_with(".zst") {
                zstd::Decoder::new(body)
                    .take(LIMIT)
                    .read_to_end(&mut text)?;
            } else if data.location.ends_with(".xz") {
                xz::Decoder::new(body).take(LIMIT).read_to_end(&mut text)?;
            } else {
                body.take(LIMIT).read_to_end(&mut text)?;
            }
            Ok((text, finish(&digest)))
        };
        // 끊기면 한 번 더 받아 본다.
        let fetched = match fetch(context) {
            Err(error) if error.kind() != io::ErrorKind::BrokenPipe => fetch(context),
            result => result,
        };
        let (text, digest) = match fetched {
            Ok(fetched) => fetched,
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => return Err(error),
            Err(error) => {
                let why = if error.raw_os_error().is_some() {
                    describe(&error)
                } else {
                    error.to_string()
                };
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "Failed to download metadata for repo '{}': {why}",
                        repository.id
                    ),
                ));
            }
        };
        if data.checksum.0 == "sha256" && !digest.eq_ignore_ascii_case(&data.checksum.1) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "the group list of repo '{}' does not match its checksum",
                    repository.id
                ),
            ));
        }
        let found = comps::parse(text.as_slice())?;
        rpm::make_directories(files, &folder)?;
        write_file(files, &text_path, &text)?;
        write_file(files, &mark_path, data.checksum.1.as_bytes())?;
        all.merge(found);
    }
    Ok(all)
}

/// 이름이나 id로 적은 것에 맞는 그룹들의 id. 환경 그룹(`^이름`으로 콕 집을 수 있다)은 그 안의 그룹들로 푼다.
/// `hidden`이면 목록에 보이지 않는 그룹도 무늬에 맞춘다.
fn pick_groups(known: &Comps, specs: &[String], hidden: bool) -> Vec<String> {
    let same = |spec: &str, id: &str, name: &str| {
        // dnf처럼 대소문자를 가리지 않는다.
        let spec = spec.to_lowercase();
        wildcard(&spec, &id.to_lowercase()) || wildcard(&spec, &name.to_lowercase())
    };
    let mut picked: Vec<String> = Vec::new();
    let mut push = |id: &str| {
        if !picked.iter().any(|have| have == id) {
            picked.push(id.to_string());
        }
    };
    for spec in specs {
        let (spec, only_environments) = match spec.strip_prefix('^') {
            Some(rest) => (rest, true),
            None => (spec.as_str(), false),
        };
        let mut matched = false;
        if !only_environments {
            for group in &known.groups {
                let exact =
                    group.id.eq_ignore_ascii_case(spec) || group.name.eq_ignore_ascii_case(spec);
                if exact || ((hidden || group.visible) && same(spec, &group.id, &group.name)) {
                    push(&group.id);
                    matched = true;
                }
            }
        }
        if !matched {
            for environment in &known.environments {
                if same(spec, &environment.id, &environment.name) {
                    for id in &environment.groups {
                        push(id);
                    }
                }
            }
        }
    }
    picked
}

fn group(
    context: &mut ToolContext<'_>,
    parsed: &Parsed,
    arguments: &[String],
) -> io::Result<ExitStatus> {
    let (command, rest) = match arguments.split_first() {
        Some((first, rest)) => (first.as_str(), rest),
        None => ("summary", arguments),
    };
    match command {
        "install" | "upgrade" | "update" => {
            if !is_root(context) {
                return Ok(FAILURE);
            }
            if rest.is_empty() {
                fail(
                    context,
                    format_args!("Need to pass a list of groups to install"),
                );
                return Ok(FAILURE);
            }
            let names: Vec<String> = rest
                .iter()
                .map(|name| format!("@{}", name.strip_prefix('@').unwrap_or(name)))
                .collect();
            transaction(context, parsed, false, &names)
        }
        "remove" | "erase" => {
            if !is_root(context) {
                return Ok(FAILURE);
            }
            group_remove(context, parsed, rest)
        }
        "mark" => {
            if !is_root(context) {
                return Ok(FAILURE);
            }
            group_mark(context, parsed, rest)
        }
        "list" | "summary" | "info" => group_show(context, parsed, command, rest),
        other => {
            fail(
                context,
                format_args!(
                    "Invalid groups sub-command, use: summary, list, info, remove, install, upgrade, mark."
                ),
            );
            let _ = other;
            Ok(FAILURE)
        }
    }
}

/// `group list`, `group summary`, `group info`.
fn group_show(
    context: &mut ToolContext<'_>,
    parsed: &Parsed,
    command: &str,
    arguments: &[String],
) -> io::Result<ExitStatus> {
    // dnf는 `hidden`, `ids`, `installed`, `available`을 낱말로도 받는다.
    let mut flags: Vec<&str> = ["hidden", "ids", "installed", "available"]
        .into_iter()
        .filter(|key| parsed.has(key))
        .collect();
    let mut patterns: Vec<String> = Vec::new();
    for word in arguments {
        match word.as_str() {
            "hidden" | "ids" | "installed" | "available" if command != "info" => {
                flags.push(match word.as_str() {
                    "hidden" => "hidden",
                    "ids" => "ids",
                    "installed" => "installed",
                    _ => "available",
                });
            }
            _ => patterns.push(word.clone()),
        }
    }
    let has = |key: &str| flags.contains(&key);
    if command == "info" && patterns.is_empty() {
        fail(context, format_args!("Need to pass a group name"));
        return Ok(FAILURE);
    }
    let (mut repositories, _, installed) = gather(context, parsed)?;
    let known = load_groups(context, &mut repositories, parsed)?;
    if known.groups.is_empty() && known.environments.is_empty() {
        fail(
            context,
            format_args!("No group data available for configured repositories."),
        );
        return Ok(FAILURE);
    }
    let marked = installed_groups(context);
    let is_installed = |id: &str| marked.iter().any(|(known, _)| known == id);
    let matches = |id: &str, name: &str| {
        patterns.is_empty()
            || patterns.iter().any(|pattern| {
                let pattern = pattern.strip_prefix('@').unwrap_or(pattern);
                wildcard(pattern, id) || wildcard(&pattern.to_lowercase(), &name.to_lowercase())
            })
    };
    if command == "info" {
        let mut shown = false;
        for environment in &known.environments {
            if !matches(&environment.id, &environment.name) {
                continue;
            }
            if shown {
                writeln!(context.stdout)?;
            }
            writeln!(context.stdout, "Environment Group: {}", environment.name)?;
            if !environment.description.is_empty() {
                writeln!(context.stdout, " Description: {}", environment.description)?;
            }
            for (title, ids) in [
                (" Mandatory Groups:", &environment.groups),
                (" Optional Groups:", &environment.options),
            ] {
                let names: Vec<&str> = ids
                    .iter()
                    .filter_map(|id| known.group(id))
                    .map(|group| group.name.as_str())
                    .collect();
                if !names.is_empty() {
                    writeln!(context.stdout, "{title}")?;
                    for name in names {
                        writeln!(context.stdout, "   {name}")?;
                    }
                }
            }
            shown = true;
        }
        for group in &known.groups {
            if !matches(&group.id, &group.name) {
                continue;
            }
            if shown {
                writeln!(context.stdout)?;
            }
            writeln!(context.stdout, "Group: {}", group.name)?;
            if !group.description.is_empty() {
                writeln!(context.stdout, " Description: {}", group.description)?;
            }
            for (title, level) in [
                (" Mandatory Packages:", Level::Mandatory),
                (" Default Packages:", Level::Default),
                (" Optional Packages:", Level::Optional),
                (" Conditional Packages:", Level::Conditional),
            ] {
                let mut names: Vec<&str> = group
                    .packages
                    .iter()
                    .filter(|member| member.level == level)
                    .map(|member| member.name.as_str())
                    .collect();
                names.sort_unstable();
                if !names.is_empty() {
                    writeln!(context.stdout, "{title}")?;
                    for name in names {
                        writeln!(context.stdout, "   {name}")?;
                    }
                }
            }
            shown = true;
        }
        if !shown {
            for pattern in &patterns {
                let _ = writeln!(context.stderr, "Warning: Group '{pattern}' does not exist.");
            }
            fail(context, format_args!("No group matched."));
            return Ok(FAILURE);
        }
        return Ok(ExitStatus::SUCCESS);
    }
    // 환경 그룹은 꼭 설치하는 그룹이 모두 설치되어 있으면 설치된 것이다.
    let environment_installed = |environment: &comps::Environment| {
        !environment.groups.is_empty() && environment.groups.iter().all(|id| is_installed(id))
    };
    let label = |name: &str, id: &str| {
        if has("ids") || parsed.has("verbose") {
            format!("   {name} ({id})")
        } else {
            format!("   {name}")
        }
    };
    let mut sections: Vec<(&str, Vec<String>)> = Vec::new();
    let show = |want_installed: bool| {
        (want_installed && !has("available")) || (!want_installed && !has("installed"))
    };
    for (title, want_installed) in [
        ("Available Environment Groups:", false),
        ("Installed Environment Groups:", true),
    ] {
        if !show(want_installed) {
            continue;
        }
        let lines: Vec<String> = known
            .environments
            .iter()
            .filter(|environment| environment_installed(environment) == want_installed)
            .filter(|environment| matches(&environment.id, &environment.name))
            .map(|environment| label(&environment.name, &environment.id))
            .collect();
        sections.push((title, lines));
    }
    for (title, want_installed) in [("Installed Groups:", true), ("Available Groups:", false)] {
        if !show(want_installed) {
            continue;
        }
        let lines: Vec<String> = known
            .groups
            .iter()
            .filter(|group| is_installed(&group.id) == want_installed)
            .filter(|group| group.visible || has("hidden"))
            .filter(|group| matches(&group.id, &group.name))
            .map(|group| label(&group.name, &group.id))
            .collect();
        sections.push((title, lines));
    }
    let _ = installed;
    if command == "summary" {
        for (title, lines) in &sections {
            if !lines.is_empty() {
                writeln!(context.stdout, "{title} {}", lines.len())?;
            }
        }
        return Ok(ExitStatus::SUCCESS);
    }
    for (title, lines) in &sections {
        if lines.is_empty() {
            continue;
        }
        writeln!(context.stdout, "{title}")?;
        for line in lines {
            context.check()?;
            writeln!(context.stdout, "{line}")?;
        }
    }
    Ok(ExitStatus::SUCCESS)
}

/// `group remove`: 그 그룹으로 설치한 패키지들을 지운다.
fn group_remove(
    context: &mut ToolContext<'_>,
    parsed: &Parsed,
    names: &[String],
) -> io::Result<ExitStatus> {
    if names.is_empty() {
        fail(
            context,
            format_args!("Need to pass a list of groups to remove"),
        );
        return Ok(FAILURE);
    }
    let (mut repositories, _, installed) = gather(context, parsed)?;
    let known = load_groups(context, &mut repositories, parsed)?;
    let mut marked = installed_groups(context);
    let mut doomed_groups: Vec<String> = Vec::new();
    for name in names {
        let spec = name.strip_prefix('@').unwrap_or(name).to_string();
        let picked: Vec<String> = pick_groups(&known, std::slice::from_ref(&spec), true)
            .into_iter()
            .filter(|id| marked.iter().any(|(have, _)| have == id))
            .collect();
        if picked.is_empty() {
            let _ = writeln!(context.stderr, "Warning: Group '{spec}' is not installed.");
        }
        for id in picked {
            if !doomed_groups.contains(&id) {
                doomed_groups.push(id);
            }
        }
    }
    if doomed_groups.is_empty() {
        fail(context, format_args!("No groups marked for removal."));
        return Ok(FAILURE);
    }
    // 다른 그룹이 아직 쓰는 패키지는 남긴다.
    let kept: Vec<&String> = marked
        .iter()
        .filter(|(id, _)| !doomed_groups.contains(id))
        .flat_map(|(_, packages)| packages)
        .collect();
    let mut packages: Vec<String> = Vec::new();
    for (id, members) in &marked {
        if !doomed_groups.contains(id) {
            continue;
        }
        for member in members {
            let have = installed.iter().any(|found| found.package.name == *member);
            if have && !kept.contains(&member) && !packages.contains(member) {
                packages.push(member.clone());
            }
        }
    }
    let status = if packages.is_empty() {
        writeln!(
            context.stdout,
            "Dependencies resolved.\nNothing to do.\nComplete!"
        )?;
        ExitStatus::SUCCESS
    } else {
        remove(context, parsed, &packages)?
    };
    if status == ExitStatus::SUCCESS {
        marked.retain(|(id, _)| !doomed_groups.contains(id));
        save_groups(context, &marked)?;
    }
    Ok(status)
}

/// `group mark install|remove`: 패키지는 건드리지 않고 그룹을 설치한 것으로, 또는 아닌 것으로 적는다.
fn group_mark(
    context: &mut ToolContext<'_>,
    parsed: &Parsed,
    arguments: &[String],
) -> io::Result<ExitStatus> {
    let Some((what, names)) = arguments.split_first() else {
        fail(
            context,
            format_args!("Invalid groups sub-command, use: install, remove."),
        );
        return Ok(FAILURE);
    };
    if !matches!(what.as_str(), "install" | "remove") || names.is_empty() {
        fail(
            context,
            format_args!("Invalid groups sub-command, use: install, remove."),
        );
        return Ok(FAILURE);
    }
    let (mut repositories, _, _) = gather(context, parsed)?;
    let known = load_groups(context, &mut repositories, parsed)?;
    let specs: Vec<String> = names
        .iter()
        .map(|name| name.strip_prefix('@').unwrap_or(name).to_string())
        .collect();
    let picked = pick_groups(&known, &specs, true);
    if picked.is_empty() {
        fail(context, format_args!("No group matched."));
        return Ok(FAILURE);
    }
    let mut marked = installed_groups(context);
    for id in picked {
        if what == "install" {
            if !marked.iter().any(|(have, _)| *have == id) {
                marked.push((id, Vec::new()));
            }
        } else {
            marked.retain(|(have, _)| *have != id);
        }
    }
    save_groups(context, &marked)?;
    writeln!(context.stdout, "Complete!")?;
    Ok(ExitStatus::SUCCESS)
}

fn makecache(context: &mut ToolContext<'_>, parsed: &Parsed) -> io::Result<ExitStatus> {
    let mut found = repositories(context, parsed)?;
    load_all(context, &mut found, parsed)?;
    writeln!(context.stdout, "Metadata cache created.")?;
    Ok(ExitStatus::SUCCESS)
}

/// 받아 둔 목록과 패키지 파일을 지운다. 정해진 이름의 파일만 지운다.
fn clean(context: &mut ToolContext<'_>, _: &Parsed) -> io::Result<ExitStatus> {
    let files = context.files;
    let cache = cache(context);
    let mut removed = 0;
    if rpm::inside_root(&cache) {
        for folder in files.read_directory(&cache).unwrap_or_default() {
            let folder = format!("{cache}/{}", folder.name);
            for name in [
                "repomd.xml",
                "packages.cache",
                "primary.checksum",
                "mirror",
                "comps.xml",
                "comps.checksum",
            ] {
                if files.remove_file(&format!("{folder}/{name}")).is_ok() {
                    removed += 1;
                }
            }
            let packages = format!("{folder}/packages");
            for entry in files.read_directory(&packages).unwrap_or_default() {
                if (entry.name.ends_with(".rpm") || entry.name.ends_with(".rpm.part"))
                    && files
                        .remove_file(&format!("{packages}/{}", entry.name))
                        .is_ok()
                {
                    removed += 1;
                }
            }
        }
    }
    writeln!(context.stdout, "{removed} files removed")?;
    Ok(ExitStatus::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_patterns() {
        assert_eq!(size_text(55 * 1024), "55 k");
        assert_eq!(size_text(2 * 1024 * 1024), "2.0 M");
        assert_eq!(size_text(306_159), "299 k");
        assert_eq!(size_text(1536), "1.5 k");
        assert_eq!(size_text(100), "100  ");
        assert!(wildcard("python3*", "python3-libs"));
        assert!(wildcard("*", ""));
        assert!(wildcard("a?c*e", "abcde"));
        assert!(wildcard("a*b*c", "a-b-b-c"));
        assert!(!wildcard("a?c", "ac"));
        assert!(!wildcard("tree", "tree2"));
    }
}
