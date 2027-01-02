//! `Files` 포트의 Windows 구현. 표준 라이브러리의 파일 API를 쓴다.

use std::borrow::Cow;
use std::fs::{self, File, FileTimes, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsHandle;
use std::path::Path;
use std::time::{Duration, SystemTime};
use zacosh_kernel::domain::account;
use zacosh_kernel::domain::devices;
use zacosh_kernel::domain::links::{self, State};
use zacosh_kernel::domain::mounts::{self, filesystem};
use zacosh_kernel::domain::permission::{Judge, Refusal, Stored};
use zacosh_kernel::domain::procfs::Node;
use zacosh_kernel::domain::protected::Guard;
use zacosh_kernel::domain::vpath;

use super::win32_protected;
use zacosh_win32::attributes::{self, Purpose};
use zacosh_win32::named::{CANNOT_ACCESS, Named};
use zacosh_win32::streams::{self, Act};

use crate::domain::port::{
    Create, DIRECTORY_SIZE, Entry, Fifo, FileIdentity, Files, Kind, Marks, Metadata, SAME_FILE,
    STREAMS_LEFT, Space,
};

const FILE_ATTRIBUTE_READONLY: u32 = 0x1;
/// 디렉터리를 파일처럼 열 수 있게 한다 (시각을 바꿀 때).
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_WRITE_ATTRIBUTES: u32 = 0x100;

pub struct Win32Files;

fn describe(metadata: &fs::Metadata) -> Metadata {
    let file_type = metadata.file_type();
    let kind = if file_type.is_symlink() {
        Kind::Link
    } else if file_type.is_dir() {
        Kind::Directory
    } else {
        Kind::File
    };
    let time = |time: io::Result<SystemTime>| time.unwrap_or(SystemTime::UNIX_EPOCH);
    let size = match kind {
        Kind::File => metadata.len(),
        Kind::Directory => DIRECTORY_SIZE,
        // 링크의 크기는 대상을 읽어야 안다 (`link_metadata`).
        _ => 0,
    };
    Metadata {
        kind,
        size,
        room: size,
        modified: time(metadata.modified()),
        accessed: time(metadata.accessed()),
        created: time(metadata.created()),
        readonly: metadata.file_attributes() & FILE_ATTRIBUTE_READONLY != 0,
        directory_link: file_type.is_symlink_dir(),
        marks: None,
    }
}

/// `\\?\C:\dir`를 `C:/dir`로, `\\?\UNC\server\share`를 `//server/share`로 적는다.
fn plain(path: &std::path::Path) -> String {
    let text = path.to_string_lossy();
    let text = match text.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => text.strip_prefix(r"\\?\").unwrap_or(&text).to_string(),
    };
    text.replace('\\', "/")
}

/// 도구가 주는 경로는 가상 경로다. Windows 경로로 바꾼다.
fn real(path: &str) -> String {
    vpath::mounts().to_windows(path)
}

/// 장부의 링크를 끝까지 따라간 Windows 경로. 링크가 가리키는 것을 열 때 쓴다.
fn reached(path: &str) -> io::Result<String> {
    Ok(real(&links::followed(path)?))
}

/// `FILE_FLAG_OPEN_REPARSE_POINT`: 링크를 따라가지 않고 링크 자체를 연다.
const ITSELF: u32 = 0x0020_0000;
/// `FILE_ATTRIBUTE_REPARSE_POINT`.
const REPARSE: u32 = 0x400;

/// `native`를 읽으려고 연다. 거기 있는 것이 다른 곳으로 가는 링크면 `None`이다: 따라가지 않는다.
fn opened(native: &str) -> io::Result<Option<File>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(ITSELF)
        .open(native)?;
    // 장치(`NUL`)에는 물을 정보가 없다.
    let special = |found: fs::Metadata| found.file_attributes() & REPARSE != 0;
    if !file.metadata().is_ok_and(special) {
        return Ok(Some(file));
    }
    // 클라우드의 파일처럼 링크가 아닌 재분석 지점은 Windows가 여는 대로 연다.
    if fs::symlink_metadata(native)?.is_symlink() {
        return Ok(None);
    }
    File::open(native).map(Some)
}

/// `native`의 정보. 여는 값이 묻는 값보다 훨씬 커서, 번호와 이름의 수, 바뀐 시각까지 한 번 열어 알아 둔다.
/// 구멍이 있는 파일은 실제로 차지한 자리를 묻는다.
fn taken(native: &str, follow: bool) -> io::Result<Metadata> {
    /// `FILE_ATTRIBUTE_SPARSE_FILE`.
    const SPARSE: u32 = 0x200;
    let look = |follow| quietly(native, follow).and_then(|file| Ok((file.metadata()?, file)));
    let opened = look(follow);
    // 없는 것은 다시 물어도 없다.
    if let Err(error) = &opened
        && error.kind() == io::ErrorKind::NotFound
    {
        return Err(io::ErrorKind::NotFound.into());
    }
    let Ok((metadata, file)) = opened else {
        // 다른 프로그램이 혼자 쓰는 파일도 디렉터리에 적힌 정보는 볼 수 있다.
        let metadata = if follow {
            fs::metadata(native)
        } else {
            fs::symlink_metadata(native)
        };
        return metadata.map(|metadata| describe(&metadata));
    };
    let mut described = describe(&metadata);
    if metadata.file_attributes() & REPARSE != 0
        && let Some(kind) = node_kind(&file)
    {
        (described.kind, described.size, described.room) = (kind, 0, 0);
    }
    described.marks = zacosh_win32::io::file_facts(file.as_handle())
        .ok()
        .map(|found| Marks {
            identity: FileIdentity {
                device: found.volume,
                file: found.index,
            },
            names: u64::from(found.links),
            changed: changed(&file).ok(),
        });
    if described.kind == Kind::File
        && metadata.file_attributes() & SPARSE != 0
        && let Ok(room) = zacosh_win32::io::allocated_size(file.as_handle())
    {
        described.room = room.min(described.size);
    }
    Ok(described)
}

/// 이미 연 `file`에 적힌 것을 보고 `judge`가 된다고 해야 준다.
fn judged(file: File, judge: Option<Judge<'_>>) -> io::Result<File> {
    if let Some(judge) = judge
        && let Some(stored) = attributes::recorded(file.as_handle())?
    {
        judge(as_stored(stored), Some(&file))?;
    }
    Ok(file)
}

/// 파일에서 읽은 것을 커널이 아는 꼴로.
fn as_stored((user, group, mode): attributes::Stored) -> Stored {
    Stored { user, group, mode }
}

/// `path`를 읽게 연다. 처음 `offset` 바이트는 건너뛴다.
fn open_read(
    path: &str,
    offset: u64,
    judge: Option<Judge<'_>>,
) -> io::Result<Box<dyn Read + 'static>> {
    let path = &*known(path);
    if crate::domain::path::is_endless_device(path) {
        return Ok(Box::new(Endless {
            random: devices::is_random(path),
        }));
    }
    // 표준 입력은 도구가 따로 받는다 (`is_standard_input`). 여기까지 온 것은 읽으려는 것이 아니다.
    if standard_number(path).is_some() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    if devices::is_closed(path) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // 이 프로세스의 터미널.
    if path == "/dev/tty" || path == "/dev/pts/0" {
        return Ok(Box::new(File::open("CONIN$")?));
    }
    let outside;
    let path = match made(path) {
        Some(found) => match found? {
            Ok(Node::Text(text)) => {
                let mut text = io::Cursor::new(text.into_bytes());
                text.set_position(offset);
                return Ok(Box::new(text));
            }
            Ok(_) => return Err(io::ErrorKind::IsADirectory.into()),
            Err(target) => {
                outside = target;
                outside.as_str()
            }
        },
        None => path,
    };
    let name = path;
    let path = &reached(path)?;
    match opened(path) {
        Ok(Some(file)) => {
            let mut file = judged(file, judge)?;
            if offset > 0 {
                file.seek(SeekFrom::Start(offset))?;
            }
            Ok(Box::new(file))
        }
        Ok(None) | Err(_) if links::adopt(name) => open_read(name, offset, judge),
        Ok(None) => {
            let mut file = judged(File::open(path)?, judge)?;
            file.seek(SeekFrom::Start(offset))?;
            Ok(Box::new(file))
        }
        // 디렉터리를 열면 Windows는 접근 거부라고만 한다.
        Err(error) if fs::metadata(path).is_ok_and(|metadata| metadata.is_dir()) => {
            let _ = error;
            Err(io::ErrorKind::IsADirectory.into())
        }
        Err(error) => Err(error),
    }
}

/// 파일의 첫머리를 읽는다. 접근 시각을 바꾸지 않는다.
fn read_head(path: &str, buffer: &mut [u8], judge: Option<Judge<'_>>) -> io::Result<usize> {
    /// `FILE_READ_DATA`, `FILE_READ_ATTRIBUTES`, `FILE_WRITE_ATTRIBUTES`.
    const QUIET: u32 = 0x1 | 0x80 | 0x100;
    if zacosh_kernel::domain::procfs::covers(path) || is_character_device(path) {
        return open_read(path, 0, judge)?.read(buffer);
    }
    let native = reached(path)?;
    let quiet = OpenOptions::new()
        .access_mode(QUIET)
        .custom_flags(ITSELF)
        .open(&native)
        .and_then(|file| {
            // 링크면 따라간 것을 연다.
            if !file
                .metadata()
                .is_ok_and(|found| found.file_attributes() & REPARSE != 0)
            {
                return Ok(file);
            }
            links::adopt(path);
            OpenOptions::new().access_mode(QUIET).open(reached(path)?)
        });
    let file = match quiet {
        Ok(file) => {
            let _ = zacosh_win32::io::keep_access_time(file.as_handle());
            file
        }
        // 속성을 고칠 권한이 없는 파일은 그냥 읽는다.
        Err(_) => File::open(&native)?,
    };
    judged(file, judge)?.read(buffer)
}

/// `path`에 쓰게 연다. `judge`가 있으면 있는 파일만 연다.
fn open_write(path: &str, how: Create, judge: Option<Judge<'_>>) -> io::Result<Box<dyn Write>> {
    // 장치로 가는 진짜 링크를 Windows가 따라가면 진짜 폴더에 파일이 생긴다.
    if how != Create::New {
        links::adopt(path);
    }
    // 없을 때만 만드는 것은 링크를 따라가지 않는다.
    let path = &*named(path, how != Create::New);
    if crate::domain::path::is_endless_device(path) {
        if path == devices::FULL {
            return Ok(Box::new(Full));
        }
        // 이 장치에 쓴 것은 버려진다.
        return Ok(Box::new(io::sink()));
    }
    match standard_number(path) {
        Some(1) => return Ok(Box::new(io::stdout())),
        Some(2) => return Ok(Box::new(io::stderr())),
        Some(_) => return Err(io::ErrorKind::PermissionDenied.into()),
        None => {}
    }
    if devices::is_closed(path) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    if path == "/dev/tty" || path == "/dev/pts/0" {
        return Ok(Box::new(OpenOptions::new().write(true).open("CONOUT$")?));
    }
    if zacosh_kernel::domain::procfs::covers(path) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // 있는 링크 위에는 새로 만들지 못한다. 그 밖에는 링크가 가리키는 것에 쓰고, 없으면 거기에 만든다.
    if matches!(how, Create::New) && links::entry(path).is_some() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let shown = links::followed(path)?;
    let path = &real(&shown);
    let mut options = OpenOptions::new();
    match how {
        Create::Truncate | Create::Over => options.write(true).create(true).truncate(true),
        Create::Append => options.append(true).create(true),
        Create::New => options.write(true).create_new(true),
    };
    let opened = match judge {
        Some(judge) if how != Create::New => {
            let purpose = if how == Create::Append {
                Purpose::Append
            } else {
                Purpose::Truncate
            };
            attributes::open_judged(path.as_ref(), purpose, &|stored, file| {
                judge(as_stored(stored), Some(file))
            })
        }
        _ => options.open(path),
    };
    match opened {
        Ok(file) => {
            links::settle_new(&shown);
            Ok(Box::new(file))
        }
        Err(_) if fs::metadata(path).is_ok_and(|metadata| metadata.is_dir()) => {
            Err(io::ErrorKind::IsADirectory.into())
        }
        Err(error) => Err(error),
    }
}

/// `source`의 나머지를 `target`에 이어 쓴다.
fn drain(source: &mut File, target: &mut File, length: u64) -> io::Result<u64> {
    const LARGE: u64 = 1 << 20;
    // 한 바이트 더 큰 버퍼면 작은 파일은 두 번의 읽기로 끝을 본다.
    let mut buffer = vec![0; length.clamp(4095, LARGE) as usize + 1];
    let mut copied = 0;
    loop {
        match source.read(&mut buffer) {
            Ok(0) => return Ok(copied),
            Ok(count) => {
                target.write_all(&buffer[..count])?;
                copied += count as u64;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

/// `target`에 `source`의 다른 데이터 스트림을 모두 두고, `source`에 없는 것은 치운다. 내려받은 파일이라는 표시
/// (`Zone.Identifier`)도 그런 스트림이다. `fresh`면 방금 만든 대상이라 치울 것이 없다. 하나가 되지 않아도 나머지는 한다.
fn pour_streams(source: &File, target: &File, fresh: bool) -> io::Result<()> {
    let (source, target) = (source.as_handle(), target.as_handle());
    let kept = streams::others(source)?;
    let mut result = Ok(());
    if !fresh {
        for name in streams::others(target)? {
            if !kept.contains(&name) {
                result = result.and(streams::open(target, &name, Act::Remove).map(drop));
            }
        }
    }
    // 스트림이 없는 파일 시스템(FAT)에는 본문만 옮긴다.
    if kept.is_empty() || !streams::supported(target) {
        return result;
    }
    for name in kept {
        let copied = streams::open(source, &name, Act::Read).and_then(|mut from| {
            let length = from.metadata()?.len();
            let mut to = streams::open(target, &name, Act::Replace)?;
            drain(&mut from, &mut to, length)
        });
        result = result.and(copied.map(drop));
    }
    result
}

/// 연 파일의 내용을 옮긴다. 다른 데이터 스트림과 수정 시각, Windows의 속성도 함께 옮긴다. `now`가 있으면 수정 시각과 접근
/// 시각은 그것이 준 때다.
fn pour(
    source: &mut File,
    target: &mut File,
    fresh: bool,
    now: Option<&dyn Fn() -> SystemTime>,
) -> io::Result<u64> {
    /// 읽기 전용, 숨김, 시스템.
    const KEPT: u32 = 0x1 | 0x2 | 0x4;
    let found = source.metadata()?;
    let copied = drain(source, target, found.len())?;
    // 본문이 먼저다. 스트림을 옮기지 못하면 그렇다고 알리되 본문은 이미 대상에 있다.
    pour_streams(source, target, fresh).map_err(|_| io::Error::from_raw_os_error(STREAMS_LEFT))?;
    let times = match now.map(|now| now()) {
        Some(now) => Ok(FileTimes::new().set_modified(now).set_accessed(now)),
        None => (found.modified()).map(|modified| FileTimes::new().set_modified(modified)),
    };
    if let Ok(times) = times {
        let _ = target.set_times(times);
    }
    if found.file_attributes() & KEPT != 0 {
        let _ = target.set_permissions(found.permissions());
    }
    Ok(copied)
}

/// 이름 붙은 파이프.
struct Pipe(Named);

impl Fifo for Pipe {
    fn meet(&self, stopped: &dyn Fn() -> bool) -> bool {
        self.0.meet(stopped)
    }

    fn read(&self, buffer: &mut [u8], stopped: &dyn Fn() -> bool) -> io::Result<Option<usize>> {
        self.0.read_unless(buffer, stopped)
    }

    fn write(&self, bytes: &[u8], stopped: &dyn Fn() -> bool) -> io::Result<Option<usize>> {
        self.0.write_unless(bytes, stopped)
    }
}

/// 재분석 지점 자체를 연 `file`이 이름 붙은 파이프나 소켓의 자리면 그 종류.
fn node_kind(file: &File) -> Option<Kind> {
    match zacosh_win32::io::reparse_tag(file.as_handle()) {
        Ok(zacosh_win32::io::FIFO_TAG) => Some(Kind::Pipe),
        Ok(zacosh_win32::io::SOCKET_TAG) => Some(Kind::Socket),
        _ => None,
    }
}

/// 상태가 바뀐 시각.
fn changed(file: &File) -> io::Result<SystemTime> {
    /// 1601년부터 1970년까지를 100나노초로 센 것.
    const BEFORE: i64 = 116_444_736_000_000_000;
    let ticks = zacosh_win32::io::change_time(file.as_handle())?;
    // 0은 파일 시스템이 적지 않은 것이다.
    if ticks <= 0 {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let ticks = ticks - BEFORE;
    let nanoseconds = ticks.rem_euclid(10_000_000) as u32 * 100;
    Ok(moment((ticks.div_euclid(10_000_000), nanoseconds)))
}

/// 장부의 시각을 시계의 시각으로.
fn moment((seconds, nanoseconds): (i64, u32)) -> SystemTime {
    let whole = Duration::from_secs(seconds.unsigned_abs());
    let start = if seconds < 0 {
        SystemTime::UNIX_EPOCH.checked_sub(whole)
    } else {
        SystemTime::UNIX_EPOCH.checked_add(whole)
    };
    start
        .and_then(|time| time.checked_add(Duration::from_nanos(u64::from(nanoseconds))))
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

/// 정션과 디렉터리로 가는 링크는 디렉터리를 지우듯, 나머지는 파일을 지우듯 지운다. 가리키는 것은 그대로다.
fn delete(native: &str) -> io::Result<()> {
    // 거의 모두 파일이다. 되지 않을 때만 무엇인지 본다.
    let Err(error) = zacosh_win32::io::remove_file(native.as_ref()) else {
        return Ok(());
    };
    if fs::symlink_metadata(native).is_ok_and(|found| found.file_type().is_symlink_dir()) {
        return fs::remove_dir(native);
    }
    Err(error)
}

/// `path`를 내용을 읽을 권한 없이 연다. `follow`가 아니면 링크 자신을 연다.
fn look_at(path: &str, follow: bool) -> io::Result<File> {
    if follow {
        quietly(&reached(path)?, true)
    } else {
        quietly(&real(path), false)
    }
}

/// Windows 경로 `native`를 정보만 보게 연다.
fn quietly(native: &str, follow: bool) -> io::Result<File> {
    /// `FILE_FLAG_OPEN_REPARSE_POINT`: 링크를 따라가지 않고 링크 자체를 연다.
    const OPEN_ITSELF: u32 = 0x0020_0000;
    let open = |itself| {
        OpenOptions::new()
            .access_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | itself)
            .open(native)
    };
    if !follow {
        return open(OPEN_ITSELF);
    }
    open(0).or_else(|error| {
        // 이름 붙은 파이프와 소켓의 자리는 그 자체로만 열린다.
        open(OPEN_ITSELF)
            .ok()
            .filter(|file| error.raw_os_error() == Some(CANNOT_ACCESS) && node_kind(file).is_some())
            .ok_or(error)
    })
}

fn facts(path: &str, follow: bool) -> io::Result<zacosh_win32::io::FileFacts> {
    let file = look_at(path, follow)?;
    zacosh_win32::io::file_facts(file.as_handle()).map_err(io::Error::from)
}

/// 디스크의 파일이면 볼륨의 번호와 그 안에서의 번호.
fn number(path: &str, follow: bool) -> Option<(u64, u64)> {
    let path = &*named(path, follow);
    if devices::at(path).is_some() || zacosh_kernel::domain::procfs::covers(path) {
        return None;
    }
    if !follow && let Some((link, _)) = links::described(path) {
        return Some((link.volume?, link.number));
    }
    numbered(&look_at(path, follow).ok()?)
}

/// 연 파일의 볼륨의 번호와 그 안에서의 번호. 번호가 없는 파일 시스템이면 `None`이다.
fn numbered(file: &File) -> Option<(u64, u64)> {
    let facts = zacosh_win32::io::file_facts(file.as_handle()).ok()?;
    (facts.index != 0).then_some((facts.volume, facts.index))
}

/// 볼륨의 번호를 Linux의 장치 번호로 바꾼다. `/dev`는 메모리에 있는 파일 시스템이라 폴더가 자리를 차지하지 않는다.
fn settle(path: &str, metadata: &mut Metadata) {
    // `/dev/..`은 `/dev` 안의 것이 아니다.
    let plain;
    let path = {
        plain = devices::plain(path);
        &*plain
    };
    if let Some(marks) = &mut metadata.marks {
        marks.identity.device = device_of(path, marks.identity.device);
    }
    if metadata.kind == Kind::Directory && mounts::device(path).is_some() {
        metadata.room = 0;
    }
}

/// `/dev/zero`와 `/dev/urandom`: 읽는 만큼 끝없이 나온다.
struct Endless {
    random: bool,
}

impl Read for Endless {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.random {
            if !zacosh_win32::random::fill(buffer) {
                return Err(io::Error::other("no random numbers"));
            }
        } else {
            buffer.fill(0);
        }
        Ok(buffer.len())
    }
}

/// `/dev/full`에 쓰는 쪽: 언제나 자리가 없다.
struct Full;

impl Write for Full {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        Err(io::ErrorKind::StorageFull.into())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// `path`가 있는 파일 시스템의 번호 (`st_dev`). `volume`은 Windows의 볼륨 번호다.
fn device_of(path: &str, volume: u64) -> u64 {
    mounts::device(path).unwrap_or_else(|| devices::of_volume(volume))
}

/// 글자 장치의 이름인가. `/dev/null`은 `NUL`로 바뀌어 온다.
fn is_character_device(path: &str) -> bool {
    devices::at(path).is_some()
}

/// 이 프로세스의 표준 입출력을 가리키는 이름(`/dev/stdin`, `/proc/self/fd/1`)이면 그 번호.
fn standard_number(path: &str) -> Option<u32> {
    let path = zacosh_kernel::domain::procfs::aliased(path);
    let number = path.strip_prefix("/proc/self/fd/")?.parse().ok()?;
    (number < 3).then_some(number)
}

/// 도구가 준 경로를 이 파일 시스템이 아는 이름으로: `/dev/stdin` 같은 것은 `/proc/self/fd` 안의 이름이고, `/dev`로 가는
/// 링크를 거친 것은 `/dev` 안의 이름이다.
fn known(path: &str) -> Cow<'_, str> {
    named(path, true)
}

/// [`known`]과 같되 `follow`가 아니면 링크 자체의 이름은 그대로 둔다.
fn named(path: &str, follow: bool) -> Cow<'_, str> {
    if let Some(there) = links::beyond(path, follow) {
        return named(&there, follow).into_owned().into();
    }
    if !follow && links::is_made(path) {
        return path.into();
    }
    match devices::plain(path) {
        Cow::Borrowed(path) => zacosh_kernel::domain::procfs::aliased(path),
        Cow::Owned(path) => zacosh_kernel::domain::procfs::aliased(&path)
            .into_owned()
            .into(),
    }
}

/// 만들어 보여 주는 것(`/proc`, `/sys`)의 정보. 고칠 수 없고, 크기는 0으로 보인다. 시각은 컴퓨터를 켠 때다.
fn made_metadata(kind: Kind) -> Metadata {
    let now = SystemTime::now();
    let since = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    // Linux 층이 알리는 것과 같이 초까지만 센다.
    let booted = (since.as_millis() as u64).saturating_sub(zacosh_win32::time::uptime()) / 1000;
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(booted);
    Metadata {
        kind,
        size: 0,
        room: 0,
        modified: now,
        accessed: now,
        // 만든 때를 모른다 (`stat`의 `-`).
        created: SystemTime::UNIX_EPOCH,
        readonly: true,
        directory_link: false,
        marks: None,
    }
}

fn made_kind(node: &Node) -> Kind {
    match node {
        Node::Directory(_) => Kind::Directory,
        Node::Text(_) => Kind::File,
        Node::Link(_) => Kind::Link,
    }
}

/// `path`가 `/proc`이나 `/sys` 안이면 거기서 보이는 것(링크는 따라가서). 그 밖이면 `None`이다.
/// 링크가 진짜 파일을 가리키면 그 경로가 `Err`로 온다.
fn made(path: &str) -> Option<io::Result<Result<Node, String>>> {
    if !zacosh_kernel::domain::procfs::covers(path) {
        return None;
    }
    Some(
        zacosh_kernel::domain::procfs::shown_through(path)
            .ok_or_else(|| io::ErrorKind::NotFound.into()),
    )
}

impl Files for Win32Files {
    fn metadata(&self, path: &str) -> io::Result<Metadata> {
        let path = &*known(path);
        let outside;
        let path = match made(path) {
            Some(found) => match found? {
                Ok(node) => return Ok(made_metadata(made_kind(&node))),
                Err(target) => {
                    outside = target;
                    outside.as_str()
                }
            },
            None => path,
        };
        if is_character_device(path) {
            return Ok(made_metadata(Kind::Character));
        }
        let native = reached(path)?;
        let mut metadata = taken(&native, false)?;
        if metadata.kind == Kind::Link {
            // 장부에 없는 진짜 링크. 우리 규칙으로 푼 경로를 연다.
            if links::adopt(path) {
                return self.metadata(path);
            }
            metadata = taken(&native, true)?;
        }
        settle(path, &mut metadata);
        Ok(metadata)
    }

    fn link_metadata(&self, path: &str) -> io::Result<Metadata> {
        let path = &*named(path, false);
        if is_character_device(path) {
            return Ok(made_metadata(Kind::Character));
        }
        if zacosh_kernel::domain::procfs::covers(path) {
            return zacosh_kernel::domain::procfs::shown_at(path)
                .map(|node| made_metadata(made_kind(&node)))
                .ok_or_else(|| io::ErrorKind::NotFound.into());
        }
        let shown = path;
        let path = &real(path);
        if let Some((link, _)) = links::described(shown) {
            let native = fs::symlink_metadata(path).ok();
            let mut metadata = Metadata {
                kind: Kind::Link,
                size: link.length,
                readonly: false,
                directory_link: native
                    .as_ref()
                    .is_some_and(|found| found.file_type().is_symlink_dir()),
                ..native
                    .as_ref()
                    .map_or_else(|| made_metadata(Kind::Link), describe)
            };
            if let Some(times) = link.times {
                metadata.modified = moment(times.modified);
                metadata.accessed = moment(times.accessed);
                metadata.created = moment(times.born);
            }
            return Ok(metadata);
        }
        let mut metadata = taken(path, false)?;
        settle(shown, &mut metadata);
        if metadata.kind == Kind::Link {
            links::adopt(shown);
            metadata.size = self
                .read_link(shown)
                .map_or(0, |target| target.len() as u64);
        }
        Ok(metadata)
    }

    fn open(&self, path: &str) -> io::Result<Box<dyn Read>> {
        open_read(path, 0, None)
    }

    fn open_judged(
        &self,
        path: &str,
        offset: u64,
        judge: Judge<'_>,
    ) -> io::Result<Box<dyn Read + '_>> {
        open_read(path, offset, Some(judge))
    }

    fn open_fifo(
        &self,
        path: &str,
        read: bool,
        judge: Judge<'_>,
    ) -> io::Result<Option<Box<dyn Fifo>>> {
        match Named::open(&reached(&known(path))?, read, !read) {
            Ok(named) => {
                if let Some(stored) = attributes::recorded(named.node().as_handle())? {
                    judge(as_stored(stored), Some(named.node()))?;
                }
                Ok(Some(Box::new(Pipe(named))))
            }
            Err(error) if error.raw_os_error() == Some(CANNOT_ACCESS) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn space(&self, path: &str) -> io::Result<Space> {
        let path = reached(path)?;
        // 없는 경로는 Windows가 "경로를 찾을 수 없다"고 한다. 유닉스처럼 "그런 파일이 없다"로 알린다.
        // 볼륨은 디렉터리로 묻는다.
        let path = if fs::metadata(&path)?.is_dir() {
            path
        } else {
            match path.rfind(['/', '\\']) {
                Some(at) => path[..=at].to_string(),
                None => ".".to_string(),
            }
        };
        let (total, free, available) =
            zacosh_win32::io::disk_space(std::path::Path::new(&path)).map_err(io::Error::from)?;
        Ok(Space {
            total,
            free,
            available,
        })
    }

    fn identity(&self, path: &str, follow: bool) -> io::Result<FileIdentity> {
        let path = &*named(path, follow);
        let shown = |path: &str| {
            // `/proc/self` 안의 것은 `/proc/번호` 안의 것과 같다.
            let own = path
                .strip_prefix("/proc/self/")
                .map(|rest| format!("/proc/{}/{rest}", std::process::id()));
            FileIdentity {
                device: if path.starts_with("/sys") {
                    filesystem::SYSTEM
                } else {
                    filesystem::PROCESSES
                },
                file: links::made_number(own.as_deref().unwrap_or(path)),
            }
        };
        let outside;
        let path = if follow {
            match made(path) {
                Some(found) => match found? {
                    Ok(_) => return Ok(shown(path)),
                    Err(target) => {
                        outside = target;
                        outside.as_str()
                    }
                },
                None => path,
            }
        } else if zacosh_kernel::domain::procfs::covers(path) {
            return Ok(shown(path));
        } else {
            path
        };
        if let Some(device) = devices::at(path) {
            return Ok(FileIdentity {
                device: device_of(device.path, 0),
                file: device.inode,
            });
        }
        if !follow && let Some((link, _)) = links::described(path) {
            return Ok(FileIdentity {
                device: device_of(path, link.volume.unwrap_or_default()),
                file: link.number,
            });
        }
        let found = facts(path, follow)?;
        Ok(FileIdentity {
            device: device_of(path, found.volume),
            file: found.index,
        })
    }

    fn change_time(&self, path: &str, follow: bool) -> io::Result<SystemTime> {
        let path = &*named(path, follow);
        if zacosh_kernel::domain::procfs::covers(path) || is_character_device(path) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        if !follow
            && let Some((link, _)) = links::described(path)
            && let Some(times) = link.times
        {
            return Ok(moment(times.changed));
        }
        changed(&look_at(path, follow)?)
    }

    fn head(&self, path: &str, buffer: &mut [u8]) -> io::Result<usize> {
        read_head(path, buffer, None)
    }

    fn head_judged(&self, path: &str, buffer: &mut [u8], judge: Judge<'_>) -> io::Result<usize> {
        read_head(path, buffer, Some(judge))
    }

    fn links(&self, path: &str, follow: bool) -> io::Result<u64> {
        let path = &*named(path, follow);
        if zacosh_kernel::domain::procfs::covers(path) || is_character_device(path) {
            return Ok(1);
        }
        if !follow && let Some((link, _)) = links::described(path) {
            return Ok(link.names);
        }
        let found = facts(path, follow)?;
        let mut names = u64::from(found.links);
        if names > 1 && !links::is_empty() {
            // 링크를 대신해 놓은 하드 링크는 이름으로 치지 않는다.
            names = names.saturating_sub(links::stand_ins(found.volume, found.index));
        }
        Ok(names.max(1))
    }

    fn is_placeholder(&self, path: &str) -> bool {
        zacosh_win32::io::is_store_placeholder(std::path::Path::new(&real(path)))
    }

    fn open_from(&self, path: &str, offset: u64) -> io::Result<Box<dyn Read + '_>> {
        if zacosh_kernel::domain::procfs::covers(path) {
            let mut file = self.open(path)?;
            io::copy(&mut file.as_mut().take(offset), &mut io::sink())?;
            return Ok(file);
        }
        links::adopt_along(path);
        let mut file = File::open(reached(path)?)?;
        file.seek(SeekFrom::Start(offset))?;
        Ok(Box::new(file))
    }

    fn create(&self, path: &str, how: Create) -> io::Result<Box<dyn Write>> {
        open_write(path, how, None)
    }

    fn create_judged(
        &self,
        path: &str,
        how: Create,
        judge: Judge<'_>,
    ) -> io::Result<Box<dyn Write + '_>> {
        open_write(path, how, Some(judge))
    }

    fn resize_judged(
        &self,
        path: &str,
        judge: Judge<'_>,
        length: &mut dyn FnMut(u64) -> Option<u64>,
    ) -> io::Result<()> {
        links::adopt(path);
        let path = &*named(path, true);
        if zacosh_kernel::domain::procfs::covers(path) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if is_character_device(path) || devices::at(path).is_some() {
            let _ = length(0);
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let native = reached(path)?;
        let opened = attributes::open_judged(native.as_ref(), Purpose::Write, &|stored, file| {
            judge(as_stored(stored), Some(file))
        });
        let file = match opened {
            // 디렉터리를 열면 Windows는 접근 거부라고만 한다.
            Err(_) if fs::metadata(&native).is_ok_and(|found| found.is_dir()) => {
                return Err(io::ErrorKind::IsADirectory.into());
            }
            opened => opened?,
        };
        let size = file.metadata()?.len();
        let Some(wanted) = length(size) else {
            return Ok(());
        };
        if wanted > size {
            // 그런 것을 모르는 파일 시스템(FAT)에서는 0으로 채워진다.
            let _ = zacosh_win32::io::make_sparse(file.as_handle());
        }
        file.set_len(wanted)?;
        // Linux에서는 길이가 그대로여도 수정 시각이 바뀐다.
        let _ = file.set_modified(SystemTime::now());
        Ok(())
    }

    fn read_directory(&self, path: &str) -> io::Result<Vec<Entry>> {
        let path = &*known(path);
        let outside;
        let path = match made(path) {
            Some(found) => match found? {
                Ok(Node::Directory(names)) => {
                    return Ok(names
                        .into_iter()
                        .map(|(name, _)| Entry {
                            name,
                            is_file: false,
                        })
                        .collect());
                }
                Ok(_) => return Err(io::ErrorKind::NotADirectory.into()),
                Err(target) => {
                    outside = target;
                    outside.as_str()
                }
            },
            None => path,
        };
        // 안의 것을 볼 때마다 지나가는 폴더이므로 미리 보아 둔다.
        links::adopt_along(path);
        let followed = links::followed(path)?;
        let shown = &*followed;
        let path = &real(shown);
        let mut entries = Vec::new();
        for entry in fs::read_dir(path)? {
            /// 읽기 전용, 디렉터리, 재분석 지점.
            const OTHER: u32 = 0x1 | 0x10 | REPARSE;
            let entry = entry?;
            entries.push(Entry {
                name: vpath::shown_name(&entry.file_name().to_string_lossy()),
                // 목록에 든 것이라 파일을 열지 않는다.
                is_file: (entry.metadata()).is_ok_and(|found| found.file_attributes() & OTHER == 0),
            });
        }
        // `/usr/bin`에는 쉘의 도구와 설치한 패키지의 프로그램이 함께 보인다.
        if let Some(overlay) = vpath::mounts().overlay(shown)
            && let Ok(found) = fs::read_dir(overlay)
        {
            for entry in found.flatten() {
                let name = vpath::shown_name(&entry.file_name().to_string_lossy());
                if !entries
                    .iter()
                    .any(|entry: &Entry| entry.name.eq_ignore_ascii_case(&name))
                {
                    entries.push(Entry {
                        name,
                        is_file: false,
                    });
                }
            }
        }
        // 가상 폴더(`/`, `/mnt`, `/usr`, `/dev`)는 실제 폴더에 없는 이름도 품는다.
        let drives = if links::normalize(shown) == "/mnt" {
            // 비어 있는 드라이브는 붙어 있지 않은 것이다.
            let mut drives = zacosh_win32::io::logical_drives();
            drives.retain(|drive| fs::metadata(format!("{drive}:/")).is_ok());
            drives
        } else {
            Vec::new()
        };
        for name in vpath::mounts()
            .virtual_children(shown, &drives)
            .unwrap_or_default()
        {
            if !entries
                .iter()
                .any(|entry| entry.name.eq_ignore_ascii_case(&name))
            {
                entries.push(Entry {
                    name,
                    is_file: false,
                });
            }
        }
        if links::normalize(shown) == "/dev/pts" {
            // 이 프로세스의 터미널은 콘솔이 있을 때만 있다.
            let own = File::open("CONIN$").is_ok().then_some("0");
            for name in own.into_iter().chain(["ptmx"]) {
                entries.retain(|entry| entry.name != name);
                entries.push(Entry {
                    name: name.to_string(),
                    is_file: false,
                });
            }
        }
        // 가리키는 것이 없는 링크는 장부에만 있다.
        for name in links::unlisted(shown, |name| entries.iter().any(|entry| entry.name == name)) {
            entries.push(Entry {
                name,
                is_file: false,
            });
        }
        Ok(entries)
    }

    fn create_directory(&self, path: &str) -> io::Result<()> {
        let path = &*named(path, false);
        if zacosh_kernel::domain::procfs::covers(path) {
            // Linux의 `/proc`에는 만드는 길이 아예 없어서 이렇게 알린다.
            return Err(if path.starts_with("/proc") {
                io::ErrorKind::NotFound.into()
            } else {
                io::ErrorKind::PermissionDenied.into()
            });
        }
        if links::entry(path).is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        fs::create_dir(real(path))?;
        links::settle_new(path);
        Ok(())
    }

    fn turn_into_node(
        &self,
        path: &str,
        kind: Kind,
        make: &dyn Fn() -> io::Result<Option<File>>,
    ) -> io::Result<()> {
        if zacosh_kernel::domain::procfs::covers(path) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if links::entry(path).is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let tag = match kind {
            Kind::Pipe => zacosh_win32::io::FIFO_TAG,
            Kind::Socket => zacosh_win32::io::SOCKET_TAG,
            _ => return Err(Refusal::NotPermitted.into()),
        };
        let native = real(path);
        let made = || match make()? {
            Some(file) => Ok(file),
            None => OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&native),
        };
        let file = made().map_err(|error: io::Error| {
            // 있는 폴더를 만들려 하면 Windows는 접근 거부라고 한다.
            if fs::symlink_metadata(&native).is_ok() {
                io::ErrorKind::AlreadyExists.into()
            } else {
                error
            }
        })?;
        if zacosh_win32::io::make_node(file.as_handle(), tag).is_err() {
            // 재분석 지점이 없는 파일 시스템(FAT)이다. 방금 만든 빈 파일을 치운다.
            drop(file);
            let _ = fs::remove_file(&native);
            return Err(Refusal::NotPermitted.into());
        }
        links::settle_new(path);
        Ok(())
    }

    fn distinguish_case(&self, path: &str) -> io::Result<()> {
        // 0x100: 속성을 쓴다 (FILE_WRITE_ATTRIBUTES). 0x0200_0000: 디렉터리를 연다.
        let directory = fs::OpenOptions::new()
            .access_mode(0x100)
            .custom_flags(0x0200_0000)
            .open(real(path))?;
        zacosh_win32::io::set_case_sensitive(directory.as_handle()).map_err(io::Error::from)
    }

    fn remove_file(&self, path: &str) -> io::Result<()> {
        let path = &*named(path, false);
        if zacosh_kernel::domain::procfs::covers(path) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if links::is_standing(path) {
            return Err(io::ErrorKind::ResourceBusy.into());
        }
        let link = links::entry(path);
        if !link
            .as_ref()
            .is_some_and(|link| link.state == State::Missing)
        {
            delete(&real(path))?;
        }
        if let Some(link) = link {
            links::forget(&link.path);
        }
        Ok(())
    }

    fn remove_directory(&self, path: &str) -> io::Result<()> {
        let path = &*named(path, false);
        if zacosh_kernel::domain::procfs::covers(path) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if links::is_standing(path) {
            return Err(io::ErrorKind::ResourceBusy.into());
        }
        if links::is_empty() {
            return zacosh_win32::io::remove_directory(real(path).as_ref());
        }
        if links::entry(path).is_some() {
            return self.remove_file(path);
        }
        // 장부에만 있는 링크도 그 안에 든 것이다.
        let native = real(path);
        let held = links::unlisted(path, |name| {
            fs::symlink_metadata(format!("{native}/{name}")).is_ok()
        });
        if !held.is_empty() {
            return Err(io::ErrorKind::DirectoryNotEmpty.into());
        }
        let name = links::placed_name(path);
        zacosh_win32::io::remove_directory(native.as_ref())?;
        links::forget_inside(&name);
        Ok(())
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let (from, to) = (&*named(from, false), &*named(to, false));
        if zacosh_kernel::domain::procfs::covers(from) || zacosh_kernel::domain::procfs::covers(to)
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        rename(from, to)
    }

    fn rename_new(&self, from: &str, to: &str) -> io::Result<()> {
        let (from, to) = (&*named(from, false), &*named(to, false));
        if zacosh_kernel::domain::procfs::covers(from) || zacosh_kernel::domain::procfs::covers(to)
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        rename_new(from, to)
    }

    fn remove_made(&self, path: &str, made: (u64, u64)) -> io::Result<()> {
        zacosh_win32::io::remove_if(real(path).as_ref(), |file| numbered(file) == Some(made))
            .map(drop)
    }

    fn copy_file(&self, from: &str, to: &str) -> io::Result<u64> {
        // 장치와 만들어 보여 주는 파일은 Windows가 베끼지 못한다. 읽어서 옮긴다 (`cp /dev/null 파일`, `cp /proc/version 파일`).
        let (source, target) = (known(from), known(to));
        if [&source, &target]
            .iter()
            .any(|path| devices::at(path).is_some())
            || zacosh_kernel::domain::procfs::covers(&source)
        {
            let mut source = self.open(&source)?;
            let mut target = self.create(&target, Create::Truncate)?;
            let count = io::copy(&mut source, &mut target)?;
            target.flush()?;
            return Ok(count);
        }
        if zacosh_kernel::domain::procfs::covers(&target) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        links::adopt(from);
        links::adopt(to);
        let target = links::followed(to)?;
        let copied = fs::copy(reached(from)?, real(&target))?;
        links::settle_new(&target);
        Ok(copied)
    }

    fn copy_judged_now(
        &self,
        from: &str,
        to: &str,
        judges: [Judge<'_>; 2],
        make: &dyn Fn() -> io::Result<Option<File>>,
        now: Option<&dyn Fn() -> SystemTime>,
    ) -> io::Result<u64> {
        let (source, target) = (known(from), known(to));
        if [&source, &target]
            .iter()
            .any(|path| devices::at(path).is_some() || zacosh_kernel::domain::procfs::covers(path))
        {
            return Err(io::Error::from_raw_os_error(CANNOT_ACCESS));
        }
        links::adopt(from);
        links::adopt(to);
        let names = [&*reached(from)?, &*reached(to)?];
        let read = |stored, file: &File| judges[0](as_stored(stored), Some(file));
        let mut source = attributes::open_judged(names[0].as_ref(), Purpose::Read, &read)?;
        let made = make()?;
        let fresh = made.is_some();
        let mut target = match made {
            Some(file) => file,
            None => {
                let target =
                    attributes::open_judged(names[1].as_ref(), Purpose::Write, &|stored, file| {
                        judges[1](as_stored(stored), Some(file))
                    })?;
                // 비우면 원본도 비는 것이면 그만둔다. 이름을 볼 때는 달랐어도 그사이에 같은 것이 되었을 수 있다.
                if numbered(&target).is_some_and(|target| numbered(&source) == Some(target)) {
                    return Err(io::Error::from_raw_os_error(SAME_FILE));
                }
                attributes::empty(&target)?;
                target
            }
        };
        pour(&mut source, &mut target, fresh, now)
    }

    fn hard_link(&self, original: &str, link: &str) -> io::Result<()> {
        let (original, link) = (&*named(original, false), &*named(link, false));
        if zacosh_kernel::domain::procfs::covers(link) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        // `/dev`는 다른 파일 시스템이다.
        if devices::at(original).is_some() {
            return Err(io::ErrorKind::CrossesDevices.into());
        }
        // 링크에 이름을 더 붙이면 그것도 같은 링크다.
        if let Some(found) = links::entry(original) {
            let kept = links::kept(&found.path);
            let link = links::placed_name(link);
            return links::make_link(&found.target, &link, kept.as_ref(), owner());
        }
        if links::entry(link).is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let name = link;
        let (original, link) = (&real(original), &real(link));
        if win32_protected::link_refused(original, link) {
            return Err(Refusal::NotPermitted.into());
        }
        fs::hard_link(original, link)?;
        links::settle_new(name);
        Ok(())
    }

    fn symbolic_link(&self, target: &str, link: &str, directory: bool) -> io::Result<()> {
        self.owned_link(target, link, directory, owner())
    }

    fn owned_link(
        &self,
        target: &str,
        link: &str,
        _directory: bool,
        owner: (u32, u32),
    ) -> io::Result<()> {
        if zacosh_kernel::domain::procfs::covers(link) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        // Windows의 이름(`C:\\폴더`)으로 적은 것은 쉘의 이름으로 적어 둔다.
        let target = if Path::new(target).is_absolute() || target.contains('\\') {
            vpath::mounts().to_virtual(target)
        } else {
            target.to_string()
        };
        links::make_link(&target, &links::placed_name(link), None, owner).map_err(|error| {
            // 링크를 놓을 디렉터리가 없다. 까닭(빈 드라이브, 파일)은 그 디렉터리에 묻는다.
            if error.kind() != io::ErrorKind::NotFound {
                return error;
            }
            let link = real(link);
            match Path::new(&link).parent().map(fs::metadata) {
                Some(Err(reason)) => reason,
                Some(Ok(found)) if !found.is_dir() => io::ErrorKind::NotADirectory.into(),
                _ => error,
            }
        })
    }

    fn link_refused(&self, target: &str, link: &str) -> bool {
        win32_protected::link_refused(&real(target), &real(link))
    }

    fn guard(&self, path: &str, follow: bool) -> Guard {
        win32_protected::guard(&real(path), follow)
    }

    fn in_system_folder(&self, path: &str) -> bool {
        win32_protected::in_system_folder(&real(path))
    }

    fn guard_new(&self, path: &str) -> Guard {
        win32_protected::guard_new(&real(path))
    }

    fn read_link(&self, path: &str) -> io::Result<String> {
        let path = &*named(path, false);
        if zacosh_kernel::domain::procfs::covers(path) {
            return match zacosh_kernel::domain::procfs::shown_at(path) {
                Some(Node::Link(target)) => Ok(target),
                Some(_) => Err(io::ErrorKind::InvalidInput.into()),
                None => Err(io::ErrorKind::NotFound.into()),
            };
        }
        let shown = path;
        let path = &real(path);
        let native = fs::read_link(path);
        // 정션에는 적은 글이 남지 않는다. 장부에 있으면 그것이 적은 그대로다.
        if let Some(link) = links::entry(shown)
            && (native.is_err() || links::trusted(&link.path).is_some())
        {
            return Ok(link.target);
        }
        native.map(|target| {
            let target = plain(&target);
            // 정션은 절대 경로로만 이어지므로 Windows 경로가 온다. 도구가 보는 가상 경로로 바꾼다.
            if std::path::Path::new(&target).is_absolute() {
                vpath::mounts().to_virtual(&target)
            } else {
                target
            }
        })
    }

    fn set_times(
        &self,
        path: &str,
        accessed: Option<SystemTime>,
        modified: Option<SystemTime>,
    ) -> io::Result<()> {
        write_times(path, accessed, modified, true)
    }

    fn set_link_times(
        &self,
        path: &str,
        accessed: Option<SystemTime>,
        modified: Option<SystemTime>,
    ) -> io::Result<()> {
        write_times(path, accessed, modified, false)
    }

    fn set_readonly(&self, path: &str, readonly: bool) -> io::Result<()> {
        if zacosh_kernel::domain::procfs::covers(path) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let path = &reached(path)?;
        let mut permissions = fs::metadata(path)?.permissions();
        permissions.set_readonly(readonly);
        fs::set_permissions(path, permissions)
    }

    fn canonical(&self, path: &str) -> io::Result<String> {
        links::adopt_along(path);
        let path = &reached(path)?;
        // 도구가 보는 경로는 가상 경로다.
        fs::canonicalize(path).map(|path| vpath::mounts().to_virtual(&plain(&path)))
    }

    fn same_file(&self, first: &str, second: &str, follow: [bool; 2]) -> bool {
        // 가리키는 것이 없는 링크는 링크 자체로 본다.
        let number = |path, follow| {
            number(path, follow).or_else(|| follow.then(|| number(path, false)).flatten())
        };
        if let (Some(first), Some(second)) = (number(first, follow[0]), number(second, follow[1])) {
            return first == second;
        }
        // 번호가 없는 파일 시스템에서는 이름으로 본다.
        let whole = |path| reached(path).and_then(fs::canonicalize);
        match (whole(first), whole(second)) {
            (Ok(first), Ok(second)) => {
                first.to_string_lossy().to_lowercase() == second.to_string_lossy().to_lowercase()
            }
            _ => false,
        }
    }

    fn file_number(&self, path: &str) -> Option<(u64, u64)> {
        number(path, true)
    }

    fn number_of(&self, file: &File) -> Option<(u64, u64)> {
        numbered(file)
    }
}

/// 접근 시각과 수정 시각을 적는다. `follow`가 아니면 링크 자체의 것을 적는다.
fn write_times(
    path: &str,
    accessed: Option<SystemTime>,
    modified: Option<SystemTime>,
    follow: bool,
) -> io::Result<()> {
    /// `FILE_FLAG_OPEN_REPARSE_POINT`.
    const OPEN_ITSELF: u32 = 0x0020_0000;
    let path = &*named(path, follow);
    if zacosh_kernel::domain::procfs::covers(path) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // 장치의 시각은 적어 둘 곳이 없다. `touch /dev/null`은 Linux에서 되는 일이다.
    if devices::at(path).is_some() {
        return Ok(());
    }
    if !follow && let Some(link) = links::entry(path) {
        let time = |time: Option<SystemTime>| time.map(links::since_1970);
        links::amend(&link.path, None, time(accessed), time(modified));
        return Ok(());
    }
    let mut times = FileTimes::new();
    if let Some(accessed) = accessed {
        times = times.set_accessed(accessed);
    }
    if let Some(modified) = modified {
        times = times.set_modified(modified);
    }
    // 속성만 쓰는 권한으로 연다. 읽기 전용 파일과 디렉터리의 시각도 바꿀 수 있다.
    let native = if follow {
        links::adopt_along(path);
        reached(path)?
    } else {
        real(path)
    };
    let open = |itself| {
        OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | itself)
            .open(&native)
    };
    open(if follow { 0 } else { OPEN_ITSELF })
        .or_else(|error| match error.raw_os_error() {
            Some(CANNOT_ACCESS) => open(OPEN_ITSELF),
            _ => Err(error),
        })?
        .set_times(times)
}

/// 새 링크의 주인. 곧 만든 사람의 것으로 고쳐 적는다 (`Guarded`).
fn owner() -> (u32, u32) {
    (account::ROOT, account::ROOT)
}

/// 이름을 바꾸고, 장부의 줄도 따라 옮긴다. 읽기 전용 파일도 덮는다: 그래도 되는지는 디렉터리의 권한이 정한다 (`Guarded`).
fn rename(from: &str, to: &str) -> io::Result<()> {
    if links::is_standing(from) || links::is_standing(to) {
        return Err(io::ErrorKind::ResourceBusy.into());
    }
    let (source, target) = (real(from), real(to));
    let replace = || zacosh_win32::io::rename(source.as_ref(), target.as_ref());
    // 링크와 얽힌 것이 없으면 이름만 바꾼다. 되지 않으면 아래에서 덮이는 것이 무엇인지부터 본다.
    if !links::concerns(from) && !links::concerns(to) && replace().is_ok() {
        return Ok(());
    }
    // 정션은 디렉터리의 한 가지라, 디렉터리가 아닌 것으로 덮지 못한다. Linux의 링크는 덮인다: 치우고 옮긴다.
    let covered = fs::symlink_metadata(&target)
        .is_ok_and(|found| found.file_type().is_symlink_dir())
        .then(|| (Win32Files.read_link(to), links::placed_name(to)));
    let kept = covered.as_ref().and_then(|(_, name)| links::kept(name));
    let carry = || -> io::Result<()> {
        if covered.is_some() {
            fs::remove_dir(&target)?;
        }
        let moved = replace();
        // 옮기지 못했으면 치운 링크를 되돌린다.
        if moved.is_err()
            && let Some((Ok(text), name)) = &covered
        {
            let _ = links::make_link(text, name, kept.as_ref(), owner());
        }
        moved
    };
    if links::is_empty() {
        return carry();
    }
    let link = links::entry(from);
    let from = link
        .as_ref()
        .map_or_else(|| links::placed_name(from), |link| link.path.clone());
    let to = links::placed_name(to);
    if link.is_some_and(|link| link.state == State::Missing) {
        // 장부에만 있는 링크다. 덮이는 것이 있으면 치운다.
        if fs::symlink_metadata(&target).is_ok() {
            delete(&target)?;
        }
    } else {
        carry()?;
    }
    links::renamed(&from, &to);
    Ok(())
}

/// [`rename`]과 같되 `to`에 이미 있는 것은 덮지 않는다.
fn rename_new(from: &str, to: &str) -> io::Result<()> {
    if links::is_standing(from) {
        return Err(io::ErrorKind::ResourceBusy.into());
    }
    // 장부에만 있는 링크는 디스크에 없어도 있는 것이다.
    if links::entry(to).is_some() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let (source, target) = (real(from), real(to));
    let carry = || zacosh_win32::io::rename_new(source.as_ref(), target.as_ref());
    if links::is_empty() || !links::concerns(from) && !links::concerns(to) {
        return carry();
    }
    let link = links::entry(from);
    let from = link
        .as_ref()
        .map_or_else(|| links::placed_name(from), |link| link.path.clone());
    let to = links::placed_name(to);
    if link.is_some_and(|link| link.state == State::Missing) {
        // 장부에만 있는 링크다. 옮길 것이 디스크에 없다.
        if fs::symlink_metadata(&target).is_ok() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
    } else {
        carry()?;
    }
    links::renamed(&from, &to);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 여럿이 한꺼번에 같은 이름으로 옮겨도 하나만 되고, 나머지는 옮기려던 것을 그대로 갖고 있다.
    #[test]
    fn a_new_name_is_given_to_only_one() {
        let folder = std::env::temp_dir().join(format!("zacosh-rename-new-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let name = |text: &str| folder.join(text).to_string_lossy().replace('\\', "/");
        for index in 0..8 {
            fs::write(name(&format!("f{index}")), index.to_string()).unwrap();
        }
        let moved: Vec<usize> = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..8)
                .map(|index| {
                    let (from, to) = (name(&format!("f{index}")), name("Taken"));
                    scope.spawn(move || match Win32Files.rename_new(&from, &to) {
                        Ok(()) => Some(index),
                        Err(error) => {
                            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
                            assert_eq!(fs::read_to_string(&from).unwrap(), index.to_string());
                            None
                        }
                    })
                })
                .collect();
            workers
                .into_iter()
                .filter_map(|worker| worker.join().unwrap())
                .collect()
        });
        assert_eq!(moved.len(), 1);
        assert_eq!(
            fs::read_to_string(name("Taken")).unwrap(),
            moved[0].to_string()
        );
        // 대소문자만 다른 이름도 있는 이름이다.
        let left = name(&format!("f{}", (moved[0] + 1) % 8));
        let error = Win32Files.rename_new(&left, &name("tAKEN")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        fs::remove_dir_all(&folder).unwrap();
    }

    /// 만든 것을 치울 때, 그 이름에 다른 것이 놓였으면 그것은 그대로다.
    #[test]
    fn only_the_file_that_was_made_is_removed() {
        let folder = std::env::temp_dir().join(format!("zacosh-made-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let [path, aside] = ["a", "b"].map(|name| folder.join(name));
        let name = path.to_string_lossy().replace('\\', "/");
        fs::write(&path, "mine").unwrap();
        let made = Win32Files.file_number(&name).unwrap();
        fs::rename(&path, &aside).unwrap();
        fs::write(&path, "other").unwrap();
        Win32Files.remove_made(&name, made).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"other");
        fs::remove_file(&path).unwrap();
        fs::rename(&aside, &path).unwrap();
        Win32Files.remove_made(&name, made).unwrap();
        assert!(!path.exists());
        fs::remove_dir_all(&folder).unwrap();
    }

    /// 이름을 보는 검사를 지나온 뒤에도 원본과 같은 파일은 비우지 않는다.
    #[test]
    fn a_copy_never_empties_its_own_source() {
        let folder = std::env::temp_dir().join(format!("zacosh-copy-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let [source, other, free] = ["a", "b", "c"].map(|name| folder.join(name));
        fs::write(&source, "text").unwrap();
        fs::write(&free, "longer text").unwrap();
        fs::hard_link(&source, &other).unwrap();
        let name = |path: &Path| path.to_string_lossy().replace('\\', "/");
        let copy = |to: &Path| {
            let judges: [Judge<'_>; 2] = [&|_, _| Ok(()), &|_, _| Ok(())];
            Win32Files.copy_judged(&name(&source), &name(to), judges, &|| Ok(None))
        };
        for to in [&other, &source] {
            assert_eq!(copy(to).unwrap_err().raw_os_error(), Some(SAME_FILE));
            assert_eq!(fs::read(&source).unwrap(), b"text");
        }
        assert_eq!(copy(&free).unwrap(), 4);
        assert_eq!(fs::read(&free).unwrap(), b"text");
        fs::remove_dir_all(&folder).unwrap();
    }
}
