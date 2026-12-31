//! 메모리를 붙이고 떼고 권한을 바꾸는 시스템 콜: `mmap`, `munmap`, `mprotect`, `mremap`, `msync`, `madvise`.

use std::sync::{Arc, Mutex};

use super::kernel::{Kernel, Opened, Outcome};
use crate::domain::errno::Errno;
use crate::domain::layout::{PAGE, page_up};
use crate::domain::port::{Access, File, FileView, Kind};
use crate::domain::seals;

/// `mmap`의 깃발: 종류(아래 네 비트)와 나머지.
const KIND: u64 = 0xf;
const SHARED: u64 = 1;
const PRIVATE: u64 = 2;
const SHARED_CHECKED: u64 = 3;
const FIXED: u64 = 0x10;
const ANONYMOUS: u64 = 0x20;
const FIXED_NO_REPLACE: u64 = 0x10_0000;
/// 커널이 아는 깃발들. `MAP_SHARED_VALIDATE`는 모르는 것이 있으면 거절한다.
const KNOWN: u64 = KIND | FIXED | ANONYMOUS | FIXED_NO_REPLACE | 0x1_ff40;
/// 한 번에 옮기는 양.
const CHUNK: u64 = 1 << 20;

/// 붙일 파일을 알아본 것.
struct Target {
    opened: Arc<Mutex<Opened>>,
    writable: bool,
    kind: Kind,
}

impl Kernel {
    /// `mmap`이 놓을 자리를 정한다.
    fn spot(&self, hint: u64, length: u64, flags: u64) -> Result<u64, Errno> {
        let fits = |start: u64| {
            start
                .checked_add(length)
                .filter(|end| self.layout.allows(start, *end))
        };
        if flags & (FIXED | FIXED_NO_REPLACE) != 0 {
            if !hint.is_multiple_of(PAGE) {
                return Err(Errno::EINVAL);
            }
            let end = fits(hint).ok_or(Errno::ENOMEM)?;
            if flags & FIXED_NO_REPLACE != 0 && !self.layout.is_free(hint, end) {
                return Err(Errno::EEXIST);
            }
            return Ok(hint);
        }
        match fits(hint) {
            Some(end)
                if hint != 0 && hint.is_multiple_of(PAGE) && self.layout.is_free(hint, end) =>
            {
                Ok(hint)
            }
            _ => self
                .layout
                .find_free(length, self.map_ceiling)
                .ok_or(Errno::ENOMEM),
        }
    }

    /// 붙일 파일이 그 권한으로 붙일 수 있는 것인지 본다.
    fn mappable(&mut self, number: u64, shared: bool, access: Access) -> Result<Target, Errno> {
        let descriptor = self.descriptor(number)?;
        if descriptor.socket.is_some() {
            return Err(Errno::ENODEV);
        }
        let opened = Arc::clone(&descriptor.opened);
        let (mode, status) = {
            let mut opened = opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if opened.flags & super::files::PATH_ONLY != 0 {
                return Err(Errno::EBADF);
            }
            (opened.flags & 3, opened.file.status()?)
        };
        // 쓰기만 하려고 연 파일은 붙이지 못하고, 함께 쓰려면 쓸 수 있게 열었어야 한다.
        if mode == 1 || shared && access.write && mode != 2 {
            return Err(Errno::EACCES);
        }
        if !matches!(status.kind, Kind::Regular | Kind::Character) {
            return Err(Errno::ENODEV);
        }
        let seals = opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .file
            .seals()
            .unwrap_or(0);
        let sealed = seals & (seals::WRITE | seals::FUTURE_WRITE) != 0;
        if shared && sealed && access.write {
            return Err(Errno::EPERM);
        }
        Ok(Target {
            opened,
            writable: mode == 2 && !sealed,
            kind: status.kind,
        })
    }

    pub(crate) fn map(
        &mut self,
        hint: u64,
        length: u64,
        protection: u64,
        flags: u64,
        number: u64,
        offset: u64,
    ) -> Outcome {
        if !offset.is_multiple_of(PAGE) {
            return Err(Errno::EINVAL);
        }
        let access = Access::from_bits(protection);
        let kind = flags & KIND;
        let shared = matches!(kind, SHARED | SHARED_CHECKED);
        // 파일 번호가 틀린 것이 다른 잘못보다 먼저다.
        let anonymous = flags & ANONYMOUS != 0;
        if !anonymous {
            self.descriptor(number)?;
        }
        if length == 0 {
            return Err(Errno::EINVAL);
        }
        let length = page_up(length).ok_or(Errno::ENOMEM)?;
        if !anonymous && offset.checked_add(length).is_none() {
            return Err(Errno::EOVERFLOW);
        }
        let address = self.spot(hint, length, flags)?;
        if !shared && kind != PRIVATE {
            return Err(Errno::EINVAL);
        }
        if !anonymous && kind == SHARED_CHECKED && flags & !KNOWN != 0 {
            return Err(Errno::EOPNOTSUPP);
        }
        let target = if anonymous {
            None
        } else {
            let target = self.mappable(number, shared, access)?;
            // `/dev/zero`를 붙이는 것은 이름 없는 메모리를 붙이는 것과 같다.
            let zero = target.kind == Kind::Character;
            if zero && !Self::is_zero(&target.opened) {
                return Err(Errno::ENODEV);
            }
            (!zero).then_some(target)
        };
        self.forget_marks(address, address + length);
        match target {
            None if shared && !access.execute => {
                self.shared_count += 1;
                let name = format!("anon-{}-{}", self.process, self.shared_count);
                self.memory.map_shared(address, length, access, &name)?;
            }
            None => self.memory.map(address, length, access)?,
            Some(target) => {
                self.map_target(address, length, access, &target, shared, offset)?;
            }
        }
        self.layout.insert(address, address + length, access);
        Ok(address)
    }

    fn is_zero(opened: &Arc<Mutex<Opened>>) -> bool {
        opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .path
            == "/dev/zero"
    }

    fn map_target(
        &mut self,
        address: u64,
        length: u64,
        access: Access,
        target: &Target,
        shared: bool,
        offset: u64,
    ) -> Result<(), Errno> {
        let backing = || {
            target
                .opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .file
                .backing()
        };
        // 실행할 코드는 그 안의 `syscall`을 바꿔 써야 한다. 파일을 고칠 수는 없으므로 베껴 온다. 쓸 수 있게 연 파일은
        // 프로그램이 그 안에 코드를 만들어 넣으려는 것이라(libffi) 함께 보아야 한다.
        if shared
            && (!access.execute || target.writable)
            && let Some(backing) = backing()
        {
            return self.memory.map_file(
                address,
                length,
                access,
                FileView {
                    backing,
                    offset,
                    writable: target.writable,
                    private: false,
                },
            );
        }
        // 혼자 쓰는 것: 읽어서 채운다.
        self.memory.map(address, length, Access::READ_WRITE)?;
        self.layout
            .insert(address, address + length, Access::READ_WRITE);
        let mut done = 0;
        let mut buffer = vec![0; 1 << 16];
        while done < length {
            let want = ((length - done) as usize).min(buffer.len());
            let count = target
                .opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .file
                .read_at(offset + done, &mut buffer[..want])?;
            if count == 0 {
                break;
            }
            self.memory.write(address + done, &buffer[..count])?;
            done += count as u64;
        }
        if access.execute {
            let name = {
                let mut opened = target
                    .opened
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                Self::plan_name(opened.file.as_mut(), offset, length)
            };
            self.intercept_file(address, length, name)?;
        }
        if access != Access::READ_WRITE {
            self.memory.protect(address, length, access)?;
        }
        self.from_files.add(address, address + length);
        // 파일의 끝을 넘은 쪽은 없는 것이다 (`SIGBUS`). 파일이 자라면 생긴다.
        let covered = page_up(done).unwrap_or(length).min(length);
        if covered < length
            && let Some(backing) = backing()
        {
            self.memory.map_file(
                address + covered,
                length - covered,
                access,
                FileView {
                    backing,
                    offset: offset + covered,
                    writable: target.writable,
                    private: true,
                },
            )?;
        }
        Ok(())
    }

    /// `[start, end)`에 있던 것에 딸린 표시들을 잊는다. 떼거나 다른 것으로 덮을 때 부른다.
    fn forget_marks(&mut self, start: u64, end: u64) {
        self.from_files.remove(start, end);
        self.not_forked.remove(start, end);
        self.wiped.remove(start, end);
    }

    pub(crate) fn unmap(&mut self, address: u64, length: u64) -> Outcome {
        let length = page_up(length)
            .filter(|length| *length != 0)
            .ok_or(Errno::EINVAL)?;
        let end = address.checked_add(length).ok_or(Errno::EINVAL)?;
        if !address.is_multiple_of(PAGE) || !self.layout.allows(address, end) {
            return Err(Errno::EINVAL);
        }
        self.memory.unmap(address, length)?;
        self.layout.remove(address, end);
        self.forget_marks(address, end);
        Ok(0)
    }

    pub(crate) fn protect(&mut self, address: u64, length: u64, protection: u64) -> Outcome {
        if !address.is_multiple_of(PAGE) {
            return Err(Errno::EINVAL);
        }
        let Some(length) = page_up(length).filter(|length| *length != 0) else {
            return Ok(0);
        };
        let end = address.checked_add(length).ok_or(Errno::ENOMEM)?;
        if !self.layout.is_mapped(address, end) {
            return Err(Errno::ENOMEM);
        }
        let access = Access::from_bits(protection);
        if access.write && self.memory.is_read_only(address, end) {
            return Err(Errno::EACCES);
        }
        // 실행 권한이 새로 생기는 쪽이 있으면 그 안의 `syscall`을 가로채게 한다. 함께 보는 메모리는 고칠 수 없다.
        let was_executable = self
            .layout
            .mappings()
            .filter(|(start, stop, _)| *start < end && address < *stop)
            .all(|(_, _, access)| access.execute);
        if access.execute && !was_executable && !self.memory.is_shared(address, end) {
            self.memory.protect(address, length, Access::READ_WRITE)?;
            self.intercept(address, length)?;
        }
        self.memory.protect(address, length, access)?;
        self.layout.protect(address, end, access);
        Ok(0)
    }

    /// `msync`.
    pub(crate) fn sync_memory(&mut self, address: u64, length: u64, flags: u64) -> Outcome {
        const ASYNC: u64 = 1;
        const INVALIDATE: u64 = 2;
        const SYNC: u64 = 4;
        if flags & !(ASYNC | INVALIDATE | SYNC) != 0
            || !address.is_multiple_of(PAGE)
            || flags & ASYNC != 0 && flags & SYNC != 0
        {
            return Err(Errno::EINVAL);
        }
        let length = page_up(length).ok_or(Errno::ENOMEM)?;
        let end = address.checked_add(length).ok_or(Errno::ENOMEM)?;
        if length == 0 {
            return Ok(0);
        }
        // 떼어진 자리가 끼어 있으면 나머지를 내린 다음 알린다. `MS_ASYNC`는 Linux에서도 아무것도 하지 않는다.
        if flags & SYNC != 0 {
            let parts: Vec<(u64, u64)> = self
                .layout
                .mappings()
                .filter(|(start, stop, _)| *start < end && address < *stop)
                .map(|(start, stop, _)| (start.max(address), stop.min(end)))
                .collect();
            for (start, stop) in parts {
                self.memory.flush(start, stop - start)?;
            }
        }
        if self.layout.is_mapped(address, end) {
            Ok(0)
        } else {
            Err(Errno::ENOMEM)
        }
    }

    /// `mremap`: 붙여 둔 것의 크기를 바꾸고, 자리가 없으면 옮긴다.
    pub(crate) fn remap(
        &mut self,
        old: u64,
        old_length: u64,
        new_length: u64,
        flags: u64,
        wanted: u64,
    ) -> Outcome {
        const MAY_MOVE: u64 = 1;
        const TO_FIXED: u64 = 2;
        const KEEP_OLD: u64 = 4;
        let fixed = flags & TO_FIXED != 0;
        let keep = flags & KEEP_OLD != 0;
        if flags & !(MAY_MOVE | TO_FIXED | KEEP_OLD) != 0
            || (fixed || keep) && flags & MAY_MOVE == 0
            || !old.is_multiple_of(PAGE)
        {
            return Err(Errno::EINVAL);
        }
        let old_length = page_up(old_length).ok_or(Errno::EINVAL)?;
        let new_length = page_up(new_length)
            .filter(|length| *length != 0)
            .ok_or(Errno::EINVAL)?;
        if keep && old_length != new_length {
            return Err(Errno::EINVAL);
        }
        let old_end = old.checked_add(old_length).ok_or(Errno::EINVAL)?;
        if fixed {
            let end = wanted.checked_add(new_length).ok_or(Errno::EINVAL)?;
            if !wanted.is_multiple_of(PAGE)
                || !self.layout.allows(wanted, end)
                || wanted < old_end && old < end
            {
                return Err(Errno::EINVAL);
            }
        }
        let access = self.layout.access_at(old).ok_or(Errno::EFAULT)?;
        let shared = self.memory.is_shared(old, old + PAGE);
        if old_length == 0 && (!shared || flags & MAY_MOVE == 0) {
            // 길이 0은 함께 보는 메모리를 한 번 더 붙이라는 뜻이다.
            return Err(Errno::EINVAL);
        }
        if !fixed && !keep && old_length != 0 {
            if new_length == old_length {
                return Ok(old);
            }
            if new_length < old_length {
                self.unmap(old + new_length, old_length - new_length)?;
                return Ok(old);
            }
        }
        // 옮기거나 늘리는 것은 성질이 같은 한 덩어리여야 한다.
        let moving = old_length.min(new_length);
        let whole = old_length == 0
            || self.layout.is_mapped(old, old + moving)
                && self
                    .layout
                    .mappings()
                    .filter(|(start, end, _)| *start < old + moving && old < *end)
                    .all(|(_, _, other)| other == access);
        if !whole {
            return Err(Errno::EFAULT);
        }
        // 바꿔 쓴 코드는 제자리에서만 돈다.
        if access.execute && !shared {
            return Err(Errno::ENOMEM);
        }
        let marked = self.from_files.touches(old, old + PAGE);
        let grown = old + new_length;
        if !fixed
            && !keep
            && old_length != 0
            && self.layout.allows(old_end, grown)
            && self.layout.is_free(old_end, grown)
        {
            if shared {
                self.memory.map_again(old, old, new_length)?;
            } else {
                self.memory.map(old_end, grown - old_end, access)?;
            }
            self.layout.insert(old_end, grown, access);
            return Ok(old);
        }
        if flags & MAY_MOVE == 0 {
            return Err(Errno::ENOMEM);
        }
        let to = if fixed {
            self.forget_marks(wanted, wanted + new_length);
            wanted
        } else {
            self.spot(0, new_length, 0)?
        };
        if shared {
            self.memory.map_again(old, to, new_length)?;
        } else {
            self.memory.map(to, new_length, Access::READ_WRITE)?;
            if access != Access::NONE {
                if !access.read {
                    self.memory.protect(old, moving, Access::READ_WRITE)?;
                }
                let mut buffer = vec![0; CHUNK.min(moving) as usize];
                let mut done = 0;
                while done < moving {
                    let part = buffer.len().min((moving - done) as usize);
                    // 붙인 파일의 끝을 넘은 쪽은 읽히지 않는다. 옮긴 곳에서는 0이 된다.
                    if self.memory.read(old + done, &mut buffer[..part]).is_ok() {
                        self.memory.write(to + done, &buffer[..part])?;
                    }
                    done += part as u64;
                }
            }
            if access != Access::READ_WRITE {
                self.memory.protect(to, new_length, access)?;
            }
            if marked {
                self.from_files.add(to, to + new_length);
            }
        }
        self.layout.insert(to, to + new_length, access);
        if keep && !shared {
            self.memory.map(old, old_length, access)?;
            self.from_files.remove(old, old_end);
        } else if old_length != 0 && !keep {
            self.unmap(old, old_length)?;
        }
        Ok(to)
    }

    /// `madvise`. 귀띔일 뿐인 것은 받아만 두고, 내용이 달라지는 것만 한다.
    pub(crate) fn advise_memory(&mut self, address: u64, length: u64, advice: u64) -> Outcome {
        const DONT_NEED: u64 = 4;
        const REMOVE: u64 = 9;
        const DONT_FORK: u64 = 10;
        const DO_FORK: u64 = 11;
        const WIPE_ON_FORK: u64 = 18;
        const KEEP_ON_FORK: u64 = 19;
        const DONT_NEED_LOCKED: u64 = 24;
        if matches!(advice, 100 | 101) {
            // MADV_HWPOISON, MADV_SOFT_OFFLINE: 메모리가 고장 난 척하기. 관리자만 한다.
            return Err(Errno::EPERM);
        }
        if !matches!(advice, 0..=4 | 8..=23 | 24 | 25) || !address.is_multiple_of(PAGE) {
            return Err(Errno::EINVAL);
        }
        let length = page_up(length).ok_or(Errno::EINVAL)?;
        let end = address.checked_add(length).ok_or(Errno::EINVAL)?;
        if length == 0 {
            return Ok(0);
        }
        let parts: Vec<(u64, u64, Access)> = self
            .layout
            .mappings()
            .filter(|(start, stop, _)| *start < end && address < *stop)
            .map(|(start, stop, access)| (start.max(address), stop.min(end), access))
            .collect();
        for (start, stop, access) in parts {
            let shared = self.memory.is_shared(start, stop);
            let anonymous = !shared && !self.from_files.touches(start, stop);
            match advice {
                DONT_NEED | DONT_NEED_LOCKED if anonymous && access != Access::NONE => {
                    self.discard(start, stop, access)?;
                }
                REMOVE => {
                    if !shared {
                        return Err(Errno::EINVAL);
                    }
                    if !access.write {
                        return Err(Errno::EACCES);
                    }
                    self.write_zeros(start, stop)?;
                }
                DONT_FORK => self.not_forked.add(start, stop),
                DO_FORK => self.not_forked.remove(start, stop),
                WIPE_ON_FORK if !anonymous => return Err(Errno::EINVAL),
                WIPE_ON_FORK => self.wiped.add(start, stop),
                KEEP_ON_FORK => self.wiped.remove(start, stop),
                _ => {}
            }
        }
        if self.layout.is_mapped(address, end) {
            Ok(0)
        } else {
            Err(Errno::ENOMEM)
        }
    }

    fn write_zeros(&mut self, start: u64, end: u64) -> Result<(), Errno> {
        let zeros = vec![0; CHUNK.min(end - start) as usize];
        let mut at = start;
        while at < end {
            let part = zeros.len().min((end - at) as usize);
            self.memory.write(at, &zeros[..part])?;
            at += part as u64;
        }
        Ok(())
    }

    /// 이름 없는 메모리의 내용을 버린다. 다시 읽으면 0이다.
    pub(crate) fn discard(&mut self, start: u64, end: u64, access: Access) -> Result<(), Errno> {
        /// 이보다 작으면 새로 붙이는 것보다 0을 적는 것이 빠르다.
        const SMALL: u64 = 1 << 16;
        if end - start < SMALL && access.write {
            return self.write_zeros(start, end);
        }
        if access.execute {
            // 바꿔 쓴 코드의 기록까지 지우지 않게, 내용만 지운다.
            self.memory
                .protect(start, end - start, Access::READ_WRITE)?;
            self.write_zeros(start, end)?;
            return self.memory.protect(start, end - start, access);
        }
        self.memory.map(start, end - start, access)
    }

    /// `fsync`, `fdatasync`.
    pub(crate) fn sync_file(&mut self, number: u64) -> Outcome {
        let descriptor = self.descriptor(number)?;
        if descriptor.socket.is_some() || descriptor.poller.is_some() {
            return Err(Errno::EINVAL);
        }
        let opened = Arc::clone(&descriptor.opened);
        // 디스크를 기다리는 동안 다른 스레드가 돌 수 있게 커널을 놓는다.
        self.block(Box::new(move || {
            let outcome = opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .file
                .sync();
            Box::new(move |_: &mut Kernel| outcome.map(|()| 0))
        }))
    }

    /// `sync`. 언제나 된다.
    pub(crate) fn sync_all(&mut self) -> Outcome {
        for one in self.memory.sharings() {
            let _ = self.memory.flush(one.start, one.end - one.start);
        }
        let _ = self.host.sync();
        Ok(0)
    }

    /// `syncfs`.
    pub(crate) fn sync_system(&mut self, number: u64) -> Outcome {
        if self.is_path_only(number) {
            return Err(Errno::EBADF);
        }
        self.descriptor(number)?;
        self.host.sync()?;
        Ok(0)
    }

    /// `sync_file_range`. 범위만 내리는 길은 없으므로 파일을 통째로 내린다.
    pub(crate) fn sync_range(
        &mut self,
        number: u64,
        offset: i64,
        length: i64,
        flags: u64,
    ) -> Outcome {
        if self.is_path_only(number) {
            return Err(Errno::EBADF);
        }
        let descriptor = self.descriptor(number)?;
        if flags as u32 & !7 != 0
            || offset < 0
            || length < 0
            || offset.checked_add(length).is_none()
        {
            return Err(Errno::EINVAL);
        }
        if descriptor.socket.is_some() {
            return Err(Errno::ESPIPE);
        }
        let kind = descriptor
            .opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .file
            .status()?
            .kind;
        if !matches!(kind, Kind::Regular | Kind::Directory | Kind::Link) {
            return Err(Errno::ESPIPE);
        }
        if flags == 0 {
            return Ok(0);
        }
        self.sync_file(number)
    }

    /// 파일을 줄이거나 비우는 `work`를 한다. 메모리에 붙어 있는 파일은 Windows가 줄이지 못하게 하므로, 그래서
    /// 막히면 붙인 것을 잠시 떼고 다시 한다. 뗀 것은 건드릴 때 다시 붙는다.
    pub(crate) fn shrinking<T>(
        &mut self,
        file: &mut dyn File,
        mut work: impl FnMut(&mut dyn File) -> Result<T, Errno>,
    ) -> Result<T, Errno> {
        /// 그사이에 다른 스레드나 프로세스가 다시 붙일 수 있다.
        const TRIES: u32 = 10;
        let mut outcome = work(file);
        for _ in 0..TRIES {
            if !matches!(outcome, Err(Errno::ETXTBSY)) {
                break;
            }
            let Some(identity) = file.identity() else {
                break;
            };
            self.memory.shed(identity);
            outcome = work(file);
            if matches!(outcome, Err(Errno::ETXTBSY)) {
                self.courier.shed_elsewhere(identity);
                self.memory.shed(identity);
                outcome = work(file);
            }
        }
        outcome
    }
}
