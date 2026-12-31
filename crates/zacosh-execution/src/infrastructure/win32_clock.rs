//! `Clock` 포트의 Win32 구현.

use std::sync::OnceLock;

use zacosh_win32::time::{LocalZone, local_zone, zone_id};

use crate::domain::port::Clock;
use crate::domain::service::calendar::{Zone, zone_abbreviation};

#[derive(Debug, Default, Clone, Copy)]
pub struct Win32Clock;

/// Windows의 시계는 1601년부터 30827년까지만 안다. 그 밖의 시각은 달력이 되풀이되는 400년 단위로 옮겨서
/// 묻는다. 그러면 지금의 규칙(일광 절약 시간)이 그대로 쓰인다.
fn zone(epoch_seconds: i64) -> Option<LocalZone> {
    const CYCLE: i64 = 146_097 * 86_400;
    local_zone(epoch_seconds).or_else(|| local_zone(epoch_seconds.rem_euclid(CYCLE)))
}

impl Clock for Win32Clock {
    fn zone_at(&self, epoch_seconds: i64) -> Zone {
        match zone(epoch_seconds) {
            Some(zone) => Zone {
                offset_seconds: zone.offset_seconds,
                name: zone_abbreviation(&zone.name, zone.offset_seconds),
            },
            None => Zone {
                offset_seconds: 0,
                name: "UTC".to_string(),
            },
        }
    }

    fn region(&self) -> Option<String> {
        // Windows에 묻는 데 1밀리초쯤 걸린다. 한 번만 묻는다.
        static REGION: OnceLock<Option<String>> = OnceLock::new();
        REGION.get_or_init(zone_id).clone()
    }
}
