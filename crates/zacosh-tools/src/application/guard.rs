//! 권한을 지키는 파일 포트: Linux의 규칙대로 막고, 새로 만든 파일에 주인과 권한을 적는다.
//!
//! 검사와 기록은 `zacosh_kernel::domain::permission`이 한다. Windows가 따로 막는 것은 그대로 Windows가 막는다.

use std::borrow::Cow;
use std::cell::RefCell;
use std::fs::File;
use std::io::{self, Read, Write};
use std::time::SystemTime;

use zacosh_kernel::domain::account::Identity;
use zacosh_kernel::domain::descriptor::{self, Opened};
use zacosh_kernel::domain::links;
use zacosh_kernel::domain::permission::{self, Held, Intent, Judge, Kept, New, Stored, Wish};
use zacosh_kernel::domain::procfs;
use zacosh_kernel::domain::protected::Guard;

use crate::domain::path::dots;
use crate::domain::port::{
    Create, Descriptors, Entry, Fifo, FileIdentity, Files, Kind, Made, Metadata, SAME_FILE, Space,
};

/// 새로 만드는 것의 주인과 그룹, 그리고 `st_mode`.
type Birth = ((u32, u32), u32);

pub(crate) struct Guarded<'a> {
    pub(crate) inner: &'a dyn Files,
    pub(crate) who: Identity,
    /// 새 파일의 권한에서 뺄 비트들 (`umask`).
    pub(crate) mask: u32,
    pub(crate) descriptors: &'a dyn Descriptors,
    /// 도구를 그만두게 할 신호가 왔는가. 이름 붙은 파이프 앞에서 기다릴 때 본다.
    pub(crate) interrupted: &'a dyn Fn() -> bool,
    /// 놓지 않고 두는 디렉터리들. 그렇게 하라고 한 도구([`Files::stay`])만 둔다.
    kept: RefCell<Option<Kept>>,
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
            kept: RefCell::default(),
        }
    }
}

impl Guarded<'_> {
    /// `/dev/stdin`, `/dev/fd/3`처럼 fd를 가리키는 이름이면 그 fd가 가리키는 것.
    fn place_of<'p>(&self, path: &'p str, follow: bool) -> io::Result<Place<'p>> {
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
        Ok(self.place_of(path, follow)?.path(path))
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
    fn join(
        &self,
        path: &str,
        read: bool,
        error: io::Error,
        judge: Judge<'_>,
    ) -> io::Result<Joined<'_>> {
        if error.raw_os_error() != Some(NODE) {
            return Err(error);
        }
        let Some(fifo) = self.inner.open_fifo(path, read, judge)? else {
            return Err(error);
        };
        self.let_go();
        if !fifo.meet(self.interrupted) {
            return Err(given_up());
        }
        Ok(Joined {
            fifo,
            interrupted: self.interrupted,
        })
    }

    /// 읽어서 옮긴다. Windows가 베끼지 못하는 것에 쓴다.
    fn pour(&self, from: &str, to: &str, now: Option<&dyn Fn() -> SystemTime>) -> io::Result<u64> {
        let mut source = self.open(from)?;
        let how = if self.exists(to) {
            Create::Over
        } else {
            Create::Truncate
        };
        let mut file = self.create(to, how)?;
        let copied = io::copy(&mut source, &mut file)?;
        file.flush()?;
        drop(file);
        if let Some(now) = now.map(|now| now()) {
            let _ = self.set_times(to, Some(now), Some(now));
        }
        Ok(copied)
    }

    /// 원본의 내용과 속성을 옮긴다. `now`가 있으면 대상의 시각은 그것이 준 때다.
    fn copy(&self, from: &str, to: &str, now: Option<&dyn Fn() -> SystemTime>) -> io::Result<u64> {
        let (source, target) = (self.place_of(from, true)?, self.place_of(to, true)?);
        if matches!(source, Place::Stream(..)) || matches!(target, Place::Stream(..)) {
            return self.pour(from, to, now);
        }
        let names = (from, to);
        let (from, to) = (&*source.path(from), &*target.path(to));
        self.read(from)?;
        self.visit(to, true)?;
        let to = &*links::followed(to)?;
        // Linux에서는 새 파일은 만든 사람의 것이고 원본의 권한을 얻으며, 있던 파일은 주인과 권한이 그대로다. 원본의 권한은
        // 연 것에서 안다.
        let wanted = std::cell::Cell::new(0o666);
        let readable = self.judge(from, Intent::READ);
        let read = |stored: Stored, file: Option<&File>| {
            let readonly = || {
                file.is_some_and(|file| {
                    file.metadata()
                        .is_ok_and(|found| found.permissions().readonly())
                })
            };
            if let Some(mode) = stored.mode {
                wanted.set(mode & if readonly() { 0o555 } else { 0o777 });
            }
            readable(stored, file)
        };
        let mut rounds = ROUNDS;
        loop {
            let existed = self.write_or_create(to)?;
            // 그렇게 만들 수 없는 파일 시스템이면 만든 다음에 적는다.
            let plain = std::cell::Cell::new(false);
            let make = || {
                if existed {
                    return Ok(None);
                }
                match self.place(to, WRITTEN, wanted.get())? {
                    Some(file) => Ok(Some(file)),
                    None => {
                        drop(self.inner.create(to, Create::New)?);
                        plain.set(true);
                        Ok(None)
                    }
                }
            };
            let judges: [Judge<'_>; 2] = [&read, &self.judge(to, Intent::WRITE)];
            let copied = self.inner.copy_judged_now(from, to, judges, &make, now);
            if plain.get() {
                self.stamp(to, wanted.get(), false);
            }
            match copied {
                // 이름 붙은 파이프와 장치는 읽어서 옮긴다.
                Err(error) if error.raw_os_error() == Some(NODE) => {
                    return self.pour(names.0, names.1, now);
                }
                // 그사이에 누가 만들었거나 지웠다.
                Err(error)
                    if rounds > 0
                        && (!existed && error.kind() == io::ErrorKind::AlreadyExists
                            || existed
                                && error.kind() == io::ErrorKind::NotFound
                                && self.exists(from)) =>
                {
                    rounds -= 1;
                }
                copied => return copied,
            }
        }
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

    /// `path`라는 이름으로 일하는 동안 그것이 든 디렉터리를 붙들어 둔다. `change`면 그 이름을 만들거나 바꾸는 일이다.
    fn hold(&self, path: &str, change: bool) -> io::Result<Held> {
        let mut kept = self.kept.borrow_mut();
        Ok(permission::world().hold_on(&self.who, "", path, change, kept.as_mut())?)
    }

    /// `held`의 이름들을 지우거나 옮기려 한다. 그것이 놓지 않고 둔 디렉터리면 먼저 놓는다.
    fn leave(&self, held: &[&Held]) {
        if let Some(kept) = self.kept.borrow_mut().as_mut() {
            kept.leave(held);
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

    /// `path`에 새로 만드는 것의 주인, 그룹과 `st_mode`.
    fn birth(&self, path: &str, wanted: u32, directory: bool) -> Birth {
        let mode = permission::creation_mode(path, wanted, self.mask, directory);
        let (group, mode) = permission::world().inherited(&self.who, path, mode, directory);
        ((self.who.user, group), mode)
    }

    /// `path`에 새로 만드는 파일의 주인, 그룹과 `st_mode`. 권한은 `mode` 그대로다.
    fn birth_exact(&self, path: &str, mode: u32) -> Birth {
        let (group, mode) = permission::world().inherited(&self.who, path, mode, false);
        ((self.who.user, group), mode)
    }

    /// 빈 파일을 권한이 꼭 `mode`이게 새로 만든다. 적을 수 없는 파일 시스템이면 그냥 만들고 `None`이다.
    fn place_exact(&self, path: &str, mode: u32, made: &Made) -> io::Result<Option<File>> {
        self.reach(path)?;
        if self.exists(path) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        self.change_entry(path)?;
        let placed = self.place_as(path, WRITTEN, &|path| self.birth_exact(path, mode))?;
        if placed.is_none() {
            drop(self.inner.create(path, Create::New)?);
            let ((user, group), mode) = self.birth_exact(path, mode);
            let _ = permission::world().assign(path, user, group, mode);
        }
        made.set(match &placed {
            Some(file) => self.inner.number_of(file),
            None => self.inner.file_number(path),
        });
        Ok(placed)
    }

    /// 빈 파일이나 디렉터리를 주인과 권한이 적힌 채로 새로 만든다. 적히지 않은 채로 있는 사이에 남이 열지 못한다. 그렇게 만들 수
    /// 없는 곳(확장 속성이 없는 파일 시스템)이면 `None`이다.
    fn place(&self, path: &str, new: New, wanted: u32) -> io::Result<Option<File>> {
        self.place_as(path, new, &|path| {
            self.birth(path, wanted, new == New::Directory)
        })
    }

    /// [`Guarded::place`]와 같되, 주인과 `st_mode`는 `birth`가 만들 경로를 보고 정한다.
    fn place_as(
        &self,
        path: &str,
        new: New,
        birth: &dyn Fn(&str) -> Birth,
    ) -> io::Result<Option<File>> {
        if procfs::covers(path) || path.starts_with("/dev/") && !path.starts_with("/dev/shm/") {
            return Ok(None);
        }
        // 장부에만 있는 링크의 자리, 링크를 거쳐 만들어 보여 주는 곳에 이르는 이름.
        if links::beyond(path, false).is_some() {
            return Ok(None);
        }
        if links::entry(path).is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let held = self.hold(path, true)?;
        let (owner, mode) = birth(&held.path);
        match permission::world().place(&held.path, new, owner, mode) {
            Ok(file) => {
                links::settle_new(&held.path);
                Ok(Some(file))
            }
            Err(error) if error.kind() == io::ErrorKind::Unsupported => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// `path`를 그렇게 쓰려고 연 것에 적힌 것을 보고 다시 검사한다. 이름으로 검사한 뒤에 그 이름이 다른 파일의 것이 되었을
    /// 수 있다.
    fn judge(
        &self,
        path: &str,
        intent: Intent,
    ) -> impl Fn(Stored, Option<&File>) -> io::Result<()> + '_ {
        let path = path.to_string();
        move |stored, file| Ok(permission::world().judge(&self.who, &path, stored, file, intent)?)
    }

    /// `offset`부터 읽게 연다. 번호가 `output`이고 읽을 것이 있는 파일이면 열지 않는다.
    fn open_at(
        &self,
        path: &str,
        offset: u64,
        output: Option<(u64, u64)>,
    ) -> io::Result<Box<dyn Read + '_>> {
        let path = match self.place_of(path, true)? {
            Place::Path(path) => path,
            Place::Stream(number, _) => return self.descriptors.reader(number),
        };
        let seen = std::cell::Cell::new(None);
        let may = self.judge(&path, Intent::READ);
        let judge = |stored: Stored, file: Option<&File>| {
            if output.is_some() {
                seen.set(file.and_then(|file| self.inner.number_of(file)));
            }
            may(stored, file)
        };
        let mut rounds = ROUNDS;
        loop {
            self.read(&path)?;
            match self.inner.open_judged(&path, offset, &judge) {
                // 이름으로는 되는데 연 것은 안 된다: 그사이에 이름이 바뀌었다. 처음부터 다시 본다.
                Err(error) if refused(&error) && rounds > 0 => {
                    permission::forget();
                    rounds -= 1;
                }
                Err(error) => return Ok(Box::new(self.join(&path, true, error, &judge)?)),
                Ok(_)
                    if output.is_some()
                        && seen.get().or_else(|| self.inner.file_number(&path)) == output
                        && self.inner.metadata(&path)?.size > 0 =>
                {
                    return Err(io::Error::from_raw_os_error(SAME_FILE));
                }
                opened => return opened,
            }
        }
    }
}

/// 없던 이름을 만들려는데 그사이에 누가 만들었을 때(또는 그 반대일 때) 처음부터 다시 보는 횟수.
const ROUNDS: usize = 40;

/// 연 파일을 보고 우리가 거절한 것인가. Windows가 거절한 것이면 그 번호가 있다.
fn refused(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied && error.raw_os_error().is_none()
}

const WRITTEN: New = New::File {
    read: false,
    write: true,
};

impl Files for Guarded<'_> {
    fn stay(&self) {
        self.kept.replace(Some(Kept::default()));
    }

    fn let_go(&self) {
        if let Some(kept) = self.kept.borrow_mut().as_mut() {
            *kept = Kept::default();
        }
    }

    fn opened_name<'p>(&self, path: &'p str, follow: bool) -> Cow<'p, str> {
        match self.place_of(path, follow) {
            Ok(place) if follow => place.path(path),
            _ => path.into(),
        }
    }

    fn metadata(&self, path: &str) -> io::Result<Metadata> {
        let path = match self.place_of(path, true)? {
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
        // `링크/.`은 그것이 가리키는 디렉터리다. 링크를 지나 들어간 현재 디렉터리도 이렇게 적힌다.
        if dots(path).is_some() {
            let found = self.metadata(path)?;
            return if found.is_directory() {
                Ok(found)
            } else {
                Err(io::ErrorKind::NotADirectory.into())
            };
        }
        self.reach(path)?;
        self.inner.link_metadata(path)
    }

    fn open(&self, path: &str) -> io::Result<Box<dyn Read + '_>> {
        self.open_at(path, 0, None)
    }

    fn open_apart(&self, path: &str, output: Option<(u64, u64)>) -> io::Result<Box<dyn Read + '_>> {
        self.open_at(path, 0, output)
    }

    fn head(&self, path: &str, buffer: &mut [u8]) -> io::Result<usize> {
        let path = &*self.path(path, true)?;
        self.read(path)?;
        self.inner
            .head_judged(path, buffer, &self.judge(path, Intent::READ))
    }

    fn change_time(&self, path: &str, follow: bool) -> io::Result<SystemTime> {
        let follow = follow || dots(path).is_some();
        let path = &*self.path(path, follow)?;
        self.visit(path, follow)?;
        self.inner.change_time(path, follow)
    }

    fn links(&self, path: &str, follow: bool) -> io::Result<u64> {
        let follow = follow || dots(path).is_some();
        let path = &*self.path(path, follow)?;
        self.visit(path, follow)?;
        self.inner.links(path, follow)
    }

    fn identity(&self, path: &str, follow: bool) -> io::Result<FileIdentity> {
        let follow = follow || dots(path).is_some();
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
        self.open_at(path, offset, None)
    }

    fn create(&self, path: &str, how: Create) -> io::Result<Box<dyn Write + '_>> {
        self.create_mode(path, how, 0o666)
    }

    fn create_mode(&self, path: &str, how: Create, mode: u32) -> io::Result<Box<dyn Write + '_>> {
        let path = match self.place_of(path, how != Create::New)? {
            Place::Path(path) => path,
            Place::Stream(number, _) => return self.descriptors.writer(number),
        };
        let path = &*path;
        let mut rounds = ROUNDS;
        loop {
            // 링크에 쓰면 가리키는 파일에 쓴다. 없으면 거기에 만든다.
            if how != Create::New {
                self.visit(path, true)?;
            }
            let target = links::followed(path)?;
            let existed = self.write_or_create(&target)?;
            if existed && matches!(how, Create::Truncate | Create::Append) {
                permission::world().reuse(&self.who, &target)?;
            }
            let opened: io::Result<Box<dyn Write + '_>> = if existed {
                if how == Create::New {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
                let intent = Intent {
                    create: how != Create::Over,
                    ..Intent::WRITE
                };
                let judge = self.judge(&target, intent);
                match self.inner.create_judged(path, how, &judge) {
                    Err(error) if error.raw_os_error() == Some(NODE) => {
                        return Ok(Box::new(self.join(path, false, error, &judge)?));
                    }
                    opened => opened,
                }
            } else {
                match self.place(&target, WRITTEN, mode) {
                    // 여럿이 함께 덧붙일 수 있게, 늘 끝에 쓰는 것으로 다시 연다. 그사이에 이름이 바뀌지 않았는가도 본다.
                    Ok(Some(_)) if how == Create::Append => {
                        let (owner, mode) = self.birth(&target, mode, false);
                        let made = Stored {
                            user: Some(owner.0),
                            group: Some(owner.1),
                            mode: Some(mode),
                        };
                        self.inner.create_judged(path, how, &|stored, _| {
                            if stored == made {
                                Ok(())
                            } else {
                                Err(io::ErrorKind::NotFound.into())
                            }
                        })
                    }
                    Ok(Some(file)) => Ok(Box::new(file)),
                    Ok(None) => {
                        let file = self.inner.create(path, how)?;
                        self.stamp(&target, mode, false);
                        return Ok(file);
                    }
                    Err(error) => Err(error),
                }
            };
            // 그사이에 누가 만들었거나 지웠다. 처음부터 다시 본다.
            let again = match &opened {
                Err(error) if existed => {
                    if refused(error) {
                        permission::forget();
                    }
                    refused(error) || error.kind() == io::ErrorKind::NotFound
                }
                Err(error) => {
                    error.kind() == io::ErrorKind::AlreadyExists && how != Create::New
                        || error.kind() == io::ErrorKind::NotFound && how == Create::Append
                }
                Ok(_) => false,
            };
            if !again || rounds == 0 {
                return opened;
            }
            rounds -= 1;
        }
    }

    fn create_exact(&self, path: &str, mode: u32, made: &Made) -> io::Result<Box<dyn Write + '_>> {
        match self.place_exact(path, mode, made)? {
            Some(file) => Ok(Box::new(file)),
            None => self.inner.create(path, Create::Over),
        }
    }

    fn remove_made(&self, path: &str, made: (u64, u64)) -> io::Result<()> {
        self.reach(path)?;
        self.change_entry(path)?;
        let held = self.hold(path, true)?;
        self.inner.remove_made(&held.path, made)
    }

    fn resize(&self, path: &str, length: &mut dyn FnMut(u64) -> Option<u64>) -> io::Result<()> {
        let path = match self.place_of(path, true)? {
            Place::Path(path) => path,
            Place::Stream(..) => {
                let _ = length(0);
                return Err(io::ErrorKind::InvalidInput.into());
            }
        };
        self.visit(&path, true)?;
        let target = links::followed(&path)?;
        self.write(&target)?;
        self.inner
            .resize_judged(&target, &self.judge(&target, Intent::WRITE), length)
    }

    fn read_directory(&self, path: &str) -> io::Result<Vec<Entry>> {
        self.read(path)?;
        if zacosh_kernel::domain::procfs::aliased(path).trim_end_matches('/') == "/proc/self/fd" {
            let numbers = self.descriptors.numbers().into_iter();
            return Ok(numbers
                .map(|number| Entry {
                    name: number.to_string(),
                    is_file: false,
                })
                .collect());
        }
        self.inner.read_directory(path)
    }

    fn create_directory(&self, path: &str) -> io::Result<()> {
        self.create_directory_mode(path, 0o777)
    }

    fn create_directory_mode(&self, path: &str, mode: u32) -> io::Result<()> {
        // 이미 있는 것을 또 만들려 하면 권한보다 `File exists`가 먼저다.
        if self.exists(path) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        self.reach(path)?;
        // `/proc`에는 만드는 길이 아예 없어서 권한보다 그것이 먼저다.
        if !path.starts_with("/proc/") {
            self.change_entry(path)?;
        }
        if self.place(path, New::Directory, mode)?.is_none() {
            self.inner.create_directory(path)?;
            self.stamp(path, mode, true);
        }
        Ok(())
    }

    fn create_node(&self, path: &str, kind: Kind, mode: u32) -> io::Result<()> {
        let existed = self.exists(path);
        if !existed {
            self.reach(path)?;
            self.change_entry(path)?;
        }
        let held = self.hold(path, !existed)?;
        let path = &*held.path;
        let placed = std::cell::Cell::new(false);
        self.inner.turn_into_node(path, kind, &|| {
            let file = self.place(path, WRITTEN, mode)?;
            placed.set(file.is_some());
            Ok(file)
        })?;
        if !placed.get() {
            self.stamp(path, mode, false);
        }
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
        let held = self.hold(path, true)?;
        self.inner.remove_file(&held.path)
    }

    fn remove_directory(&self, path: &str) -> io::Result<()> {
        match dots(path) {
            Some(".") => return Err(io::ErrorKind::InvalidInput.into()),
            Some(_) => return Err(io::ErrorKind::DirectoryNotEmpty.into()),
            None => {}
        }
        self.reach(path)?;
        if self.exists(path) {
            self.change_entry(path)?;
        }
        let held = self.hold(path, true)?;
        self.leave(&[&held]);
        self.inner.remove_directory(&held.path)
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        if dots(from).is_some() || dots(to).is_some() {
            return Err(io::ErrorKind::ResourceBusy.into());
        }
        self.reach(from)?;
        self.reach(to)?;
        self.change_entry(from)?;
        self.change_entry(to)?;
        let (from, to) = (self.hold(from, true)?, self.hold(to, true)?);
        self.leave(&[&from, &to]);
        let result = self.inner.rename(&from.path, &to.path);
        permission::forget();
        result
    }

    fn rename_new(&self, from: &str, to: &str) -> io::Result<()> {
        if dots(from).is_some() || dots(to).is_some() {
            return Err(io::ErrorKind::ResourceBusy.into());
        }
        self.reach(from)?;
        self.reach(to)?;
        // Linux처럼 있다는 것이 먼저다. 남의 것이라 지울 수 없는 이름(`/tmp`)이어도 그렇다.
        if self.exists(to) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        self.change_entry(from)?;
        self.change_entry(to)?;
        let (from, to) = (self.hold(from, true)?, self.hold(to, true)?);
        self.leave(&[&from, &to]);
        let result = self.inner.rename_new(&from.path, &to.path);
        permission::forget();
        result
    }

    fn copy_file(&self, from: &str, to: &str) -> io::Result<u64> {
        self.copy(from, to, None)
    }

    fn copy_file_now(&self, from: &str, to: &str, now: &dyn Fn() -> SystemTime) -> io::Result<u64> {
        self.copy(from, to, Some(now))
    }

    fn copy_new(
        &self,
        from: &str,
        to: &str,
        mode: u32,
        now: Option<&dyn Fn() -> SystemTime>,
        made: &Made,
    ) -> io::Result<u64> {
        let pour = || {
            let mut source = self.open(from)?;
            let mut target = self.create_exact(to, mode, made)?;
            let copied = io::copy(&mut source, &mut target)?;
            target.flush()?;
            Ok(copied)
        };
        let source = match self.place_of(from, true)? {
            Place::Path(path) => path,
            Place::Stream(..) => return pour(),
        };
        self.read(&source)?;
        let judges: [Judge<'_>; 2] = [&self.judge(&source, Intent::READ), &|_, _| Ok(())];
        let make = || self.place_exact(to, mode, made);
        match self.inner.copy_judged_now(&source, to, judges, &make, now) {
            // 이름 붙은 파이프와 장치는 읽어서 옮긴다. 대상은 아직 만들지 않았다.
            Err(error) if error.raw_os_error() == Some(NODE) => pour(),
            copied => copied,
        }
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
        let (original, link) = (self.hold(original, false)?, self.hold(link, true)?);
        self.inner.hard_link(&original.path, &link.path)
    }

    fn symbolic_link(&self, target: &str, link: &str, directory: bool) -> io::Result<()> {
        self.reach(link)?;
        self.change_entry(link)?;
        // 진짜 링크든 장부의 링크든 만든 사람의 것이다.
        let held = self.hold(link, true)?;
        let owner = (self.who.user, self.who.group);
        self.inner.owned_link(target, &held.path, directory, owner)
    }

    fn link_refused(&self, target: &str, link: &str) -> bool {
        self.inner.link_refused(target, link)
    }

    fn guard(&self, path: &str, follow: bool) -> Guard {
        // 링크를 지나 적은 `.`은 링크가 아니라 그 폴더를 다루겠다는 말이다.
        self.inner.guard(path, follow || dots(path).is_some())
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
        let held = self.hold(&links::followed(path)?, false)?;
        self.inner.set_times(&held.path, accessed, modified)
    }

    fn set_link_times(
        &self,
        path: &str,
        accessed: Option<SystemTime>,
        modified: Option<SystemTime>,
    ) -> io::Result<()> {
        if dots(path).is_some() {
            return self.set_times(path, accessed, modified);
        }
        if permission::world().owned(&self.who, path).is_err() {
            self.write(path)?;
        }
        let held = self.hold(path, false)?;
        self.inner.set_link_times(&held.path, accessed, modified)
    }

    fn set_readonly(&self, path: &str, readonly: bool) -> io::Result<()> {
        let path = &*self.path(path, true)?;
        // 권한은 주인과 `root`만 바꾼다.
        permission::world().owned(&self.who, path)?;
        let held = self.hold(&links::followed(path)?, false)?;
        self.inner.set_readonly(&held.path, readonly)
    }

    fn canonical(&self, path: &str) -> io::Result<String> {
        let path = &*self.path(path, true)?;
        self.inner.canonical(path)
    }

    fn same_file(&self, first: &str, second: &str, follow: [bool; 2]) -> bool {
        self.inner.same_file(
            &self.opened_name(first, follow[0]),
            &self.opened_name(second, follow[1]),
            follow,
        )
    }

    fn file_number(&self, path: &str) -> Option<(u64, u64)> {
        let path = &*self.path(path, true).ok()?;
        self.visit(path, true).ok()?;
        self.inner.file_number(path)
    }
}
