//! systemd의 달력 표현 (`OnCalendar=`): `Mon..Fri *-*-* 09:00:00`, `daily`, `*:0/15`.
//!
//! 언제 다음 차례가 오는지를 계산한다. 달의 끝에서 세는 날(`~`)과 `UTC` 말고의 시간대 이름은 모른다.

use zacosh_kernel::domain::calendar::{DateTime, Zone, days_from_civil};

/// 한 칸에 올 수 있는 값들: 시작, 끝, 걸음 (걸음이 0이면 시작 하나뿐).
type Range = (u32, u32, u32);

/// 한 칸 (년, 월, 일, 시, 분, 초). 비어 있으면 어느 값이든 된다.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Field(Vec<Range>);

impl Field {
    fn has(&self, value: u32) -> bool {
        self.0.is_empty()
            || self.0.iter().any(|(start, end, step)| match step {
                0 => value == *start,
                step => value >= *start && value <= *end && (value - start).is_multiple_of(*step),
            })
    }

    /// `text`를 읽는다. 값은 `least`와 `most` 사이여야 한다.
    fn parse(text: &str, least: u32, most: u32) -> Option<Self> {
        if text == "*" {
            return Some(Self::default());
        }
        let mut ranges = Vec::new();
        for part in text.split(',') {
            let (span, step) = match part.split_once('/') {
                Some((span, step)) => (
                    span,
                    Some(step.parse::<u32>().ok().filter(|step| *step > 0)?),
                ),
                None => (part, None),
            };
            let number = |text: &str| {
                // 초에는 소수점 아래가 붙을 수 있다. 버린다.
                let whole = text.split_once('.').map_or(text, |(whole, _)| whole);
                whole
                    .parse::<u32>()
                    .ok()
                    .filter(|value| (least..=most).contains(value))
            };
            let range = match (span, span.split_once("..")) {
                ("*", _) => (least, most, step.unwrap_or(1)),
                (_, Some((start, end))) => {
                    let (start, end) = (number(start)?, number(end)?);
                    if start > end {
                        return None;
                    }
                    (start, end, step.unwrap_or(1))
                }
                (single, None) => match step {
                    // `5/10`: 5부터 10씩.
                    Some(step) => (number(single)?, most, step),
                    None => (number(single)?, 0, 0),
                },
            };
            ranges.push(range);
        }
        Some(Self(ranges))
    }
}

/// 달력 표현 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Calendar {
    /// 되는 요일들 (비트 0이 일요일). 다 켜져 있으면 어느 요일이든 된다.
    weekdays: u8,
    year: Field,
    month: Field,
    day: Field,
    hour: Field,
    minute: Field,
    second: Field,
    /// 현지 시각이 아니라 UTC로 본다.
    utc: bool,
}

const EVERY_DAY: u8 = 0x7f;

fn weekday(text: &str) -> Option<u32> {
    const NAMES: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
    let lower = text.to_ascii_lowercase();
    NAMES
        .iter()
        .position(|name| {
            lower == *name
                || (lower.len() > 3 && lower.starts_with(name) && is_weekday_name(&lower))
        })
        .map(|index| index as u32)
}

fn is_weekday_name(lower: &str) -> bool {
    matches!(
        lower,
        "sunday" | "monday" | "tuesday" | "wednesday" | "thursday" | "friday" | "saturday"
    )
}

/// 요일 칸: `Mon`, `Mon,Fri`, `Mon..Fri`. 요일이 아니면 `None`이다.
fn weekdays(text: &str) -> Option<u8> {
    let mut mask = 0u8;
    for part in text.trim_end_matches(',').split(',') {
        match part.split_once("..").or_else(|| part.split_once('-')) {
            Some((start, end)) => {
                let (start, end) = (weekday(start)?, weekday(end)?);
                // 월요일부터 세어 `Fri..Mon`처럼 주말을 넘는 것도 받는다.
                let mut at = start;
                loop {
                    mask |= 1 << at;
                    if at == end {
                        break;
                    }
                    at = (at + 1) % 7;
                }
            }
            None => mask |= 1 << weekday(part)?,
        }
    }
    (mask != 0).then_some(mask)
}

impl Calendar {
    /// 달력 표현을 읽는다. 읽을 수 없으면 `None`이다.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let short = match text.to_ascii_lowercase().as_str() {
            "minutely" => Some("*-*-* *:*:00"),
            "hourly" => Some("*-*-* *:00:00"),
            "daily" | "midnight" => Some("*-*-* 00:00:00"),
            "weekly" => Some("Mon *-*-* 00:00:00"),
            "monthly" => Some("*-*-01 00:00:00"),
            "quarterly" => Some("*-01,04,07,10-01 00:00:00"),
            "semiannually" | "semi-annually" => Some("*-01,07-01 00:00:00"),
            "yearly" | "annually" => Some("*-01-01 00:00:00"),
            _ => None,
        };
        let mut words: Vec<&str> = short.unwrap_or(text).split_whitespace().collect();
        if words.is_empty() || text.contains('~') {
            return None;
        }
        let utc = match words.last() {
            Some(zone) if zone.eq_ignore_ascii_case("UTC") => {
                words.pop();
                true
            }
            _ => false,
        };
        let mut calendar = Self {
            weekdays: EVERY_DAY,
            year: Field::default(),
            month: Field::default(),
            day: Field::default(),
            hour: Field(vec![(0, 0, 0)]),
            minute: Field(vec![(0, 0, 0)]),
            second: Field(vec![(0, 0, 0)]),
            utc,
        };
        let mut words = words.into_iter().peekable();
        if let Some(mask) = words.peek().and_then(|word| weekdays(word)) {
            calendar.weekdays = mask;
            words.next();
        }
        let mut dated = false;
        if let Some(word) = words.peek().filter(|word| !word.contains(':')) {
            let parts: Vec<&str> = word.split('-').collect();
            let (year, month, day) = match parts.as_slice() {
                [year, month, day] => (*year, *month, *day),
                [month, day] => ("*", *month, *day),
                _ => return None,
            };
            calendar.year = Field::parse(year, 1970, 2199)?;
            calendar.month = Field::parse(month, 1, 12)?;
            calendar.day = Field::parse(day, 1, 31)?;
            dated = true;
            words.next();
        }
        if let Some(word) = words.next() {
            let parts: Vec<&str> = word.split(':').collect();
            let (hour, minute, second) = match parts.as_slice() {
                [hour, minute, second] => (*hour, *minute, *second),
                [hour, minute] => (*hour, *minute, "0"),
                _ => return None,
            };
            calendar.hour = Field::parse(hour, 0, 23)?;
            calendar.minute = Field::parse(minute, 0, 59)?;
            calendar.second = Field::parse(second, 0, 59)?;
        } else if !dated && calendar.weekdays == EVERY_DAY {
            return None;
        }
        words.next().is_none().then_some(calendar)
    }

    /// `after`(유닉스 시간)보다 뒤에 오는 첫 차례. `zone`은 그때의 현지 시간대를 알려 준다.
    /// 몇 해 안에 차례가 없으면 `None`이다.
    pub fn next(&self, after: i64, zone: &dyn Fn(i64) -> Zone) -> Option<i64> {
        let zone_at = |epoch: i64| {
            if self.utc {
                Zone::default()
            } else {
                zone(epoch)
            }
        };
        let start = DateTime::new(after + 1, zone_at(after + 1));
        let first_day = days_from_civil(start.year, start.month, start.day);
        // 2월 29일처럼 드문 날도 여덟 해 안에는 온다.
        for day in first_day..first_day + 366 * 8 + 2 {
            // 그날 낮 12시로 그날의 날짜와 시간대를 안다 (서머타임이 바뀌는 날에도 날짜는 맞다).
            let noon = day * 86_400 + 43_200;
            let date = DateTime::new(noon, Zone::default());
            if !self.year.has(u32::try_from(date.year).ok()?)
                || !self.month.has(date.month)
                || !self.day.has(date.day)
                || self.weekdays & (1 << date.weekday) == 0
            {
                continue;
            }
            let offset = i64::from(zone_at(noon).offset_seconds);
            let floor = if day == first_day {
                (start.hour, start.minute, start.second)
            } else {
                (0, 0, 0)
            };
            for hour in (floor.0..24).filter(|hour| self.hour.has(*hour)) {
                let least = if hour == floor.0 { floor.1 } else { 0 };
                for minute in (least..60).filter(|minute| self.minute.has(*minute)) {
                    let least = if hour == floor.0 && minute == floor.1 {
                        floor.2
                    } else {
                        0
                    };
                    if let Some(second) = (least..60).find(|second| self.second.has(*second)) {
                        let local = day * 86_400 + i64::from(hour * 3600 + minute * 60 + second);
                        // 서머타임이 바뀌는 날에는 그 시각의 시간대가 낮 12시의 것과 다를 수 있다.
                        let mut epoch = local - offset;
                        let exact = i64::from(zone_at(epoch).offset_seconds);
                        if exact != offset {
                            epoch = local - exact;
                        }
                        if epoch > after {
                            return Some(epoch);
                        }
                    }
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(_: i64) -> Zone {
        Zone::default()
    }

    fn at(year: i64, month: u32, day: u32, hour: i64, minute: i64, second: i64) -> i64 {
        days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second
    }

    fn next(text: &str, after: i64) -> Option<i64> {
        Calendar::parse(text)?.next(after, &utc)
    }

    #[test]
    fn the_short_words_mean_what_systemd_says() {
        // 2026-12-31은 목요일이다.
        let now = at(2026, 12, 31, 9, 30, 15);
        assert_eq!(next("minutely", now), Some(at(2026, 12, 31, 9, 31, 0)));
        assert_eq!(next("hourly", now), Some(at(2026, 12, 31, 10, 0, 0)));
        assert_eq!(next("daily", now), Some(at(2027, 1, 1, 0, 0, 0)));
        assert_eq!(next("weekly", now), Some(at(2027, 1, 4, 0, 0, 0)));
        assert_eq!(next("monthly", now), Some(at(2027, 1, 1, 0, 0, 0)));
        assert_eq!(next("quarterly", now), Some(at(2027, 1, 1, 0, 0, 0)));
        assert_eq!(
            next("yearly", at(2027, 1, 1, 0, 0, 0)),
            Some(at(2028, 1, 1, 0, 0, 0))
        );
    }

    #[test]
    fn dates_times_weekdays_lists_ranges_and_steps_are_read() {
        let now = at(2026, 12, 31, 9, 30, 15);
        assert_eq!(next("*-*-* 02:00:00", now), Some(at(2027, 1, 1, 2, 0, 0)));
        assert_eq!(next("09:45", now), Some(at(2026, 12, 31, 9, 45, 0)));
        assert_eq!(next("*:0/15", now), Some(at(2026, 12, 31, 9, 45, 0)));
        assert_eq!(next("*:*:0/20", now), Some(at(2026, 12, 31, 9, 30, 20)));
        assert_eq!(
            next("Mon..Fri 18:00", now),
            Some(at(2026, 12, 31, 18, 0, 0))
        );
        assert_eq!(next("Sat,Sun 18:00", now), Some(at(2027, 1, 2, 18, 0, 0)));
        assert_eq!(next("Fri", now), Some(at(2027, 1, 1, 0, 0, 0)));
        assert_eq!(next("2027-03-01", now), Some(at(2027, 3, 1, 0, 0, 0)));
        assert_eq!(next("02-29 12:00", now), Some(at(2028, 2, 29, 12, 0, 0)));
        assert_eq!(
            next("*-*-1,15 06:30:00", now),
            Some(at(2027, 1, 1, 6, 30, 0))
        );
        assert_eq!(
            next("*-*-* 8..10:00", now),
            Some(at(2026, 12, 31, 10, 0, 0))
        );
        assert_eq!(
            next("Mon *-*-* 00:00:00 UTC", now),
            Some(at(2027, 1, 4, 0, 0, 0))
        );
        // 지금과 꼭 같은 때는 다음 차례가 아니다.
        assert_eq!(next("09:30:15", now), Some(at(2027, 1, 1, 9, 30, 15)));
    }

    #[test]
    fn the_local_zone_moves_the_time() {
        let seoul = |_: i64| Zone {
            offset_seconds: 9 * 3600,
            name: "KST".to_string(),
        };
        let now = at(2026, 12, 31, 0, 30, 0);
        // 서울의 09:30. 서울의 12:00은 UTC의 03:00이다.
        let calendar = Calendar::parse("12:00").unwrap();
        assert_eq!(calendar.next(now, &seoul), Some(at(2026, 12, 31, 3, 0, 0)));
        let calendar = Calendar::parse("12:00 UTC").unwrap();
        assert_eq!(calendar.next(now, &seoul), Some(at(2026, 12, 31, 12, 0, 0)));
    }

    #[test]
    fn what_cannot_be_read_is_refused_and_a_past_date_never_comes() {
        for text in [
            "",
            "sometimes",
            "25:00",
            "*-13-01",
            "*-*-32",
            "Mon..Fri..Sun 10:00",
            "*-*~1",
            "10:00 Asia/Seoul",
            "5..1:00",
            "*:0/0",
            "1-2-3-4",
        ] {
            assert!(
                Calendar::parse(text).is_none(),
                "{text:?} should not be read"
            );
        }
        assert_eq!(next("2020-01-01", at(2026, 1, 1, 0, 0, 0)), None);
    }
}
