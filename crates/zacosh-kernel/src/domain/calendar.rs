//! 달력 계산과 `strftime` 꼴의 날짜 형식 (`printf '%(%F %T)T'`).
//!
//! 이름과 기본 꼴은 C(POSIX) 로케일의 것이다: `%c`는 `Thu Jan  1 09:00:00 1970`, `%x`는 `01/01/70`.

const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// 시간대: UTC와의 차이(초)와 이름.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Zone {
    pub offset_seconds: i32,
    pub name: String,
}

/// 년월일 시분초로 나눈 시각.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DateTime {
    pub epoch: i64,
    pub year: i64,
    /// 1~12
    pub month: u32,
    /// 1~31
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// 0(일요일)~6
    pub weekday: u32,
    /// 그해의 몇째 날인가. 0부터 센다.
    pub year_day: u32,
    pub zone: Zone,
}

pub fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// 1970-01-01부터 센 날수를 (년, 월, 일)로 바꾼다.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_index + 2) / 5 + 1) as u32;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    } as u32;
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// (년, 월, 일)을 1970-01-01부터 센 날수로 바꾼다.
pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let month = i64::from(month);
    let day_of_year =
        (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// gnulib이 그 지시자에 받지 않는 `E`·`O` 수식어인가 (GNU date로 하나하나 확인했다).
fn refuses_modifier(modifier: Option<char>, conversion: char) -> bool {
    match modifier {
        Some('E') => "aAbBhdDeFgGHIjklmMNSUVWw".contains(conversion),
        Some('O') => "aAcDFqxXY".contains(conversion),
        _ => false,
    }
}

/// gnulib의 꼴로 연도(`digits`가 4)나 세기, 연도의 끝 두 자리(2)를 적는다. 부호도 폭에 든다.
fn year_field(
    value: u64,
    negative: bool,
    digits: usize,
    flag: Option<char>,
    width: Option<usize>,
) -> String {
    // `+`는 수가 제 자릿수를 넘거나 폭을 그보다 넓게 주었을 때만 부호를 적는다.
    let limit = if digits == 2 { 99 } else { 9999 };
    let plus = flag == Some('+') && (value > limit || width.is_some_and(|width| width > digits));
    let sign = match (negative, plus) {
        (true, _) => "-",
        (false, true) => "+",
        (false, false) => "",
    };
    let text = value.to_string();
    let missing = width
        .unwrap_or(digits)
        .saturating_sub(sign.len() + text.len());
    match flag {
        Some('-') => format!("{sign}{text}"),
        Some('_') => format!("{}{sign}{text}", " ".repeat(missing)),
        _ => format!("{sign}{}{text}", "0".repeat(missing)),
    }
}

impl DateTime {
    /// 유닉스 시간을 `zone`의 현지 시각으로 나눈다.
    pub fn new(epoch: i64, zone: Zone) -> Self {
        let local = epoch + i64::from(zone.offset_seconds);
        let days = local.div_euclid(86_400);
        let seconds = local.rem_euclid(86_400) as u32;
        let (year, month, day) = civil_from_days(days);
        Self {
            epoch,
            year,
            month,
            day,
            hour: seconds / 3600,
            minute: seconds / 60 % 60,
            second: seconds % 60,
            weekday: (days + 4).rem_euclid(7) as u32,
            year_day: (days - days_from_civil(year, 1, 1)) as u32,
            zone,
        }
    }

    /// ISO 8601의 (주 기준 연도, 주 번호).
    fn iso_week(&self) -> (i64, u32) {
        // 그해 1월 1일의 요일로 그해의 주 수를 안다.
        let weeks_in = |year: i64| -> u32 {
            let first = (days_from_civil(year, 1, 1) + 4).rem_euclid(7);
            if first == 4 || (first == 3 && is_leap(year)) {
                53
            } else {
                52
            }
        };
        let iso_weekday = i64::from((self.weekday + 6) % 7) + 1;
        let week = (i64::from(self.year_day) + 1 - iso_weekday + 10) / 7;
        if week < 1 {
            (self.year - 1, weeks_in(self.year - 1))
        } else if week > i64::from(weeks_in(self.year)) {
            (self.year + 1, 1)
        } else {
            (self.year, week as u32)
        }
    }

    fn hour12(&self) -> u32 {
        match self.hour % 12 {
            0 => 12,
            hour => hour,
        }
    }

    /// glibc의 `strftime`처럼 형식을 채운다. GNU의 플래그(`-`, `_`, `0`, `^`, `#`)와 폭을 안다.
    ///
    /// `printf '%(…)T'`, `awk`, `find`가 쓰는 꼴이다. 연도를 네 자리로 채우지 않는다.
    pub fn format(&self, format: &str) -> String {
        self.fill(format, false)
    }

    /// coreutils(gnulib의 `nstrftime`)처럼 형식을 채운다. `date`가 쓰는 꼴이다.
    ///
    /// [`DateTime::format`]과 다른 점: 연도를 네 자리로 채우고, `+` 플래그를 알고, `%F`는 다섯 자리가 넘는
    /// 연도 앞에 `+`를 붙이고, 맞지 않는 `E`·`O` 수식어가 붙은 지시자는 적힌 그대로 내보낸다.
    pub fn format_gnulib(&self, format: &str) -> String {
        self.fill(format, true)
    }

    /// gnulib의 꼴로 연도가 든 지시자를 채운다. 연도와 상관없는 지시자면 `None`이다.
    /// `flag`는 `-`, `_`, `0`, `+` 가운데 마지막에 적힌 것이다.
    fn gnulib_year(
        &self,
        conversion: char,
        modifier: Option<char>,
        flag: Option<char>,
        width: Option<usize>,
    ) -> Option<String> {
        let (value, negative) = (self.year.unsigned_abs(), self.year < 0);
        // `%c`와 `%x`, `E`가 붙은 것, 음수가 아닌 수에 `O`가 붙은 것은 gnulib도 libc의 `strftime`에 맡긴다.
        let by_libc = match (conversion, modifier) {
            ('c' | 'x', _) | ('Y' | 'C' | 'y', Some('E')) | ('y' | 'g', Some('O')) => true,
            ('C', Some('O')) => !negative,
            ('G', Some('O')) => self.iso_week().0 >= 0,
            _ => false,
        };
        if by_libc {
            // libc는 연도를 `int`로 셈해서 2147483647년을 넘으면 음수가 된다.
            let year = i64::from(self.year as i32);
            return Some(match conversion {
                'c' => self.format("%a %b %e %H:%M:%S ") + &year.to_string(),
                'Y' => year.to_string(),
                'C' => year.div_euclid(100).to_string(),
                'G' => i64::from(self.iso_week().0 as i32).to_string(),
                'g' => format!("{:02}", i64::from(self.iso_week().0 as i32).rem_euclid(100)),
                _ => self.format(&format!("%{conversion}")),
            });
        }
        Some(match conversion {
            'Y' => year_field(value, negative, 4, flag, width),
            // 기원전의 세기는 0 쪽으로 자르고 부호를 따로 적는다 (-1년은 `-0`).
            'C' => year_field(value / 100, negative, 2, flag, width),
            'y' => year_field(value % 100, false, 2, flag, width),
            'G' => {
                let year = self.iso_week().0;
                year_field(year.unsigned_abs(), year < 0, 4, flag, width)
            }
            'g' => {
                // gnulib의 셈을 그대로 옮겼다. 1900년부터 센 해의 나머지에 주 때문에 생긴 차이를 더한다.
                let year = self.iso_week().0;
                let rest = ((self.year - 1900) % 100 + (year - self.year)) % 100;
                let rest = match rest {
                    0.. => rest,
                    _ if year < 0 => -rest,
                    _ => rest + 100,
                };
                year_field(rest.unsigned_abs(), false, 2, flag, width)
            }
            'D' => self.format("%m/%d/") + &year_field(value % 100, false, 2, flag, None),
            'F' => {
                // 플래그도 폭도 없으면 `%+4Y-%m-%d`다. 폭은 `-%m-%d`의 여섯 글자를 뺀 만큼이 연도의 것이다.
                let (flag, width) = match (flag, width) {
                    (None, None) => (Some('+'), 4),
                    _ => (flag, width.unwrap_or(0).saturating_sub(6)),
                };
                year_field(value, negative, 4, flag, Some(width)) + &self.format("-%m-%d")
            }
            _ => return None,
        })
    }

    fn fill(&self, format: &str, gnulib: bool) -> String {
        let mut out = String::new();
        let mut chars = format.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '%' {
                out.push(c);
                continue;
            }
            let after_percent = chars.clone();
            let mut pad: Option<char> = None;
            let mut no_pad = false;
            let mut last_flag: Option<char> = None;
            let (mut upper, mut swap) = (false, false);
            while let Some(flag) = chars.peek().copied() {
                match flag {
                    '-' => no_pad = true,
                    '_' => pad = Some(' '),
                    '0' => pad = Some('0'),
                    '^' => upper = true,
                    '#' => swap = true,
                    '+' if gnulib => pad = Some('0'),
                    _ => break,
                }
                if matches!(flag, '-' | '_' | '0' | '+') {
                    last_flag = Some(flag);
                }
                chars.next();
            }
            if gnulib {
                no_pad = last_flag == Some('-');
            }
            let mut width: Option<usize> = None;
            while let Some(digit) = chars.peek().and_then(|c| c.to_digit(10)) {
                width = Some(width.unwrap_or(0) * 10 + digit as usize);
                chars.next();
            }
            // `%Ey`, `%Od` 같은 로케일 수식어는 뜻이 없다. gnulib은 하나만 읽는다.
            let mut modifier = None;
            while let Some(found) = chars.next_if(|c| *c == 'E' || *c == 'O') {
                modifier = Some(found);
                if gnulib {
                    break;
                }
            }
            let Some(conversion) = chars.next() else {
                out.push('%');
                if gnulib {
                    out.extend(after_percent);
                }
                break;
            };
            // gnulib은 모르는 지시자를 플래그와 폭까지 적힌 그대로 내보낸다.
            let as_written = || {
                let length = after_percent.clone().count() - chars.clone().count();
                let directive: String = after_percent.clone().take(length).collect();
                format!("%{directive}")
            };
            // 수: (값, 기본 폭, 기본 채움 글자)
            let number = |value: i64, digits: usize, fill: char| (value, digits, fill);
            enum Piece {
                Number((i64, usize, char)),
                Text(String),
            }
            let year = if gnulib {
                self.gnulib_year(conversion, modifier, last_flag, width)
            } else {
                None
            };
            let piece = match conversion {
                _ if gnulib && refuses_modifier(modifier, conversion) => {
                    swap = false;
                    Piece::Text(as_written())
                }
                _ if let Some(text) = year => Piece::Text(text),
                'a' => Piece::Text(WEEKDAYS[self.weekday as usize][..3].to_string()),
                'A' => Piece::Text(WEEKDAYS[self.weekday as usize].to_string()),
                'b' | 'h' => Piece::Text(MONTHS[self.month as usize - 1][..3].to_string()),
                'B' => Piece::Text(MONTHS[self.month as usize - 1].to_string()),
                'c' => Piece::Text(self.format("%a %b %e %H:%M:%S %Y")),
                'C' => Piece::Number(number(self.year.div_euclid(100), 2, '0')),
                'd' => Piece::Number(number(self.day.into(), 2, '0')),
                'D' | 'x' => Piece::Text(self.format("%m/%d/%y")),
                'e' => Piece::Number(number(self.day.into(), 2, ' ')),
                'F' => Piece::Text(self.format("%Y-%m-%d")),
                'g' => Piece::Number(number(self.iso_week().0.rem_euclid(100), 2, '0')),
                'G' => Piece::Number(number(self.iso_week().0, 1, '0')),
                'H' => Piece::Number(number(self.hour.into(), 2, '0')),
                'I' => Piece::Number(number(self.hour12().into(), 2, '0')),
                'j' => Piece::Number(number(i64::from(self.year_day) + 1, 3, '0')),
                'k' => Piece::Number(number(self.hour.into(), 2, ' ')),
                'l' => Piece::Number(number(self.hour12().into(), 2, ' ')),
                'm' => Piece::Number(number(self.month.into(), 2, '0')),
                'M' => Piece::Number(number(self.minute.into(), 2, '0')),
                'n' => Piece::Text("\n".to_string()),
                'p' => Piece::Text(if self.hour < 12 { "AM" } else { "PM" }.to_string()),
                'P' => Piece::Text(if self.hour < 12 { "am" } else { "pm" }.to_string()),
                'r' => Piece::Text(self.format("%I:%M:%S %p")),
                'R' => Piece::Text(self.format("%H:%M")),
                's' => Piece::Number(number(self.epoch, 1, '0')),
                'S' => Piece::Number(number(self.second.into(), 2, '0')),
                't' => Piece::Text("\t".to_string()),
                'T' | 'X' => Piece::Text(self.format("%H:%M:%S")),
                'u' => Piece::Number(number(i64::from((self.weekday + 6) % 7) + 1, 1, '0')),
                'U' => Piece::Number(number(
                    i64::from((self.year_day + 7 - self.weekday) / 7),
                    2,
                    '0',
                )),
                'V' => Piece::Number(number(self.iso_week().1.into(), 2, '0')),
                'w' => Piece::Number(number(self.weekday.into(), 1, '0')),
                'W' => Piece::Number(number(
                    i64::from((self.year_day + 7 - (self.weekday + 6) % 7) / 7),
                    2,
                    '0',
                )),
                'y' => Piece::Number(number(self.year.rem_euclid(100), 2, '0')),
                'Y' => Piece::Number(number(self.year, 1, '0')),
                'z' => {
                    let offset = self.zone.offset_seconds;
                    let sign = if offset < 0 { '-' } else { '+' };
                    let minutes = offset.unsigned_abs() / 60;
                    Piece::Text(format!("{sign}{:02}{:02}", minutes / 60, minutes % 60))
                }
                'Z' => Piece::Text(self.zone.name.clone()),
                '%' => Piece::Text("%".to_string()),
                _ if gnulib => {
                    swap = false;
                    Piece::Text(as_written())
                }
                other => Piece::Text(format!("%{other}")),
            };
            let piece = match piece {
                // gnulib은 `O`가 붙은 수를 libc에 맡기고, 폭은 글처럼 채운다. `%s`는 스스로 적는다.
                Piece::Number((value, digits, fill))
                    if gnulib && modifier == Some('O') && conversion != 's' && value >= 0 =>
                {
                    Piece::Text(match fill {
                        '0' => format!("{value:0digits$}"),
                        _ => format!("{value:digits$}"),
                    })
                }
                other => other,
            };
            match piece {
                Piece::Number((value, digits, fill)) => {
                    let text = value.unsigned_abs().to_string();
                    let sign = if value < 0 { "-" } else { "" };
                    let fill = pad.unwrap_or(fill);
                    let width = if no_pad { 0 } else { width.unwrap_or(digits) };
                    let missing = width.saturating_sub(text.len() + sign.len());
                    if fill == '0' {
                        out.push_str(sign);
                        out.extend(std::iter::repeat_n('0', missing));
                    } else {
                        out.extend(std::iter::repeat_n(' ', missing));
                        out.push_str(sign);
                    }
                    out.push_str(&text);
                }
                Piece::Text(text) => {
                    let text = if upper {
                        text.to_uppercase()
                    } else if swap && !(gnulib && conversion == 'c') {
                        // `#`: 대문자뿐인 말은 소문자로, 그 밖에는 대문자로.
                        if text.chars().any(char::is_lowercase) {
                            text.to_uppercase()
                        } else {
                            text.to_lowercase()
                        }
                    } else {
                        text
                    };
                    let width = if gnulib && no_pad { None } else { width };
                    let missing = width.unwrap_or(0).saturating_sub(text.chars().count());
                    let fill = if pad == Some('0') { '0' } else { ' ' };
                    out.extend(std::iter::repeat_n(fill, missing));
                    out.push_str(&text);
                }
            }
        }
        out
    }
}

/// `TZ` 변수의 값을 읽는다. 아는 꼴은 `UTC`, `GMT`와 POSIX의 `이름±시[:분]`(`KST-9`, `EST5EDT`)이다.
/// `Asia/Seoul` 같은 지역 이름은 시간대 자료가 있어야 하므로 알지 못한다 (`None`).
/// 일광 절약 시간 규칙은 읽지 않는다.
pub fn zone_from_tz(tz: &str) -> Option<Zone> {
    let tz = tz.strip_prefix(':').unwrap_or(tz);
    let (name, rest) = if let Some(rest) = tz.strip_prefix('<') {
        let (name, rest) = rest.split_once('>')?;
        (name, rest)
    } else {
        let end = tz
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(tz.len());
        tz.split_at(end)
    };
    if name.len() < 3 {
        return None;
    }
    // 차이는 표준시의 것만 읽는다. 뒤에 일광 절약 시간 이름이 올 수 있다.
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '+' | '-' | ':')))
        .unwrap_or(rest.len());
    let offset = &rest[..end];
    if offset.is_empty() {
        return matches!(name, "UTC" | "GMT" | "UCT").then(|| Zone {
            offset_seconds: 0,
            name: name.to_string(),
        });
    }
    let (sign, body) = match offset.strip_prefix('-') {
        Some(body) => (1, body),
        None => (-1, offset.strip_prefix('+').unwrap_or(offset)),
    };
    let mut seconds = 0i32;
    for (part, unit) in body.split(':').zip([3600, 60, 1]) {
        seconds += part.parse::<i32>().ok()? * unit;
    }
    Some(Zone {
        offset_seconds: sign * seconds,
        name: name.to_string(),
    })
}

/// Windows의 시간대 이름(`Korea Standard Time`)을 유닉스식 약어(`KST`)로 줄인다.
/// 영어가 아닌 이름은 줄일 수 없으므로 glibc처럼 `+09` 꼴로 쓴다.
pub fn zone_abbreviation(name: &str, offset_seconds: i32) -> String {
    if name == "Coordinated Universal Time" {
        return "UTC".to_string();
    }
    let words: Vec<&str> = name.split_whitespace().collect();
    if words.len() >= 2
        && words
            .iter()
            .all(|word| word.chars().all(|c| c.is_ascii_alphabetic() || c == '.'))
    {
        return words
            .iter()
            .filter_map(|word| word.chars().next())
            .collect();
    }
    let sign = if offset_seconds < 0 { '-' } else { '+' };
    let minutes = offset_seconds.unsigned_abs() / 60;
    if minutes % 60 == 0 {
        format!("{sign}{:02}", minutes / 60)
    } else {
        format!("{sign}{:02}{:02}", minutes / 60, minutes % 60)
    }
}

/// 일광 절약 시간이 바뀌는 때 (`M달.주.요일/시각`의 재료). 주 5는 그달의 마지막 주다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZoneTurn {
    pub month: u16,
    pub week: u16,
    pub weekday: u16,
    pub seconds: u32,
}

/// POSIX의 `TZ` 글 (`KST-9`, `PST8PDT,M3.2.0,M11.1.0`). `name`은 Windows의 시간대 이름이다.
///
/// 부호가 거꾸로다: UTC보다 9시간 빠른 곳이 `-9`다.
pub fn posix_zone(
    name: &str,
    standard_offset: i32,
    daylight_offset: i32,
    turns: Option<(ZoneTurn, ZoneTurn)>,
) -> String {
    // 글자 셋 이상의 영문 약어가 아니면 꺾쇠로 싼다 (`<+0530>`).
    let label = |name: &str, offset: i32| {
        // 이름이 이미 약어다 (`UTC`).
        if (3..=6).contains(&name.len()) && name.chars().all(|c| c.is_ascii_uppercase()) {
            return name.to_string();
        }
        let short = zone_abbreviation(name, offset);
        if short.len() >= 3 && short.chars().all(|c| c.is_ascii_alphabetic()) {
            short
        } else if short.chars().all(|c| c.is_ascii_alphabetic()) {
            format!("<{}>", zone_abbreviation("", offset))
        } else {
            format!("<{short}>")
        }
    };
    let clock = |seconds: i64| {
        let (sign, seconds) = (if seconds < 0 { "-" } else { "" }, seconds.abs());
        let (hours, minutes, rest) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
        match (minutes, rest) {
            (0, 0) => format!("{sign}{hours}"),
            (_, 0) => format!("{sign}{hours}:{minutes:02}"),
            _ => format!("{sign}{hours}:{minutes:02}:{rest:02}"),
        }
    };
    let mut text = format!(
        "{}{}",
        label(name, standard_offset),
        clock(-i64::from(standard_offset))
    );
    if let Some((start, end)) = turns
        && daylight_offset != standard_offset
    {
        let when = |turn: ZoneTurn| {
            format!(
                ",M{}.{}.{}/{}",
                turn.month,
                turn.week,
                turn.weekday,
                clock(i64::from(turn.seconds))
            )
        };
        text.push_str(&label(
            &name.replace("Standard", "Daylight"),
            daylight_offset,
        ));
        text.push_str(&clock(-i64::from(daylight_offset)));
        text.push_str(&when(start));
        text.push_str(&when(end));
    }
    text
}

/// 시간대 파일(`/etc/localtime`, TZif 2판)의 내용. 규칙은 끝에 붙는 `TZ` 글(`posix`)에 있다.
///
/// 바뀌는 때를 아주 먼 옛날에 하나 적어 둔다. glibc는 마지막으로 바뀐 때보다 뒤의 시각에만 끝의 글을 쓰고,
/// 바뀌는 때가 하나도 없으면 그 글을 보지 않는다.
pub fn zone_file(posix: &str, standard_offset: i32) -> Vec<u8> {
    // 끝의 글에서 표준 시간의 약어를 꺼낸다 (`<+09>-9` → `+09`, `KST-9` → `KST`).
    let short: String = match posix.strip_prefix('<') {
        Some(rest) => rest.chars().take_while(|c| *c != '>').collect(),
        None => posix
            .chars()
            .take_while(|c| c.is_ascii_alphabetic())
            .collect(),
    };
    let block = |wide: bool| {
        let mut bytes = Vec::new();
        bytes.extend(b"TZif2");
        bytes.extend([0u8; 15]);
        // 개수: UTC 표시, 표준 표시, 윤초, 바뀌는 때, 종류, 약어 글자.
        for count in [0u32, 0, 0, 1, 1, short.len() as u32 + 1] {
            bytes.extend(count.to_be_bytes());
        }
        if wide {
            bytes.extend((-(1i64 << 59)).to_be_bytes());
        } else {
            bytes.extend(i32::MIN.to_be_bytes());
        }
        bytes.push(0);
        bytes.extend(standard_offset.to_be_bytes());
        bytes.extend([0u8, 0]);
        bytes.extend(short.as_bytes());
        bytes.push(0);
        bytes
    };
    let mut bytes = block(false);
    bytes.extend(block(true));
    bytes.push(b'\n');
    bytes.extend(posix.as_bytes());
    bytes.push(b'\n');
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 실제 Linux 프로그램으로 확인할 때 쓴다: `ZACOSH_DUMP_ZONES`에 적은 폴더에 시간대 파일들을 적어 둔다.
    /// 그 변수가 없으면 아무 일도 하지 않는다.
    #[test]
    fn zone_files_for_a_check_with_real_programs() {
        let Some(folder) = std::env::var_os("ZACOSH_DUMP_ZONES") else {
            return;
        };
        let folder = std::path::PathBuf::from(folder);
        let turn = |month, week, weekday, seconds| ZoneTurn {
            month,
            week,
            weekday,
            seconds,
        };
        let zones = [
            // 미국 태평양: 3월 둘째 일요일 2시에 시작, 11월 첫째 일요일 2시에 끝.
            (
                "pacific",
                "Pacific Standard Time",
                -28_800,
                -25_200,
                Some((turn(3, 2, 0, 7200), turn(11, 1, 0, 7200))),
            ),
            // 중부 유럽: 3월 마지막 일요일 2시에 시작, 10월 마지막 일요일 3시에 끝.
            (
                "europe",
                "W. Europe Standard Time",
                3600,
                7200,
                Some((turn(3, 5, 0, 7200), turn(10, 5, 0, 10_800))),
            ),
            // 호주 동부(남반구): 10월 첫째 일요일 2시에 시작, 4월 첫째 일요일 3시에 끝.
            (
                "sydney",
                "AUS Eastern Standard Time",
                36_000,
                39_600,
                Some((turn(10, 1, 0, 7200), turn(4, 1, 0, 10_800))),
            ),
            ("india", "India Standard Time", 19_800, 19_800, None),
            (
                "newfoundland",
                "Newfoundland Standard Time",
                -12_600,
                -9000,
                Some((turn(3, 2, 0, 7200), turn(11, 1, 0, 7200))),
            ),
        ];
        for (file, name, standard, daylight, turns) in zones {
            let text = posix_zone(name, standard, daylight, turns);
            std::fs::write(folder.join(file), zone_file(&text, standard)).unwrap();
            std::fs::write(folder.join(format!("{file}.txt")), text).unwrap();
        }
    }

    #[test]
    fn a_zone_becomes_a_posix_text_and_a_zone_file() {
        assert_eq!(
            posix_zone("Korea Standard Time", 32_400, 32_400, None),
            "KST-9"
        );
        assert_eq!(posix_zone("UTC", 0, 0, None), "UTC0");
        assert_eq!(
            posix_zone("India Standard Time", 19_800, 19_800, None),
            "IST-5:30"
        );
        let (start, end) = (
            ZoneTurn {
                month: 3,
                week: 2,
                weekday: 0,
                seconds: 7200,
            },
            ZoneTurn {
                month: 11,
                week: 1,
                weekday: 0,
                seconds: 7200,
            },
        );
        assert_eq!(
            posix_zone(
                "Pacific Standard Time",
                -28_800,
                -25_200,
                Some((start, end))
            ),
            "PST8PDT7,M3.2.0/2,M11.1.0/2"
        );
        // 약어로 줄일 수 없는 이름은 시차를 꺾쇠에 넣는다.
        assert_eq!(
            posix_zone("대한민국 표준시", 32_400, 32_400, None),
            "<+09>-9"
        );
        let file = zone_file("KST-9", 32_400);
        assert!(file.starts_with(b"TZif2"));
        assert!(file.ends_with(b"\nKST-9\n"));
        // 머리 44바이트, 바뀌는 때 4 + 종류 번호 1 + 종류 6 + 약어 4.
        assert_eq!(&file[44 + 5..44 + 9], &32_400i32.to_be_bytes());
        assert_eq!(file.len(), (44 + 15) + (44 + 19) + 7);
    }

    fn utc(epoch: i64) -> DateTime {
        DateTime::new(
            epoch,
            Zone {
                offset_seconds: 0,
                name: "UTC".to_string(),
            },
        )
    }

    #[test]
    fn the_epoch_and_other_dates() {
        assert_eq!(utc(0).format("%F %T %a %j"), "1970-01-01 00:00:00 Thu 001");
        assert_eq!(utc(1_700_000_000).format("%F %T"), "2023-11-14 22:13:20");
        assert_eq!(utc(951_782_400).format("%F %A"), "2000-02-29 Tuesday");
        assert_eq!(utc(-1).format("%F %T"), "1969-12-31 23:59:59");
        assert_eq!(utc(4_102_444_800).format("%Y %j"), "2100 001");
    }

    #[test]
    fn zones_shift_the_clock() {
        let seoul = DateTime::new(
            0,
            Zone {
                offset_seconds: 32_400,
                name: "KST".to_string(),
            },
        );
        assert_eq!(seoul.format("%H:%M %Z %z %s"), "09:00 KST +0900 0");
        let west = DateTime::new(
            0,
            Zone {
                offset_seconds: -12_600,
                name: "X".to_string(),
            },
        );
        assert_eq!(west.format("%F %R %z"), "1969-12-31 20:30 -0330");
    }

    #[test]
    fn every_conversion() {
        let time = utc(1_700_000_000);
        assert_eq!(time.format("%c"), "Tue Nov 14 22:13:20 2023");
        assert_eq!(
            time.format("%x %X %D %R %r"),
            "11/14/23 22:13:20 11/14/23 22:13 10:13:20 PM"
        );
        assert_eq!(
            time.format("%b %B %h %C %y %e %d %m"),
            "Nov November Nov 20 23 14 14 11"
        );
        assert_eq!(time.format("%I %l %k %p %P %u %w"), "10 10 22 PM pm 2 2");
        assert_eq!(time.format("%G %g %V %U %W"), "2023 23 46 46 46");
        assert_eq!(time.format("100%% %n%t|%q"), "100% \n\t|%q");
        assert_eq!(utc(5 * 3600).format("%e|%k|%l|%I"), " 1| 5| 5|05");
    }

    #[test]
    fn iso_weeks_at_year_boundaries() {
        // 2021-01-01은 금요일: ISO로는 2020년의 53주다.
        assert_eq!(
            utc(1_609_459_200).format("%F %G-W%V %U %W"),
            "2021-01-01 2020-W53 00 00"
        );
        // 2024-12-30은 월요일: ISO로는 2025년의 1주다.
        assert_eq!(
            utc(1_735_516_800).format("%F %G-W%V"),
            "2024-12-30 2025-W01"
        );
    }

    #[test]
    fn flags_and_widths() {
        let time = utc(5 * 3600 + 86_400 * 4);
        assert_eq!(
            time.format("%-d|%_d|%-H|%_H|%5Y|%-j|%03e"),
            "5| 5|5| 5|01970|5|005"
        );
        assert_eq!(
            time.format("%^a|%^B|%#Z|%10A|%-m"),
            "MON|JANUARY|utc|    Monday|1"
        );
    }

    /// 기댓값은 모두 coreutils 8.32의 `date`가 내는 것이다.
    #[test]
    fn gnulib_years() {
        let show = |epoch| utc(epoch).format_gnulib("%F|%Y|%C|%y|%G|%g|%c|%x|%D");
        assert_eq!(
            show(-62_198_755_200),
            "-001-01-01|-001|-0|01|-002|02|Fri Jan  1 00:00:00 -1|01/01/99|01/01/01"
        );
        assert_eq!(
            show(-62_167_219_200),
            "0000-01-01|0000|00|00|-001|01|Sat Jan  1 00:00:00 0|01/01/00|01/01/00"
        );
        assert_eq!(
            show(-59_037_897_600),
            "0099-03-01|0099|00|99|0099|99|Sun Mar  1 00:00:00 99|03/01/99|03/01/99"
        );
        assert_eq!(
            show(1_704_067_200),
            "2024-01-01|2024|20|24|2024|24|Mon Jan  1 00:00:00 2024|01/01/24|01/01/24"
        );
        assert_eq!(
            show(327_403_382_400),
            "+12345-01-01|12345|123|45|12345|45|Mon Jan  1 00:00:00 12345|01/01/45|01/01/45"
        );
    }

    #[test]
    fn gnulib_year_flags_and_widths() {
        let old = utc(-59_037_897_600);
        assert_eq!(
            old.format_gnulib("%-Y|%_Y|%5Y|%_5Y|%+Y|%+5Y|%-_6Y|%_-6Y|%EY|%05EY|%_5EY"),
            "99|  99|00099|   99|0099|+0099|    99|99|99|00099|   99"
        );
        assert_eq!(
            old.format_gnulib("%-F|%+F|%5F|%10F|%_10F|%012F|%+12F|%-12F|%12D|%-12D"),
            "99-03-01|99-03-01|99-03-01|0099-03-01|  99-03-01|000099-03-01|+00099-03-01|99-03-01|    03/01/99|03/01/99"
        );
        let far = utc(327_403_382_400);
        assert_eq!(
            far.format_gnulib("%+Y|%+C|%+3y|%+G|%-F|%+F|%10F"),
            "+12345|+123|+45|+12345|12345-01-01|+12345-01-01|12345-01-01"
        );
        assert_eq!(
            utc(1_104_537_600).format_gnulib("%_D|%-D|%+D"),
            "01/01/ 5|01/01/5|01/01/05"
        );
    }

    #[test]
    fn gnulib_writes_refused_directives_as_they_are() {
        let time = utc(0);
        assert_eq!(
            time.format_gnulib("%OY|%EF|%12EF|%EEY|%Ed|%Od|%5!|%+!|%#c"),
            "%OY|%EF|       %12EF|%EEY|%Ed|01|  %5!|%+!|Thu Jan  1 00:00:00 1970"
        );
        assert_eq!(time.format_gnulib("%+5"), "%+5");
        // `O`가 붙은 수는 libc가 적고, 폭은 빈칸으로 채운다.
        assert_eq!(
            utc(-59_037_897_600).format_gnulib("%OC|%OG|%5Oy|%5Od|%05Od|%-5Od|%#Ed|%#Q"),
            "0|99|   99|   01|00001|01|%#Ed|%#Q"
        );
    }

    /// `printf '%(…)T'`, `awk`, `find`는 glibc의 꼴이다. gnulib의 꼴이 섞이지 않는다.
    #[test]
    fn libc_years_are_not_padded() {
        assert_eq!(
            utc(-59_037_897_600).format("%F|%Y|%G|%10F|%+Y"),
            "99-03-01|99|99|  99-03-01|%+Y"
        );
        assert_eq!(utc(327_403_382_400).format("%F"), "12345-01-01");
    }

    #[test]
    fn tz_values() {
        let zone = |tz| zone_from_tz(tz).map(|zone: Zone| (zone.offset_seconds, zone.name));
        assert_eq!(zone("UTC"), Some((0, "UTC".to_string())));
        assert_eq!(zone("UTC0"), Some((0, "UTC".to_string())));
        assert_eq!(zone("KST-9"), Some((32_400, "KST".to_string())));
        assert_eq!(zone("EST5EDT"), Some((-18_000, "EST".to_string())));
        assert_eq!(zone("IST-5:30"), Some((19_800, "IST".to_string())));
        assert_eq!(zone("<+03>-3"), Some((10_800, "+03".to_string())));
        assert_eq!(zone("Asia/Seoul"), None);
        assert_eq!(zone(""), None);
    }

    #[test]
    fn windows_zone_names() {
        assert_eq!(zone_abbreviation("Korea Standard Time", 32_400), "KST");
        assert_eq!(zone_abbreviation("Pacific Daylight Time", -25_200), "PDT");
        assert_eq!(zone_abbreviation("Coordinated Universal Time", 0), "UTC");
        assert_eq!(zone_abbreviation("대한민국 표준시", 32_400), "+09");
        assert_eq!(zone_abbreviation("India Standard Time", 19_800), "IST");
        assert_eq!(zone_abbreviation("현지", -12_600), "-0330");
    }

    #[test]
    fn days_round_trip() {
        for days in [-800_000, -1, 0, 59, 60, 11_016, 19_675, 60_000] {
            let (year, month, day) = civil_from_days(days);
            assert_eq!(days_from_civil(year, month, day), days);
        }
    }
}
