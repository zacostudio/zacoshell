//! 사람이 적은 날짜를 읽는다 (`touch -d`, `touch -t`).
//!
//! GNU 도구가 받는 꼴 가운데 흔한 것을 받는다:
//! `2024-03-05`, `2024-03-05 14:30:00`, `2024-03-05T14:30:00Z`, `14:30`, `@1700000000`,
//! `now`, `today`, `yesterday`, `tomorrow`, `3 days ago`, `+2 hours`, `next week`, `last month`.

use zacosh_kernel::domain::calendar::{DateTime, Zone, days_from_civil};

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
    extra_seconds: i64,
    /// 상대 표현이 옮기는 달 수와 날 수 (`tomorrow`, `2 months ago`, `next friday`).
    shift_months: i64,
    shift_days: i64,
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
    (hour < 24 && minute < 60 && second < 62).then_some((hour, minute, second, nanos, zone))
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

/// 현지 시각의 년월일 시분초를 유닉스 시간으로 바꾼다. `offset_at`은 그 시각의 현지 시간대다.
fn local_to_epoch(local_seconds: i64, offset_at: &dyn Fn(i64) -> i32) -> i64 {
    let guess = local_seconds - i64::from(offset_at(local_seconds));
    local_seconds - i64::from(offset_at(guess))
}

/// 현지 시각으로 적은 것이 그곳의 시계에 없는 시각이면(일광 절약 시간이 시작할 때 건너뛰는 한 시간)
/// `None`이다. GNU `date`가 "invalid date"라고 하는 경우다.
///
/// GNU처럼 적힌 날짜와 시각만 그렇게 따진다. 상대 표현(`tomorrow`)으로 옮겨 간 곳이 없는 시각이면
/// 거절하지 않고 시계가 가리키는 시각으로 읽는다.
fn finish(fields: Fields, offset_at: &dyn Fn(i64) -> i32) -> Option<Moment> {
    let local_at = |shift_months: i64, shift_days: i64| {
        // 달이 넘치면 해로 올린다.
        let months = fields.year * 12 + (fields.month - 1) + shift_months;
        let (year, month) = (months.div_euclid(12), months.rem_euclid(12) + 1);
        let days = days_from_civil(year, month as u32, 1) + (fields.day - 1) + shift_days;
        days * 86_400 + fields.hour * 3600 + fields.minute * 60 + fields.second
    };
    let written = local_at(0, 0);
    if fields.offset.is_none() {
        // 그 시각을 다시 현지 시각으로 읽어 같아야 있는 시각이다.
        let epoch = local_to_epoch(written, offset_at);
        if epoch + i64::from(offset_at(epoch)) != written {
            return None;
        }
    }
    let local = local_at(fields.shift_months, fields.shift_days);
    let epoch = match fields.offset {
        Some(offset) => local - offset,
        None => {
            let epoch = local_to_epoch(local, offset_at);
            if epoch + i64::from(offset_at(epoch)) == local {
                epoch
            } else {
                // 옮겨 간 곳이 없는 시각이다. GNU처럼 건너뛴 만큼 뒤로 민다: 바뀌기 전의 차이로 읽는다.
                local - i64::from(offset_at(local - 86_400))
            }
        }
    };
    Some((epoch + fields.extra_seconds, fields.nanos))
}

/// `text`를 읽는다. `now`는 지금, `offset_at`은 어느 유닉스 시간에서의 현지 시간대(초)다.
pub fn parse(text: &str, now: Moment, offset_at: &dyn Fn(i64) -> i32) -> Option<Moment> {
    let text = text.trim();
    if let Some(epoch) = text.strip_prefix('@') {
        let (seconds, fraction) = epoch.split_once('.').unwrap_or((epoch, ""));
        if !(fraction.is_empty() || digits(fraction)) {
            return None;
        }
        let nanos: u32 = format!("{fraction:0<9}")[..9].parse().ok()?;
        return Some((seconds.parse().ok()?, nanos));
    }
    let today = DateTime::new(
        now.0,
        Zone {
            offset_seconds: offset_at(now.0),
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
                // 시각 뒤에 따로 적은 시간대.
                Err(_) => {
                    fields.offset = Some(parse_zone(word)?);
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
        fields.shift_months += months * count;
        if seconds % 86_400 == 0 {
            fields.shift_days += seconds / 86_400 * count;
        } else {
            fields.extra_seconds += seconds * count;
        }
    }
    if let Some((wanted, ordinal)) = day_wanted
        && !dated
    {
        // 그 날짜의 요일에서 가장 가까운 다음 그 요일로 간다 (GNU와 같은 셈).
        let months = fields.year * 12 + (fields.month - 1) + fields.shift_months;
        let days = days_from_civil(months.div_euclid(12), (months.rem_euclid(12) + 1) as u32, 1)
            + (fields.day - 1)
            + fields.shift_days;
        let current = (days + 4).rem_euclid(7);
        let skip = i64::from(ordinal > 0 && current != wanted);
        fields.shift_days += (wanted - current).rem_euclid(7) + 7 * (ordinal - skip);
    }
    finish(fields, offset_at)
}

/// `touch -t`의 꼴: `[[CC]YY]MMDDhhmm[.ss]`. 현지 시각이다.
pub fn parse_stamp(text: &str, now: Moment, offset_at: &dyn Fn(i64) -> i32) -> Option<Moment> {
    let (main, seconds) = text.split_once('.').unwrap_or((text, "0"));
    if !digits(main) || !digits(seconds) || seconds.len() > 2 {
        return None;
    }
    let number = |range: std::ops::Range<usize>| main[range].parse::<i64>().ok();
    let this_year = DateTime::new(
        now.0,
        Zone {
            offset_seconds: offset_at(now.0),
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
        Fields {
            year,
            month,
            day,
            hour,
            minute,
            second,
            nanos: 0,
            offset: None,
            extra_seconds: 0,
            shift_months: 0,
            shift_days: 0,
        },
        offset_at,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2024-03-05 12:00:00 KST.
    const NOW: Moment = (1_709_607_600, 0);

    fn kst(_: i64) -> i32 {
        9 * 3600
    }

    fn read(text: &str) -> Option<i64> {
        parse(text, NOW, &kst).map(|(seconds, _)| seconds)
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
        assert_eq!(parse("@5.25", NOW, &kst), Some((5, 250_000_000)));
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
