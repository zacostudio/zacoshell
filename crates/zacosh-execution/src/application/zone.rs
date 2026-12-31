//! 쉘이 적는 현지 시각(`printf '%(…)T'`, 프롬프트)의 시간대.

use std::sync::{Arc, PoisonError};

use zacosh_kernel::domain::calendar::{DateTime, Zone};
use zacosh_kernel::domain::zonefile::ZoneFile;

use crate::domain::model::ShellState;
use crate::domain::port::{Clock, FileSystem};

/// 시간대 파일은 몇 KB다. 그보다 훨씬 큰 것은 시간대 파일이 아니다.
const LARGEST: usize = 1 << 20;

/// 쉘의 `TZ`가 말하는 곳의 그 시각. bash처럼 내보낸(`export`) `TZ`만 듣는다.
pub fn local_time(
    state: &ShellState,
    files: &dyn FileSystem,
    clock: &dyn Clock,
    epoch: i64,
) -> DateTime {
    let tz = state
        .variable("TZ")
        .filter(|variable| variable.exported)
        .and_then(|_| state.get("TZ"));
    let file = zone_file(state, files, clock, tz);
    let zone = |epoch| -> Zone {
        match &*file {
            Some(file) => file.zone_at(epoch),
            None => clock.zone_at(epoch),
        }
    };
    let time = DateTime::new(epoch, zone(epoch));
    let reaches = (*file).as_ref().is_none_or(|file| file.reaches(epoch));
    if time.fits() && reaches {
        return time;
    }
    // 해가 C의 `struct tm`에 들어가지 않는 시각을 bash는 0으로 본다.
    DateTime::new(0, zone(0))
}

/// `TZ`가 `tz`일 때의 시간대. 프롬프트마다 파일을 다시 읽지 않게, 마지막으로 읽은 것을 남겨 둔다.
fn zone_file(
    state: &ShellState,
    files: &dyn FileSystem,
    clock: &dyn Clock,
    tz: Option<&str>,
) -> Arc<Option<ZoneFile>> {
    let mut cache = state
        .zone_cache
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some((name, file)) = &*cache
        && name.as_deref() == tz
    {
        return Arc::clone(file);
    }
    let listed = |folder: &str, name: &str| {
        files
            .read_directory(folder)
            .is_ok_and(|entries| entries.iter().any(|entry| entry.name == name))
    };
    let file = Arc::new(ZoneFile::local(
        tz,
        &|| clock.region(),
        &|path| files.read_prefix(path, LARGEST).ok(),
        &listed,
    ));
    *cache = Some((tz.map(str::to_string), Arc::clone(&file)));
    file
}
