//! `TZ` 변수를 따르는 시계. 도구는 모두 이 시계로 현지 시각을 안다.
//!
//! 도구마다 `TZ`를 읽게 하면 빠뜨리는 도구가 생긴다. 그래서 도구에 넘기는 시계가 스스로 시간대를 고른다.

use std::io::Read;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use zacosh_kernel::domain::calendar::Zone;
use zacosh_kernel::domain::zonefile::ZoneFile;

use crate::domain::port::{Clock, Files};

pub(crate) struct ZonedClock<'a> {
    inner: &'a dyn Clock,
    files: &'a dyn Files,
    /// `TZ`의 값. 없으면 이 컴퓨터의 시간대다.
    tz: Option<String>,
    /// 읽은 시간대. 시각을 처음 적을 때 읽는다. `None`이면 Windows가 아는 시간대를 쓴다.
    zone: OnceLock<Option<ZoneFile>>,
}

impl<'a> ZonedClock<'a> {
    pub(crate) fn new(inner: &'a dyn Clock, files: &'a dyn Files, tz: Option<&str>) -> Self {
        Self {
            inner,
            files,
            tz: tz.map(str::to_string),
            zone: OnceLock::new(),
        }
    }

    fn read(&self, path: &str) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        // 시간대 파일은 몇 KB다. 그보다 훨씬 큰 것은 시간대 파일이 아니다.
        self.files
            .open(path)
            .ok()?
            .take(1 << 20)
            .read_to_end(&mut bytes)
            .ok()?;
        Some(bytes)
    }

    fn zone(&self) -> Option<&ZoneFile> {
        self.zone
            .get_or_init(|| {
                let listed = |folder: &str, name: &str| {
                    self.files
                        .read_directory(folder)
                        .is_ok_and(|entries| entries.iter().any(|entry| entry.name == name))
                };
                ZoneFile::local(
                    self.tz.as_deref(),
                    &|| self.inner.region(),
                    &|path| self.read(path),
                    &listed,
                )
            })
            .as_ref()
    }
}

impl Clock for ZonedClock<'_> {
    fn now(&self) -> SystemTime {
        self.inner.now()
    }

    fn zone_at(&self, epoch_seconds: i64) -> Zone {
        match self.zone() {
            Some(zone) => zone.zone_at(epoch_seconds),
            None => self.inner.zone_at(epoch_seconds),
        }
    }

    fn daylight_at(&self, epoch_seconds: i64) -> bool {
        match self.zone() {
            Some(zone) => zone.daylight_at(epoch_seconds),
            None => self.inner.daylight_at(epoch_seconds),
        }
    }

    fn reaches(&self, epoch_seconds: i64) -> bool {
        self.zone().is_none_or(|zone| zone.reaches(epoch_seconds))
    }

    fn region(&self) -> Option<String> {
        self.inner.region()
    }

    fn sleep(&self, duration: Duration) {
        self.inner.sleep(duration);
    }
}
