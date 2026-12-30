//! `Clock` 포트의 Win32 구현.

use zacosh_win32::time::local_zone;

use crate::domain::port::Clock;
use crate::domain::service::calendar::{Zone, zone_abbreviation};

#[derive(Debug, Default, Clone, Copy)]
pub struct Win32Clock;

impl Clock for Win32Clock {
    fn zone_at(&self, epoch_seconds: i64) -> Zone {
        match local_zone(epoch_seconds) {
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
}
