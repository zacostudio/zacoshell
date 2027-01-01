//! 권한을 지키는 파일 포트: Linux의 규칙대로 막고, 새로 만든 파일에 주인과 권한을 적는다.
//!
//! 검사와 기록은 `zacosh_kernel::domain::permission`이 한다. Windows가 따로 막는 것은 그대로 Windows가 막는다.

use std::borrow::Cow;
use std::io::{self, Read, Write};
use std::time::SystemTime;

use zacosh_kernel::domain::account::Identity;
use zacosh_kernel::domain::descriptor::{self, Opened};
use zacosh_kernel::domain::links;
use zacosh_kernel::domain::permission::{self, Wish};
use zacosh_kernel::domain::protected::Guard;

use crate::domain::port::{
    Create, Descriptors, Entry, Fifo, FileIdentity, Files, Kind, Metadata, Space,
};

pub(crate) struct Guarded<'a> {
    pub(crate) inner: &'a dyn Files,
    pub(crate) who: Identity,
    /// 새 파일의 권한에서 뺄 비트들 (`umask`).
    pub(crate) mask: u32,
    pub(crate) descriptors: &'a dyn Descriptors,
    /// 도구를 그만두게 할 신호가 왔는가. 이름 붙은 파이프 앞에서 기다릴 때 본다.
    pub(crate) interrupted: &'a dyn Fn() -> bool,
}

/// `ERROR_CANT_ACCESS_FILE`: 보통 파일로 열 수 없는 자리다.
const NODE: i32 = 1920;

/// 상대 쪽과 만난 이름 붙은 파이프.
struct Joined<'a> {
    fifo: Box<dyn Fifo>,
    interrupted: &'a dyn Fn() -> bool,
}

fn given_up() -> io::Error {
    io::Error::other("Interrupted system call")
}

impl Read for Joined<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.fifo
            .read(buffer, self.interrupted)?
            .ok_or_else(given_up)
    }
}

impl Write for Joined<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.fifo
            .write(bytes, self.interrupted)?
            .ok_or_else(given_up)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// 도구가 준 경로가 닿는 곳.
enum Place<'p> {
    Path(Cow<'p, str>),
    /// 이름으로 다시 열 수 없는 fd (파이프, 지운 파일).
    Stream(u32, Opened),
}

impl<'p> Place<'p> {
    /// 파일 시스템에 물을 경로. 이름이 없는 fd면 도구가 준 그대로다.
    fn path(self, given: &'p str) -> Cow<'p, str> {
        match self {
            Self::Path(path) => path,
            Self::Stream(..) => given.into(),
        }
    }
}

impl<'a> Guarded<'a> {
    /// 환경에 적힌 사용자와 `umask`로 지킨다.
    pub(crate) fn of(
        inner: &'a dyn Files,
        environment: &[(String, String)],
        descriptors: &'a dyn Descriptors,
        interrupted: &'a dyn Fn() -> bool,
    ) -> Self {
        Self {
            inner,
            who: Identity::of(zacosh_kernel::domain::account::effective(environment)),
            mask: permission::mask(environment),
            descriptors,
            interrupted,
        }
    }
}

impl Guarded<'_> {
    /// `/dev/stdin`, `/dev/fd/3`처럼 fd를 가리키는 이름이면 그 fd가 가리키는 것.
    fn place<'p>(&self, path: &'p str, follow: bool) -> io::Result<Place<'p>> {
        let Some(number) = descriptor::number(path, follow) else {
            return Ok(Place::Path(path.into()));
        };
        let opened = self
            .descriptors
            .opened(number)
            .ok_or(io::ErrorKind::NotFound)?;
        Ok(match opened {
            Opened::File(name) => Place::Path(name.into()),
            Opened::Device(name) => Place::Path(name.into()),
            other => Place::Stream(number, other),
        })
    }

    fn path<'p>(&self, path: &'p str, follow: bool) -> io::Result<Cow<'p, str>> {
        Ok(self.place(path, follow)?.path(path))
    }

    /// `/proc/self/fd/3`이라는 링크 자체를 묻는 이름이면 그것이 가리키는 것.
    fn link(&self, path: &str) -> io::Result<Option<Opened>> {
        match descriptor::number(path, false) {
            Some(number) => match self.descriptors.opened(number) {
                Some(opened) => Ok(Some(opened)),
                None => Err(io::ErrorKind::NotFound.into()),
            },
            None => Ok(None),
        }
    }

    /// 보통 파일로 열다가 난 오류 `error`가 이름 붙은 파이프라서 난 것이면, 그것을 열고 상대 쪽을 기다린다.
    fn join(&self, path: &str, read: bool, error: io::Error) -> io::Result<Joined<'_>> {
        if error.raw_os_error() != Some(NODE) {
            return Err(error);
        }
        let Some(fifo) = self.inner.open_fifo(path, read)? else {
            return Err(error);
        };
        if !fifo.meet(self.interrupted) {
            return Err(given_up());
        }
        Ok(Joined {
            fifo,
            interrupted: self.interrupted,
        })
    }

    /// 읽어서 옮긴다. Windows가 베끼지 못하는 것에 쓴다.
    fn pour(&self, from: &str, to: &str) -> io::Result<u64> {
        let mut source = self.open(from)?;
        let how = if self.exists(to) {
            Create::Over
        } else {
            Create::Truncate
        };
        let mut file = self.create(to, how)?;
        let copied = io::copy(&mut source, &mut file)?;
        file.flush()?;
        Ok(copied)
    }

    fn read(&self, path: &str) -> io::Result<()> {
        Ok(permission::world().access(&self.who, path, Wish::Read)?)
    }

    /// 지나갈 수 없는 디렉터리 안의 것은 있는지도 알 수 없다.
    fn reach(&self, path: &str) -> io::Result<()> {
        Ok(permission::world().reach(&self.who, path)?)
    }

    fn write(&self, path: &str) -> io::Result<()> {
        Ok(permission::world().access(&self.who, path, Wish::Write)?)
    }

    /// 따라가서 보는 것(`stat`)은 거기까지 갈 수 있고, 남이 `/tmp` 같은 곳에 놓은 링크가 아니어야 한다.
    fn visit(&self, path: &str, follow: bool) -> io::Result<()> {
        if follow {
            Ok(permission::world().visit(&self.who, path, true)?)
        } else {
            self.reach(path)
        }
    }

    fn change_entry(&self, path: &str) -> io::Result<()> {
        Ok(permission::world().entry(&self.who, path)?)
    }

    fn exists(&self, path: &str) -> bool {
        self.inner.link_metadata(path).is_ok()
    }

    /// 있는 파일이면 그 파일에, 없으면 그것이 놓일 디렉터리에 쓸 수 있어야 한다. 있었는가를 돌려준다.
    fn write_or_create(&self, path: &str) -> io::Result<bool> {
        self.reach(path)?;
        if self.who.is_root() {
            return Ok(self.exists(path));
        }
        if self.exists(path) {
            self.write(path)?;
            Ok(true)
        } else {
            self.change_entry(path)?;
            Ok(false)
        }
    }

    /// 방금 만든 파일에 주인과 권한을 적는다.
    fn stamp(&self, path: &str, wanted: u32, directory: bool) {
        let mode = permission::creation_mode(path, wanted, self.mask, directory);
        permission::world().created(&self.who, path, mode, directory);
    }
}

impl Files for Guarded<'_> {
    fn opened_name<'p>(&self, path: &'p str, follow: bool) -> Cow<'p, str> {
        match self.place(path, follow) {
            Ok(place) if follow => place.path(path),
            _ => path.into(),
        }
    }

    fn metadata(&self, path: &str) -> io::Result<Metadata> {
        let path = match self.place(path, true)? {
            Place::Path(path) => path,
            Place::Stream(_, opened) => {
                // 파이프는 늘 비어 보인다.
                let (kind, size) = match opened {
                    Opened::Nameless(size) => (Kind::File, size),
                    _ => (Kind::Pipe, 0),
                };
                return Ok(Metadata {
                    kind,
                    size,
                    ..self.inner.metadata("/proc/self/status")?
                });
            }
        };
        self.reach(&path)?;
        let found = self.inner.metadata(&path);
        permission::world().visit(&self.who, &path, found.is_ok())?;
        found
    }

    fn link_metadata(&self, path: &str) -> io::Result<Metadata> {
        if self.link(path)?.is_some() {
            return self.inner.link_metadata("/proc/self/cwd");
        }
        self.reach(path)?;
        self.inner.link_metadata(path)
    }

    fn open(&self, path: &str) -> io::Result<Box<dyn Read + '_>> {
        let path = match self.place(path, true)? {
            Place::Path(path) => path,
            Place::Stream(number, _) => return self.descriptors.reader(number),
        };
        self.read(&path)?;
        match self.inner.open(&path) {
            Err(error) => Ok(Box::new(self.join(&path, true, error)?)),
            opened => opened,
        }
    }

    fn head(&self, path: &str, buffer: &mut [u8]) -> io::Result<usize> {
        let path = &*self.path(path, true)?;
        self.read(path)?;
        self.inner.head(path, buffer)
    }

    fn change_time(&self, path: &str, follow: bool) -> io::Result<SystemTime> {
        let path = &*self.path(path, follow)?;
        self.visit(path, follow)?;
        self.inner.change_time(path, follow)
    }

    fn links(&self, path: &str, follow: bool) -> io::Result<u64> {
        let path = &*self.path(path, follow)?;
        self.visit(path, follow)?;
        self.inner.links(path, follow)
    }

    fn identity(&self, path: &str, follow: bool) -> io::Result<FileIdentity> {
        let path = &*self.path(path, follow)?;
        self.visit(path, follow)?;
        self.inner.identity(path, follow)
    }

    fn space(&self, path: &str) -> io::Result<Space> {
        let path = &*self.path(path, true)?;
        self.inner.space(path)
    }

    fn is_placeholder(&self, path: &str) -> bool {
        self.inner.is_placeholder(path)
    }

    fn open_from(&self, path: &str, offset: u64) -> io::Result<Box<dyn Read + '_>> {
        let path = match self.place(path, true)? {
            Place::Path(path) => path,
            Place::Stream(number, _) => return self.descriptors.reader(number),
        };
        self.read(&path)?;
        match self.inner.open_from(&path, offset) {
            Err(error) => Ok(Box::new(self.join(&path, true, error)?)),
            opened => opened,
        }
    }

    fn create(&self, path: &str, how: Create) -> io::Result<Box<dyn Write + '_>> {
        let path = match self.place(path, how != Create::New)? {
            Place::Path(path) => path,
            Place::Stream(number, _) => return self.descriptors.writer(number),
        };
        let path = &*path;
        // 링크에 쓰면 가리키는 파일에 쓴다. 없으면 거기에 만든다.
        if how != Create::New {
            self.visit(path, true)?;
        }
        let target = links::followed(path)?;
        let existed = self.write_or_create(&target)?;
        if existed && matches!(how, Create::Truncate | Create::Append) {
            permission::world().reuse(&self.who, &target)?;
        }
        let file = match self.inner.create(path, how) {
            Ok(file) => file,
            Err(error) => Box::new(self.join(path, false, error)?),
        };
        if !existed {
            self.stamp(&target, 0o666, false);
        }
        Ok(file)
    }

    fn read_directory(&self, path: &str) -> io::Result<Vec<Entry>> {
        self.read(path)?;
        if zacosh_kernel::domain::procfs::aliased(path).trim_end_matches('/') == "/proc/self/fd" {
            let numbers = self.descriptors.numbers().into_iter();
            return Ok(numbers
                .map(|number| Entry {
                    name: number.to_string(),
                })
                .collect());
        }
        self.inner.read_directory(path)
    }

    fn create_directory(&self, path: &str) -> io::Result<()> {
        // 이미 있는 것을 또 만들려 하면 권한보다 `File exists`가 먼저다.
        if self.exists(path) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        self.reach(path)?;
        // `/proc`에는 만드는 길이 아예 없어서 권한보다 그것이 먼저다.
        if !path.starts_with("/proc/") {
            self.change_entry(path)?;
        }
        self.inner.create_directory(path)?;
        self.stamp(path, 0o777, true);
        Ok(())
    }

    fn create_node(&self, path: &str, kind: Kind) -> io::Result<()> {
        let existed = self.exists(path);
        if !existed {
            self.reach(path)?;
            self.change_entry(path)?;
        }
        self.inner.create_node(path, kind)?;
        self.stamp(path, 0o666, false);
        Ok(())
    }

    fn distinguish_case(&self, path: &str) -> io::Result<()> {
        self.inner.distinguish_case(path)
    }

    fn remove_file(&self, path: &str) -> io::Result<()> {
        // 거기까지 갈 수 있는지도 함께 본다. 거의 언제나 허락되므로, 거절할 때만 까닭을 가린다: 없는 것은 없다고 말한다.
        if let Err(refused) = self.change_entry(path) {
            self.reach(path)?;
            if self.exists(path) {
                return Err(refused);
            }
        }
        self.inner.remove_file(path)
    }

    fn remove_directory(&self, path: &str) -> io::Result<()> {
        self.reach(path)?;
        if self.exists(path) {
            self.change_entry(path)?;
        }
        self.inner.remove_directory(path)
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        self.reach(from)?;
        self.reach(to)?;
        self.change_entry(from)?;
        self.change_entry(to)?;
        let result = self.inner.rename(from, to);
        permission::forget();
        result
    }

    fn copy_file(&self, from: &str, to: &str) -> io::Result<u64> {
        let (source, target) = (self.place(from, true)?, self.place(to, true)?);
        if matches!(source, Place::Stream(..)) || matches!(target, Place::Stream(..)) {
            return self.pour(from, to);
        }
        let names = (from, to);
        let (from, to) = (&*source.path(from), &*target.path(to));
        self.read(from)?;
        self.visit(to, true)?;
        let to = &*links::followed(to)?;
        let existed = self.write_or_create(to)?;
        // Windows는 복사하면서 원본에 적힌 주인과 권한도 옮긴다. Linux에서는 새 파일은 만든 사람의 것이고,
        // 있던 파일은 주인과 권한이 그대로다.
        let world = permission::world();
        let source = world.facts(from);
        let before = if existed { world.facts(to) } else { None };
        let copied = match self.inner.copy_file(from, to) {
            // 이름 붙은 파이프는 읽어서 옮긴다.
            Err(error) if error.raw_os_error() == Some(NODE) => {
                return self.pour(names.0, names.1);
            }
            copied => copied?,
        };
        match (before, source) {
            (Some(before), _) if before.exact => {
                let _ = world.set_owner(to, Some(before.user), Some(before.group), true);
                let _ = world.set_mode(to, before.mode);
            }
            (Some(_), Some(source)) if !source.exact => {}
            (Some(before), _) => {
                // 적힌 것이 없던 파일이다. 원본의 것이 옮겨 왔으니 기본값을 적어 덮는다.
                let _ = world.set_owner(to, Some(before.user), Some(before.group), true);
                let _ = world.set_mode(to, before.mode);
            }
            (None, Some(source)) if source.exact => self.stamp(to, source.mode & 0o777, false),
            (None, _) => self.stamp(to, 0o666, false),
        }
        Ok(copied)
    }

    fn hard_link(&self, original: &str, link: &str) -> io::Result<()> {
        self.reach(link)?;
        self.change_entry(link)?;
        // Red Hat(`protected_hardlinks`)처럼: 자기 것이 아니고 읽고 쓸 수도 없는 파일에는 링크를 만들지 못한다.
        if self.who.user != zacosh_kernel::domain::account::ROOT {
            let world = zacosh_kernel::domain::permission::world();
            let own = world
                .facts(original)
                .is_some_and(|facts| facts.user == self.who.user);
            let open = world
                .access(
                    &self.who,
                    original,
                    zacosh_kernel::domain::permission::Wish::Read,
                )
                .is_ok()
                && world
                    .access(
                        &self.who,
                        original,
                        zacosh_kernel::domain::permission::Wish::Write,
                    )
                    .is_ok();
            if !own && !open {
                return Err(io::Error::from(io::ErrorKind::PermissionDenied));
            }
        }
        self.inner.hard_link(original, link)
    }

    fn symbolic_link(&self, target: &str, link: &str, directory: bool) -> io::Result<()> {
        self.reach(link)?;
        self.change_entry(link)?;
        // 진짜 링크든 장부의 링크든 만든 사람의 것이다.
        self.inner
            .owned_link(target, link, directory, (self.who.user, self.who.group))
    }

    fn link_refused(&self, target: &str, link: &str) -> bool {
        self.inner.link_refused(target, link)
    }

    fn guard(&self, path: &str, follow: bool) -> Guard {
        self.inner.guard(path, follow)
    }

    fn in_system_folder(&self, path: &str) -> bool {
        self.inner.in_system_folder(path)
    }

    fn guard_new(&self, path: &str) -> Guard {
        self.inner.guard_new(path)
    }

    fn read_link(&self, path: &str) -> io::Result<String> {
        if let Some(opened) = self.link(path)? {
            return Ok(opened.text());
        }
        self.reach(path)?;
        self.inner.read_link(path)
    }

    fn set_times(
        &self,
        path: &str,
        accessed: Option<SystemTime>,
        modified: Option<SystemTime>,
    ) -> io::Result<()> {
        let path = &*self.path(path, true)?;
        // 주인이거나 쓸 수 있어야 한다.
        if permission::world().owned(&self.who, path).is_err() {
            self.write(path)?;
        }
        self.inner.set_times(path, accessed, modified)
    }

    fn set_link_times(
        &self,
        path: &str,
        accessed: Option<SystemTime>,
        modified: Option<SystemTime>,
    ) -> io::Result<()> {
        if permission::world().owned(&self.who, path).is_err() {
            self.write(path)?;
        }
        self.inner.set_link_times(path, accessed, modified)
    }

    fn set_readonly(&self, path: &str, readonly: bool) -> io::Result<()> {
        let path = &*self.path(path, true)?;
        // 권한은 주인과 `root`만 바꾼다.
        permission::world().owned(&self.who, path)?;
        self.inner.set_readonly(path, readonly)
    }

    fn canonical(&self, path: &str) -> io::Result<String> {
        let path = &*self.path(path, true)?;
        self.inner.canonical(path)
    }

    fn same_file(&self, first: &str, second: &str) -> bool {
        self.inner.same_file(
            &self.opened_name(first, true),
            &self.opened_name(second, true),
        )
    }
}
