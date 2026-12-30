//! `Clock` 포트의 Win32 구현.

use std::thread;
use std::time::{Duration, SystemTime};

use zacosh_kernel::domain::calendar::{Zone, zone_abbreviation};
use zacosh_win32::time::local_zone;

use crate::domain::port::Clock;

pub struct Win32Clock;

impl Clock for Win32Clock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }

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

    fn sleep(&self, duration: Duration) {
        thread::sleep(duration);
    }
}
