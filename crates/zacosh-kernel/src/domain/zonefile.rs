//! 시간대 파일(TZif)을 읽는다: `/usr/share/zoneinfo/Europe/Berlin` 같은 파일에서 어느 시각의 UTC와의
//! 차이와 약어를 찾는다.
//!
//! 파일에 적힌 바뀌는 때를 쓰고, 마지막으로 바뀐 때보다 뒤의 시각에는 파일 끝의 POSIX `TZ` 글
//! (`CET-1CEST,M3.5.0,M10.5.0/3`)의 규칙을 쓴다.

use super::calendar::{DateTime, Zone, days_from_civil, is_leap};

/// 시간대 자료가 놓이는 곳.
pub const ZONES: &str = "/usr/share/zoneinfo";

/// `TZ`에 적힌 이름이 가리키는 시간대 파일의 경로. 파일 이름으로 쓸 수 없는 글이면 `None`이다.
fn path_of(name: &str) -> Option<String> {
    let plain = |part: &str| {
        !part.is_empty()
            && !part.starts_with('.')
            && part.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'+' | b'.')
            })
    };
    // Windows의 장치 이름(`NUL`, `CON`, `COM1`)은 폴더 안에 적어도 장치를 연다.
    let device = |part: &str| {
        let stem = part.split('.').next().unwrap_or(part).to_ascii_uppercase();
        matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.ends_with(|c: char| c.is_ascii_digit()))
    };
    let relative = name.strip_prefix('/');
    let parts = relative.unwrap_or(name);
    if name.len() > 255 || !parts.split('/').all(|part| plain(part) && !device(part)) {
        return None;
    }
    Some(match relative {
        Some(_) => name.to_string(),
        None => format!("{ZONES}/{name}"),
    })
}

/// 시간의 한 종류: UTC와의 차이(초), 일광 절약 시간인가, 약어.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Kind {
    offset: i32,
    daylight: bool,
    name: String,
}

/// 바뀌는 날: `M달.주.요일`, `J날`(1~365, 2월 29일은 세지 않는다), `날`(0~365, 2월 29일도 센다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Day {
    Week { month: u32, week: u32, weekday: u32 },
    Julian(u32),
    Counted(u32),
}

/// 바뀌는 날과 그날의 시각(`/시각`, 초).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Turn {
    day: Day,
    seconds: i64,
}

/// 파일 끝의 `TZ` 글이 말하는 규칙.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Rule {
    standard: Kind,
    /// 일광 절약 시간과 그것이 시작하는 때, 끝나는 때.
    daylight: Option<(Kind, Turn, Turn)>,
}

/// 읽어 들인 시간대 파일.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneFile {
    /// 바뀌는 때(UTC 초)와 그때부터의 시간 종류. 시각 순이다.
    transitions: Vec<(i64, usize)>,
    kinds: Vec<Kind>,
    rule: Option<Rule>,
    /// 파일이 아니라 `TZ`에 적은 규칙(`KST-9`)에서 왔는가.
    written: bool,
}

/// 헤더에 적힌 개수들.
struct Counts {
    utc: usize,
    standard: usize,
    leap: usize,
    time: usize,
    kind: usize,
    characters: usize,
}

impl Counts {
    fn read(header: &[u8]) -> Option<Self> {
        if header.len() < 44 || &header[..4] != b"TZif" {
            return None;
        }
        let number = |at: usize| {
            let bytes: [u8; 4] = header[at..at + 4].try_into().ok()?;
            usize::try_from(u32::from_be_bytes(bytes)).ok()
        };
        Some(Self {
            utc: number(20)?,
            standard: number(24)?,
            leap: number(28)?,
            time: number(32)?,
            kind: number(36)?,
            characters: number(40)?,
        })
    }

    /// 헤더 뒤의 자료 길이. `wide`면 시각이 8바이트다.
    fn length(&self, wide: bool) -> Option<usize> {
        let time = if wide { 8 } else { 4 };
        self.time
            .checked_mul(time + 1)?
            .checked_add(self.kind.checked_mul(6)?)?
            .checked_add(self.characters)?
            .checked_add(self.leap.checked_mul(time + 4)?)?
            .checked_add(self.standard)?
            .checked_add(self.utc)
    }
}

impl ZoneFile {
    /// 파일의 내용을 읽는다. 시간대 파일이 아니거나 깨졌으면 `None`이다.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let first = Counts::read(bytes)?;
        let version = bytes[4];
        let (counts, data, wide, rest) = if version >= b'2' {
            // 2판부터는 8바이트 시각으로 적은 둘째 묶음이 뒤따른다. 그것을 쓴다.
            let second = bytes.get(44 + first.length(false)?..)?;
            let counts = Counts::read(second)?;
            let length = counts.length(true)?;
            let data = second.get(44..44 + length)?;
            (counts, data, true, second.get(44 + length..))
        } else {
            let length = first.length(false)?;
            (first, bytes.get(44..44 + length)?, false, None)
        };
        if counts.kind == 0 {
            return None;
        }
        let width = if wide { 8 } else { 4 };
        let (times, data) = data.split_at(counts.time * width);
        let (indexes, data) = data.split_at(counts.time);
        let (kinds, data) = data.split_at(counts.kind * 6);
        let names = &data[..counts.characters];
        let kinds: Vec<Kind> = kinds
            .as_chunks::<6>()
            .0
            .iter()
            .map(|kind| {
                let start = usize::from(kind[5]).min(names.len());
                let end = names[start..]
                    .iter()
                    .position(|byte| *byte == 0)
                    .map_or(names.len(), |at| start + at);
                Kind {
                    offset: i32::from_be_bytes([kind[0], kind[1], kind[2], kind[3]]),
                    daylight: kind[4] != 0,
                    // 약어는 영문자, 숫자, `+`, `-`다. 그 밖의 바이트(제어 문자)는 화면에 내지 않는다.
                    name: names[start..end]
                        .iter()
                        .map(|byte| match byte {
                            b'+' | b'-' => char::from(*byte),
                            byte if byte.is_ascii_alphanumeric() => char::from(*byte),
                            _ => '?',
                        })
                        .collect(),
                }
            })
            .collect();
        let mut transitions = Vec::with_capacity(counts.time);
        for (time, index) in times.chunks_exact(width).zip(indexes) {
            let at = if wide {
                i64::from_be_bytes(time.try_into().ok()?)
            } else {
                i64::from(i32::from_be_bytes(time.try_into().ok()?))
            };
            let index = usize::from(*index);
            if index >= kinds.len() {
                return None;
            }
            transitions.push((at, index));
        }
        // 끝의 글: 줄바꿈 둘 사이에 있다.
        let rule = rest
            .and_then(|rest| rest.strip_prefix(b"\n"))
            .and_then(|rest| rest.split(|byte| *byte == b'\n').next())
            .and_then(|text| std::str::from_utf8(text).ok())
            .and_then(rule);
        Some(Self {
            transitions,
            kinds,
            rule,
            written: false,
        })
    }

    /// POSIX의 `TZ` 글에 규칙이 적혀 있으면(`CET-1CEST,M3.5.0,M10.5.0/3`, `KST-9`) 그것으로 만든다.
    pub fn from_posix(text: &str) -> Option<Self> {
        let rule = rule(text.strip_prefix(':').unwrap_or(text))?;
        Some(Self {
            transitions: Vec::new(),
            kinds: vec![rule.standard.clone()],
            rule: Some(rule),
            written: true,
        })
    }

    /// UTC. `TZ`가 비었을 때의 시간대다.
    pub fn utc() -> Self {
        Self::fixed(Rule {
            standard: Kind {
                offset: 0,
                daylight: false,
                name: "UTC".to_string(),
            },
            daylight: None,
        })
    }

    fn fixed(rule: Rule) -> Self {
        Self {
            transitions: Vec::new(),
            kinds: vec![rule.standard.clone()],
            rule: Some(rule),
            written: true,
        }
    }

    /// 현지 시각을 적을 시간대: `tz`(`TZ`의 값)가 있으면 그것이 말하는 곳, 없으면 이 컴퓨터가 있는 곳이다.
    /// 시간대 자료에서 찾지 못하면 `None`이다: 부른 쪽이 Windows가 아는 시간대를 쓴다.
    ///
    /// `region`은 이 컴퓨터가 있는 곳의 이름(`Asia/Seoul`), `read`는 파일을 읽는 것, `listed`는 폴더에 그
    /// 이름이 대소문자까지 같게 있는가다.
    pub fn local(
        tz: Option<&str>,
        region: &dyn Fn() -> Option<String>,
        read: &dyn Fn(&str) -> Option<Vec<u8>>,
        listed: &dyn Fn(&str, &str) -> bool,
    ) -> Option<Self> {
        let Some(tz) = tz else {
            // Linux 프로그램이 보는 `/etc/localtime`과 같은 것을 본다: 놓아 둔 파일이 있으면 그것, 없으면
            // 시간대 자료에서 이 컴퓨터의 지역을 찾는다. 거기에는 옛 규칙과 제대로 된 약어가 있다.
            return read("/etc/localtime")
                .or_else(|| read(&format!("{ZONES}/{}", region()?)))
                .and_then(|bytes| Self::parse(&bytes));
        };
        // Windows는 대소문자를 가리지 않고 열지만, Linux에서 `asia/seoul`은 없는 파일이다.
        Self::from_variable(tz, &|path| {
            let bytes = read(path)?;
            let exact = path.strip_prefix(ZONES).is_none_or(|name| {
                let mut folder = ZONES.to_string();
                name.split('/').filter(|part| !part.is_empty()).all(|part| {
                    let found = listed(&folder, part);
                    folder = format!("{folder}/{part}");
                    found
                })
            });
            exact.then_some(bytes)
        })
    }

    /// `TZ` 변수의 값이 말하는 시간대를 glibc와 같은 차례로 찾는다: 비었으면 UTC, 다음은 시간대 자료의
    /// 파일(`Europe/Berlin`), 다음은 규칙을 적은 글(`CET-1CEST,M3.5.0,M10.5.0/3`)이다. 어느 것도 아니면
    /// UTC이고, 앞에 적힌 영문자가 약어로 남는다 (`Foo/Bar`는 `Foo`).
    ///
    /// `read`는 파일을 읽는다. 없으면 `None`을 돌려준다. 지역 이름인데 시간대 자료가 설치되어 있지 않으면
    /// `None`이다: 부른 쪽이 이 컴퓨터의 시간대를 쓴다.
    pub fn from_variable(tz: &str, read: &dyn Fn(&str) -> Option<Vec<u8>>) -> Option<Self> {
        let tz = tz.strip_prefix(':').unwrap_or(tz);
        if tz.is_empty() {
            return Some(Self::utc());
        }
        let found = path_of(tz)
            .and_then(|path| read(&path))
            .and_then(|bytes| Self::parse(&bytes));
        if found.is_some() {
            return found;
        }
        if tz.contains('/') && rule(tz).is_none() && read(&format!("{ZONES}/UTC")).is_none() {
            return None;
        }
        Some(Self::fixed(lenient_rule(tz)))
    }

    /// 그 시각(UTC 초)의 현지 시각을 셀 수 있는가. glibc는 규칙을 글로 받으면 UTC로 센 해부터 구하므로 그 해도
    /// C의 `struct tm`에 들어가야 한다. 파일에서 온 시간대는 현지의 해만 들어가면 된다.
    pub fn reaches(&self, epoch: i64) -> bool {
        let utc = Zone {
            offset_seconds: 0,
            name: String::new(),
        };
        !self.written || DateTime::new(epoch, utc).fits()
    }

    /// 그 시각(UTC 초)의 시간대.
    pub fn zone_at(&self, epoch: i64) -> Zone {
        let kind = self.kind_at(epoch);
        Zone {
            offset_seconds: kind.offset,
            name: kind.name.clone(),
        }
    }

    /// 그 시각(UTC 초)이 일광 절약 시간인가.
    pub fn daylight_at(&self, epoch: i64) -> bool {
        self.kind_at(epoch).daylight
    }

    fn kind_at(&self, epoch: i64) -> &Kind {
        let after = self.transitions.partition_point(|(at, _)| *at <= epoch);
        // 마지막으로 바뀐 때보다 뒤다: 끝의 글이 있으면 그 규칙을 쓴다.
        if after == self.transitions.len()
            && let Some(rule) = &self.rule
        {
            return rule.at(epoch);
        }
        match after {
            // 처음 바뀐 때보다 앞이다: 첫 표준 시간(없으면 첫 종류)이다.
            0 => self
                .kinds
                .iter()
                .find(|kind| !kind.daylight)
                .unwrap_or(&self.kinds[0]),
            after => &self.kinds[self.transitions[after - 1].1],
        }
    }
}

impl Rule {
    fn at(&self, epoch: i64) -> &Kind {
        let Some((daylight, start, end)) = &self.daylight else {
            return &self.standard;
        };
        // 그 시각이 든 해. 한 해의 두 때만 보면 된다: 남반구는 순서가 거꾸로다. glibc는 UTC로 센 해를 쓴다.
        let year = year_of(epoch);
        // glibc는 1970년보다 앞의 해에서도 바뀌는 때를 1970년부터 센다. 그래서 그때는 늘 표준시(남반구는
        // 늘 일광 절약 시간)다. 뒤의 해의 날수는 32비트로 세어, 넘치는 해(5881581년)부터는 엉뚱한 때가 된다.
        let days = days_from_civil(year, 1, 1);
        let counted = i64::from(days.max(0) as i32);
        let astray = (days - counted).saturating_mul(86400);
        let begins = start
            .moment(year)
            .saturating_sub(astray)
            .saturating_sub(i64::from(self.standard.offset));
        let ends = end
            .moment(year)
            .saturating_sub(astray)
            .saturating_sub(i64::from(daylight.offset));
        let inside = if begins < ends {
            begins <= epoch && epoch < ends
        } else {
            !(ends <= epoch && epoch < begins)
        };
        if inside { daylight } else { &self.standard }
    }
}

impl Turn {
    /// 그 해에 이 때가 오는 시각을, 그곳의 시계로 읽은 값을 UTC인 것처럼 센 초.
    fn moment(&self, year: i64) -> i64 {
        let days = match self.day {
            Day::Week {
                month,
                week,
                weekday,
            } => {
                let first = days_from_civil(year, month, 1);
                // 1970-01-01은 목요일(4)이다.
                let first_weekday = (first + 4).rem_euclid(7);
                let mut day = 1
                    + (i64::from(weekday) - first_weekday).rem_euclid(7)
                    + 7 * (i64::from(week) - 1);
                let length = match month {
                    2 if is_leap(year) => 29,
                    2 => 28,
                    4 | 6 | 9 | 11 => 30,
                    _ => 31,
                };
                while day > length {
                    day -= 7;
                }
                first + day - 1
            }
            // 60번째 날은 늘 3월 1일이다.
            Day::Julian(day) => {
                days_from_civil(year, 1, 1) + i64::from(day) - 1
                    + i64::from(is_leap(year) && day >= 60)
            }
            Day::Counted(day) => days_from_civil(year, 1, 1) + i64::from(day),
        };
        // 아주 먼 해에서도 넘치지 않게 한다.
        days.saturating_mul(86400).saturating_add(self.seconds)
    }
}

fn year_of(epoch: i64) -> i64 {
    // 날수에서 해를 구한다 (그레고리력의 400년 주기).
    let days = epoch.div_euclid(86400) + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    // 3월에 시작하는 해다. 1월과 2월은 다음 해다.
    year_of_era + era * 400 + i64::from(day_of_year >= 306)
}

/// `CET-1CEST,M3.5.0,M10.5.0/3` 같은 글을 읽는다. 일광 절약 시간의 이름만 있고 때가 없으면 glibc처럼
/// 미국의 규칙(`M3.2.0,M11.1.0`)을 쓴다.
fn rule(text: &str) -> Option<Rule> {
    let (name, rest) = label(text)?;
    let (offset, rest) = clock(rest)?;
    let standard = Kind {
        offset: i32::try_from(-offset).ok()?,
        daylight: false,
        name,
    };
    if rest.is_empty() {
        return Some(Rule {
            standard,
            daylight: None,
        });
    }
    let (name, rest) = label(rest)?;
    // 차이를 적지 않으면 표준 시간보다 한 시간 빠르다.
    let (offset, rest) = match clock(rest) {
        Some((offset, rest)) => (i32::try_from(-offset).ok()?, rest),
        None => (standard.offset + 3600, rest),
    };
    let daylight = Kind {
        offset,
        daylight: true,
        name,
    };
    let (start, end) = if rest.is_empty() {
        (turn("M3.2.0")?, turn("M11.1.0")?)
    } else {
        let mut parts = rest.strip_prefix(',')?.split(',');
        let turns = (turn(parts.next()?)?, turn(parts.next()?)?);
        if parts.next().is_some() {
            return None;
        }
        turns
    };
    Some(Rule {
        standard,
        daylight: Some((daylight, start, end)),
    })
}

/// `TZ`에 적힌 글을 glibc처럼 너그럽게 읽는다. 읽을 수 있는 데까지만 쓰고, 나머지는 버린다.
fn lenient_rule(text: &str) -> Rule {
    let kind = |offset: i64, daylight: bool, name: &str| Kind {
        offset: offset as i32,
        daylight,
        name: name.to_string(),
    };
    let only = |standard: Kind| Rule {
        standard,
        daylight: None,
    };
    let Some((name, rest)) = label(text) else {
        return only(kind(0, false, ""));
    };
    let Some((offset, rest)) = lenient_clock(rest) else {
        return only(kind(0, false, &name));
    };
    let standard = kind(-offset, false, &name);
    let Some((name, rest)) = label(rest) else {
        return only(standard);
    };
    // 차이를 적지 않으면 표준 시간보다 한 시간 빠르다.
    let (offset, rest) = lenient_clock(rest).unwrap_or((-i64::from(standard.offset) - 3600, rest));
    let daylight = kind(-offset, true, &name);
    let rest = rest.strip_prefix(',').unwrap_or(rest);
    let mut parts = rest.split(',');
    // 읽지 못한 때는 glibc에서 그해의 첫 순간으로 남는다. 앞의 것을 읽지 못하면 뒤의 것도 읽지 않는다.
    let unread = Turn {
        day: Day::Counted(0),
        seconds: 0,
    };
    let mut next = |american: &str| match parts.next() {
        None | Some("") => turn(american),
        Some(text) => turn(text),
    };
    let start = next("M3.2.0");
    let end = start.and_then(|_| next("M11.1.0"));
    Rule {
        standard,
        daylight: Some((daylight, start.unwrap_or(unread), end.unwrap_or(unread))),
    }
}

/// `[+-]시[:분[:초]]`를 glibc처럼 읽는다: 시는 24, 분과 초는 59를 넘으면 그 값으로 줄인다.
fn lenient_clock(text: &str) -> Option<(i64, &str)> {
    let (sign, mut rest) = match text.as_bytes().first()? {
        b'-' => (-1, &text[1..]),
        b'+' => (1, &text[1..]),
        _ => (1, text),
    };
    let mut seconds = 0;
    for (index, (scale, most)) in [(3600, 24), (60, 59), (1, 59)].into_iter().enumerate() {
        let part = match index {
            0 => rest,
            _ => match rest.strip_prefix(':') {
                Some(part) => part,
                None => break,
            },
        };
        let end = part
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(part.len());
        if end == 0 {
            if index == 0 {
                return None;
            }
            break;
        }
        seconds += part[..end].parse::<i64>().map_or(most, |n| n.min(most)) * scale;
        rest = &part[end..];
    }
    Some((sign * seconds, rest))
}

/// 약어: 영문자 셋 이상이거나 꺾쇠로 싼 것(`<+0530>`).
fn label(text: &str) -> Option<(String, &str)> {
    if let Some(rest) = text.strip_prefix('<') {
        let (name, rest) = rest.split_once('>')?;
        return Some((name.to_string(), rest));
    }
    let end = text
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(text.len());
    (end >= 3).then(|| (text[..end].to_string(), &text[end..]))
}

/// `[+-]시[:분[:초]]`를 초로 읽는다.
fn clock(text: &str) -> Option<(i64, &str)> {
    let (sign, body) = match text.as_bytes().first()? {
        b'-' => (-1, &text[1..]),
        b'+' => (1, &text[1..]),
        _ => (1, text),
    };
    let end = body
        .find(|c: char| !(c.is_ascii_digit() || c == ':'))
        .unwrap_or(body.len());
    if end == 0 {
        return None;
    }
    let mut seconds = 0;
    // 시는 167까지 쓸 수 있다. 터무니없이 큰 수는 받지 않는다.
    for (part, scale) in body[..end].split(':').zip([3600, 60, 1]) {
        seconds += part.parse::<i64>().ok().filter(|n| *n < 1000)? * scale;
    }
    Some((sign * seconds, &body[end..]))
}

fn turn(text: &str) -> Option<Turn> {
    let (date, time) = match text.split_once('/') {
        Some((date, time)) => (date, Some(time)),
        None => (text, None),
    };
    let day = if let Some(weeks) = date.strip_prefix('M') {
        let mut numbers = weeks.split('.');
        let mut number = |range: std::ops::RangeInclusive<u32>| {
            numbers
                .next()?
                .parse::<u32>()
                .ok()
                .filter(|n| range.contains(n))
        };
        let day = Day::Week {
            month: number(1..=12)?,
            week: number(1..=5)?,
            weekday: number(0..=6)?,
        };
        if numbers.next().is_some() {
            return None;
        }
        day
    } else if let Some(day) = date.strip_prefix('J') {
        Day::Julian(day.parse().ok().filter(|day| (1..=365).contains(day))?)
    } else {
        // 부호나 빈 글을 수로 읽지 않는다.
        if date.is_empty() || !date.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Day::Counted(date.parse().ok().filter(|day| (0..=365).contains(day))?)
    };
    let seconds = match time {
        Some(time) => match clock(time)? {
            (seconds, "") => seconds,
            _ => return None,
        },
        None => 7200,
    };
    Some(Turn { day, seconds })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::calendar::zone_file;

    /// 1판과 2판의 묶음을 갖춘 파일을 만든다.
    fn file(transitions: &[(i64, u8)], kinds: &[(i32, bool, &str)], footer: &str) -> Vec<u8> {
        let mut names = Vec::new();
        let mut table = Vec::new();
        for (offset, daylight, name) in kinds {
            table.extend(offset.to_be_bytes());
            table.push(u8::from(*daylight));
            table.push(names.len() as u8);
            names.extend(name.as_bytes());
            names.push(0);
        }
        let header = |version: u8, times: usize| {
            let mut header = b"TZif".to_vec();
            header.push(version);
            header.extend([0; 15]);
            for count in [0, 0, 0, times, kinds.len(), names.len()] {
                header.extend((count as u32).to_be_bytes());
            }
            header
        };
        // 1판의 묶음: 바뀌는 때 없이 종류만 적는다.
        let mut bytes = header(b'2', 0);
        bytes.extend(&table);
        bytes.extend(&names);
        bytes.extend(header(b'2', transitions.len()));
        for (at, _) in transitions {
            bytes.extend(at.to_be_bytes());
        }
        bytes.extend(transitions.iter().map(|(_, index)| *index));
        bytes.extend(&table);
        bytes.extend(&names);
        bytes.extend(format!("\n{footer}\n").as_bytes());
        bytes
    }

    fn shown(zone: Zone) -> (i32, String) {
        (zone.offset_seconds, zone.name)
    }

    #[test]
    fn the_times_in_the_file_decide_up_to_the_last_one() {
        // 서울: 1954년에 +0830, 1961년에 +09.
        let seoul = ZoneFile::parse(&file(
            &[(-498_128_400, 1), (-264_932_100, 2)],
            &[
                (30472, false, "LMT"),
                (30600, false, "KST"),
                (32400, false, "KST"),
            ],
            "KST-9",
        ))
        .unwrap();
        assert_eq!(shown(seoul.zone_at(-1_000_000_000)), (30472, "LMT".into()));
        assert_eq!(shown(seoul.zone_at(-400_000_000)), (30600, "KST".into()));
        assert_eq!(shown(seoul.zone_at(1_800_000_000)), (32400, "KST".into()));
    }

    /// 기댓값은 glibc 2.28의 `date`가 내는 것이다.
    #[test]
    fn rules_before_1970_follow_glibc() {
        let name = |tz: &str, epoch| {
            let zone = ZoneFile::from_variable(tz, &|_| None).unwrap();
            zone.zone_at(epoch).name
        };
        // 1960-06-01과 1960-12-01.
        for epoch in [-302_490_000, -286_678_800] {
            assert_eq!(name("CET-1CEST,M3.5.0,M10.5.0/3", epoch), "CET");
            assert_eq!(name("AEST-10AEDT,M10.1.0,M4.1.0/3", epoch), "AEDT");
        }
    }

    #[test]
    fn rules_in_very_far_years_follow_glibc() {
        let north = ZoneFile::from_posix("EST5EDT,M3.2.0,M11.1.0").unwrap();
        let south = ZoneFile::from_posix("AEST-10AEDT,M10.1.0,M4.1.0/3").unwrap();
        let july = |year| days_from_civil(year, 7, 1) * 86400;
        assert!(north.daylight_at(july(5_881_579)) && !south.daylight_at(july(5_881_579)));
        assert!(!north.daylight_at(july(5_881_581)) && south.daylight_at(july(5_881_581)));
    }

    #[test]
    fn the_rule_at_the_end_decides_after_the_last_time() {
        let berlin = ZoneFile::parse(&file(
            &[(828_234_000, 1)],
            &[(3600, false, "CET"), (7200, true, "CEST")],
            "CET-1CEST,M3.5.0,M10.5.0/3",
        ))
        .unwrap();
        // 2026-01-15, 2026-07-01 (UTC 정오).
        assert_eq!(shown(berlin.zone_at(1_768_478_400)), (3600, "CET".into()));
        assert_eq!(shown(berlin.zone_at(1_782_907_200)), (7200, "CEST".into()));
        // 2026-03-29 01:00 UTC에 바뀐다.
        assert_eq!(
            shown(berlin.zone_at(1_774_746_000 - 1)),
            (3600, "CET".into())
        );
        assert_eq!(shown(berlin.zone_at(1_774_746_000)), (7200, "CEST".into()));
        // 2026-10-25 01:00 UTC에 돌아온다.
        assert_eq!(
            shown(berlin.zone_at(1_792_890_000 - 1)),
            (7200, "CEST".into())
        );
        assert_eq!(shown(berlin.zone_at(1_792_890_000)), (3600, "CET".into()));
    }

    #[test]
    fn the_south_has_summer_over_the_new_year() {
        let sydney = ZoneFile::parse(&file(
            &[(0, 0)],
            &[(36000, false, "AEST"), (39600, true, "AEDT")],
            "AEST-10AEDT,M10.1.0,M4.1.0/3",
        ))
        .unwrap();
        // 2026-01-01과 2026-12-31은 여름, 2026-07-01은 겨울이다.
        assert_eq!(shown(sydney.zone_at(1_767_225_600)), (39600, "AEDT".into()));
        assert_eq!(shown(sydney.zone_at(1_798_675_200)), (39600, "AEDT".into()));
        assert_eq!(shown(sydney.zone_at(1_782_907_200)), (36000, "AEST".into()));
    }

    #[test]
    fn names_in_brackets_and_minutes_are_read() {
        let india = rule("<+0530>-5:30").unwrap();
        assert_eq!(
            (india.standard.offset, india.standard.name.as_str()),
            (19800, "+0530")
        );
        let newfoundland = rule("NST3:30NDT,M3.2.0,M11.1.0").unwrap();
        assert_eq!(newfoundland.standard.offset, -12600);
        assert_eq!(newfoundland.daylight.unwrap().0.offset, -9000);
        // `J날`은 2월 29일을 세지 않고, `날`은 0부터 세며 2월 29일도 센다.
        let at = |text: &str, year: i64, month: u32, day: u32, hour: i64| {
            let zone = ZoneFile::from_posix(text).unwrap();
            // 표준 시간이 UTC보다 다섯 시간 앞선 곳의 시계로 읽은 시각이다.
            let epoch = days_from_civil(year, month, day) * 86400 + hour * 3600 - 5 * 3600;
            zone.daylight_at(epoch)
        };
        let julian = "AAA-5BBB,J60,J300";
        assert!(!at(julian, 2024, 3, 1, 1) && at(julian, 2024, 3, 1, 3));
        assert!(!at(julian, 2023, 3, 1, 1) && at(julian, 2023, 3, 1, 3));
        assert!(at(julian, 2026, 6, 1, 12) && !at(julian, 2026, 1, 15, 12));
        let counted = "AAA-5BBB,59,299";
        assert!(at(counted, 2024, 3, 1, 1) && !at(counted, 2024, 2, 29, 1));
        assert!(!at(counted, 2023, 3, 1, 1) && at(counted, 2023, 3, 1, 3));
        assert!(at("AAA-5BBB,J1/0,J365/18", 2026, 6, 1, 12));
        assert_eq!(rule("EST5EDT,J0,J300"), None);
        assert_eq!(rule("EST5EDT,J366,J300"), None);
        assert_eq!(rule("EST5EDT,366,300"), None);
        assert_eq!(rule("EST5EDT,+60,300"), None);
        assert_eq!(rule("EST5EDT,M3.2.0.1,M11.1.0"), None);
        // 때를 적지 않은 일광 절약 시간은 미국의 규칙이다.
        assert_eq!(rule("EST5EDT"), rule("EST5EDT,M3.2.0,M11.1.0"));
        // 터무니없이 큰 수.
        assert_eq!(rule("AAA9223372036854775807"), None);
        assert_eq!(rule("AAA1BBB,M3.2.0/9223372036854775807,M11.1.0"), None);
        let berlin = ZoneFile::from_posix("CET-1CEST,M3.5.0,M10.5.0/3").unwrap();
        assert_eq!(shown(berlin.zone_at(1_782_907_200)), (7200, "CEST".into()));
        assert_eq!(shown(berlin.zone_at(i64::MAX)), (3600, "CET".into()));
        assert_eq!(shown(berlin.zone_at(i64::MIN)), (3600, "CET".into()));
    }

    /// 기댓값은 모두 glibc 2.28이 내는 것이다. 여름은 2024-07-03, 겨울은 2024-01-01이다.
    #[test]
    fn the_tz_variable_is_read_as_glibc_does() {
        let seoul = file(&[], &[(32400, false, "KST")], "KST-9");
        let read = |path: &str| {
            matches!(
                path,
                "/usr/share/zoneinfo/Asia/Seoul" | "/usr/share/zoneinfo/UTC"
            )
            .then(|| seoul.clone())
        };
        let at = |tz: &str, epoch: i64| {
            let zone = ZoneFile::from_variable(tz, &read).unwrap().zone_at(epoch);
            (zone.offset_seconds, zone.name)
        };
        let is = |tz: &str, summer: (i32, &str), winter: (i32, &str)| {
            assert_eq!(at(tz, 1_720_000_000), (summer.0, summer.1.into()), "{tz}");
            assert_eq!(at(tz, 1_704_067_200), (winter.0, winter.1.into()), "{tz}");
        };
        for tz in [
            "Asia/Seoul",
            ":Asia/Seoul",
            "/usr/share/zoneinfo/Asia/Seoul",
        ] {
            is(tz, (32400, "KST"), (32400, "KST"));
        }
        is("", (0, "UTC"), (0, "UTC"));
        is(":", (0, "UTC"), (0, "UTC"));
        is("Foo/Bar", (0, "Foo"), (0, "Foo"));
        is("KST", (0, "KST"), (0, "KST"));
        is("KST-9 ", (32400, "KST"), (32400, "KST"));
        is("AB-9", (0, ""), (0, ""));
        is("../etc", (0, ""), (0, ""));
        is("KST-25", (86400, "KST"), (86400, "KST"));
        is("KST-24:59:59", (89999, "KST"), (89999, "KST"));
        is("EST5xxx", (-14400, "xxx"), (-18000, "EST"));
        is("EST5EDT,J60,J300", (-14400, "EDT"), (-18000, "EST"));
        is("EST5EDT,junk", (-14400, "EDT"), (-14400, "EDT"));
        // 시간대 자료가 없으면 지역 이름은 알 수 없다. 규칙을 적은 글은 그래도 안다.
        let nothing = |_: &str| None;
        assert_eq!(ZoneFile::from_variable("Asia/Seoul", &nothing), None);
        assert!(ZoneFile::from_variable("KST-9", &nothing).is_some());
        for name in ["NUL", "Asia/con.txt", "a//b", "Asia/../UTC", "a b"] {
            assert_eq!(path_of(name), None, "{name}");
        }
    }

    #[test]
    fn the_file_this_shell_writes_is_read_back() {
        let bytes = zone_file("PST8PDT,M3.2.0,M11.1.0", -28800);
        let zone = ZoneFile::parse(&bytes).unwrap();
        assert_eq!(shown(zone.zone_at(1_768_478_400)), (-28800, "PST".into()));
        assert_eq!(shown(zone.zone_at(1_782_907_200)), (-25200, "PDT".into()));
    }

    #[test]
    fn broken_files_are_refused() {
        assert_eq!(ZoneFile::parse(b""), None);
        assert_eq!(
            ZoneFile::parse(b"not a zone file at all, but long enough to hold a header"),
            None
        );
        let whole = file(&[(0, 1)], &[(0, false, "UTC"), (3600, true, "BST")], "UTC0");
        for length in 0..whole.len() - 6 {
            // 잘린 파일은 읽지 못하거나, 읽더라도 죽지 않는다.
            let _ = ZoneFile::parse(&whole[..length]);
        }
        // 없는 종류를 가리키는 때.
        assert_eq!(
            ZoneFile::parse(&file(&[(0, 5)], &[(0, false, "UTC")], "UTC0")),
            None
        );
    }

    #[test]
    fn a_written_rule_needs_the_utc_year_too() {
        // 한국에서는 아직 들어가는 해이지만 UTC로는 앞 해다.
        let (first, last) = (-67_768_040_609_740_800, 67_768_036_191_676_799);
        let mut zone = ZoneFile::from_posix("KST-9").unwrap();
        assert!(zone.reaches(first) && !zone.reaches(first - 1));
        assert!(zone.reaches(last) && !zone.reaches(last + 1));
        zone.written = false;
        assert!(zone.reaches(first - 1) && zone.reaches(last + 1));
    }
}
