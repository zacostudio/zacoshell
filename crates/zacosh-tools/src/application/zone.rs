//! `TZ` 변수를 따르는 시계. 도구는 모두 이 시계로 현지 시각을 안다.
//!
//! 도구마다 `TZ`를 읽게 하면 빠뜨리는 도구가 생긴다. 그래서 도구에 넘기는 시계가 스스로 시간대를 고른다.

use std::io::Read;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use zacosh_kernel::domain::calendar::Zone;
use zacosh_kernel::domain::zonefile::{ZONES, ZoneFile};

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

    /// 사용자가 적은 이름의 시간대 파일. Windows는 대소문자를 가리지 않고 열지만, Linux에서 `asia/seoul`은
    /// 없는 파일이다.
    fn read_exact_name(&self, path: &str) -> Option<Vec<u8>> {
        let bytes = self.read(path)?;
        let exact = path.strip_prefix(ZONES).is_none_or(|name| {
            let mut folder = ZONES.to_string();
            name.split('/').filter(|part| !part.is_empty()).all(|part| {
                let found = self
                    .files
                    .read_directory(&folder)
                    .is_ok_and(|entries| entries.iter().any(|entry| entry.name == part));
                folder = format!("{folder}/{part}");
                found
            })
        });
        exact.then_some(bytes)
    }

    fn zone(&self) -> Option<&ZoneFile> {
        self.zone
            .get_or_init(|| match &self.tz {
                Some(tz) => ZoneFile::from_variable(tz, &|path| self.read_exact_name(path)),
                // Linux 프로그램이 보는 `/etc/localtime`과 같은 것을 본다: 놓아 둔 파일이 있으면 그것, 없으면
                // 시간대 자료에서 이 컴퓨터의 지역을 찾는다. 거기에는 옛 규칙과 제대로 된 약어가 있다.
                None => self
                    .read("/etc/localtime")
                    .or_else(|| self.read(&format!("{ZONES}/{}", self.inner.region()?)))
                    .and_then(|bytes| ZoneFile::parse(&bytes)),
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

    fn region(&self) -> Option<String> {
        self.inner.region()
    }

    fn sleep(&self, duration: Duration) {
        self.inner.sleep(duration);
    }
}
