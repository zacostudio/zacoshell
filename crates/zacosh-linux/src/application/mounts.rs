//! 붙어 있는 파일 시스템들 ([`zacosh_kernel::domain::mounts`])을 Linux 프로그램에게 보여 준다. 표는 쉘의 도구와 같다.

use std::sync::{Arc, OnceLock};

pub(crate) use zacosh_kernel::domain::mounts::{device, magic, mount_of};

use super::kernel::Kernel;
use crate::domain::port::Mount;

/// 이만큼(100분의 1초) 동안은 다시 알아보지 않는다.
const FRESH: u64 = 100;

static BOOTED: OnceLock<i64> = OnceLock::new();

/// 컴퓨터가 켜진 때를 적어 둔다. 프로그램을 시작할 때 한 번 부른다.
pub(crate) fn set_booted(seconds: i64) {
    let _ = BOOTED.set(seconds);
}

/// 디스크에 없는 것(장치 파일, `/proc`)의 시각: 컴퓨터가 켜진 때다.
pub(crate) fn booted() -> (i64, u32) {
    (BOOTED.get().copied().unwrap_or(0), 0)
}

impl Kernel {
    /// 지금 붙어 있는 것들. 최상위가 맨 앞이다.
    pub(crate) fn mounted(&mut self) -> Arc<Vec<Mount>> {
        let (seconds, nanos) = self.host.monotonic();
        let now = seconds as u64 * 100 + u64::from(nanos) / 10_000_000;
        if let Some((taken, mounted)) = &self.mounted
            && now.saturating_sub(*taken) < FRESH
        {
            return Arc::clone(mounted);
        }
        let mounted = Arc::new(self.host.mounts());
        self.mounted = Some((now, Arc::clone(&mounted)));
        mounted
    }
}
