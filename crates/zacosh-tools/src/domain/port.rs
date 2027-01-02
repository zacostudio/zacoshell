//! 도구가 바깥 세계와 닿는 포트: 파일 시스템, 시계, 터미널.
//!
//! 경로는 모두 절대 경로다. 도구가 받은 이름을 `ToolContext::resolve`로 바꿔서 넘긴다.

use std::borrow::Cow;
use std::cell::Cell;
use std::fs::File;
use std::io::{self, Read, Write};
use std::time::{Duration, SystemTime};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::calendar::Zone;
use zacosh_kernel::domain::descriptor::Opened;
use zacosh_kernel::domain::permission::{Judge, Stored};
use zacosh_kernel::domain::protected::Guard;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
    /// 심벌릭 링크나 정션 자체. 링크를 따라가지 않고 물었을 때만 나온다.
    Link,
    /// 글자 장치 (`/dev/null`, `/dev/tty`).
    Character,
    /// 이름 붙은 파이프 (`mkfifo`).
    Pipe,
    /// 유닉스 소켓이 있는 자리.
    Socket,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Metadata {
    pub kind: Kind,
    /// 디스크에서 차지하는 바이트 수. 구멍이 있는 파일은 크기보다 적다.
    pub room: u64,
    /// 파일의 바이트 수. 디렉터리는 4096, 링크는 적힌 대상의 길이다 (Linux 층의 `st_size`와 같다).
    pub size: u64,
    pub modified: SystemTime,
    pub accessed: SystemTime,
    pub created: SystemTime,
    /// Windows의 읽기 전용 속성. 유닉스의 쓰기 권한 없음에 해당한다.
    pub readonly: bool,
    /// `Kind::Link`일 때: 디렉터리를 가리키는 링크(디렉터리 심벌릭 링크, 정션)인가.
    pub directory_link: bool,
    /// 정보를 볼 때 함께 알게 된 것. 없으면 따로 물어야 한다 ([`Files::identity`], [`Files::links`], [`Files::change_time`]).
    pub marks: Option<Marks>,
}

/// 파일을 한 번 열어 크기, 시각과 함께 아는 것.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Marks {
    pub identity: FileIdentity,
    /// 파일 시스템이 센 이름의 수. 링크를 대신해 놓은 것까지 셌을 수 있다.
    pub names: u64,
    /// 상태가 바뀐 시각. 파일 시스템이 적지 않으면 없다.
    pub changed: Option<SystemTime>,
}

impl Metadata {
    pub fn is_directory(&self) -> bool {
        self.kind == Kind::Directory
    }

    pub fn is_link(&self) -> bool {
        self.kind == Kind::Link
    }

    /// 디스크에서 차지하는 512바이트 블록 수. Linux 층의 `st_blocks`와 같은 규칙이라서, 여기서 센 것과
    /// Linux 프로그램이 센 것이 같다. NTFS가 실제로 잡은 자리는 디렉터리가 0이고 클러스터 크기를 따라
    /// 달라져서 쓰지 않는다.
    pub fn blocks(&self) -> u64 {
        match self.kind {
            Kind::File | Kind::Directory => self.room.div_ceil(4096) * 8,
            _ => 0,
        }
    }
}

/// `Metadata::blocks`가 세는 단위.
pub const BLOCK: u64 = 512;

/// 디렉터리의 크기로 보여 주는 값.
pub const DIRECTORY_SIZE: u64 = 4096;

/// 파일이 누구인가: 파일 시스템의 번호와 그 안에서의 번호. 같은 파일이면 어느 이름으로 물어도 같다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileIdentity {
    pub device: u64,
    pub file: u64,
}

/// 파일 시스템의 크기 (바이트).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Space {
    pub total: u64,
    /// 비어 있는 것.
    pub free: u64,
    /// 그 가운데 이 사용자가 쓸 수 있는 것.
    pub available: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// 목록을 읽을 때 쓸 수 있는 보통 파일이었다. 거짓이면 그 밖의 것이거나 모르는 것이다.
    pub is_file: bool,
}

/// 파일을 쓰려고 여는 방식.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Create {
    /// 있으면 비우고 없으면 만든다.
    Truncate,
    /// 있는 파일을 비우고 쓴다. Linux의 `O_CREAT` 없는 열기라서 남이 `/tmp`에 놓은 파일도 된다 (`cp`).
    Over,
    /// 있으면 끝에 잇고 없으면 만든다.
    Append,
    /// 없을 때만 만든다.
    New,
}

/// 도구가 받은 fd들. `/dev/stdin`, `/dev/fd/3` 같은 이름이 가리키는 것이다.
pub trait Descriptors: Sync {
    /// 열려 있는 번호들. 작은 것부터다.
    fn numbers(&self) -> Vec<u32> {
        Vec::new()
    }
    fn opened(&self, _number: u32) -> Option<Opened> {
        None
    }
    /// 열려 있는 것을 그대로 이어 읽는다.
    fn reader(&self, _number: u32) -> io::Result<Box<dyn Read>> {
        Err(io::ErrorKind::NotFound.into())
    }
    fn writer(&self, _number: u32) -> io::Result<Box<dyn Write>> {
        Err(io::ErrorKind::NotFound.into())
    }
}

/// 아무것도 열려 있지 않다.
pub struct NoDescriptors;

impl Descriptors for NoDescriptors {}

/// 연 이름 붙은 파이프. 기다리는 일은 모두 `stopped`가 참이 되면 그만둔다.
pub trait Fifo {
    /// 상대 쪽이 열 때까지 기다린다. 그만두었으면 `false`다.
    fn meet(&self, stopped: &dyn Fn() -> bool) -> bool;
    /// 읽는다. 쓰는 쪽이 모두 닫혔으면 0, 그만두었으면 `None`이다.
    fn read(&self, buffer: &mut [u8], stopped: &dyn Fn() -> bool) -> io::Result<Option<usize>>;
    /// 쓴다. 읽는 쪽이 없으면 `BrokenPipe`, 그만두었으면 `None`이다.
    fn write(&self, bytes: &[u8], stopped: &dyn Fn() -> bool) -> io::Result<Option<usize>>;
}

pub trait Files {
    /// 이제부터 몇 안 되는 디렉터리의 이름들로 잇달아 일한다 (`rm`, `cp`, `mv`). 디렉터리를 붙들어 둔 채로 일해도 된다.
    fn stay(&self) {}
    /// 붙들어 둔 디렉터리를 모두 놓는다. 사람의 답처럼 오래 걸릴 수 있는 것을 기다리기 전에 부른다.
    fn let_go(&self) {}
    /// `path`가 열려 있는 fd를 가리키는 이름이고 그 fd가 파일이나 장치면 그것의 경로, 아니면 `path` 그대로.
    fn opened_name<'p>(&self, path: &'p str, _follow: bool) -> Cow<'p, str> {
        path.into()
    }
    /// 링크를 따라가서 본 정보.
    fn metadata(&self, path: &str) -> io::Result<Metadata>;
    /// 링크를 따라가지 않고 본 정보.
    fn link_metadata(&self, path: &str) -> io::Result<Metadata>;
    fn open(&self, path: &str) -> io::Result<Box<dyn Read + '_>>;
    /// [`Files::open_from`]과 같되, 연 것에 적힌 주인과 권한을 `judge`가 된다고 해야 준다.
    fn open_judged(
        &self,
        path: &str,
        offset: u64,
        judge: Judge<'_>,
    ) -> io::Result<Box<dyn Read + '_>> {
        judge(Stored::default(), None)?;
        if offset == 0 {
            self.open(path)
        } else {
            self.open_from(path, offset)
        }
    }
    /// 이름 붙은 파이프를 연다. 상대 쪽을 기다리지는 않는다. 그런 것이 아니면 `None`이다.
    fn open_fifo(
        &self,
        _path: &str,
        _read: bool,
        _judge: Judge<'_>,
    ) -> io::Result<Option<Box<dyn Fifo>>> {
        Ok(None)
    }
    /// 그 경로의 파일이 누구인가. `follow`면 링크를 따라간다.
    fn identity(&self, _path: &str, _follow: bool) -> io::Result<FileIdentity> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// 내용이나 이름, 속성이 마지막으로 바뀐 때 (유닉스의 `ctime`). `follow`면 링크를 따라간다.
    fn change_time(&self, _path: &str, _follow: bool) -> io::Result<SystemTime> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// 파일의 첫머리를 읽는다. 여느 읽기와 달리 접근 시각을 바꾸지 않는다: 종류를 알아보려고 읽는 것이다.
    fn head(&self, path: &str, buffer: &mut [u8]) -> io::Result<usize> {
        self.open(path)?.read(buffer)
    }
    /// [`Files::head`]와 같되, 연 것에 적힌 주인과 권한을 `judge`가 된다고 해야 읽는다.
    fn head_judged(&self, path: &str, buffer: &mut [u8], judge: Judge<'_>) -> io::Result<usize> {
        judge(Stored::default(), None)?;
        self.head(path, buffer)
    }
    /// 그 파일의 이름(하드 링크)이 몇 개인가. `follow`면 링크를 따라간다.
    fn links(&self, _path: &str, _follow: bool) -> io::Result<u64> {
        Ok(1)
    }
    /// 그 경로가 있는 파일 시스템의 크기.
    fn space(&self, _path: &str) -> io::Result<Space> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// 처음 `offset` 바이트를 건너뛰고 읽게 연다 (`tail -f`).
    /// 진짜 프로그램이 아닌 자리표시인가 (Microsoft Store의 `python.exe` 등). 명령을 찾을 때 건너뛴다.
    fn is_placeholder(&self, _path: &str) -> bool {
        false
    }

    fn open_from(&self, path: &str, offset: u64) -> io::Result<Box<dyn Read + '_>> {
        let mut file = self.open(path)?;
        io::copy(&mut file.as_mut().take(offset), &mut io::sink())?;
        Ok(file)
    }
    fn create(&self, path: &str, how: Create) -> io::Result<Box<dyn Write + '_>>;
    /// [`Files::create`]와 같되, 새로 만들면 처음부터 그 권한이다 (`umask`는 뺀다). 나중에 권한을 줄이면 그사이에 남이 연다.
    fn create_mode(&self, path: &str, how: Create, _mode: u32) -> io::Result<Box<dyn Write + '_>> {
        self.create(path, how)
    }
    /// 없는 파일을 만들고 쓰려고 연다. [`Files::create_mode`]와 달리 권한이 `mode` 그대로다: `umask`를 빼지 않고 이름을 보고
    /// 실행 비트를 켜지도 않는다 (`install`).
    ///
    /// 만든 것의 번호를 `made`에 적는다. 다 쓰지 못했을 때 [`Files::remove_made`]로 치운다.
    fn create_exact(&self, path: &str, mode: u32, _made: &Made) -> io::Result<Box<dyn Write + '_>> {
        self.create_mode(path, Create::New, mode)
    }
    /// `path`에 있는 것이 번호가 `made`인 파일이면 지운다. 그사이에 다른 것이 놓였으면 그대로 둔다.
    fn remove_made(&self, _path: &str, _made: (u64, u64)) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// 있는 파일을 쓰려고 연다. 연 것에 적힌 주인과 권한을 `judge`가 된다고 해야 하고, 비우는 것은 그다음이다.
    fn create_judged(
        &self,
        path: &str,
        how: Create,
        judge: Judge<'_>,
    ) -> io::Result<Box<dyn Write + '_>> {
        judge(Stored::default(), None)?;
        self.create(path, how)
    }
    /// 디렉터리에 든 것들. `.`과 `..`은 없다. 순서는 정해져 있지 않다.
    fn read_directory(&self, path: &str) -> io::Result<Vec<Entry>>;
    fn create_directory(&self, path: &str) -> io::Result<()>;
    /// [`Files::create_directory`]와 같되, 처음부터 그 권한이다 (`umask`는 뺀다).
    fn create_directory_mode(&self, path: &str, _mode: u32) -> io::Result<()> {
        self.create_directory(path)
    }
    /// 이름 붙은 파이프가 있는 자리를 만든다. 이미 있는 이름이면 `AlreadyExists`다.
    /// `mode`에서는 `umask`를 뺀다.
    fn create_node(&self, path: &str, kind: Kind, _mode: u32) -> io::Result<()> {
        self.turn_into_node(path, kind, &|| Ok(None))
    }
    /// [`Files::create_node`]와 같되, `make`가 빈 파일을 새로 만들어 주면 그것을 그 종류로 바꾼다. `None`이면 스스로 만든다.
    fn turn_into_node(
        &self,
        _path: &str,
        _kind: Kind,
        _make: &dyn Fn() -> io::Result<Option<std::fs::File>>,
    ) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// 디렉터리 안에서 이름의 대소문자를 가리게 한다 (Linux의 디렉터리처럼). 그 뒤에 그 안에 만드는
    /// 디렉터리도 그렇게 된다. 할 수 없는 곳에서는 오류다.
    fn distinguish_case(&self, _path: &str) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
    /// 파일이나 파일을 가리키는 링크를 지운다.
    fn remove_file(&self, path: &str) -> io::Result<()>;
    /// 빈 디렉터리나 디렉터리를 가리키는 링크를 지운다.
    fn remove_directory(&self, path: &str) -> io::Result<()>;
    /// 이름을 바꾼다. `to`에 파일이 있으면 덮어쓴다.
    fn rename(&self, from: &str, to: &str) -> io::Result<()>;
    /// 이름을 바꾸되 `to`에 이미 있는 것은 덮지 않는다: [`io::ErrorKind::AlreadyExists`]다. 있는지 보는 것과 옮기는 것이 한
    /// 번에 되어서, 다른 프로그램이 그사이에 놓은 것도 덮지 않는다.
    fn rename_new(&self, _from: &str, _to: &str) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// 파일의 내용과 속성, 수정 시각을 복사한다. 복사한 바이트 수를 돌려준다.
    fn copy_file(&self, from: &str, to: &str) -> io::Result<u64>;
    /// [`Files::copy_file`]과 같되, 대상의 시각은 원본의 것이 아니라 다 옮긴 때에 `now`가 준 것이다.
    fn copy_file_now(&self, from: &str, to: &str, now: &dyn Fn() -> SystemTime) -> io::Result<u64> {
        let copied = self.copy_file(from, to)?;
        let now = now();
        let _ = self.set_times(to, Some(now), Some(now));
        Ok(copied)
    }
    /// `from`의 내용을 [`Files::create_exact`]로 새로 만든 `to`에 옮긴다. `now`가 있으면 시각은 [`Files::copy_file_now`]의
    /// 것이다.
    fn copy_new(
        &self,
        from: &str,
        to: &str,
        mode: u32,
        now: Option<&dyn Fn() -> SystemTime>,
        made: &Made,
    ) -> io::Result<u64> {
        let mut source = self.open(from)?;
        let mut target = self.create_exact(to, mode, made)?;
        let copied = io::copy(&mut source, &mut target)?;
        target.flush()?;
        drop(target);
        if let Some(now) = now.map(|now| now()) {
            let _ = self.set_times(to, Some(now), Some(now));
        }
        Ok(copied)
    }
    /// 있는 파일의 길이를 바꾼다 (`truncate`). 연 파일의 지금 길이를 `length`에 주고 그것이 답한 길이로 한다. `None`이면 그대로
    /// 둔다. 늘어난 곳은 디스크를 차지하지 않고 0으로 읽힌다. 길이가 없는 장치면 [`io::ErrorKind::InvalidInput`]이다.
    fn resize(&self, path: &str, length: &mut dyn FnMut(u64) -> Option<u64>) -> io::Result<()> {
        self.resize_judged(path, &|_, _| Ok(()), length)
    }
    /// [`Files::resize`]와 같되, 연 것에 적힌 주인과 권한을 `judge`가 된다고 해야 한다.
    fn resize_judged(
        &self,
        _path: &str,
        _judge: Judge<'_>,
        _length: &mut dyn FnMut(u64) -> Option<u64>,
    ) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// [`Files::copy_file`]과 같되, `judges`가 원본과 (있던) 대상을 연 것에 적힌 것을 보고 된다고 해야 한다. 원본을 연
    /// 다음에 `make`가 대상을 새로 만들어 준다. 있는 파일에 쓸 것이면 `None`을 준다.
    fn copy_judged(
        &self,
        from: &str,
        to: &str,
        judges: [Judge<'_>; 2],
        make: &dyn Fn() -> io::Result<Option<std::fs::File>>,
    ) -> io::Result<u64> {
        self.copy_judged_now(from, to, judges, make, None)
    }
    /// [`Files::copy_judged`]와 같다. `now`가 있으면 대상의 시각은 [`Files::copy_file_now`]의 것이다.
    fn copy_judged_now(
        &self,
        from: &str,
        to: &str,
        _judges: [Judge<'_>; 2],
        _make: &dyn Fn() -> io::Result<Option<std::fs::File>>,
        now: Option<&dyn Fn() -> SystemTime>,
    ) -> io::Result<u64> {
        match now {
            Some(now) => self.copy_file_now(from, to, now),
            None => self.copy_file(from, to),
        }
    }
    fn hard_link(&self, original: &str, link: &str) -> io::Result<()>;
    /// `target`은 적힌 그대로 링크에 들어간다. `directory`는 디렉터리를 가리키는 링크로 만들라는 뜻이다.
    fn symbolic_link(&self, target: &str, link: &str, directory: bool) -> io::Result<()>;

    /// 주인과 그룹이 `owner`인 심볼릭 링크를 만든다. 주인을 적을 줄 모르면 그냥 만든다.
    fn owned_link(
        &self,
        target: &str,
        link: &str,
        directory: bool,
        _owner: (u32, u32),
    ) -> io::Result<()> {
        self.symbolic_link(target, link, directory)
    }
    fn read_link(&self, path: &str) -> io::Result<String>;
    /// `link`라는 이름으로 `target`을 가리키는 링크를 만들면 지워져서는 안 되는 폴더(시스템 폴더, 드라이브의
    /// 최상위 등)에 닿는가. 그런 링크는 `hard_link`와 `symbolic_link`도 거절한다.
    fn link_refused(&self, _target: &str, _link: &str) -> bool {
        false
    }
    /// 지워져서는 안 되는 폴더와 어떤 사이인가. 통째로 지우거나 바꾸기 전에 본다. `follow`가 아니면 링크 자체를 본다.
    fn guard(&self, _path: &str, _follow: bool) -> Guard {
        Guard::Free
    }
    /// 시스템 폴더에 든 것인가 ([`Guard::Within`]). 링크면 링크가 놓인 자리를 본다. 파일 하나를 지울 때마다 묻는다.
    fn in_system_folder(&self, path: &str) -> bool {
        self.guard(path, false) == Guard::Within
    }
    /// 아직 없는 이름에 무엇을 만들거나 옮겨 놓으면 지워져서는 안 되는 폴더와 어떤 사이가 되는가. [`Files::guard`]는
    /// 없는 것을 보통 폴더로 친다.
    fn guard_new(&self, _path: &str) -> Guard {
        Guard::Free
    }
    /// 접근 시각과 수정 시각을 바꾼다. `None`인 쪽은 그대로 둔다.
    fn set_times(
        &self,
        path: &str,
        accessed: Option<SystemTime>,
        modified: Option<SystemTime>,
    ) -> io::Result<()>;
    /// 링크를 따라가지 않고 링크 자체의 시각을 바꾼다 (`touch -h`).
    fn set_link_times(
        &self,
        path: &str,
        accessed: Option<SystemTime>,
        modified: Option<SystemTime>,
    ) -> io::Result<()> {
        self.set_times(path, accessed, modified)
    }
    fn set_readonly(&self, path: &str, readonly: bool) -> io::Result<()>;
    /// 링크를 모두 따라간 절대 경로. `/`로 적는다.
    fn canonical(&self, path: &str) -> io::Result<String>;
    /// 두 경로가 같은 파일인가. 이름이 여럿인 파일(하드 링크)이면 어느 이름으로 물어도 같다. `follow`는 저마다 링크를
    /// 따라가는가다. 알 수 없으면 `false`다.
    fn same_file(&self, first: &str, second: &str, follow: [bool; 2]) -> bool;
    /// 디스크의 파일이면 볼륨의 번호와 그 안에서의 번호. 링크를 따라간다. [`Files::identity`]와 달리 어느 마운트를
    /// 거친 이름인지는 상관없다.
    fn file_number(&self, _path: &str) -> Option<(u64, u64)> {
        None
    }
    /// 연 파일의 [`Files::file_number`].
    fn number_of(&self, _file: &File) -> Option<(u64, u64)> {
        None
    }
    /// [`Files::open`]과 같되, 번호가 `output`이고 읽을 것이 있는 파일이면 [`SAME_FILE`] 오류다.
    fn open_apart(
        &self,
        path: &str,
        _output: Option<(u64, u64)>,
    ) -> io::Result<Box<dyn Read + '_>> {
        self.open(path)
    }
}

/// 새로 만든 파일의 번호 ([`Files::file_number`])를 적는 곳. 아직 만들지 않았거나 번호가 없으면 `None`이다.
pub type Made = Cell<Option<(u64, u64)>>;

/// 읽을 파일과 쓸 파일이 같다는 오류의 번호. Windows가 쓰지 않는 자리(29번째 비트)의 것이다.
pub const SAME_FILE: i32 = 0x2000_0001;

/// 본문은 옮겼으나 다른 데이터 스트림까지 같게 하지는 못했다는 오류의 번호.
pub const STREAMS_LEFT: i32 = 0x2000_0002;

pub trait Clock {
    fn now(&self) -> SystemTime;
    /// 유닉스 시간 `epoch_seconds`에서의 현지 시간대.
    fn zone_at(&self, epoch_seconds: i64) -> Zone;
    /// 그 시각이 일광 절약 시간인가.
    fn daylight_at(&self, _epoch_seconds: i64) -> bool {
        false
    }
    /// 그 시각의 현지 시각을 셀 수 있는가. 결과의 해가 들어가는지는 따로 본다 (`DateTime::fits`).
    fn reaches(&self, _epoch_seconds: i64) -> bool {
        true
    }
    /// 이 컴퓨터가 있는 곳을 시간대 자료에서 부르는 이름 (`Asia/Seoul`).
    fn region(&self) -> Option<String> {
        None
    }
    fn sleep(&self, duration: Duration);
}

pub trait Terminal: Sync {
    /// 콘솔 창의 칸 수. 콘솔이 없으면 `None`이다.
    fn width(&self) -> Option<usize>;
    /// 터미널에 `prompt`를 쓰고 메아리 없이 한 줄을 읽는다 (암호). 터미널이 없으면 오류고,
    /// 읽다가 그만두면(Ctrl+C, Ctrl+D) `None`이다.
    fn read_secret(&self, _prompt: &str) -> io::Result<Option<String>> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
    /// 이 터미널을 다른 터미널과 가르는 이름. 터미널이 없으면 `None`이다.
    fn session(&self) -> Option<String> {
        None
    }
}

/// 내려받는 것: 길이(서버가 알려 주었으면)와 본문.
pub struct Download {
    pub length: Option<u64>,
    pub body: Box<dyn Read>,
}

pub trait Network: Sync {
    /// `url`(http나 https)을 받아 온다. 서버가 없다고 하면(404) `NotFound` 오류다.
    fn get(&self, url: &str) -> io::Result<Download>;
}

/// 도구가 실행해 달라고 하는 다른 명령 (`env 명령`, `xargs 명령`).
pub struct CommandRequest<'a> {
    /// 명령 이름과 인자.
    pub arguments: &'a [String],
    pub environment: &'a [(String, String)],
    /// 현재 디렉터리의 절대 경로.
    pub directory: &'a str,
    /// 표준 입력으로 아무것도 주지 않는다.
    pub null_input: bool,
    /// 첫 인자가 쉘 명령줄이다 (`awk`의 `system()`과 파이프). 이 쉘이 직접 읽어 실행한다.
    pub shell: bool,
    /// 명령의 표준 입력으로 줄 바이트.
    pub input: Option<&'a [u8]>,
    /// 있으면 명령의 표준 출력을 여기에 모은다.
    pub capture: Option<&'a mut Vec<u8>>,
    /// 있으면 시간 제한을 둔다.
    pub limit: Option<Limit<'a>>,
    /// 있으면 띄운 프로세스의 번호를 여기에 적는다. 프로세스를 띄우지 않았으면 그대로 둔다.
    pub process: Option<&'a std::cell::Cell<u32>>,
}

/// 명령에 주는 시간 제한 (`timeout`).
#[derive(Clone, Copy)]
pub struct Limit<'a> {
    /// 이만큼 지나면 `signal`을 보낸다.
    pub after: Duration,
    pub signal: u8,
    /// 그러고도 이만큼 더 지나면 강제로 끝낸다.
    pub kill_after: Option<Duration>,
    /// 시간이 다 되어 신호를 보냈으면 참으로 바뀐다.
    pub expired: &'a std::sync::atomic::AtomicBool,
    /// 강제로 끝내는 신호까지 보냈으면 참으로 바뀐다.
    pub killed: &'a std::sync::atomic::AtomicBool,
}

/// 돌고 있는 프로세스 하나 (`ps`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessRow {
    pub id: u32,
    pub parent: u32,
    /// 실행 파일의 이름.
    pub name: String,
    /// 실행 파일의 전체 경로. 열 수 없는 프로세스는 없다.
    pub path: Option<String>,
    /// 시작한 때 (유닉스 시간).
    pub started: Option<i64>,
    /// 쓴 CPU 시간.
    pub cpu: Option<Duration>,
    /// 메모리에 올라 있는 크기와 잡아 둔 크기 (바이트).
    pub resident: u64,
    pub committed: u64,
    /// 이 도구와 같은 터미널에 붙어 있는가.
    pub same_terminal: bool,
}

/// 이 컴퓨터와 돌고 있는 프로세스들에 대해 묻는 통로.
pub trait Machine: Sync {
    fn host_name(&self) -> String {
        "localhost".to_string()
    }
    /// 컴퓨터를 켠 뒤로 지난 시간. 모르면 `None`이다.
    fn uptime(&self) -> Option<Duration> {
        None
    }
    /// 쓸 수 있는 프로세서의 수.
    fn processors(&self) -> usize {
        1
    }
    /// 운영체제의 판: (큰 번호, 작은 번호, 빌드 번호).
    fn os_version(&self) -> (u32, u32, u32) {
        (10, 0, 0)
    }
    /// 설치된 메모리 (바이트).
    fn total_memory(&self) -> u64 {
        0
    }
    fn own_process(&self) -> u32 {
        0
    }
    /// `process_id`가 이 프로세스를 띄운 쪽(조상)이거나 이 프로세스인가. `sudo`가 터미널 없이 암호를
    /// 기억하는 단위를 환경 변수로 받을 때, 남의 단위를 대는 것을 걸러 낸다.
    fn started_by(&self, _process_id: u32) -> bool {
        true
    }
    /// `sudo`, `su`, `passwd`가 `root`의 권한을 주는 도우미에게 일을 넘겨야 하면, 그때 실행할 이 프로그램의
    /// 경로. `None`이면 스스로 한다 (이미 `root`의 권한으로 돌고 있거나, 잠그지 않는 루트 폴더다).
    fn authority(&self) -> Option<String> {
        None
    }
    /// 아직 암호가 없는 계정의 첫 암호를 지금 받아도 되는가. 진짜 `root` 권한을 쥔 도우미 아래에서는
    /// 승격 확인을 거친 바로 그 부탁만 된다.
    fn first_password_allowed(&self) -> bool {
        true
    }
    /// 첫 암호를 받을 수 없어 거절했을 때 부른다: 도우미를 끝내 다음 부탁이 승격 확인을 다시 거치게 한다.
    fn restart_authority(&self) {}
    /// 맞힐 수 없는 무작위 바이트로 채운다. 그럴 수 없으면 `false`다.
    fn random(&self, _buffer: &mut [u8]) -> bool {
        false
    }
    fn processes(&self) -> Vec<ProcessRow> {
        Vec::new()
    }
    /// 이 프로세스와 끝난 자식들이 쓴 CPU 시간: (사용자, 시스템).
    fn cpu_times(&self) -> (Duration, Duration) {
        (Duration::ZERO, Duration::ZERO)
    }

    // ---- 서비스 (`systemctl`) ----

    /// 서비스 `name`의 묶음에 든 프로세스들. 묶음이 없으면(서비스가 돌고 있지 않으면) `None`이다.
    ///
    /// 서비스마다 감독하는 프로세스가 묶음을 만들고 그 안에 들어간다. 그 프로세스가 띄운 것은 부모가 먼저
    /// 끝나도(데몬) 묶음에 남는다. 묶음은 안에 프로세스가 있는 동안만 있다.
    fn service_group(&self, _name: &str) -> Option<Vec<u32>> {
        None
    }
    /// 서비스 `name`의 묶음을 만들고 이 프로세스가 들어간다. 이미 있으면(다른 감독이 돌고 있으면) `false`다.
    fn service_join(&self, _name: &str) -> bool {
        false
    }
    /// 서비스 `name`의 묶음에 든 프로세스를 모두 끝낸다.
    fn service_end(&self, _name: &str) {}
    /// 이 쉘의 도구 `tool`을 터미널과 상관없는 프로세스로 띄운다. 창이 없고, 쉘과 터미널이 끝나도 남는다.
    /// 표준 출력과 오류는 `log`(Linux식 경로)의 끝에 붙는다. 띄운 프로세스의 번호를 돌려준다.
    fn spawn_detached(
        &self,
        _tool: &str,
        _arguments: &[String],
        _environment: &[(String, String)],
        _log: &str,
    ) -> io::Result<u32> {
        unavailable()
    }
    /// 프로세스에 유닉스 신호를 보낸다. 신호를 받지 못하는 것(Windows 프로그램)이면 `false`다.
    fn signal(&self, _process_id: u32, _signal: u32) -> bool {
        false
    }
    /// 프로세스를 강제로 끝낸다.
    fn terminate(&self, _process_id: u32) -> bool {
        false
    }
    /// 로그인할 때 실행할 명령을 정한다 (`None`이면 지운다). 켜 둔 서비스를 그때 띄운다.
    /// 기본 자리가 아닌 루트 폴더(시험, 실험)에서는 아무것도 하지 않고 `false`를 돌려준다.
    fn autostart(&self, _command: Option<&[String]>) -> io::Result<bool> {
        Ok(false)
    }
}

/// 도구를 부른 쪽(쉘, 운영체제)이 명령을 실행해 주는 통로.
pub trait Commands {
    /// 명령을 실행하고 끝나기를 기다린다. 도구의 표준 입출력을 물려준다. 그런 명령이 없으면 `None`이다.
    fn run(&self, request: CommandRequest<'_>) -> Option<ExitStatus>;
}

/// 도구가 쓰는 포트 묶음.
#[derive(Clone, Copy)]
pub struct System<'a> {
    pub files: &'a (dyn Files + Sync),
    pub clock: &'a (dyn Clock + Sync),
    pub terminal: &'a dyn Terminal,
    pub network: &'a dyn Network,
    pub machine: &'a dyn Machine,
}

/// 아무것도 할 수 없는 포트. 파일을 건드리지 않는 도구의 단위 테스트가 쓴다.
pub struct Unavailable;

fn unavailable<T>() -> io::Result<T> {
    Err(io::ErrorKind::Unsupported.into())
}

impl Files for Unavailable {
    fn metadata(&self, _: &str) -> io::Result<Metadata> {
        unavailable()
    }
    fn link_metadata(&self, _: &str) -> io::Result<Metadata> {
        unavailable()
    }
    fn open(&self, _: &str) -> io::Result<Box<dyn Read>> {
        unavailable()
    }
    fn create(&self, _: &str, _: Create) -> io::Result<Box<dyn Write>> {
        unavailable()
    }
    fn read_directory(&self, _: &str) -> io::Result<Vec<Entry>> {
        unavailable()
    }
    fn create_directory(&self, _: &str) -> io::Result<()> {
        unavailable()
    }
    fn remove_file(&self, _: &str) -> io::Result<()> {
        unavailable()
    }
    fn remove_directory(&self, _: &str) -> io::Result<()> {
        unavailable()
    }
    fn rename(&self, _: &str, _: &str) -> io::Result<()> {
        unavailable()
    }
    fn copy_file(&self, _: &str, _: &str) -> io::Result<u64> {
        unavailable()
    }
    fn hard_link(&self, _: &str, _: &str) -> io::Result<()> {
        unavailable()
    }
    fn symbolic_link(&self, _: &str, _: &str, _: bool) -> io::Result<()> {
        unavailable()
    }
    fn read_link(&self, _: &str) -> io::Result<String> {
        unavailable()
    }
    fn set_times(&self, _: &str, _: Option<SystemTime>, _: Option<SystemTime>) -> io::Result<()> {
        unavailable()
    }
    fn set_readonly(&self, _: &str, _: bool) -> io::Result<()> {
        unavailable()
    }
    fn canonical(&self, _: &str) -> io::Result<String> {
        unavailable()
    }
    fn same_file(&self, _: &str, _: &str, _: [bool; 2]) -> bool {
        false
    }
}

impl Clock for Unavailable {
    fn now(&self) -> SystemTime {
        SystemTime::UNIX_EPOCH
    }
    fn zone_at(&self, _: i64) -> Zone {
        Zone::default()
    }
    fn sleep(&self, _: Duration) {}
}

impl Machine for Unavailable {}

impl Commands for Unavailable {
    fn run(&self, _: CommandRequest<'_>) -> Option<ExitStatus> {
        None
    }
}

impl Network for Unavailable {
    fn get(&self, _: &str) -> io::Result<Download> {
        unavailable()
    }
}

impl Terminal for Unavailable {
    fn width(&self) -> Option<usize> {
        None
    }
}

impl System<'static> {
    pub const UNAVAILABLE: Self = Self {
        files: &Unavailable,
        clock: &Unavailable,
        terminal: &Unavailable,
        network: &Unavailable,
        machine: &Unavailable,
    };
}
