//! 이름 없는 파일(`memfd_create`)과 그 봉인(`F_ADD_SEALS`).

use super::kernel::{Kernel, Outcome};
use crate::domain::errno::Errno;
use crate::domain::port::{Kind, Open};
use crate::domain::seals::{EXEC as SEAL_EXEC, FUTURE_WRITE, GROW, SEAL, SHRINK, WRITE};
use zacosh_kernel::domain::permission;

/// 이런 파일의 경로로 적어 두는 이름의 앞부분. `/proc/PID/fd`에 이렇게 보인다.
pub(crate) const PREFIX: &str = "/memfd:";

impl Kernel {
    pub(crate) fn memory_file(&mut self, name: u64, flags: u64) -> Outcome {
        const CLOSE_ON_EXEC: u64 = 1;
        const ALLOW_SEALING: u64 = 2;
        const HUGE: u64 = 4;
        const NO_EXEC: u64 = 8;
        const EXEC: u64 = 0x10;
        const LONGEST: usize = 249;
        let flags = flags & 0xFFFF_FFFF;
        if flags & HUGE != 0 {
            // 큰 쪽을 모르는 커널의 답이다.
            return Err(Errno::ENOSYS);
        }
        if flags & !(CLOSE_ON_EXEC | ALLOW_SEALING | NO_EXEC | EXEC) != 0
            || flags & NO_EXEC != 0 && flags & EXEC != 0
        {
            return Err(Errno::EINVAL);
        }
        let name = self.read_text(name)?;
        if name.len() > LONGEST {
            return Err(Errno::EINVAL);
        }
        self.shared_count += 1;
        let place = format!("/dev/shm/.memfd-{}-{}", self.process, self.shared_count);
        let options = Open {
            read: true,
            write: true,
            create: true,
            exclusive: true,
            ..Open::default()
        };
        let mode = if flags & NO_EXEC != 0 { 0o666 } else { 0o777 };
        let mut file = self.host.open(&place, options, mode)?;
        let _ = self.host.unlink(&place);
        let who = self.who();
        file.set_marks(who.user, who.group, permission::REGULAR | mode);
        // 봉인을 허락하지 않은 것은 더 봉인하지 못하게 봉인한 것이다.
        let seals = match (flags & NO_EXEC != 0, flags & ALLOW_SEALING != 0) {
            (true, _) => SEAL_EXEC,
            (false, true) => 0,
            (false, false) => SEAL,
        };
        file.set_seals(seals)?;
        let close = if flags & CLOSE_ON_EXEC != 0 {
            0x8_0000
        } else {
            0
        };
        self.install_opened(file, format!("{PREFIX}{name}"), 2 | close)
    }

    /// `F_GET_SEALS`.
    pub(crate) fn seals(&mut self, number: u64) -> Outcome {
        let opened = self.opened(number)?;
        let opened = opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // `/dev/shm`의 파일은 봉인할 수 없는 것으로 보인다.
        opened
            .file
            .seals()
            .or_else(|| opened.path.starts_with("/dev/shm/").then_some(SEAL))
            .map(u64::from)
            .ok_or(Errno::EINVAL)
    }

    /// `F_ADD_SEALS`. 막는 순서는 커널의 것이다.
    pub(crate) fn add_seals(&mut self, number: u64, wanted: u64) -> Outcome {
        let opened = self.opened(number)?;
        let mut opened = opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if opened.file.status()?.kind != Kind::Regular {
            return Err(Errno::EINVAL);
        }
        if opened.flags & 3 == 0 {
            return Err(Errno::EPERM);
        }
        let wanted = wanted as u32;
        if wanted & !(SEAL_EXEC | (SEAL_EXEC - 1)) != 0 {
            return Err(Errno::EINVAL);
        }
        let Some(old) = opened.file.seals() else {
            return Err(if opened.path.starts_with("/dev/shm/") {
                Errno::EPERM
            } else {
                Errno::EINVAL
            });
        };
        if old & SEAL != 0 {
            return Err(Errno::EPERM);
        }
        if wanted & WRITE != 0
            && old & WRITE == 0
            && let Some(identity) = opened.file.identity()
            && self.memory.is_written(identity)
        {
            return Err(Errno::EBUSY);
        }
        // 실행 권한을 봉인하면서 실행할 수 있는 파일이면 쓰기도 함께 봉인한다.
        let executable = opened
            .file
            .marks()
            .is_some_and(|(_, _, mode)| mode & 0o111 != 0);
        let more = if wanted & SEAL_EXEC != 0 && executable {
            SHRINK | GROW | WRITE | FUTURE_WRITE
        } else {
            0
        };
        opened.file.set_seals(old | wanted | more)?;
        Ok(0)
    }
}
