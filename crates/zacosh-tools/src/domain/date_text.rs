//! 사람이 적은 날짜를 읽는다 (`touch -d`, `touch -t`).
//!
//! GNU 도구가 받는 꼴 가운데 흔한 것을 받는다:
//! `2024-03-05`, `2024-03-05 14:30:00`, `2024-03-05T14:30:00Z`, `14:30`, `@1700000000`,
//! `now`, `today`, `yesterday`, `tomorrow`, `3 days ago`, `+2 hours`, `next week`, `last month`.

use zacosh_kernel::domain::calendar::{DateTime, Zone, days_from_civil, is_leap};

use crate::domain::port::Clock;

/// 읽은 시각: 유닉스 시간의 초와 나노초.
pub type Moment = (i64, u32);

struct Fields {
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    nanos: u32,
    /// 날짜나 시각에 붙은 시간대(UTC와의 차이, 초). 없으면 현지 시각이다.
    offset: Option<i64>,
    /// 그 시간대를 현지의 약어로 적었으면(`EST`) 그것이 일광 절약 시간인가. 적은 시각이 그때 그 약어를
    /// 쓰지 않으면 GNU처럼 받지 않는다.
    local_named: Option<bool>,
    extra_seconds: i64,
    /// 상대 표현이 옮기는 달 수와 날 수 (`tomorrow`, `2 months ago`).
    shift_months: i64,
    shift_days: i64,
}

/// 어느 시각의 현지 시간: UTC와의 차이(초), 일광 절약 시간인가, 약어.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    pub offset: i32,
    pub daylight: bool,
    pub name: String,
}

/// 글에 무엇이 적혀 있었는가.
#[derive(Default)]
struct Seen {
    dated: bool,
    timed: bool,
    /// 요일을 적었으면 (요일, 몇 번째).
    weekday: Option<(i64, i64)>,
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// `YYYY-MM-DD` 또는 `YYYY/MM/DD`.
fn parse_date(text: &str) -> Option<(i64, i64, i64)> {
    let parts: Vec<&str> = text.split(['-', '/']).collect();
    let [year, month, day] = parts.as_slice() else {
        return None;
    };
    if year.len() < 4 || !digits(year) || !digits(month) || !digits(day) {
        return None;
    }
    let (month, day): (i64, i64) = (month.parse().ok()?, day.parse().ok()?);
    ((1..=12).contains(&month) && (1..=31).contains(&day)).then_some((
        year.parse().ok()?,
        month,
        day,
    ))
}

/// `+09:00`, `-0530`, `+9`, `Z`, `UTC`.
fn parse_zone(text: &str) -> Option<i64> {
    // 널리 쓰는 시간대 약자. Windows에는 시간대 이름의 목록이 없어서 여기 적은 것만 안다.
    let named = match text.to_ascii_uppercase().as_str() {
        "Z" | "UTC" | "GMT" | "UT" => Some(0),
        "EST" => Some(-5 * 60),
        "EDT" => Some(-4 * 60),
        "CST" => Some(-6 * 60),
        "CDT" => Some(-5 * 60),
        "MST" => Some(-7 * 60),
        "MDT" => Some(-6 * 60),
        "PST" => Some(-8 * 60),
        "PDT" => Some(-7 * 60),
        "KST" | "JST" => Some(9 * 60),
        "CET" => Some(60),
        "CEST" => Some(120),
        "BST" => Some(60),
        "IST" => Some(5 * 60 + 30),
        _ => None,
    };
    if let Some(minutes) = named {
        return Some(minutes * 60);
    }
    let sign = match text.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let body = text[1..].replace(':', "");
    if !digits(&body) {
        return None;
    }
    let (hours, minutes): (i64, i64) = match body.len() {
        1 | 2 => (body.parse().ok()?, 0),
        4 => (body[..2].parse().ok()?, body[2..].parse().ok()?),
        _ => return None,
    };
    (hours <= 14 && minutes < 60).then_some(sign * (hours * 3600 + minutes * 60))
}

/// `HH:MM[:SS[.frac]]`에 시간대가 붙어 있을 수 있다.
fn parse_time(text: &str) -> Option<(i64, i64, i64, u32, Option<i64>)> {
    let zone_at = text
        .char_indices()
        .find(|(_, c)| matches!(c, '+' | '-' | 'Z' | 'z'))
        .map(|(at, _)| at);
    let (clock, zone) = match zone_at {
        Some(at) => (&text[..at], Some(parse_zone(&text[at..])?)),
        None => (text, None),
    };
    let mut parts = clock.split(':');
    let (hour, minute) = (parts.next()?, parts.next()?);
    let second = parts.next().unwrap_or("0");
    if parts.next().is_some() || !digits(hour) || !digits(minute) {
        return None;
    }
    let (second, fraction) = second.split_once(['.', ',']).unwrap_or((second, ""));
    if !digits(second) || !(fraction.is_empty() || digits(fraction)) {
        return None;
    }
    let nanos: u32 = format!("{fraction:0<9}")[..9].parse().ok()?;
    let (hour, minute, second): (i64, i64, i64) = (
        hour.parse().ok()?,
        minute.parse().ok()?,
        second.parse().ok()?,
    );
    (hour < 24 && minute < 60 && second < 60).then_some((hour, minute, second, nanos, zone))
}

/// 단위 이름을 (달 수, 초 수)로 바꾼다.
fn unit(word: &str) -> Option<(i64, i64)> {
    let word = word.to_ascii_lowercase();
    let word = word.strip_suffix('s').unwrap_or(&word);
    Some(match word {
        "sec" | "second" => (0, 1),
        "min" | "minute" => (0, 60),
        "hour" => (0, 3600),
        "day" => (0, 86_400),
        "week" => (0, 7 * 86_400),
        "fortnight" => (0, 14 * 86_400),
        "month" => (1, 0),
        "year" => (12, 0),
        _ => return None,
    })
}

/// 달 이름(`Mar`, `March`)을 번호로 바꾼다.
fn month(word: &str) -> Option<i64> {
    const NAMES: [&str; 12] = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    let word = word.trim_end_matches('.');
    if word.len() < 3 {
        return None;
    }
    if word == "sept" {
        return Some(9);
    }
    let found = NAMES
        .iter()
        .position(|name| *name == word || (word.len() == 3 && name.starts_with(word)))?;
    Some(found as i64 + 1)
}

/// 요일 이름(`Mon`, `Monday`)을 번호로 바꾼다. 일요일이 0이다.
fn weekday(word: &str) -> Option<i64> {
    const NAMES: [&str; 7] = [
        "sunday",
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
    ];
    let word = word.trim_end_matches('.');
    if word.len() < 3 {
        return None;
    }
    let short = matches!(word, "tues" | "wednes" | "thur" | "thurs");
    NAMES
        .iter()
        .position(|name| *name == word || ((word.len() == 3 || short) && name.starts_with(word)))
        .map(|at| at as i64)
}

/// `10pm`, `10:30am`에서 (시, 분, 초)를 읽는다.
fn parse_meridian(word: &str) -> Option<(i64, i64, i64)> {
    let (clock, afternoon) = match word
        .strip_suffix("pm")
        .or_else(|| word.strip_suffix("p.m."))
    {
        Some(clock) => (clock, true),
        None => (
            word.strip_suffix("am")
                .or_else(|| word.strip_suffix("a.m."))?,
            false,
        ),
    };
    let (hour, minute, second) = if digits(clock) {
        (clock.parse().ok()?, 0, 0)
    } else {
        let (hour, minute, second, _, _) = parse_time(clock)?;
        (hour, minute, second)
    };
    if !(1..=12).contains(&hour) {
        return None;
    }
    Some((hour % 12 + if afternoon { 12 } else { 0 }, minute, second))
}

/// 현지 시각(그곳의 시계로 읽은 값을 UTC인 것처럼 센 초)을 유닉스 시간으로 바꾼다. 시계에 꼭 한 번
/// 있는 시각이 아닐 때 고르는 방식은 glibc `mktime`과 같다: `hint`(앞서 찾은 시간대의 차이)로 먼저
/// 짐작하고, 없는 시각이면 두 후보 가운데 일광 절약 시간 쪽을, 둘이 같으면 먼저 짐작한 쪽을 고른다.
/// 돌려주는 값의 둘째는 그 시각이 시계에 있는가다.
fn to_epoch(local: i64, hint: i64, place_at: &dyn Fn(i64) -> Place) -> Option<(i64, bool)> {
    let mut t = local.checked_sub(hint)?;
    let (mut t1, mut t2, mut daylight2) = (t, t, false);
    for _ in 0..6 {
        let place = place_at(t);
        let next = local.checked_sub(i64::from(place.offset))?;
        if next == t {
            return Some((t, true));
        }
        if t == t1 && t != t2 && daylight2 <= place.daylight {
            return Some((t, false));
        }
        (t1, t2, t, daylight2) = (t2, t, next, place.daylight);
    }
    None
}

fn month_length(year: i64, month: i64) -> i64 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// 읽은 것을 GNU `date`와 같은 순서로 셈한다: 적힌 날짜와 시각 → 요일 → 상대 달·날 → 상대 시·분·초.
///
/// 적힌 날짜와 시각이 없는 날(`2024-02-30`)이거나 그곳의 시계에 없는 시각(일광 절약 시간이 시작할 때
/// 건너뛰는 한 시간)이면 `None`이다. 상대 표현으로 옮겨 간 곳이 그런 시각이면 거절하지 않는다.
fn finish(
    fields: &Fields,
    seen: &Seen,
    now: Moment,
    place_at: &dyn Fn(i64) -> Place,
) -> Option<Moment> {
    // C의 `struct tm`에 들어가는 해까지만 받는다.
    let year_fits = |year: i64| i32::try_from(year.checked_sub(1900)?).ok().map(|_| year);
    let fixed = fields.offset;
    let offset_of = |epoch: i64| fixed.unwrap_or_else(|| i64::from(place_at(epoch).offset));
    let convert = |local: i64, hint: i64| match fixed {
        Some(offset) => Some((local.checked_sub(offset)?, true)),
        None => to_epoch(local, hint, place_at),
    };
    let broken = |epoch: i64| {
        Some(DateTime::new(
            epoch,
            Zone {
                offset_seconds: i32::try_from(offset_of(epoch)).ok()?,
                name: String::new(),
            },
        ))
    };
    let clock = fields.hour * 3600 + fields.minute * 60 + fields.second;
    let absolute = seen.dated || seen.timed || seen.weekday.is_some();
    let here = place_at(now.0);
    let mut start = if !absolute && fixed.is_none() {
        // 날짜도 시각도 적지 않았다: 지금이다 (시계가 겹치는 한 시간 안에서도 지금 쪽이다).
        now.0
    } else {
        year_fits(fields.year)?;
        if !(1..=12).contains(&fields.month)
            || !(1..=month_length(fields.year, fields.month)).contains(&fields.day)
        {
            return None;
        }
        let days = days_from_civil(fields.year, fields.month as u32, fields.day as u32);
        let (epoch, exact) = convert(days.checked_mul(86_400)?.checked_add(clock)?, 0)?;
        if !exact {
            return None;
        }
        if let Some(daylight) = fields.local_named {
            let place = place_at(epoch);
            if Some(i64::from(place.offset)) != fixed || place.daylight != daylight {
                return None;
            }
        }
        epoch
    };
    if let Some((wanted, ordinal)) = seen.weekday
        && !seen.dated
    {
        // 그날의 요일에서 가장 가까운 다음 그 요일로 간다.
        let tm = broken(start)?;
        let days = days_from_civil(tm.year, tm.month, tm.day);
        let current = i64::from(tm.weekday);
        let skip = i64::from(ordinal > 0 && current != wanted);
        let days = days + (wanted - current).rem_euclid(7) + 7 * (ordinal - skip);
        let local = days
            .checked_mul(86_400)?
            .checked_add(i64::from(tm.hour * 3600 + tm.minute * 60 + tm.second))?;
        start = convert(local, offset_of(start))?.0;
    }
    if fields.shift_months != 0 || fields.shift_days != 0 {
        let tm = broken(start)?;
        // GNU처럼 `int`를 넘는 양은 받지 않는다.
        i32::try_from(fields.shift_months).ok()?;
        i32::try_from(i64::from(tm.day).checked_add(fields.shift_days)?).ok()?;
        // 달이 넘치면 해로 올린다.
        let months = tm.year * 12 + i64::from(tm.month) - 1 + fields.shift_months;
        let year = year_fits(months.div_euclid(12))?;
        let days = days_from_civil(year, months.rem_euclid(12) as u32 + 1, 1) + i64::from(tm.day)
            - 1
            + fields.shift_days;
        let local = days.checked_mul(86_400)?.checked_add(clock)?;
        start = convert(local, offset_of(start))?.0;
        if !absolute && fixed.is_none() && place_at(start).daylight != here.daylight {
            // 지금에서 센 것이다: GNU는 지금과 같은 쪽(일광 절약 시간이거나 아니거나)의 시계로 읽으려
            // 하고, 가까운 때에 그런 시계가 있으면 그 차이로 센다. 그래서 여름과 겨울을 넘으면 한 시간
            // 어긋난다 (`date -d '6 months'`).
            if let Some(offset) = nearby_offset(start, here.daylight, place_at) {
                start = local.checked_sub(i64::from(offset))?;
            }
        }
    }
    // 해가 `struct tm`을 넘는지는 GNU처럼 적는 쪽이 본다.
    Some((start.checked_add(fields.extra_seconds)?, fields.nanos))
}

/// 현지 약어의 표: 지금의 것과, 앞으로 아홉 달 안에 일광 절약 시간 여부가 달라졌을 때의 것 (GNU와 같다).
fn local_names(now: i64, place_at: &dyn Fn(i64) -> Place) -> Vec<Place> {
    let here = place_at(now);
    let other = (1..=3)
        .map(|quarter| place_at(now.saturating_add(quarter * 90 * 86_400)))
        .find(|place| place.daylight != here.daylight)
        .filter(|place| !place.name.eq_ignore_ascii_case(&here.name));
    std::iter::once(here).chain(other).collect()
}

/// 이 시계가 아는 현지 시간.
pub fn places(clock: &dyn Clock) -> impl Fn(i64) -> Place + '_ {
    |epoch| {
        let zone = clock.zone_at(epoch);
        Place {
            offset: zone.offset_seconds,
            daylight: clock.daylight_at(epoch),
            name: zone.name,
        }
    }
}

/// 날짜 앞에 적은 시간대(`TZ="America/New_York" 2024-07-01 12:00`)를 떼어 (시간대, 나머지)로 나눈다.
/// 따옴표 안의 `\\`와 `\"`는 그 글자다. 닫는 따옴표가 없으면 시간대가 아니다.
pub fn leading_zone(text: &str) -> Option<(String, &str)> {
    let body = text.trim_start().strip_prefix("TZ=\"")?;
    let mut zone = String::new();
    let mut chars = body.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return Some((zone, &body[at + 1..])),
            '\\' => match chars.next()?.1 {
                escaped @ ('\\' | '"') => zone.push(escaped),
                _ => return None,
            },
            c => zone.push(c),
        }
    }
    None
}

/// `@` 뒤에 적은 유닉스 시간. 소수점(`.`이나 `,`) 아래는 나노초까지 읽고, 그보다 작은 것은 아래로 버린다.
fn parse_epoch(text: &str) -> Option<Moment> {
    let text = text.trim_start();
    let (whole, fraction) = match text.split_once(['.', ',']) {
        Some((whole, fraction)) if digits(fraction) => (whole, fraction),
        Some(_) => return None,
        None => (text, ""),
    };
    let seconds: i64 = whole.parse().ok()?;
    let padded = format!("{fraction:0<9}");
    let nanos: u32 = padded[..9].parse().ok()?;
    if !whole.starts_with('-') {
        return Some((seconds, nanos));
    }
    let nanos = nanos + u32::from(padded[9..].bytes().any(|digit| digit != b'0'));
    if nanos == 0 {
        return Some((seconds, 0));
    }
    // -1.5초는 -2초에서 0.5초 뒤다.
    let seconds = seconds.checked_sub(1)?;
    Some((seconds, 1_000_000_000 - nanos))
}

/// `text`를 읽는다. `now`는 지금, `place_at`은 어느 유닉스 시간에서의 현지 시간이다.
///
/// 일광 절약 시간 여부와 약어까지 알아야 시계가 바뀌는 곳에서 GNU `date`와 같은 쪽을 고르고,
/// 현지 약어(`EST`)를 적은 시각을 가려 받는다.
pub fn parse_in(text: &str, now: Moment, place_at: &dyn Fn(i64) -> Place) -> Option<Moment> {
    let text = text.trim();
    if let Some(epoch) = text.strip_prefix('@') {
        return parse_epoch(epoch);
    }
    let today = DateTime::new(
        now.0,
        Zone {
            offset_seconds: place_at(now.0).offset,
            name: String::new(),
        },
    );
    let mut fields = Fields {
        year: today.year,
        month: i64::from(today.month),
        day: i64::from(today.day),
        hour: i64::from(today.hour),
        minute: i64::from(today.minute),
        second: i64::from(today.second),
        nanos: now.1,
        offset: None,
        local_named: None,
        extra_seconds: 0,
        shift_months: 0,
        shift_days: 0,
    };
    let midnight = |fields: &mut Fields| {
        (fields.hour, fields.minute, fields.second, fields.nanos) = (0, 0, 0, 0);
    };
    let mut time_given = false;
    // 요일을 적었으면 (요일, 몇 번째). 날짜를 다 읽은 뒤에 맞춘다.
    let mut day_wanted: Option<(i64, i64)> = None;
    // 날짜를 적었는가. 적었으면 GNU처럼 요일은 보지 않는다 (`2026-03-01 next sunday`는 그날이다).
    let mut dated = false;
    // 수 앞에 따로 적은 부호 (`now + 30 minutes`).
    let mut sign = 1;
    let words: Vec<&str> = text
        .split_whitespace()
        .map(|word| word.trim_end_matches(','))
        .filter(|word| !word.is_empty())
        .collect();
    let mut index = 0;
    while index < words.len() {
        let word = words[index];
        let lower = word.to_ascii_lowercase();
        index += 1;
        let next_is_unit = |index: usize| words.get(index).is_some_and(|next| unit(next).is_some());
        if word == "+" || word == "-" {
            sign = if word == "-" { -1 } else { 1 };
            continue;
        }
        // `20240305`
        if word.len() == 8 && digits(word) && !next_is_unit(index) {
            let (year, month, day): (i64, i64, i64) = (
                word[..4].parse().ok()?,
                word[4..6].parse().ok()?,
                word[6..].parse().ok()?,
            );
            if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
                return None;
            }
            (fields.year, fields.month, fields.day) = (year, month, day);
            dated = true;
            if !time_given {
                midnight(&mut fields);
            }
            continue;
        }
        // `Mar 5 2024`, `March 5`, `5 Mar 2024`
        let day_first = digits(word)
            && word.len() <= 2
            && words
                .get(index)
                .is_some_and(|next| month(&next.to_ascii_lowercase()).is_some());
        if day_first || month(&lower).is_some() {
            let (name, day) = if day_first {
                index += 1;
                (words[index - 1].to_ascii_lowercase(), Some(word))
            } else {
                let day = words
                    .get(index)
                    .copied()
                    .filter(|next| digits(next) && next.len() <= 2);
                if day.is_some() {
                    index += 1;
                }
                (lower.clone(), day)
            };
            fields.month = month(&name)?;
            dated = true;
            fields.day = match day {
                Some(day) => day.parse().ok().filter(|day| (1..=31).contains(day))?,
                None => 1,
            };
            if let Some(year) = words
                .get(index)
                .filter(|next| digits(next) && next.len() == 4)
            {
                fields.year = year.parse().ok()?;
                index += 1;
            }
            if !time_given {
                midnight(&mut fields);
            }
            continue;
        }
        if let Some(day) = weekday(&lower) {
            day_wanted = Some((day, 0));
            if !time_given {
                midnight(&mut fields);
            }
            continue;
        }
        if let Some((hour, minute, second)) = parse_meridian(&lower) {
            (fields.hour, fields.minute, fields.second, fields.nanos) = (hour, minute, second, 0);
            time_given = true;
            continue;
        }
        if matches!(lower.as_str(), "am" | "pm" | "a.m." | "p.m.") && time_given {
            if !(1..=12).contains(&fields.hour) {
                return None;
            }
            fields.hour = fields.hour % 12 + if lower.starts_with('p') { 12 } else { 0 };
            continue;
        }
        // 시각 뒤에 따로 적은 시간대 (`14:07:09 +0900`). 뒤에 단위가 오면 더하는 양이다.
        if time_given
            && word.starts_with(['+', '-'])
            && word.len() >= 5
            && !next_is_unit(index)
            && let Some(offset) = parse_zone(word)
        {
            fields.offset = Some(offset);
            continue;
        }
        // `2024-03-05T14:30:00`
        let (date_part, time_part) = match word.split_once(['T', 't']) {
            Some((date, time)) if parse_date(date).is_some() => (date, Some(time)),
            _ => (word, None),
        };
        if let Some((year, month, day)) = parse_date(date_part) {
            (fields.year, fields.month, fields.day) = (year, month, day);
            dated = true;
            if !time_given {
                midnight(&mut fields);
            }
            if let Some(time) = time_part {
                let (hour, minute, second, nanos, zone) = parse_time(time)?;
                (fields.hour, fields.minute, fields.second, fields.nanos) =
                    (hour, minute, second, nanos);
                fields.offset = zone.or(fields.offset);
                time_given = true;
            }
            continue;
        }
        if let Some((hour, minute, second, nanos, zone)) = parse_time(word) {
            (fields.hour, fields.minute, fields.second, fields.nanos) =
                (hour, minute, second, nanos);
            fields.offset = zone.or(fields.offset);
            time_given = true;
            continue;
        }
        match lower.as_str() {
            "now" | "today" => continue,
            "yesterday" => {
                fields.shift_days -= 1;
                continue;
            }
            "tomorrow" => {
                fields.shift_days += 1;
                continue;
            }
            "midnight" => {
                midnight(&mut fields);
                time_given = true;
                continue;
            }
            "noon" => {
                midnight(&mut fields);
                fields.hour = 12;
                time_given = true;
                continue;
            }
            _ => {}
        }
        // `next week`, `last month`, `3 days ago`, `+2 hours`, `-1 day`
        let count: i64 = match lower.as_str() {
            "next" => 1,
            "last" => -1,
            _ => match word.parse() {
                Ok(count) => count,
                // 시각 뒤에 따로 적은 시간대. 현지의 약어가 먼저다.
                Err(_) => {
                    let local = local_names(now.0, place_at)
                        .into_iter()
                        .filter(|place| place.name.bytes().all(|b| b.is_ascii_alphabetic()))
                        .find(|place| {
                            !place.name.is_empty() && place.name.eq_ignore_ascii_case(word)
                        });
                    match local {
                        Some(place) => {
                            fields.offset = Some(i64::from(place.offset));
                            fields.local_named = Some(place.daylight);
                        }
                        None => {
                            fields.offset = Some(parse_zone(word)?);
                            fields.local_named = None;
                        }
                    }
                    continue;
                }
            },
        };
        // `next friday`, `last sunday`
        if let Some(day) = words
            .get(index)
            .and_then(|next| weekday(&next.to_ascii_lowercase()))
            && matches!(lower.as_str(), "next" | "last")
        {
            index += 1;
            day_wanted = Some((day, count));
            if !time_given {
                midnight(&mut fields);
            }
            continue;
        }
        let count = count * std::mem::replace(&mut sign, 1);
        let (months, seconds) = unit(words.get(index)?)?;
        index += 1;
        let ago = words
            .get(index)
            .is_some_and(|next| next.eq_ignore_ascii_case("ago"));
        if ago {
            index += 1;
        }
        let count = if ago { -count } else { count };
        fields.shift_months = fields
            .shift_months
            .checked_add(months.checked_mul(count)?)?;
        if seconds % 86_400 == 0 {
            fields.shift_days = fields
                .shift_days
                .checked_add((seconds / 86_400).checked_mul(count)?)?;
        } else {
            fields.extra_seconds = fields
                .extra_seconds
                .checked_add(seconds.checked_mul(count)?)?;
        }
    }
    let seen = Seen {
        dated,
        timed: time_given,
        weekday: day_wanted,
    };
    finish(&fields, &seen, now, place_at)
}

/// `touch -t`의 꼴: `[[CC]YY]MMDDhhmm[.ss]`. 현지 시각이다.
pub fn parse_stamp(text: &str, now: Moment, place_at: &dyn Fn(i64) -> Place) -> Option<Moment> {
    let (main, seconds) = text.split_once('.').unwrap_or((text, "0"));
    if !digits(main) || !digits(seconds) || seconds.len() > 2 {
        return None;
    }
    let number = |range: std::ops::Range<usize>| main[range].parse::<i64>().ok();
    let this_year = DateTime::new(
        now.0,
        Zone {
            offset_seconds: place_at(now.0).offset,
            name: String::new(),
        },
    )
    .year;
    let (year, rest) = match main.len() {
        8 => (this_year, 0),
        10 => {
            let short = number(0..2)?;
            (
                if short >= 69 {
                    1900 + short
                } else {
                    2000 + short
                },
                2,
            )
        }
        12 => (number(0..4)?, 4),
        _ => return None,
    };
    let (month, day) = (number(rest..rest + 2)?, number(rest + 2..rest + 4)?);
    let (hour, minute) = (number(rest + 4..rest + 6)?, number(rest + 6..rest + 8)?);
    let second: i64 = seconds.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return None;
    }
    if second > 61 {
        return None;
    }
    finish(
        &Fields {
            year,
            month,
            day,
            hour,
            minute,
            second,
            nanos: 0,
            offset: None,
            local_named: None,
            extra_seconds: 0,
            shift_months: 0,
            shift_days: 0,
        },
        &Seen {
            dated: true,
            timed: true,
            weekday: None,
        },
        now,
        place_at,
    )
}

/// 그곳의 시계로 읽은 값(UTC인 것처럼 센 초)을 C의 `mktime`처럼 유닉스 시간으로 바꾼다.
/// `daylight`는 `tm_isdst`다: 적은 시각이 그때의 시계와 어긋나면, 가까운 때에 그런 시계가 있으면 그 차이로,
/// 없으면 한 시간 차이로 센다. `hint`는 앞서 찾은 시간대의 차이다.
pub fn from_local(
    local: i64,
    daylight: Option<bool>,
    hint: i64,
    place_at: &dyn Fn(i64) -> Place,
) -> Option<i64> {
    let (epoch, _) = to_epoch(local, hint, place_at)?;
    let Some(wanted) = daylight else {
        return Some(epoch);
    };
    let here = place_at(epoch);
    let offset = if here.daylight != wanted {
        // 건너뛴 시각이면 건너뛰기 전의 시계가 그런 시계일 수 있다. 아니면 이 값은 `here`와 같다.
        let before = place_at(local.checked_sub(i64::from(here.offset))?);
        if before.daylight == wanted {
            Some(before.offset)
        } else {
            nearby_offset(epoch, wanted, place_at)
        }
    } else if epoch.checked_add(i64::from(here.offset))? == local {
        return Some(epoch);
    } else {
        // 시계가 건너뛴 시각이다. 적은 쪽의 시계가 그대로 갔다고 보고 센다.
        Some(here.offset)
    };
    match offset {
        Some(offset) => local.checked_sub(i64::from(offset)),
        None => epoch.checked_add(if wanted { -3600 } else { 3600 }),
    }
}

/// 가까운 때 가운데 일광 절약 시간 여부가 `daylight`인 때의 UTC와의 차이. 찾는 간격과 범위는 glibc의 것이다.
fn nearby_offset(epoch: i64, daylight: bool, place_at: &dyn Fn(i64) -> Place) -> Option<i32> {
    const STRIDE: i64 = 601_200;
    (1..=447).find_map(|step| {
        [-1, 1].into_iter().find_map(|side| {
            let place = place_at(epoch.checked_add(side * step * STRIDE)?);
            (place.daylight == daylight).then_some(place.offset)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2024-03-05 12:00:00 KST.
    const NOW: Moment = (1_709_607_600, 0);

    fn kst(_: i64) -> Place {
        Place {
            offset: 9 * 3600,
            ..Place::default()
        }
    }

    fn read(text: &str) -> Option<i64> {
        parse_in(text, NOW, &kst).map(|(seconds, _)| seconds)
    }

    #[test]
    fn absolute_dates_and_times() {
        assert_eq!(read("2024-03-05"), Some(NOW.0 - 12 * 3600));
        assert_eq!(read("2024-03-05 12:00"), Some(NOW.0));
        assert_eq!(read("2024-03-05T12:00:00"), Some(NOW.0));
        assert_eq!(read("2024-03-05T03:00:00Z"), Some(NOW.0));
        assert_eq!(read("2024-03-05 03:00:00 +00:00"), Some(NOW.0));
        assert_eq!(read("2024-03-05T12:00:00+09:00"), Some(NOW.0));
        assert_eq!(read("@1700000000"), Some(1_700_000_000));
        assert_eq!(read("13:30"), Some(NOW.0 + 5400));
        // 1970년보다 앞의 소수는 아래로 센다: 나노초는 늘 0 이상이다.
        let epoch = |text: &str| parse_in(text, NOW, &kst);
        assert_eq!(epoch("@5.25"), Some((5, 250_000_000)));
        assert_eq!(epoch("@5,5"), Some((5, 500_000_000)));
        assert_eq!(epoch("@ +5 "), Some((5, 0)));
        assert_eq!(epoch("@1.123456789987"), Some((1, 123_456_789)));
        assert_eq!(epoch("@-1.5"), Some((-2, 500_000_000)));
        assert_eq!(epoch("@-0.5"), Some((-1, 500_000_000)));
        assert_eq!(epoch("@-1.0"), Some((-1, 0)));
        assert_eq!(epoch("@-1.9999999999"), Some((-2, 0)));
        for wrong in [
            "@",
            "@5.",
            "@.5",
            "@-1.",
            "@1e3",
            "@5 days",
            "@9223372036854775808",
        ] {
            assert_eq!(epoch(wrong), None, "{wrong}");
        }
    }

    /// 기댓값은 gawk(glibc 2.28)의 `mktime`이 `TZ=America/New_York`에서 내는 것이다.
    #[test]
    fn local_time_with_a_daylight_flag() {
        let place = |epoch: i64| {
            let daylight = (1_710_054_000..1_730_613_600).contains(&epoch);
            Place {
                offset: if daylight { -14_400 } else { -18_000 },
                daylight,
                name: String::new(),
            }
        };
        let read = |local, flag| from_local(local, flag, 0, &place);
        // 2024-07-01 12:00.
        assert_eq!(read(1_719_835_200, Some(true)), Some(1_719_849_600));
        assert_eq!(read(1_719_835_200, Some(false)), Some(1_719_853_200));
        // 2024-11-03 01:30은 두 번 온다.
        assert_eq!(read(1_730_597_400, Some(true)), Some(1_730_611_800));
        assert_eq!(read(1_730_597_400, Some(false)), Some(1_730_615_400));
        // 2024-03-10 02:30은 없다.
        assert_eq!(read(1_710_037_800, None), Some(1_710_055_800));
        assert_eq!(read(1_710_037_800, Some(true)), Some(1_710_052_200));
        assert_eq!(read(1_710_037_800, Some(false)), Some(1_710_055_800));
    }

    #[test]
    fn a_zone_before_the_date() {
        let split = |text| leading_zone(text).map(|(tz, rest)| (tz, rest.to_string()));
        assert_eq!(
            split("TZ=\"America/New_York\" 9:00"),
            Some(("America/New_York".into(), " 9:00".into()))
        );
        assert_eq!(
            split(r#"TZ="a\"b\\" x"#),
            Some((r#"a"b\"#.into(), " x".into()))
        );
        assert_eq!(split("TZ=\"open 9:00"), None);
        assert_eq!(split("9:00"), None);
    }

    #[test]
    fn relative_dates() {
        assert_eq!(read("now"), Some(NOW.0));
        assert_eq!(read("yesterday"), Some(NOW.0 - 86_400));
        assert_eq!(read("tomorrow"), Some(NOW.0 + 86_400));
        assert_eq!(read("3 days ago"), Some(NOW.0 - 3 * 86_400));
        assert_eq!(read("+2 hours"), Some(NOW.0 + 7200));
        assert_eq!(read("next week"), Some(NOW.0 + 7 * 86_400));
        assert_eq!(read("1 month ago"), Some(NOW.0 - 29 * 86_400));
        assert_eq!(read("2024-01-01 + 1 day"), read("2024-01-02"));
        assert_eq!(read("now - 2 hours"), Some(NOW.0 - 7200));
    }

    #[test]
    fn names_of_months_and_days() {
        assert_eq!(read("Mar 5 2024"), read("2024-03-05"));
        assert_eq!(read("5 March 2024 10:00"), read("2024-03-05 10:00"));
        assert_eq!(read("March 5, 2024 3pm"), read("2024-03-05 15:00"));
        assert_eq!(read("1 sept 2020"), read("2020-09-01"));
        assert_eq!(read("20240305"), read("2024-03-05"));
        assert_eq!(
            read("Tue, 05 Mar 2024 14:07:09 +0000"),
            read("2024-03-05T14:07:09Z")
        );
        assert_eq!(read("2024-03-05 14:00 EST"), read("2024-03-05T19:00:00Z"));
        assert_eq!(read("10:30 PM"), read("22:30"));
        assert_eq!(read("12am"), read("00:00"));
        // 날짜를 적으면 GNU처럼 요일은 보지 않는다 (2024-03-05는 화요일이다).
        assert_eq!(read("2024-03-05 friday"), read("2024-03-05"));
        assert_eq!(read("2024-03-05 next tuesday"), read("2024-03-05"));
        assert_eq!(read("last sunday 2024-03-05"), read("2024-03-05"));
        assert_eq!(read("Mar 5 2024 friday"), read("2024-03-05"));
        // 날짜가 없으면 오늘(화요일)에서 센다. GNU의 셈: 지난 일요일은 가장 가까운 지난 일요일이다.
        assert_eq!(read("friday"), read("2024-03-08"));
        assert_eq!(read("tuesday"), read("2024-03-05"));
        assert_eq!(read("next tuesday"), read("2024-03-12"));
        assert_eq!(read("last sunday"), read("2024-03-03"));
        assert_eq!(read("13pm"), None);
        assert_eq!(read("Foo 5"), None);
        assert_eq!(read("2024-01-31 1 month"), read("2024-03-02"));
    }

    /// 3월 둘째 일요일 02:00에 한 시간 앞으로, 11월 첫 일요일 02:00에 뒤로 가는 곳 (2026년: 3월 8일, 11월 1일).
    fn eastern(epoch: i64) -> Place {
        let (begins, ends) = (1_772_953_200, 1_793_512_800);
        let daylight = (begins..ends).contains(&epoch);
        Place {
            offset: if daylight { -4 * 3600 } else { -5 * 3600 },
            daylight,
            name: if daylight { "EDT" } else { "EST" }.to_string(),
        }
    }

    fn east(text: &str) -> Option<String> {
        // 지금은 2026-01-15 12:00 EST다.
        let (epoch, _) = parse_in(text, (1_768_496_400, 0), &eastern)?;
        let place = eastern(epoch);
        let zone = Zone {
            offset_seconds: place.offset,
            name: place.name,
        };
        Some(DateTime::new(epoch, zone).format("%F %T %Z"))
    }

    #[test]
    fn times_at_a_change_of_the_clock_are_chosen_as_gnu_date_does() {
        let is =
            |text: &str, wanted: &str| assert_eq!(east(text).as_deref(), Some(wanted), "{text}");
        // 없는 시각은 받지 않고, 겹치는 시각은 앞의 것이다.
        assert_eq!(east("2026-03-08 02:30"), None);
        is("2026-03-08 01:59:59", "2026-03-08 01:59:59 EST");
        is("2026-03-08 03:00", "2026-03-08 03:00:00 EDT");
        is("2026-11-01 01:30", "2026-11-01 01:30:00 EDT");
        // 상대 표현으로 없는 시각에 닿으면 건너뛴 만큼 뒤로 간다. 어느 쪽에서 닿아도 같다.
        is("2026-03-07 02:30 tomorrow", "2026-03-08 03:30:00 EDT");
        is("2026-03-09 02:30 yesterday", "2026-03-08 03:30:00 EDT");
        is("2026-04-08 02:30 1 month ago", "2026-03-08 03:30:00 EDT");
        assert_eq!(east("2026-03-08 02:30 tomorrow"), None);
        // 겹치는 시각에 닿으면 떠난 곳의 시계를 따른다.
        is("2026-11-02 01:30 yesterday", "2026-11-01 01:30:00 EST");
        is("2026-10-31 01:30 tomorrow", "2026-11-01 01:30:00 EDT");
        // 현지의 약어를 적으면 그때 그 약어를 쓰는 시각이어야 한다.
        assert_eq!(east("2026-03-08 02:30 EST"), None);
        assert_eq!(east("2026-07-01 12:00 est"), None);
        is("2026-07-01 12:00 EDT", "2026-07-01 12:00:00 EDT");
        is("2026-11-01 01:30 EST", "2026-11-01 01:30:00 EST");
        is("2026-03-07 12:00 EST 6 months", "2026-09-07 13:00:00 EDT");
        is("2026-01-07 12:00 PST", "2026-01-07 15:00:00 EST");
        // 날짜도 시각도 없이 지금에서 세면 지금의 시계로 읽는다 (여름으로 넘어가면 한 시간 늦다).
        is("now", "2026-01-15 12:00:00 EST");
        is("6 months", "2026-07-15 13:00:00 EDT");
        is("12:00 6 months", "2026-07-15 12:00:00 EDT");
        is("1 month", "2026-02-15 12:00:00 EST");
    }

    #[test]
    fn weekdays_come_before_relative_days() {
        // 지금은 화요일 2024-03-05다.
        assert_eq!(read("friday tomorrow"), read("2024-03-09"));
        assert_eq!(read("friday 1 month"), read("2024-04-08"));
        assert_eq!(read("next friday 2 days ago"), read("2024-03-06"));
        assert_eq!(read("friday 3 hours"), read("2024-03-08 03:00"));
    }

    #[test]
    fn days_that_do_not_exist_and_amounts_too_large_are_rejected() {
        for text in [
            "2024-02-30",
            "2023-02-29",
            "2024-04-31",
            "Feb 30 2024",
            "20240230",
            "2024-01-01 23:59:60",
            "2024-01-01 24:00",
            "99999999999-01-01",
            "2024-01-01 2147483647 days",
            "2024-01-01 99999999999 days",
            "2024-01-01 9223372036854775807 days",
            "2024-01-01 2147483647 years",
            "2024-01-01 9999999999 months",
            "2024-01-01 9223372036854775807 seconds",
            "9223372036854775807 weeks",
        ] {
            assert_eq!(read(text), None, "{text}");
        }
        assert!(read("2024-02-29").is_some());
        assert!(read("2024-01-01 100000000 days").is_some());
        assert!(read("2024-01-01 100000 years").is_some());
        assert_eq!(read("2024-12-31 1 month"), read("2025-01-31"));
    }

    #[test]
    fn garbage_is_rejected() {
        assert_eq!(read("not a date"), None);
        assert_eq!(read("2024-13-01"), None);
        assert_eq!(read("25:00"), None);
        assert_eq!(read("3 parsecs"), None);
    }

    #[test]
    fn touch_stamps() {
        let stamp = |text: &str| parse_stamp(text, NOW, &kst).map(|(seconds, _)| seconds);
        assert_eq!(stamp("202403051200"), Some(NOW.0));
        assert_eq!(stamp("2403051200.30"), Some(NOW.0 + 30));
        assert_eq!(stamp("03051200"), Some(NOW.0));
        assert_eq!(stamp("0305120"), None);
        assert_eq!(stamp("202413051200"), None);
    }
}
