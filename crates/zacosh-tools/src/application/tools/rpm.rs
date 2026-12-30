//! `rpm`: RedHat 계열의 패키지를 쉘의 루트 폴더에 설치하고, 조회하고, 지운다.
//!
//! 파일은 쉘의 루트 폴더(가상 경로 `/`가 가리키는 곳) 안에만 쓴다. 그 밖(`/tmp`, 드라이브,
//! 쉘의 도구 폴더)을 가리키는 파일은 건너뛴다. 설치한 패키지의 머리는 `/var/lib/rpm/zacosh`에 둔다.

use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Write};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, UNIX_EPOCH};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::calendar::DateTime;
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::vpath;

use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::cpio::Archive;
use crate::domain::digest::{Algorithm, Digest};
use crate::domain::openpgp;
use crate::domain::options::{Mode, Parsed, Spec};
use crate::domain::path;
use crate::domain::port::{Create, Files, Limit};
use crate::domain::rpm::{File, Package};
use crate::domain::{inflate, xz, zstd};

pub(crate) const TOOL: Tool = Tool {
    name: "rpm",
    run,
    help: "\
Usage: rpm [OPTION...]

Query options (with -q or --query):
  -a, --all                 query all installed packages
  -f, --file                query the package owning each file
  -p, --package             query a package file
  -i, --info                list descriptive information
  -l, --list                list files in package
  -R, --requires            list capabilities required by package
      --provides            list capabilities this package provides
      --scripts             list package specific scriptlet(s)

Install/Upgrade/Erase options:
  -i, --install             install package(s)
  -U, --upgrade=<packagefile>+   upgrade package(s)
  -e, --erase=<package>+    erase (uninstall) package
  -h, --hash                print hash marks as package installs (good with -v)
  -v, --verbose             provide more detailed output
      --nodeps              do not verify package dependencies
      --force               short hand for --replacepkgs --replacefiles
      --replacepkgs         reinstall if the package is already present
      --replacefiles        ignore file conflicts between packages
      --oldpackage          upgrade to an old version of the package
      --noscripts           do not execute package scriptlet(s)
      --test                don't install, but tell if it would work or not

Packages are installed into the shell's root folder. Scriptlets run in this
shell; one that fails is reported as a warning. Lua scriptlets are skipped.
      --help        display this help and exit
      --version     output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("i", "install"),
    Spec::new("U", "upgrade"),
    Spec::new("e", "erase"),
    Spec::new("q", "query"),
    Spec::new("a", "all"),
    Spec::new("l", "list"),
    Spec::new("p", "package"),
    Spec::new("f", "file"),
    Spec::new("R", "requires"),
    Spec::long("provides"),
    Spec::long("scripts"),
    Spec::long("info"),
    Spec::new("v", "verbose"),
    Spec::new("h", "hash"),
    Spec::long("nodeps"),
    Spec::long("force"),
    Spec::long("replacepkgs"),
    Spec::long("replacefiles"),
    Spec::long("oldpackage"),
    Spec::long("noscripts"),
    Spec::long("nosignature"),
    Spec::long("nodigest"),
    Spec::long("test"),
];

/// 설치한 패키지들의 머리를 두는 곳.
const DATABASE: &str = "/var/lib/rpm/zacosh";

/// 설치되어 있는 패키지.
pub(crate) struct Installed {
    pub(crate) package: Package,
    /// 설치한 때 (유닉스 시간).
    pub(crate) when: i64,
}

/// 설치하려는 패키지 파일.
struct Candidate {
    path: String,
    package: Package,
    /// 파일 첫머리의 머리 부분. 설치하고 나면 이것을 그대로 남겨 둔다.
    header: Vec<u8>,
}

/// 읽은 것을 모아 두는 읽개.
struct Tee<'a> {
    inner: &'a mut dyn Read,
    seen: Vec<u8>,
}

impl Read for Tee<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buffer)?;
        self.seen.extend_from_slice(&buffer[..count]);
        Ok(count)
    }
}

/// 읽은 것의 해시를 함께 셈하는 읽개.
/// 패키지의 내용을 푸는 읽개. 누른 방식은 패키지마다 다르다.
enum Payload<R: Read> {
    Zstd(Box<zstd::Decoder<R>>),
    Xz(Box<xz::Decoder<R>>),
    Gzip(Box<inflate::Decoder<R>>),
}

/// 설치 스크립트는 관리자용 프로그램(`alternatives`, `ldconfig` 등)을 이름만으로 부른다. rpm처럼 그것들이
/// 있는 곳을 찾는 길의 앞에 둔다.
const SCRIPTLET_PATH: &str = "PATH=/usr/sbin:/sbin:$PATH; export PATH\n";

/// 풀 줄 아는 방식인가.
fn known_compressor(name: &str) -> bool {
    matches!(name, "zstd" | "xz" | "gzip")
}

impl<R: Read> Payload<R> {
    fn new(compressor: &str, source: R) -> Self {
        match compressor {
            "xz" => Self::Xz(Box::new(xz::Decoder::new(source))),
            "gzip" => Self::Gzip(Box::new(inflate::Decoder::new(source))),
            _ => Self::Zstd(Box::new(zstd::Decoder::new(source))),
        }
    }

    fn into_inner(self) -> R {
        match self {
            Self::Zstd(decoder) => decoder.into_inner(),
            Self::Xz(decoder) => decoder.into_inner(),
            Self::Gzip(decoder) => decoder.into_inner(),
        }
    }
}

impl<R: Read> Read for Payload<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Zstd(decoder) => decoder.read(buffer),
            Self::Xz(decoder) => decoder.read(buffer),
            Self::Gzip(decoder) => decoder.read(buffer),
        }
    }
}

struct Hashing {
    inner: Box<dyn Read>,
    digest: Digest,
}

impl Read for Hashing {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buffer)?;
        self.digest.update(&buffer[..count]);
        Ok(count)
    }
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// 오류 메시지. rpm은 도구 이름 대신 `error:`를 앞에 붙인다.
fn fail(context: &mut ToolContext<'_>, message: std::fmt::Arguments<'_>) {
    let _ = writeln!(context.stderr, "error: {message}");
}

/// 오류의 설명. 패키지가 잘못된 것이면 그 까닭을, 아니면 운영체제가 말한 것을 적는다.
fn explain(error: &io::Error) -> String {
    if error.kind() == io::ErrorKind::InvalidData {
        error.to_string()
    } else {
        describe(error)
    }
}

/// 쉘의 루트 폴더 안의 경로인가. 그 밖의 곳에는 쓰지도 지우지도 않는다.
pub(crate) fn inside_root(path: &str) -> bool {
    let mounts = vpath::mounts();
    !mounts.root.is_empty()
        && mounts
            .to_windows(path)
            .strip_prefix(&mounts.root)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// 패키지에 적힌 주인, 그룹, 권한을 파일에 적는다. 장부에 없는 이름은 rpm처럼 `root`로 한다.
fn apply_attributes(path: &str, file: &File) {
    use zacosh_kernel::domain::{account, permission};
    let book = account::accounts();
    let user = book.user(&file.user).map_or(account::ROOT, |user| user.id);
    let group = book
        .group(&file.group)
        .map_or(account::ROOT, |group| group.id);
    // 적을 수 없는 파일 시스템이면 기본값으로 보일 뿐이다.
    let _ = permission::world().assign(path, user, group, file.mode);
}

pub(crate) fn make_directories(files: &dyn Files, path: &str) -> io::Result<()> {
    if path.is_empty()
        || path == "/"
        || files
            .metadata(path)
            .is_ok_and(|metadata| metadata.is_directory())
    {
        return Ok(());
    }
    if let Some((parent, _)) = path.rsplit_once('/') {
        make_directories(files, parent)?;
    }
    match files.create_directory(path) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Ok(()) => {
            // Linux의 패키지에는 대소문자만 다른 이름이 한 디렉터리에 들어 있기도 하다. 쉘의 루트 안에 새로
            // 만드는 디렉터리는 대소문자를 가리게 한다. Windows가 그 기능을 켜 두지 않았으면 그냥 둔다.
            if inside_root(path) {
                let _ = files.distinguish_case(path);
            }
            Ok(())
        }
        result => result,
    }
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

/// 설치한 패키지들을 이름 순서로 읽는다.
pub(crate) fn database(context: &ToolContext<'_>) -> Vec<Installed> {
    let mut found = Vec::new();
    let Ok(entries) = context.files.read_directory(DATABASE) else {
        return found;
    };
    for entry in entries {
        if !entry.name.ends_with(".hdr") {
            continue;
        }
        let path = format!("{DATABASE}/{}", entry.name);
        let Ok(mut file) = context.files.open(&path) else {
            continue;
        };
        let Ok(package) = Package::read(&mut *file) else {
            continue;
        };
        let when = context
            .files
            .metadata(&path)
            .ok()
            .and_then(|metadata| metadata.modified.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |elapsed| elapsed.as_secs() as i64);
        found.push(Installed { package, when });
    }
    found.sort_by(|a, b| {
        (a.package.name.as_str(), a.package.architecture.as_str())
            .cmp(&(b.package.name.as_str(), b.package.architecture.as_str()))
    });
    found
}

fn record_path(package: &Package) -> String {
    format!("{DATABASE}/{}.{}.hdr", package.name, package.architecture)
}

/// 패키지 파일의 머리를 읽는다.
fn read_candidate(context: &mut ToolContext<'_>, name: &str) -> Option<Candidate> {
    let path = context.resolve(name);
    let mut file = match context.files.open(&path) {
        Ok(file) => file,
        Err(error) => {
            fail(
                context,
                format_args!("open of {name} failed: {}", describe(&error)),
            );
            return None;
        }
    };
    let mut tee = Tee {
        inner: &mut *file,
        seen: Vec::new(),
    };
    match Package::read(&mut tee) {
        Ok(package) => Some(Candidate {
            path,
            package,
            header: tee.seen,
        }),
        Err(_) => {
            fail(
                context,
                format_args!("{name}: not an rpm package (or package manifest)"),
            );
            None
        }
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    if parsed.has("query") {
        return query(context, &parsed);
    }
    let modes = ["install", "upgrade", "erase"]
        .iter()
        .filter(|mode| parsed.has(mode))
        .count();
    if modes > 1 {
        return Ok(context.usage_error(format_args!("only one major mode may be specified")));
    }
    if modes == 0 {
        return Ok(context.usage_error(format_args!("no arguments given")));
    }
    if vpath::mounts().root.is_empty() {
        fail(
            context,
            format_args!("the shell has no root folder to install into"),
        );
        return Ok(FAILURE);
    }
    // 패키지를 설치하고 지우는 일은 `root`만 한다. rpm은 데이터베이스를 잠그지 못했다고 알린다.
    if super::unix::current(context) != zacosh_kernel::domain::account::ROOT {
        fail(
            context,
            format_args!(
                "can't create transaction lock on /var/lib/rpm/.rpm.lock (Permission denied)"
            ),
        );
        return Ok(FAILURE);
    }
    if parsed.has("erase") {
        if parsed.operands.is_empty() {
            return Ok(context.usage_error(format_args!("no packages given for erase")));
        }
        return erase(context, &parsed.operands, &|key| parsed.has(key));
    }
    if parsed.operands.is_empty() {
        return Ok(context.usage_error(format_args!("no packages given for install")));
    }
    install(context, &parsed.operands, &|key| parsed.has(key))
}

// ---- 조회 ----

fn query(context: &mut ToolContext<'_>, parsed: &Parsed) -> io::Result<ExitStatus> {
    let installed = database(context);
    let mut failures: u32 = 0;
    // (패키지, 설치한 때)
    let mut chosen: Vec<(Package, Option<i64>)> = Vec::new();
    if parsed.has("package") {
        for name in &parsed.operands {
            match read_candidate(context, name) {
                Some(candidate) => chosen.push((candidate.package, None)),
                None => failures += 1,
            }
        }
    } else if parsed.has("all") {
        chosen.extend(
            installed
                .iter()
                .map(|found| (found.package.clone(), Some(found.when))),
        );
    } else if parsed.has("file") {
        for name in &parsed.operands {
            let path = context.resolve(name);
            if context.files.link_metadata(&path).is_err() {
                fail(
                    context,
                    format_args!("file {name}: No such file or directory"),
                );
                failures += 1;
                continue;
            }
            match installed
                .iter()
                .find(|found| found.package.files.iter().any(|file| file.path == path))
            {
                Some(found) => chosen.push((found.package.clone(), Some(found.when))),
                None => {
                    writeln!(context.stdout, "file {path} is not owned by any package")?;
                    failures += 1;
                }
            }
        }
    } else {
        if parsed.operands.is_empty() {
            return Ok(context.usage_error(format_args!("no arguments given for query")));
        }
        for label in &parsed.operands {
            let before = chosen.len();
            chosen.extend(
                installed
                    .iter()
                    .filter(|found| found.package.matches(label))
                    .map(|found| (found.package.clone(), Some(found.when))),
            );
            if chosen.len() == before {
                writeln!(context.stdout, "package {label} is not installed")?;
                failures += 1;
            }
        }
    }
    let information = parsed.has("info") || parsed.has("install");
    let (list, requires, provides, scripts) = (
        parsed.has("list"),
        parsed.has("requires"),
        parsed.has("provides"),
        parsed.has("scripts"),
    );
    for (package, when) in &chosen {
        context.check()?;
        if information {
            describe_package(context, package, *when)?;
        }
        if provides {
            for name in &package.provides {
                writeln!(context.stdout, "{name}")?;
            }
        }
        if requires {
            for name in &package.requires {
                writeln!(context.stdout, "{name}")?;
            }
        }
        if scripts {
            let all = &package.scripts;
            let bodies = [
                ("preinstall", &all.before_install),
                ("postinstall", &all.after_install),
                ("preuninstall", &all.before_remove),
                ("postuninstall", &all.after_remove),
            ];
            for ((label, body), program) in bodies.into_iter().zip(&all.programs) {
                match (body, program) {
                    (Some(body), program) => {
                        let program = program.as_deref().unwrap_or("/bin/sh");
                        writeln!(context.stdout, "{label} scriptlet (using {program}):")?;
                        writeln!(context.stdout, "{}", body.trim_end_matches('\n'))?;
                    }
                    (None, Some(program)) => {
                        writeln!(context.stdout, "{label} program: {program}")?;
                    }
                    (None, None) => {}
                }
            }
        }
        if list {
            if package.files.is_empty() {
                writeln!(context.stdout, "(contains no files)")?;
            }
            for file in &package.files {
                writeln!(context.stdout, "{}", file.path)?;
            }
        }
        if !(information || list || requires || provides || scripts) {
            writeln!(context.stdout, "{}", package.full_name())?;
        }
    }
    Ok(ExitStatus::new(failures.min(255) as u8))
}

fn describe_package(
    context: &mut ToolContext<'_>,
    package: &Package,
    when: Option<i64>,
) -> io::Result<()> {
    let date = |context: &ToolContext<'_>, epoch: i64| {
        DateTime::new(epoch, context.clock.zone_at(epoch)).format("%a %d %b %Y %I:%M:%S %p %Z")
    };
    let or_none = |text: &str| {
        if text.is_empty() {
            "(none)".to_string()
        } else {
            text.to_string()
        }
    };
    let mut lines = vec![("Name", package.name.clone())];
    if let Some(epoch) = package.epoch {
        lines.push(("Epoch", epoch.to_string()));
    }
    lines.push(("Version", package.version.clone()));
    lines.push(("Release", package.release.clone()));
    lines.push(("Architecture", package.architecture.clone()));
    lines.push((
        "Install Date",
        when.map_or("(not installed)".to_string(), |when| date(context, when)),
    ));
    lines.push((
        "Group",
        if package.group.is_empty() {
            "Unspecified".to_string()
        } else {
            package.group.clone()
        },
    ));
    lines.push(("Size", package.size.to_string()));
    lines.push(("License", or_none(&package.license)));
    lines.push(("Source RPM", or_none(&package.source)));
    if let Some(built) = package.build_time {
        lines.push(("Build Date", date(context, built as i64)));
    }
    lines.push(("Build Host", or_none(&package.build_host)));
    if !package.packager.is_empty() {
        lines.push(("Packager", package.packager.clone()));
    }
    if !package.vendor.is_empty() {
        lines.push(("Vendor", package.vendor.clone()));
    }
    if !package.url.is_empty() {
        lines.push(("URL", package.url.clone()));
    }
    lines.push(("Summary", package.summary.clone()));
    for (label, value) in lines {
        writeln!(context.stdout, "{label:<12}: {value}")?;
    }
    writeln!(context.stdout, "Description :\n{}", package.description)
}

// ---- 설치 ----

/// 진행 표시의 한 줄. 터미널이면 rpm처럼 `#` 33개와 백분율을, 아니면 `#` 50개를 쓴다.
fn progress(context: &mut ToolContext<'_>, label: &str) -> io::Result<()> {
    if context.stdout_terminal {
        writeln!(context.stdout, "{label:<38.38}{} [100%]", "#".repeat(33))
    } else {
        writeln!(context.stdout, "{label:<38.38}{}", "#".repeat(50))
    }
}

/// 필요한 것이 채워지는가.
pub(crate) fn satisfied(
    context: &ToolContext<'_>,
    requirement: &str,
    providers: &[&Package],
) -> bool {
    // 쉘과 쉘에 든 도구는 그 자리에 있는 것으로 친다.
    let own = requirement
        .strip_prefix("/usr/bin/")
        .or_else(|| requirement.strip_prefix("/bin/"))
        .is_some_and(|name| {
            matches!(name, "sh" | "bash") || crate::application::find(name).is_some()
        });
    own || requirement.starts_with("rpmlib(")
        || providers.iter().any(|package| {
            package.name == requirement
                || package.provides.iter().any(|name| name == requirement)
                || (requirement.starts_with('/')
                    && package.files.iter().any(|file| file.path == requirement))
        })
        || (requirement.starts_with('/') && context.files.metadata(requirement).is_ok())
}

/// 설치된 키들(`/etc/pki/rpm-gpg`). `rpm`은 이 키로 서명한 패키지를 믿는다.
fn trusted_keys(context: &ToolContext<'_>) -> Vec<openpgp::PublicKey> {
    const KEYS: &str = "/etc/pki/rpm-gpg";
    let mut keys = Vec::new();
    for entry in context.files.read_directory(KEYS).unwrap_or_default() {
        let mut bytes = Vec::new();
        let read = context
            .files
            .open(&format!("{KEYS}/{}", entry.name))
            .and_then(|mut file| file.read_to_end(&mut bytes));
        if read.is_err() {
            continue;
        }
        let binary = std::str::from_utf8(&bytes)
            .ok()
            .and_then(openpgp::dearmor)
            .unwrap_or(bytes);
        keys.extend(openpgp::public_keys(&binary));
    }
    keys
}

/// `dnf`에 직접 준 패키지 파일들의 서명을 `rpm -i`처럼 확인한다. 하나라도 틀리면 거짓이다.
pub(crate) fn local_signatures_hold(context: &mut ToolContext<'_>, paths: &[String]) -> bool {
    let keys = trusted_keys(context);
    let mut good = true;
    for path in paths {
        match read_candidate(context, path) {
            Some(candidate) => good &= signature_holds(context, &candidate, &keys),
            None => good = false,
        }
    }
    good
}

/// 패키지의 서명이 맞는가. rpm처럼 한다: 틀린 서명이면 설치하지 않고, 키가 없으면 경고만 하고,
/// 서명이 없는 패키지는 요약값만 확인하고 설치한다.
fn signature_holds(
    context: &mut ToolContext<'_>,
    candidate: &Candidate,
    keys: &[openpgp::PublicKey],
) -> bool {
    let file = candidate.path.rsplit('/').next().unwrap_or(&candidate.path);
    let Ok(signed) = crate::domain::rpm::read_signed(&mut candidate.header.as_slice()) else {
        return true;
    };
    let Some(blob) = signed.signature else {
        return true;
    };
    let signature = match openpgp::signature(&blob) {
        Ok(signature) => signature,
        Err(openpgp::Problem::Unsupported(what)) => {
            fail(
                context,
                format_args!("{file}: Header signature uses {what}, which is not accepted"),
            );
            return false;
        }
        Err(_) => {
            fail(context, format_args!("{file}: Header signature: BAD"));
            return false;
        }
    };
    let id = signature.issuer.map_or_else(String::new, |issuer| {
        format!("{:08x}", issuer & 0xFFFF_FFFF)
    });
    let candidates: Vec<&openpgp::PublicKey> = keys
        .iter()
        .filter(|key| signature.issuer.is_none_or(|issuer| issuer == key.id))
        .collect();
    if candidates.is_empty() {
        let _ = writeln!(
            context.stderr,
            "warning: {file}: Header V4 RSA/SHA256 Signature, key ID {id}: NOKEY"
        );
        return true;
    }
    if candidates
        .iter()
        .any(|key| openpgp::verify(&signature, key, &[&signed.header]).is_ok())
    {
        return true;
    }
    fail(
        context,
        format_args!("{file}: Header V4 RSA/SHA256 Signature, key ID {id}: BAD"),
    );
    false
}

/// 패키지 파일들을 설치한다. `has`는 옵션이 켜져 있는지 답한다 (`upgrade`, `nodeps`, `verbose` 등. `dnf`는 dnf가 부른 것).
pub(crate) fn install(
    context: &mut ToolContext<'_>,
    operands: &[String],
    has: &dyn Fn(&str) -> bool,
) -> io::Result<ExitStatus> {
    let upgrade = has("upgrade");
    let force = has("force");
    let (verbose, hash) = (has("verbose"), has("hash"));
    let mut failures = 0;
    let mut candidates: Vec<Candidate> = Vec::new();
    for name in operands {
        match read_candidate(context, name) {
            Some(candidate) => {
                if candidates
                    .iter()
                    .all(|other| other.package.full_name() != candidate.package.full_name())
                {
                    candidates.push(candidate);
                }
            }
            None => failures += 1,
        }
    }
    if failures > 0 {
        return Ok(FAILURE);
    }
    // 서명을 확인한다. `dnf`는 저장소의 키로 이미 확인하고 부른다.
    if !has("dnf") && !has("nosignature") {
        let keys = trusted_keys(context);
        let mut bad = false;
        for candidate in &candidates {
            bad |= !signature_holds(context, candidate, &keys);
        }
        if bad {
            return Ok(FAILURE);
        }
    }
    let installed = database(context);

    // 이미 있는 것, 옛것, 다른 아키텍처.
    let mut problems: Vec<String> = Vec::new();
    // 새 패키지가 갈아 치우는 설치된 패키지의 번호들.
    let mut replaced: HashSet<usize> = HashSet::new();
    let mut skipped: HashSet<usize> = HashSet::new();
    for (number, candidate) in candidates.iter().enumerate() {
        let package = &candidate.package;
        if !matches!(package.architecture.as_str(), "x86_64" | "noarch") {
            problems.push(format!(
                "package {} is intended for a different architecture",
                package.full_name()
            ));
            continue;
        }
        if !known_compressor(&package.compressor) {
            problems.push(format!(
                "package {} uses {} compression, which is not supported yet",
                package.full_name(),
                package.compressor
            ));
            continue;
        }
        for (index, found) in installed.iter().enumerate() {
            let old = &found.package;
            if old.name != package.name || old.architecture != package.architecture {
                continue;
            }
            if old.full_name() == package.full_name() {
                if force || has("replacepkgs") {
                    replaced.insert(index);
                } else if upgrade {
                    // `-U`는 이미 있는 판을 조용히 넘어간다.
                    skipped.insert(number);
                    problems.push(format!(
                        "package {} is already installed",
                        package.full_name()
                    ));
                } else {
                    problems.push(format!(
                        "package {} is already installed",
                        package.full_name()
                    ));
                }
            } else if upgrade {
                if package.compare(old).is_lt() && !(force || has("oldpackage")) {
                    problems.push(format!(
                        "package {} (which is newer than {}) is already installed",
                        old.full_name(),
                        package.full_name()
                    ));
                } else {
                    replaced.insert(index);
                }
            }
        }
    }
    if !problems.is_empty() {
        for problem in &problems {
            let _ = writeln!(context.stderr, "\t{problem}");
        }
        return Ok(FAILURE);
    }

    // 다른 패키지의 파일과 겹치는가.
    if !(force || has("replacefiles")) {
        let mut owners: HashMap<&str, &Package> = HashMap::new();
        for (index, found) in installed.iter().enumerate() {
            if replaced.contains(&index) {
                continue;
            }
            for file in found
                .package
                .files
                .iter()
                .filter(|file| !file.is_directory())
            {
                owners.insert(&file.path, &found.package);
            }
        }
        for candidate in &candidates {
            for file in candidate
                .package
                .files
                .iter()
                .filter(|file| !file.is_directory())
            {
                if let Some(owner) = owners.get(file.path.as_str()) {
                    // 내용이 같은 파일은 함께 가져도 된다.
                    let same = owner.files.iter().any(|other| {
                        other.path == file.path
                            && other.digest == file.digest
                            && other.link == file.link
                    });
                    if !same {
                        problems.push(format!(
                            "file {} from install of {} conflicts with file from package {}",
                            file.path,
                            candidate.package.full_name(),
                            owner.full_name()
                        ));
                    }
                }
            }
        }
    }

    // 필요한 것이 다 있는가: 설치된 것과 함께 설치하는 것을 모두 본다.
    if !has("nodeps") {
        let mut providers: Vec<&Package> = candidates.iter().map(|c| &c.package).collect();
        providers.extend(
            installed
                .iter()
                .enumerate()
                .filter(|(index, _)| !replaced.contains(index))
                .map(|(_, found)| &found.package),
        );
        let mut missing: Vec<String> = Vec::new();
        for candidate in &candidates {
            for requirement in &candidate.package.requires {
                if !satisfied(context, requirement, &providers) {
                    let line = format!(
                        "{requirement} is needed by {}",
                        candidate.package.full_name()
                    );
                    if !missing.contains(&line) {
                        missing.push(line);
                    }
                }
            }
        }
        if !missing.is_empty() {
            fail(context, format_args!("Failed dependencies:"));
            for line in missing {
                let _ = writeln!(context.stderr, "\t{line}");
            }
            return Ok(FAILURE);
        }
    }
    if !problems.is_empty() {
        for problem in &problems {
            let _ = writeln!(context.stderr, "\t{problem}");
        }
        return Ok(FAILURE);
    }

    if hash {
        progress(context, "Verifying...")?;
        progress(context, "Preparing...")?;
    } else if verbose {
        writeln!(context.stdout, "Verifying packages...")?;
        writeln!(context.stdout, "Preparing packages...")?;
    }
    if has("test") {
        return Ok(ExitStatus::SUCCESS);
    }
    if hash {
        writeln!(context.stdout, "Updating / installing...")?;
    }
    let scripts = !has("noscripts");
    // 푼 패키지들. `%post`는 모두 푼 뒤에 실행한다. 스크립트가 함께 설치한 다른 패키지의 프로그램을 쓰기 때문이다.
    let mut finished: Vec<(usize, bool)> = Vec::new();
    // 가리키는 곳이 아직 없어 놓지 못한 링크들.
    let mut unplaced: Vec<(String, String)> = Vec::new();
    for (number, candidate) in candidates.iter().enumerate() {
        if skipped.contains(&number) {
            continue;
        }
        let package = &candidate.package;
        let old: Vec<&Package> = installed
            .iter()
            .enumerate()
            .filter(|(index, found)| {
                replaced.contains(index)
                    && found.package.name == package.name
                    && found.package.architecture == package.architecture
            })
            .map(|(_, found)| &found.package)
            .collect();
        let upgrading = !old.is_empty();
        if scripts {
            run_scriptlet(
                context,
                package,
                Scriptlet::BeforeInstall,
                if upgrading { 2 } else { 1 },
            )?;
        }
        finished.push((number, upgrading));
        let extracted = extract(context, candidate, upgrading);
        if let Ok(links) = &extracted {
            unplaced.extend(links.iter().cloned());
        }
        if let Err(error) = extracted {
            if error.kind() == io::ErrorKind::BrokenPipe {
                return Err(error);
            }
            fail(
                context,
                format_args!("unpacking of archive failed: {}", explain(&error)),
            );
            fail(
                context,
                format_args!("{}: install failed", package.full_name()),
            );
            return Ok(FAILURE);
        }
        // 옛 판에만 있던 파일을 지운다.
        let kept: HashSet<&str> = package
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        for previous in old {
            let others: Vec<&Package> = installed
                .iter()
                .map(|found| &found.package)
                .filter(|other| other.full_name() != previous.full_name())
                .collect();
            remove_files(context, previous, &others, &kept);
        }
        if has("dnf") {
            let action = if upgrading { "Upgrading" } else { "Installing" };
            writeln!(
                context.stdout,
                "  {action:<17}: {:<55} {:>3}/{}",
                package.full_name(),
                number + 1,
                candidates.len()
            )?;
        } else if hash {
            let label = format!(
                "{:>4}:{}-{}-{}",
                number + 1,
                package.name,
                package.version,
                package.release
            );
            progress(context, &label)?;
        } else if verbose {
            writeln!(context.stdout, "{}", package.full_name())?;
        }
    }
    if scripts {
        for (number, upgrading) in finished {
            context.check()?;
            run_scriptlet(
                context,
                &candidates[number].package,
                Scriptlet::AfterInstall,
                if upgrading { 2 } else { 1 },
            )?;
        }
    }
    // 다른 패키지나 스크립트가 만든 파일을 가리키는 링크를 이제 놓는다.
    let unplaced = place_links(context.files, unplaced)?;
    // 남은 것은 가리키는 곳이 없는 링크다. 쉘이 대신 내놓는 파일을 가리키는 것은 말하지 않는다.
    if verbose {
        for (link, target) in &unplaced {
            if inside_root(&path::resolve(parent(link), target)) {
                let _ = writeln!(
                    context.stderr,
                    "warning: {link}: cannot create the link to {target}"
                );
            }
        }
    }
    Ok(ExitStatus::SUCCESS)
}

/// 설치 스크립트의 종류. `Scripts::programs`의 순서와 같다.
#[derive(Clone, Copy)]
enum Scriptlet {
    BeforeInstall,
    AfterInstall,
    BeforeRemove,
    AfterRemove,
}

/// 스크립트 하나가 쓸 수 있는 시간.
const SCRIPTLET_TIME: Duration = Duration::from_secs(120);

/// 패키지의 설치 스크립트 하나를 실행한다. `count`는 이 일이 끝난 뒤 남는 그 패키지의 수다
/// (새로 설치하면 1, 올리면 2, 지우면 0).
///
/// 실패는 경고로만 알린다. 스크립트가 쓰는 Linux 프로그램 가운데 여기서 돌지 않는 것이 있을 수 있고,
/// 그렇다고 설치를 되돌릴 일은 아니다.
fn run_scriptlet(
    context: &mut ToolContext<'_>,
    package: &Package,
    kind: Scriptlet,
    count: u32,
) -> io::Result<()> {
    let scripts = &package.scripts;
    let (label, script) = match kind {
        Scriptlet::BeforeInstall => ("%pre", &scripts.before_install),
        Scriptlet::AfterInstall => ("%post", &scripts.after_install),
        Scriptlet::BeforeRemove => ("%preun", &scripts.before_remove),
        Scriptlet::AfterRemove => ("%postun", &scripts.after_remove),
    };
    let program = scripts.programs[kind as usize].as_deref();
    let shell = matches!(
        program,
        None | Some("/bin/sh" | "/bin/bash" | "/usr/bin/sh" | "/usr/bin/bash")
    );
    let arguments: Vec<String> = match (program, script) {
        // rpm에 든 Lua로 쓴 것은 실행할 수 없다.
        (Some("<lua>"), _) => return Ok(()),
        (_, Some(script)) if shell => [
            "sh",
            "-c",
            &format!("{SCRIPTLET_PATH}{script}"),
            "sh",
            &count.to_string(),
        ]
        .map(str::to_string)
        .to_vec(),
        // `%post -p /sbin/ldconfig`처럼 프로그램만 적은 것.
        (Some(program), None) => vec![program.to_string()],
        _ => return Ok(()),
    };
    let (expired, killed) = (AtomicBool::new(false), AtomicBool::new(false));
    let limit = Limit {
        after: SCRIPTLET_TIME,
        signal: 15,
        kill_after: Some(Duration::from_secs(5)),
        expired: &expired,
        killed: &killed,
    };
    let status = match context.run_detached(&arguments, limit)? {
        Some(status) => status,
        // `sh`를 찾지 못하면 이 쉘이 직접 읽는다.
        None if shell => {
            let text = format!(
                "set -- {count}\n{SCRIPTLET_PATH}{}",
                script.as_deref().unwrap_or_default()
            );
            match context.run_shell(&text, Some(b""), false)? {
                Some((status, _)) => status,
                None => return Ok(()),
            }
        }
        // 그 프로그램이 아직 설치되지 않았다.
        None => return Ok(()),
    };
    if status != ExitStatus::SUCCESS {
        let _ = writeln!(
            context.stderr,
            "warning: {label}({}) scriptlet failed, exit status {}",
            package.full_name(),
            status.code()
        );
    }
    Ok(())
}

/// 패키지의 내용을 루트 폴더에 풀고, 머리를 남겨 둔다.
fn extract(
    context: &mut ToolContext<'_>,
    candidate: &Candidate,
    upgrading: bool,
) -> io::Result<Vec<(String, String)>> {
    let package = &candidate.package;
    let files = context.files;
    let mut source = files.open(&candidate.path)?;
    io::copy(
        &mut source.as_mut().take(candidate.header.len() as u64),
        &mut io::sink(),
    )?;
    // 풀기 전에 눌린 내용 전체의 해시를 먼저 견준다. 맞지 않는 패키지의 파일은 하나도 쓰지 않는다.
    if let Some(expected) = package
        .payload_digest
        .as_ref()
        .filter(|expected| expected.len() == 64)
    {
        let mut digest = Digest::new(Algorithm::Sha256);
        let mut buffer = vec![0u8; 1 << 16];
        loop {
            context.check()?;
            let count = source.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            digest.update(&buffer[..count]);
        }
        if !digest.finish().eq_ignore_ascii_case(expected) {
            return Err(invalid("payload digest mismatch".to_string()));
        }
        source = files.open(&candidate.path)?;
        io::copy(
            &mut source.as_mut().take(candidate.header.len() as u64),
            &mut io::sink(),
        )?;
    }
    let hashing = Hashing {
        inner: source,
        digest: Digest::new(Algorithm::Sha256),
    };
    let mut archive = Archive::new(Payload::new(&package.compressor, hashing));
    let listed: HashMap<&str, &File> = package
        .files
        .iter()
        .map(|file| (file.path.as_str(), file))
        .collect();
    // 링크는 가리키는 파일이 생긴 뒤에 만든다.
    let mut links: Vec<(String, String)> = Vec::new();
    // 하드 링크로 묶인 파일들: 내용은 마지막 것에만 들어 있다.
    let mut grouped: HashMap<u32, Vec<String>> = HashMap::new();
    let mut buffer = vec![0u8; 64 * 1024];
    while let Some(entry) = archive.next()? {
        context.check()?;
        let name = entry.name.strip_prefix('.').unwrap_or(&entry.name);
        let path = if name.starts_with('/') {
            name.to_string()
        } else {
            format!("/{name}")
        };
        let Some(file) = listed.get(path.as_str()) else {
            return Err(invalid(format!(
                "{path} is in the archive but not in the package header"
            )));
        };
        if !inside_root(&path) {
            continue;
        }
        match entry.mode & 0o170_000 {
            0o040_000 => {
                make_directories(files, &path)?;
                apply_attributes(&path, file);
            }
            0o120_000 => {
                let mut target = String::new();
                (&mut archive).take(4096).read_to_string(&mut target)?;
                links.push((path, target));
            }
            0o100_000 => {
                if entry.links > 1 && entry.size == 0 && file.size > 0 {
                    grouped.entry(entry.inode).or_default().push(path);
                    continue;
                }
                let mut destination = path.clone();
                // 고쳐 쓴 설정 파일은 덮어쓰지 않고 새것을 옆에 둔다.
                if upgrading && file.flags & 1 != 0 && files.link_metadata(&path).is_ok() {
                    destination.push_str(".rpmnew");
                    let _ = writeln!(context.stderr, "warning: {path} created as {destination}");
                }
                make_directories(files, parent(&destination))?;
                let _ = files.set_readonly(&destination, false);
                let _ = files.remove_file(&destination);
                let algorithm = match file.digest.len() {
                    64 => Some(Algorithm::Sha256),
                    32 => Some(Algorithm::Md5),
                    _ => None,
                };
                let mut digest = algorithm.map(Digest::new);
                let written = (|| -> io::Result<()> {
                    let mut out = files.create(&destination, Create::Truncate)?;
                    loop {
                        let count = archive.read(&mut buffer)?;
                        if count == 0 {
                            break;
                        }
                        if let Some(digest) = &mut digest {
                            digest.update(&buffer[..count]);
                        }
                        out.write_all(&buffer[..count])?;
                    }
                    out.flush()
                })();
                if let Err(error) = written {
                    let _ = files.remove_file(&destination);
                    return Err(io::Error::new(
                        error.kind(),
                        format!("{path}: {}", explain(&error)),
                    ));
                }
                if digest.is_some_and(|digest| !digest.finish().eq_ignore_ascii_case(&file.digest))
                {
                    let _ = files.remove_file(&destination);
                    return Err(invalid(format!("{path}: digest mismatch")));
                }
                let modified = UNIX_EPOCH + Duration::from_secs(u64::from(entry.modified));
                let _ = files.set_times(&destination, None, Some(modified));
                apply_attributes(&destination, file);
                for other in grouped.remove(&entry.inode).unwrap_or_default() {
                    make_directories(files, parent(&other))?;
                    let _ = files.remove_file(&other);
                    if files.hard_link(&destination, &other).is_err() {
                        files.copy_file(&destination, &other)?;
                    }
                }
            }
            // 장치 파일 같은 것은 만들지 않는다.
            _ => {}
        }
    }
    // 눌린 내용 전체의 해시를 견준다.
    let mut decoder = archive.into_inner();
    io::copy(&mut decoder, &mut io::sink())?;
    let payload = decoder.into_inner().digest.finish();
    if let Some(expected) = &package.payload_digest
        && expected.len() == 64
        && !payload.eq_ignore_ascii_case(expected)
    {
        return Err(invalid("payload digest mismatch".to_string()));
    }

    let waiting = place_links(files, links)?;

    make_directories(files, DATABASE)?;
    let record = record_path(package);
    let _ = files.remove_file(&record);
    let mut out = files.create(&record, Create::Truncate)?;
    out.write_all(&candidate.header)?;
    out.flush()?;
    Ok(waiting)
}

/// 심볼릭 링크들을 놓는다. 놓지 못한 것을 돌려준다.
///
/// 심볼릭 링크를 만들 권한이 없으면(개발자 모드가 꺼진 Windows) 같은 파일을 가리키는 하드 링크나 복사본을 둔다.
/// 그러려면 가리키는 파일이 있어야 한다. 설치 스크립트가 나중에 만드는 파일을 가리키는 링크는 그때까지 남는다.
fn place_links(
    files: &dyn Files,
    links: Vec<(String, String)>,
) -> io::Result<Vec<(String, String)>> {
    // 링크가 다른 링크를 가리키기도 하므로, 더 만들 수 있는 것이 없을 때까지 되풀이한다.
    let mut waiting = links;
    loop {
        let before = waiting.len();
        let mut failed: Vec<(String, String)> = Vec::new();
        for (link, target) in waiting {
            // 디렉터리를 링크로 바꾸지는 않는다 (`/bin`, `/lib64`는 쉘이 이미 `/usr` 아래로 잇는다).
            if files
                .link_metadata(&link)
                .is_ok_and(|metadata| metadata.is_directory())
            {
                continue;
            }
            make_directories(files, parent(&link))?;
            let _ = files.remove_file(&link);
            let _ = files.remove_directory(&link);
            let pointed = path::resolve(parent(&link), &target);
            let directory = files
                .metadata(&pointed)
                .is_ok_and(|metadata| metadata.is_directory());
            if files.symbolic_link(&target, &link, directory).is_ok() {
                continue;
            }
            let stood_in = !directory
                && inside_root(&pointed)
                && files.metadata(&pointed).is_ok()
                && (files.hard_link(&pointed, &link).is_ok()
                    || files.copy_file(&pointed, &link).is_ok());
            if !stood_in {
                failed.push((link, target));
            }
        }
        waiting = failed;
        if waiting.is_empty() || waiting.len() == before {
            return Ok(waiting);
        }
    }
}

// ---- 삭제 ----

/// 패키지의 파일을 지운다. 다른 패키지도 가진 파일과 `keep`에 든 파일은 남긴다. 디렉터리는 비었을 때만 지운다.
fn remove_files(
    context: &mut ToolContext<'_>,
    package: &Package,
    others: &[&Package],
    keep: &HashSet<&str>,
) {
    let files = context.files;
    for file in package.files.iter().rev() {
        let path = file.path.as_str();
        if keep.contains(path)
            || !inside_root(path)
            || others
                .iter()
                .any(|other| other.files.iter().any(|theirs| theirs.path == path))
        {
            continue;
        }
        match files.link_metadata(path) {
            Ok(metadata) if metadata.is_directory() => {
                let _ = files.remove_directory(path);
            }
            Ok(metadata) => {
                let _ = files.set_readonly(path, false);
                if files.remove_file(path).is_err() && metadata.is_link() {
                    let _ = files.remove_directory(path);
                }
            }
            Err(_) => {}
        }
    }
}

/// 설치된 패키지를 지운다.
pub(crate) fn erase(
    context: &mut ToolContext<'_>,
    operands: &[String],
    has: &dyn Fn(&str) -> bool,
) -> io::Result<ExitStatus> {
    let installed = database(context);
    let mut doomed: Vec<usize> = Vec::new();
    let mut failures = 0;
    for label in operands {
        let found: Vec<usize> = installed
            .iter()
            .enumerate()
            .filter(|(_, found)| found.package.matches(label))
            .map(|(index, _)| index)
            .collect();
        if found.is_empty() {
            fail(context, format_args!("package {label} is not installed"));
            failures += 1;
        }
        for index in found {
            if !doomed.contains(&index) {
                doomed.push(index);
            }
        }
    }
    if failures > 0 {
        return Ok(FAILURE);
    }
    let staying: Vec<&Package> = installed
        .iter()
        .enumerate()
        .filter(|(index, _)| !doomed.contains(index))
        .map(|(_, found)| &found.package)
        .collect();
    if !has("nodeps") {
        // 남는 패키지가 필요로 하는 것을, 지우고 나서도 채울 수 있는가.
        let mut broken: Vec<String> = Vec::new();
        for index in &doomed {
            let package = &installed[*index].package;
            let mut offered: Vec<&str> = package.provides.iter().map(String::as_str).collect();
            offered.push(&package.name);
            offered.extend(package.files.iter().map(|file| file.path.as_str()));
            for other in &staying {
                for requirement in &other.requires {
                    if offered.contains(&requirement.as_str())
                        && !staying.iter().any(|package| {
                            package.name == *requirement
                                || package.provides.contains(requirement)
                                || package.files.iter().any(|file| file.path == *requirement)
                        })
                    {
                        let line = format!(
                            "{requirement} is needed by (installed) {}",
                            other.full_name()
                        );
                        if !broken.contains(&line) {
                            broken.push(line);
                        }
                    }
                }
            }
        }
        if !broken.is_empty() {
            fail(context, format_args!("Failed dependencies:"));
            for line in broken {
                let _ = writeln!(context.stderr, "\t{line}");
            }
            return Ok(FAILURE);
        }
    }
    if has("verbose") {
        writeln!(context.stdout, "Preparing packages...")?;
    }
    if has("test") {
        return Ok(ExitStatus::SUCCESS);
    }
    for index in &doomed {
        context.check()?;
        let package = &installed[*index].package;
        let scripts = !has("noscripts");
        if scripts {
            run_scriptlet(context, package, Scriptlet::BeforeRemove, 0)?;
        }
        remove_files(context, package, &staying, &HashSet::new());
        if scripts {
            run_scriptlet(context, package, Scriptlet::AfterRemove, 0)?;
        }
        let record = record_path(package);
        if let Err(error) = context.files.remove_file(&record) {
            fail(
                context,
                format_args!("{}: {}", package.full_name(), describe(&error)),
            );
            failures += 1;
        } else if has("dnf") {
            writeln!(
                context.stdout,
                "  {:<17}: {}",
                "Erasing",
                package.full_name()
            )?;
        } else if has("verbose") {
            writeln!(context.stdout, "{}", package.full_name())?;
        }
    }
    Ok(if failures > 0 {
        FAILURE
    } else {
        ExitStatus::SUCCESS
    })
}
