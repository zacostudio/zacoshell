//! 시간대. 어느 시각에 이 컴퓨터의 현지 시각이 UTC와 얼마나 다른지 알아낸다.

use std::ptr;

use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::System::Time::{
    DYNAMIC_TIME_ZONE_INFORMATION, FileTimeToSystemTime, GetDynamicTimeZoneInformation,
    SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
};

/// 1601년(FILETIME의 기준)부터 1970년(유닉스 시간의 기준)까지의 초.
const EPOCH_DIFFERENCE: i64 = 11_644_473_600;
const TICKS_PER_SECOND: i64 = 10_000_000;

/// 어느 시각의 현지 시간대.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalZone {
    /// 현지 시각에서 UTC를 뺀 초. 한국은 32400이다.
    pub offset_seconds: i32,
    /// 일광 절약 시간이 적용되는 시각이다.
    pub daylight: bool,
    /// Windows의 시간대 이름 (`Korea Standard Time`, `Pacific Daylight Time`).
    /// 표시 언어와 상관없이 영어다.
    pub name: String,
}

fn ticks(time: FILETIME) -> i64 {
    (i64::from(time.dwHighDateTime) << 32) | i64::from(time.dwLowDateTime)
}

/// 유닉스 시간 `epoch_seconds`에서의 현지 시간대. FILETIME으로 나타낼 수 없는 시각이면 `None`이다.
pub fn local_zone(epoch_seconds: i64) -> Option<LocalZone> {
    let utc_ticks = epoch_seconds
        .checked_add(EPOCH_DIFFERENCE)?
        .checked_mul(TICKS_PER_SECOND)
        .filter(|ticks| *ticks >= 0)?;
    let utc = FILETIME {
        dwLowDateTime: (utc_ticks & 0xffff_ffff) as u32,
        dwHighDateTime: (utc_ticks >> 32) as u32,
    };
    let empty = SYSTEMTIME {
        wYear: 0,
        wMonth: 0,
        wDayOfWeek: 0,
        wDay: 0,
        wHour: 0,
        wMinute: 0,
        wSecond: 0,
        wMilliseconds: 0,
    };
    let (mut universal, mut local) = (empty, empty);
    let mut local_time = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    // SAFETY: 모든 포인터는 이 호출 동안 살아 있는 지역 변수를 가리킨다.
    if unsafe { FileTimeToSystemTime(&utc, &mut universal) } == 0 {
        return None;
    }
    // SAFETY: 시간대 포인터가 null이면 지금 쓰는 시간대를 쓴다. 나머지는 살아 있는 지역 변수다.
    if unsafe { SystemTimeToTzSpecificLocalTime(ptr::null(), &universal, &mut local) } == 0 {
        return None;
    }
    // SAFETY: 두 포인터는 이 호출 동안 살아 있는 지역 변수를 가리킨다.
    if unsafe { SystemTimeToFileTime(&local, &mut local_time) } == 0 {
        return None;
    }
    let offset_seconds = i32::try_from((ticks(local_time) - utc_ticks) / TICKS_PER_SECOND).ok()?;

    // SAFETY: DYNAMIC_TIME_ZONE_INFORMATION은 정수와 정수 배열로만 이루어져 0으로 채운 값이 유효하다.
    let mut information: DYNAMIC_TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `information`은 이 호출 동안 살아 있는 쓰기 가능한 구조체다.
    unsafe { GetDynamicTimeZoneInformation(&mut information) };
    let standard_offset = -(information.Bias + information.StandardBias) * 60;
    let daylight = offset_seconds != standard_offset;
    // 표시 이름(`StandardName`)은 Windows의 언어를 따른다. 레지스트리의 키 이름은 언제나 영어다.
    let raw = &information.TimeZoneKeyName;
    let length = raw.iter().position(|unit| *unit == 0).unwrap_or(raw.len());
    let mut name = String::from_utf16_lossy(&raw[..length]);
    if daylight {
        name = name.replace("Standard", "Daylight");
    }
    Some(LocalZone {
        offset_seconds,
        daylight,
        name,
    })
}

/// 일광 절약 시간이 바뀌는 때: 해마다 `month`월의 `week`번째(5는 마지막) `weekday`요일(0은 일요일) `seconds`초.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Turn {
    pub month: u16,
    pub week: u16,
    pub weekday: u16,
    /// 그날 자정에서 흐른 초 (현지 시각).
    pub seconds: u32,
}

/// 이 컴퓨터의 시간대가 따르는 규칙.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneRules {
    /// Windows의 시간대 이름 (`Korea Standard Time`). 표시 언어와 상관없이 영어다.
    pub name: String,
    /// 표준 시간일 때 현지 시각에서 UTC를 뺀 초.
    pub standard_offset: i32,
    /// 일광 절약 시간일 때의 같은 값.
    pub daylight_offset: i32,
    /// 일광 절약 시간이 시작하는 때와 끝나는 때. 쓰지 않는 시간대이거나 해마다 정해진 날짜로 적힌 것이면
    /// `None`이다.
    pub turns: Option<(Turn, Turn)>,
}

/// 이 컴퓨터의 시간대 규칙.
pub fn zone_rules() -> ZoneRules {
    // SAFETY: DYNAMIC_TIME_ZONE_INFORMATION은 정수와 정수 배열로만 이루어져 0으로 채운 값이 유효하다.
    let mut information: DYNAMIC_TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `information`은 이 호출 동안 살아 있는 쓰기 가능한 구조체다.
    unsafe { GetDynamicTimeZoneInformation(&mut information) };
    let raw = &information.TimeZoneKeyName;
    let length = raw.iter().position(|unit| *unit == 0).unwrap_or(raw.len());
    let turn = |date: &SYSTEMTIME| {
        // 해가 적혀 있으면 그해에만 맞는 날짜다. 달이 0이면 일광 절약 시간이 없다.
        (date.wYear == 0 && (1..=12).contains(&date.wMonth) && (1..=5).contains(&date.wDay)).then(
            || Turn {
                month: date.wMonth,
                week: date.wDay,
                weekday: date.wDayOfWeek % 7,
                seconds: u32::from(date.wHour) * 3600
                    + u32::from(date.wMinute) * 60
                    + u32::from(date.wSecond),
            },
        )
    };
    let turns = (information.DynamicDaylightTimeDisabled == 0)
        .then(|| turn(&information.DaylightDate).zip(turn(&information.StandardDate)))
        .flatten();
    ZoneRules {
        name: String::from_utf16_lossy(&raw[..length]),
        standard_offset: -(information.Bias + information.StandardBias) * 60,
        daylight_offset: -(information.Bias + information.DaylightBias) * 60,
        turns,
    }
}

/// 이 컴퓨터의 시간대를 유닉스에서 부르는 이름 (`Asia/Seoul`). 알 수 없으면 `None`이다.
///
/// Windows에 든 ICU(`icu.dll`, Windows 10 1903부터)에게 묻는다. 그 라이브러리가 없는 Windows에서도
/// 쉘이 떠야 하므로 필요할 때 찾아서 부른다.
pub fn zone_id() -> Option<String> {
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    type GetDefault = unsafe extern "C" fn(*mut u16, i32, *mut i32) -> i32;
    let library: Vec<u16> = "icu.dll\0".encode_utf16().collect();
    // SAFETY: 이름은 0으로 끝나는 글이다. 시스템 폴더에서만 찾는다. 한 번 올린 라이브러리는 프로세스가
    // 끝날 때까지 둔다.
    let module = unsafe {
        LoadLibraryExW(
            library.as_ptr(),
            ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if module.is_null() {
        return None;
    }
    // SAFETY: `module`은 방금 올린 라이브러리이고 이름은 0으로 끝난다.
    let found = unsafe { GetProcAddress(module, c"ucal_getDefaultTimeZone".as_ptr().cast()) }?;
    // SAFETY: ICU가 문서로 밝힌 이 함수의 꼴이다: (결과 버퍼, 그 크기, 오류 코드) → 길이.
    let get: GetDefault = unsafe { std::mem::transmute(found) };
    let mut buffer = [0u16; 128];
    let mut error = 0i32;
    // SAFETY: 버퍼는 넘긴 크기만큼 쓸 수 있고 `error`는 쓰기 가능한 지역 변수다.
    let length = unsafe { get(buffer.as_mut_ptr(), buffer.len() as i32, &mut error) };
    // 0보다 크면 실패다 (음수는 경고).
    if error > 0 || length <= 0 || length as usize > buffer.len() {
        return None;
    }
    let name = String::from_utf16_lossy(&buffer[..length as usize]);
    // 경로로 쓸 이름이다. 뜻밖의 글자가 있으면 버린다.
    let plain = name.split('/').all(|part| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_+-".contains(c))
    });
    (plain && name != "Etc/Unknown").then_some(name)
}

/// 컴퓨터가 켜진 뒤로 흐른 밀리초. 10~16밀리초씩 나아가는 거친 시계지만 읽는 값이 거의 들지 않는다.
/// 잠깐 기억해 둔 것이 낡았는지 볼 때 쓴다.
pub fn uptime() -> u64 {
    // SAFETY: 인자가 없고 실패하지 않는다.
    unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_offset_is_within_a_day() {
        let zone = local_zone(1_700_000_000).expect("표현할 수 있는 시각이다");
        assert!(zone.offset_seconds.abs() <= 14 * 3600);
        assert_eq!(zone.offset_seconds % 60, 0);
    }

    #[test]
    fn times_before_1601_cannot_be_converted() {
        assert_eq!(local_zone(-20_000_000_000), None);
    }
}
