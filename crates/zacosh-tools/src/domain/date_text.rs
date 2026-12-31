//! 사람이 적은 날짜를 읽는다 (`date -d`, `touch -d`, `find -newermt`, `touch -t`).
//!
//! GNU 도구들이 함께 쓰는 gnulib `parse_datetime`의 문법과 셈을 그대로 옮긴 것이다. 낱말 하나를 미리
//! 보고 길게 읽는 쪽을 고르는 것까지 같으므로, 받는 글과 받지 않는 글, 그 뜻이 GNU `date`와 같다
//! (`12:00 +1 day`의 `+1`은 시간대다). `Trace`를 켜면 `date --debug`가 적는 설명도 모은다.

use std::cell::Cell;

use zacosh_kernel::domain::calendar::{DateTime, Zone, days_from_civil};

use crate::domain::port::Clock;

/// 읽은 시각: 유닉스 시간의 초와 나노초.
pub type Moment = (i64, u32);

const HOUR: i64 = 3600;
const BILLION: i64 = 1_000_000_000;

/// 어느 시각의 현지 시간: UTC와의 차이(초), 일광 절약 시간인가, 약어.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    pub offset: i32,
    pub daylight: bool,
    pub name: String,
}

/// 읽으면서 알아낸 것을 적어 두는 곳 (`date --debug`). 꺼 두면 아무것도 적지 않는다.
#[derive(Default)]
pub struct Trace {
    on: bool,
    /// 쓰는 시간대의 이름. 정한 것이 없으면 `None`이다.
    zone: Option<String>,
    /// 그 시간대를 날짜 앞에 적었는가 (`TZ="…" 날짜`).
    zone_in_text: bool,
    lines: Vec<String>,
}

impl Trace {
    pub fn on(zone: Option<String>, zone_in_text: bool) -> Self {
        Self {
            on: true,
            zone,
            zone_in_text,
            lines: Vec::new(),
        }
    }

    pub fn into_lines(self) -> Vec<String> {
        self.lines
    }

    fn say(&mut self, line: impl FnOnce() -> String) {
        if self.on {
            let line = line();
            self.lines.push(line);
        }
    }
}

/// 글에 적힌 정수. 자릿수에 따라 뜻이 달라진다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Integer {
    value: i64,
    digits: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    Year,
    Month,
    /// 며칠인가.
    Days(i64),
    Hour,
    Minute,
    Second,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    End,
    /// 모르는 낱말이나 너무 큰 수. 문법의 어디에도 맞지 않으므로 여기까지 오면 읽지 못한 것이다.
    Unknown,
    Number(Integer),
    /// 부호가 붙은 정수. `true`면 `-`다.
    Signed(Integer, bool),
    Decimal(i64, u32),
    SignedDecimal(i64, u32),
    /// 오전이면 `false`, 오후면 `true`.
    Meridian(bool),
    Month(i64),
    Day(i64),
    /// 현지의 약어. 일광 절약 시간의 것인지 가릴 수 없으면 `None`이다.
    LocalZone(Option<bool>),
    Zone(i64),
    /// 일광 절약 시간의 약어. 값은 한 시간을 더하기 전의 것이다.
    DaylightZone(i64),
    Daylight,
    /// `T`: 날짜와 시각 사이에 적거나, 군용 시간대다.
    LetterT,
    Unit(Unit),
    DayShift(i64),
    Ordinal(i64),
    Ago(i64),
    Mark(u8),
}

const MONTHS_AND_DAYS: &[(&str, Token)] = &[
    ("JANUARY", Token::Month(1)),
    ("FEBRUARY", Token::Month(2)),
    ("MARCH", Token::Month(3)),
    ("APRIL", Token::Month(4)),
    ("MAY", Token::Month(5)),
    ("JUNE", Token::Month(6)),
    ("JULY", Token::Month(7)),
    ("AUGUST", Token::Month(8)),
    ("SEPTEMBER", Token::Month(9)),
    ("SEPT", Token::Month(9)),
    ("OCTOBER", Token::Month(10)),
    ("NOVEMBER", Token::Month(11)),
    ("DECEMBER", Token::Month(12)),
    ("SUNDAY", Token::Day(0)),
    ("MONDAY", Token::Day(1)),
    ("TUESDAY", Token::Day(2)),
    ("TUES", Token::Day(2)),
    ("WEDNESDAY", Token::Day(3)),
    ("WEDNES", Token::Day(3)),
    ("THURSDAY", Token::Day(4)),
    ("THUR", Token::Day(4)),
    ("THURS", Token::Day(4)),
    ("FRIDAY", Token::Day(5)),
    ("SATURDAY", Token::Day(6)),
];

const UNIVERSAL_ZONES: &[&str] = &["GMT", "UT", "UTC"];

/// gnulib이 아는 시간대 약어. 뜻이 여럿인 약어도 이 표의 것으로 읽는다.
const ZONES: &[(&str, Token)] = &[
    ("WET", Token::Zone(0)),
    ("WEST", Token::DaylightZone(0)),
    ("BST", Token::DaylightZone(0)),
    ("ART", Token::Zone(-3 * HOUR)),
    ("BRT", Token::Zone(-3 * HOUR)),
    ("BRST", Token::DaylightZone(-3 * HOUR)),
    ("NST", Token::Zone(-3 * HOUR - 1800)),
    ("NDT", Token::DaylightZone(-3 * HOUR - 1800)),
    ("AST", Token::Zone(-4 * HOUR)),
    ("ADT", Token::DaylightZone(-4 * HOUR)),
    ("CLT", Token::Zone(-4 * HOUR)),
    ("CLST", Token::DaylightZone(-4 * HOUR)),
    ("EST", Token::Zone(-5 * HOUR)),
    ("EDT", Token::DaylightZone(-5 * HOUR)),
    ("CST", Token::Zone(-6 * HOUR)),
    ("CDT", Token::DaylightZone(-6 * HOUR)),
    ("MST", Token::Zone(-7 * HOUR)),
    ("MDT", Token::DaylightZone(-7 * HOUR)),
    ("PST", Token::Zone(-8 * HOUR)),
    ("PDT", Token::DaylightZone(-8 * HOUR)),
    ("AKST", Token::Zone(-9 * HOUR)),
    ("AKDT", Token::DaylightZone(-9 * HOUR)),
    ("HST", Token::Zone(-10 * HOUR)),
    ("HAST", Token::Zone(-10 * HOUR)),
    ("HADT", Token::DaylightZone(-10 * HOUR)),
    ("SST", Token::Zone(-12 * HOUR)),
    ("WAT", Token::Zone(HOUR)),
    ("CET", Token::Zone(HOUR)),
    ("CEST", Token::DaylightZone(HOUR)),
    ("MET", Token::Zone(HOUR)),
    ("MEZ", Token::Zone(HOUR)),
    ("MEST", Token::DaylightZone(HOUR)),
    ("MESZ", Token::DaylightZone(HOUR)),
    ("EET", Token::Zone(2 * HOUR)),
    ("EEST", Token::DaylightZone(2 * HOUR)),
    ("CAT", Token::Zone(2 * HOUR)),
    ("SAST", Token::Zone(2 * HOUR)),
    ("EAT", Token::Zone(3 * HOUR)),
    ("MSK", Token::Zone(3 * HOUR)),
    ("MSD", Token::DaylightZone(3 * HOUR)),
    ("IST", Token::Zone(5 * HOUR + 1800)),
    ("SGT", Token::Zone(8 * HOUR)),
    ("KST", Token::Zone(9 * HOUR)),
    ("JST", Token::Zone(9 * HOUR)),
    ("GST", Token::Zone(10 * HOUR)),
    ("NZST", Token::Zone(12 * HOUR)),
    ("NZDT", Token::DaylightZone(12 * HOUR)),
];

const UNITS: &[(&str, Unit)] = &[
    ("YEAR", Unit::Year),
    ("MONTH", Unit::Month),
    ("FORTNIGHT", Unit::Days(14)),
    ("WEEK", Unit::Days(7)),
    ("DAY", Unit::Days(1)),
    ("HOUR", Unit::Hour),
    ("MINUTE", Unit::Minute),
    ("MIN", Unit::Minute),
    ("SECOND", Unit::Second),
    ("SEC", Unit::Second),
];

/// `SECOND`는 단위라서 차례를 나타내는 말에 없다.
const RELATIVE_WORDS: &[(&str, Token)] = &[
    ("TOMORROW", Token::DayShift(1)),
    ("YESTERDAY", Token::DayShift(-1)),
    ("TODAY", Token::DayShift(0)),
    ("NOW", Token::DayShift(0)),
    ("LAST", Token::Ordinal(-1)),
    ("THIS", Token::Ordinal(0)),
    ("NEXT", Token::Ordinal(1)),
    ("FIRST", Token::Ordinal(1)),
    ("THIRD", Token::Ordinal(3)),
    ("FOURTH", Token::Ordinal(4)),
    ("FIFTH", Token::Ordinal(5)),
    ("SIXTH", Token::Ordinal(6)),
    ("SEVENTH", Token::Ordinal(7)),
    ("EIGHTH", Token::Ordinal(8)),
    ("NINTH", Token::Ordinal(9)),
    ("TENTH", Token::Ordinal(10)),
    ("ELEVENTH", Token::Ordinal(11)),
    ("TWELFTH", Token::Ordinal(12)),
    ("AGO", Token::Ago(-1)),
    ("HENCE", Token::Ago(1)),
];

/// 한 글자로 적는 군용 시간대.
fn military(letter: u8) -> Option<Token> {
    Some(match letter {
        b'A'..=b'I' => Token::Zone(i64::from(letter - b'A' + 1) * HOUR),
        b'K'..=b'M' => Token::Zone(i64::from(letter - b'K' + 10) * HOUR),
        b'N'..=b'S' | b'U'..=b'Y' => Token::Zone(-i64::from(letter - b'N' + 1) * HOUR),
        b'T' => Token::LetterT,
        b'Z' => Token::Zone(0),
        _ => return None,
    })
}

/// 상대 표현을 모은 것 (`2 months ago`, `+3 hours`).
#[derive(Debug, Clone, Copy, Default)]
struct Shift {
    years: i64,
    months: i64,
    days: i64,
    hours: i64,
    minutes: i64,
    seconds: i64,
    nanos: i64,
}

impl Shift {
    fn new(unit: Unit, count: i64) -> Option<Self> {
        let mut shift = Self::default();
        match unit {
            Unit::Year => shift.years = count,
            Unit::Month => shift.months = count,
            Unit::Days(days) => shift.days = count.checked_mul(days)?,
            Unit::Hour => shift.hours = count,
            Unit::Minute => shift.minutes = count,
            Unit::Second => shift.seconds = count,
        }
        Some(shift)
    }

    fn add(&mut self, other: Self, factor: i64) -> Option<()> {
        let sum = |mine: &mut i64, theirs: i64| -> Option<()> {
            *mine = mine.checked_add(theirs.checked_mul(factor)?)?;
            Some(())
        };
        sum(&mut self.years, other.years)?;
        sum(&mut self.months, other.months)?;
        sum(&mut self.days, other.days)?;
        sum(&mut self.hours, other.hours)?;
        sum(&mut self.minutes, other.minutes)?;
        sum(&mut self.seconds, other.seconds)?;
        sum(&mut self.nanos, other.nanos)
    }

    fn text(&self) -> String {
        let parts: Vec<String> = [
            (self.years, "year(s)"),
            (self.months, "month(s)"),
            (self.days, "day(s)"),
            (self.hours, "hour(s)"),
            (self.minutes, "minutes"),
            (self.seconds, "seconds"),
            (self.nanos, "nanoseconds"),
        ]
        .into_iter()
        .filter(|(count, _)| *count != 0)
        .map(|(count, name)| format!("{count:+} {name}"))
        .collect();
        if parts.is_empty() {
            "today/this/now".to_string()
        } else {
            parts.join(" ")
        }
    }
}

/// 어떤 부분을 몇 번 적었는가. 두 번 적으면 받지 않는다.
#[derive(Default, Clone, Copy)]
struct Seen {
    dates: u32,
    days: u32,
    local_zones: u32,
    daylight: u32,
    times: u32,
    zones: u32,
    year: bool,
    shift: bool,
    ordinal: bool,
}

/// 사람의 달력으로 적은 시각. 적힌 그대로라서 없는 날이나 없는 시각일 수 있다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Civil {
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
}

impl Civil {
    fn of(moment: &DateTime) -> Self {
        Self {
            year: moment.year,
            month: i64::from(moment.month),
            day: i64::from(moment.day),
            hour: i64::from(moment.hour),
            minute: i64::from(moment.minute),
            second: i64::from(moment.second),
        }
    }

    /// UTC의 시각인 것처럼 센 초. 넘치는 달과 날은 다음으로 올린다.
    fn count(&self) -> Option<i64> {
        let year = year_fits(
            self.year
                .checked_add(self.month.checked_sub(1)?.div_euclid(12))?,
        )?;
        let month = (self.month - 1).rem_euclid(12) as u32 + 1;
        days_from_civil(year, month, 1)
            .checked_add(self.day.checked_sub(1)?)?
            .checked_mul(86_400)?
            .checked_add(self.hour * HOUR + self.minute * 60 + self.second)
    }

    fn date_text(&self) -> String {
        format!("(Y-M-D) {}", self.date_only())
    }

    fn date_only(&self) -> String {
        format!("{}-{:02}-{:02}", year_text(self.year), self.month, self.day)
    }

    fn time_text(&self) -> String {
        format!("{:02}:{:02}:{:02}", self.hour, self.minute, self.second)
    }

    /// 날짜와 시각. 시간대를 적은 글이면 그것도 붙인다.
    fn text(&self, zone: Option<i64>) -> String {
        let mut text = format!("{} {}", self.date_text(), self.time_text());
        if let Some(zone) = zone {
            text.push_str(&format!(" TZ={}", zone_text(zone)));
        }
        text
    }
}

/// C의 `struct tm`에 들어가는 해면 그대로 돌려준다.
fn year_fits(year: i64) -> Option<i64> {
    i32::try_from(year.checked_sub(1900)?).ok().map(|_| year)
}

fn year_text(year: i64) -> String {
    let sign = if year < 0 { "-" } else { "" };
    format!("{sign}{:04}", year.unsigned_abs())
}

/// UTC와의 차이를 `+09`나 `+05:30`으로 적는다.
fn zone_text(offset: i64) -> String {
    let sign = if offset < 0 { '-' } else { '+' };
    let size = offset.abs();
    let mut text = format!("{sign}{:02}", size / HOUR);
    if size % HOUR != 0 {
        text.push_str(&format!(":{:02}", size % HOUR / 60));
        if size % 60 != 0 {
            text.push_str(&format!(":{:02}", size % 60));
        }
    }
    text
}

struct Reader<'t> {
    text: &'t [u8],
    at: usize,
    ahead: Option<Token>,
    /// 현지에서 쓰는 약어와 그것이 일광 절약 시간의 것인가.
    local_names: Vec<(String, Option<bool>)>,
    trace: &'t mut Trace,
    seen: Seen,
    /// 이미 설명에 적은 것들.
    told: Seen,
    year: Integer,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    nanos: u32,
    /// 오전이면 `Some(false)`, 오후면 `Some(true)`.
    meridian: Option<bool>,
    zone: i64,
    local_daylight: Option<bool>,
    ordinal: i64,
    weekday: i64,
    shift: Shift,
    epoch: Option<Moment>,
}

impl Reader<'_> {
    fn byte(&self, at: usize) -> u8 {
        self.text.get(at).copied().unwrap_or(0)
    }

    fn peek(&mut self) -> Option<Token> {
        if self.ahead.is_none() {
            self.ahead = Some(self.lex().unwrap_or(Token::Unknown));
        }
        self.ahead
    }

    fn take(&mut self) -> Option<Token> {
        let token = self.peek();
        self.ahead = None;
        token
    }

    /// 다음 낱말. 모르는 낱말이나 너무 큰 수면 `None`이다.
    fn lex(&mut self) -> Option<Token> {
        let space = |byte: u8| byte.is_ascii_whitespace() || byte == 0x0b;
        loop {
            while space(self.byte(self.at)) {
                self.at += 1;
            }
            let first = self.byte(self.at);
            if first.is_ascii_digit() || matches!(first, b'-' | b'+') {
                let sign = match first {
                    b'-' => Some(true),
                    b'+' => Some(false),
                    _ => None,
                };
                if sign.is_some() {
                    self.at += 1;
                    while space(self.byte(self.at)) {
                        self.at += 1;
                    }
                    if !self.byte(self.at).is_ascii_digit() {
                        // 수가 따르지 않는 부호는 건너뛴다.
                        continue;
                    }
                }
                return self.number(sign);
            }
            if first.is_ascii_alphabetic() {
                let mut word = Vec::new();
                while self.byte(self.at).is_ascii_alphabetic() || self.byte(self.at) == b'.' {
                    // gnulib은 앞의 열아홉 글자만 본다.
                    if word.len() < 19 {
                        word.push(self.byte(self.at).to_ascii_uppercase());
                    }
                    self.at += 1;
                }
                let word = String::from_utf8_lossy(&word).into_owned();
                let found = self.lookup(&word);
                if found.is_none() {
                    self.trace.say(|| format!("error: unknown word '{word}'"));
                }
                return found;
            }
            if first != b'(' {
                self.at += 1;
                return Some(if self.at > self.text.len() {
                    Token::End
                } else {
                    Token::Mark(first)
                });
            }
            // 괄호 안은 주석이다.
            let mut depth = 0;
            loop {
                if self.at >= self.text.len() {
                    self.at += 1;
                    return Some(Token::End);
                }
                match self.byte(self.at) {
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    _ => {}
                }
                self.at += 1;
                if depth == 0 {
                    break;
                }
            }
        }
    }

    /// 수 하나. `sign`은 부호가 있을 때 그것이 `-`인가다.
    fn number(&mut self, sign: Option<bool>) -> Option<Token> {
        let negative = sign == Some(true);
        let start = self.at;
        let mut at = start;
        let mut value = 0i64;
        while self.byte(at).is_ascii_digit() {
            let digit = i64::from(self.byte(at) - b'0');
            value = value
                .checked_mul(10)?
                .checked_add(if negative { -digit } else { digit })?;
            at += 1;
        }
        if !(matches!(self.byte(at), b'.' | b',') && self.byte(at + 1).is_ascii_digit()) {
            self.at = at;
            let integer = Integer {
                value,
                digits: at - start,
            };
            return Some(match sign {
                Some(negative) => Token::Signed(integer, negative),
                None => Token::Number(integer),
            });
        }
        at += 1;
        let mut nanos = 0u32;
        for _ in 0..9 {
            nanos *= 10;
            if self.byte(at).is_ascii_digit() {
                nanos += u32::from(self.byte(at) - b'0');
                at += 1;
            }
        }
        // 나노초보다 작은 것은 아래로 버린다. 음수면 0에서 먼 쪽이다.
        let mut rest = false;
        while self.byte(at).is_ascii_digit() {
            rest |= self.byte(at) != b'0';
            at += 1;
        }
        if negative {
            nanos += u32::from(rest);
            if nanos != 0 {
                // -1.5초는 -2초에서 0.5초 뒤다.
                value = value.checked_sub(1)?;
                nanos = BILLION as u32 - nanos;
            }
        }
        self.at = at;
        Some(if sign.is_some() {
            Token::SignedDecimal(value, nanos)
        } else {
            Token::Decimal(value, nanos)
        })
    }

    /// 대문자로 바꾼 낱말의 뜻.
    fn lookup(&self, word: &str) -> Option<Token> {
        match word {
            "AM" | "A.M." => return Some(Token::Meridian(false)),
            "PM" | "P.M." => return Some(Token::Meridian(true)),
            _ => {}
        }
        let short = word.len() == 3 || word.len() == 4 && word.ends_with('.');
        if let Some((_, token)) = MONTHS_AND_DAYS.iter().find(|(name, _)| {
            if short {
                name[..3] == word[..3]
            } else {
                *name == word
            }
        }) {
            return Some(*token);
        }
        if let Some(token) = self.lookup_zone(word) {
            return Some(token);
        }
        if word == "DST" {
            return Some(Token::Daylight);
        }
        let singular = word.strip_suffix('S').unwrap_or(word);
        if let Some((_, unit)) = UNITS
            .iter()
            .find(|(name, _)| *name == word || *name == singular)
        {
            return Some(Token::Unit(*unit));
        }
        if let Some((_, token)) = RELATIVE_WORDS.iter().find(|(name, _)| *name == word) {
            return Some(*token);
        }
        if let [letter] = word.as_bytes() {
            return military(*letter);
        }
        if word.contains('.') {
            return self.lookup_zone(&word.replace('.', ""));
        }
        None
    }

    fn lookup_zone(&self, word: &str) -> Option<Token> {
        if UNIVERSAL_ZONES.contains(&word) {
            return Some(Token::Zone(0));
        }
        if let Some((_, daylight)) = self.local_names.iter().find(|(name, _)| name == word) {
            return Some(Token::LocalZone(*daylight));
        }
        ZONES
            .iter()
            .find(|(name, _)| *name == word)
            .map(|(_, token)| *token)
    }

    /// `parsed … part:` 줄: 이번에 새로 알게 된 것들.
    fn tell(&mut self, what: &str) {
        if !self.trace.on {
            return;
        }
        let mut parts = Vec::new();
        if self.seen.dates > 0 && self.told.dates == 0 {
            self.told.dates = 1;
            parts.push(format!(
                "(Y-M-D) {}-{:02}-{:02}",
                year_text(self.year.value),
                self.month,
                self.day
            ));
        }
        if self.seen.year != self.told.year {
            self.told.year = self.seen.year;
            parts.push(format!("year: {}", year_text(self.year.value)));
        }
        if self.seen.times > 0 && self.told.times == 0 {
            self.told.times = 1;
            let mut time = format!("{:02}:{:02}:{:02}", self.hour, self.minute, self.second);
            if self.nanos != 0 {
                time.push_str(&format!(".{:09}", self.nanos));
            }
            if self.meridian == Some(true) {
                time.push_str("pm");
            }
            parts.push(time);
        }
        if self.seen.days > 0 && self.told.days == 0 {
            self.told.days = 1;
            parts.push(format!(
                "{} (day ordinal={} number={})",
                self.day_text(),
                self.ordinal,
                self.weekday
            ));
        }
        if self.seen.local_zones > 0 && self.told.local_zones == 0 {
            self.told.local_zones = 1;
            parts.push(format!(
                "isdst={}{}",
                self.local_daylight.map_or(-1, i32::from),
                if self.seen.daylight > 0 { " DST" } else { "" }
            ));
        }
        if self.seen.zones > 0 && self.told.zones == 0 {
            self.told.zones = 1;
            parts.push(format!("UTC{}", zone_text(self.zone)));
        }
        if let Some((seconds, _)) = self.epoch {
            parts.push(format!("number of seconds: {seconds}"));
        }
        let parts = parts.join(" ");
        self.trace.say(|| format!("parsed {what} part: {parts}"));
    }

    fn tell_shift(&mut self, what: &str) {
        let shift = self.shift;
        self.trace
            .say(|| format!("parsed {what} part: {}", shift.text()));
    }

    /// 적힌 요일 (`next/first Fri`).
    fn day_text(&self) -> String {
        const ORDINALS: [&str; 14] = [
            "last",
            "this",
            "next/first",
            "(SECOND)",
            "third",
            "fourth",
            "fifth",
            "sixth",
            "seventh",
            "eight",
            "ninth",
            "tenth",
            "eleventh",
            "twelfth",
        ];
        const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        let day = DAYS[self.weekday as usize % 7];
        if !self.seen.ordinal {
            return day.to_string();
        }
        match usize::try_from(self.ordinal + 1)
            .ok()
            .and_then(|at| ORDINALS.get(at))
        {
            Some(word) => format!("{word} {day}"),
            None => format!("{} {day}", self.ordinal),
        }
    }

    /// 글 전체를 읽는다.
    fn read(&mut self) -> Option<()> {
        if self.peek()? == Token::Mark(b'@') {
            self.take();
            self.epoch = Some(match self.take()? {
                Token::Number(whole) | Token::Signed(whole, _) => (whole.value, 0),
                Token::Decimal(seconds, nanos) | Token::SignedDecimal(seconds, nanos) => {
                    (seconds, nanos)
                }
                _ => return None,
            });
            self.tell("number of seconds");
            return (self.take()? == Token::End).then_some(());
        }
        loop {
            match self.take()? {
                Token::End => return Some(()),
                Token::Number(number) => self.after_number(number)?,
                Token::Signed(count, _) => {
                    let unit = self.unit()?;
                    self.relative(Shift::new(unit, count.value)?)?;
                }
                Token::Decimal(seconds, nanos) | Token::SignedDecimal(seconds, nanos) => {
                    if self.unit()? != Unit::Second {
                        return None;
                    }
                    self.relative(Shift {
                        seconds,
                        nanos: i64::from(nanos),
                        ..Shift::default()
                    })?;
                }
                Token::Ordinal(ordinal) => match self.take()? {
                    Token::Day(day) => self.weekday(day, Some(ordinal)),
                    Token::Unit(unit) => self.relative(Shift::new(unit, ordinal)?)?,
                    _ => return None,
                },
                Token::Unit(unit) => self.relative(Shift::new(unit, 1)?)?,
                Token::DayShift(days) => {
                    self.shift_by(Shift::new(Unit::Days(1), days)?, 1)?;
                    self.tell_shift("relative");
                }
                Token::Month(month) => self.after_month(month)?,
                Token::Day(day) => {
                    if self.peek() == Some(Token::Mark(b',')) {
                        self.take();
                    }
                    self.weekday(day, None);
                }
                Token::LocalZone(daylight) => {
                    self.local_daylight = daylight;
                    if self.peek() == Some(Token::Daylight) {
                        self.take();
                        self.local_daylight = Some(true);
                        self.seen.daylight += 1;
                    }
                    self.seen.local_zones += 1;
                    self.tell("local_zone");
                }
                Token::DaylightZone(offset) => {
                    self.zone = offset + HOUR;
                    self.zone_done();
                }
                Token::Zone(offset) => self.after_zone(offset)?,
                Token::LetterT => {
                    self.zone = -7 * HOUR;
                    if let Some(Token::Signed(count, _)) = self.peek() {
                        self.take();
                        self.relative_zone(count)?;
                    }
                    self.zone_done();
                }
                _ => return None,
            }
        }
    }

    fn unit(&mut self) -> Option<Unit> {
        match self.take()? {
            Token::Unit(unit) => Some(unit),
            _ => None,
        }
    }

    fn plain_number(&mut self) -> Option<Integer> {
        match self.take()? {
            Token::Number(number) => Some(number),
            _ => None,
        }
    }

    fn shift_by(&mut self, shift: Shift, factor: i64) -> Option<()> {
        self.shift.add(shift, factor)?;
        self.seen.shift = true;
        Some(())
    }

    /// 단위까지 읽은 상대 표현. 뒤에 `ago`가 올 수 있다.
    fn relative(&mut self, shift: Shift) -> Option<()> {
        let factor = match self.peek() {
            Some(Token::Ago(factor)) => {
                self.take();
                factor
            }
            _ => 1,
        };
        self.shift_by(shift, factor)?;
        self.tell_shift("relative");
        Some(())
    }

    /// 시간대 바로 뒤에 적은 상대 표현 (`UTC +1 day`).
    fn relative_zone(&mut self, count: Integer) -> Option<()> {
        let unit = self.unit()?;
        self.shift_by(Shift::new(unit, count.value)?, 1)?;
        self.tell_shift("relative");
        Some(())
    }

    fn zone_done(&mut self) {
        self.seen.zones += 1;
        self.tell("zone");
    }

    fn after_zone(&mut self, offset: i64) -> Option<()> {
        self.zone = offset;
        match self.peek() {
            Some(Token::Daylight) => {
                self.take();
                self.zone += HOUR;
            }
            Some(Token::Signed(count, negative)) => {
                self.take();
                if matches!(self.peek(), Some(Token::Unit(_))) {
                    self.relative_zone(count)?;
                } else {
                    self.zone = self.hours_and_minutes(count, negative)? + offset;
                }
            }
            _ => {}
        }
        self.zone_done();
        Some(())
    }

    /// 부호가 붙은 시간대의 값(초): `+9`, `+0530`, `+05:30`. 하루를 넘으면 받지 않는다.
    fn hours_and_minutes(&mut self, hours: Integer, negative: bool) -> Option<i64> {
        let minutes = if self.peek() == Some(Token::Mark(b':')) {
            self.take();
            let minutes = self.plain_number()?.value;
            let whole = hours.value.checked_mul(60)?;
            if negative {
                whole.checked_sub(minutes)?
            } else {
                whole.checked_add(minutes)?
            }
        } else {
            let value = if hours.digits <= 2 {
                hours.value * 100
            } else {
                hours.value
            };
            value / 100 * 60 + value % 100
        };
        (-24 * 60..=24 * 60)
            .contains(&minutes)
            .then_some(minutes * 60)
    }

    /// 시각 뒤에 붙은 시간대. 부호가 있는 수가 오면 언제나 시간대로 읽는다.
    fn zone_after_time(&mut self) -> Option<()> {
        if let Some(Token::Signed(hours, negative)) = self.peek() {
            self.take();
            self.zone = self.hours_and_minutes(hours, negative)?;
            self.seen.zones += 1;
        }
        Some(())
    }

    fn set_time(&mut self, hour: i64, minute: i64, second: i64, nanos: u32) {
        (self.hour, self.minute, self.second, self.nanos) = (hour, minute, second, nanos);
        self.meridian = None;
    }

    /// `시` 다음의 `:`부터 읽는다. `twelve`면 뒤에 오전, 오후가 올 수 있다.
    fn clock(&mut self, hour: Integer, twelve: bool) -> Option<()> {
        self.take();
        let minute = self.plain_number()?.value;
        let (mut second, mut nanos) = (0, 0);
        if self.peek() == Some(Token::Mark(b':')) {
            self.take();
            (second, nanos) = match self.take()? {
                Token::Number(whole) => (whole.value, 0),
                Token::Decimal(whole, nanos) => (whole, nanos),
                _ => return None,
            };
        }
        match self.peek() {
            Some(Token::Meridian(afternoon)) if twelve => {
                self.take();
                self.set_time(hour.value, minute, second, nanos);
                self.meridian = Some(afternoon);
            }
            _ => {
                self.zone_after_time()?;
                self.set_time(hour.value, minute, second, nanos);
            }
        }
        Some(())
    }

    fn weekday(&mut self, day: i64, ordinal: Option<i64>) {
        self.weekday = day;
        self.ordinal = ordinal.unwrap_or(0);
        self.seen.ordinal |= ordinal.is_some();
        self.seen.days += 1;
        self.tell("day");
    }

    fn date_done(&mut self, month: i64, day: i64) {
        (self.month, self.day) = (month, day);
        self.seen.dates += 1;
        self.tell("date");
    }

    fn after_month(&mut self, month: i64) -> Option<()> {
        let day = match self.take()? {
            // `jan-17-1992`
            Token::Signed(day, _) => {
                let Token::Signed(year, _) = self.take()? else {
                    return None;
                };
                self.set_year(year, true)?;
                day.value.checked_neg()?
            }
            Token::Number(day) => {
                if self.peek() == Some(Token::Mark(b',')) {
                    self.take();
                    let year = self.plain_number()?;
                    self.set_year(year, false)?;
                }
                day.value
            }
            _ => return None,
        };
        self.date_done(month, day);
        Some(())
    }

    /// `turned`면 수 앞의 `-`가 부호가 아니라 잇는 줄이다.
    fn set_year(&mut self, year: Integer, turned: bool) -> Option<()> {
        self.year = Integer {
            value: if turned {
                year.value.checked_neg()?
            } else {
                year.value
            },
            digits: year.digits,
        };
        Some(())
    }

    fn after_number(&mut self, number: Integer) -> Option<()> {
        match self.peek() {
            Some(Token::Meridian(afternoon)) => {
                self.take();
                self.set_time(number.value, 0, 0, 0);
                self.meridian = Some(afternoon);
                self.seen.times += 1;
                self.tell("time");
            }
            Some(Token::Mark(b':')) => {
                self.clock(number, true)?;
                self.seen.times += 1;
                self.tell("time");
            }
            Some(Token::Mark(b'/')) => {
                self.take();
                let second = self.plain_number()?;
                if self.peek() != Some(Token::Mark(b'/')) {
                    self.date_done(number.value, second.value);
                    return Some(());
                }
                self.take();
                let third = self.plain_number()?;
                if number.digits >= 4 {
                    self.trace.say(|| {
                        format!(
                            "warning: value {} has {} digits. Assuming YYYY/MM/DD",
                            number.value, number.digits
                        )
                    });
                    self.year = number;
                    self.date_done(second.value, third.value);
                } else {
                    self.trace.say(|| {
                        format!(
                            "warning: value {} has less than 4 digits. Assuming MM/DD/YY[YY]",
                            number.value
                        )
                    });
                    self.year = third;
                    self.date_done(number.value, second.value);
                }
            }
            Some(Token::Month(month)) => {
                self.take();
                match self.peek() {
                    Some(Token::Signed(year, _)) => {
                        self.take();
                        self.set_year(year, true)?;
                    }
                    Some(Token::Number(year)) => {
                        self.take();
                        self.set_year(year, false)?;
                    }
                    _ => {}
                }
                self.date_done(month, number.value);
            }
            Some(Token::Day(day)) => {
                self.take();
                self.weekday(day, Some(number.value));
            }
            Some(Token::Unit(unit)) => {
                self.take();
                self.relative(Shift::new(unit, number.value)?)?;
            }
            Some(Token::Signed(second, negative)) => {
                self.take();
                self.number_and_signed(number, second, negative)?;
            }
            _ => {
                self.digits(number);
                self.tell("number");
            }
        }
        Some(())
    }

    /// 수 뒤에 부호 붙은 수: `2024-03-05`, `20240305 +1 day`, `12 +09`.
    fn number_and_signed(&mut self, first: Integer, second: Integer, negative: bool) -> Option<()> {
        match self.peek() {
            Some(Token::Signed(third, _)) => {
                self.take();
                self.year = first;
                (self.month, self.day) = (second.value.checked_neg()?, third.value.checked_neg()?);
                if self.peek() != Some(Token::LetterT) {
                    self.date_done(self.month, self.day);
                    return Some(());
                }
                self.take();
                let hour = self.plain_number()?;
                match self.peek()? {
                    Token::Mark(b':') => self.clock(hour, false)?,
                    Token::Signed(..) => {
                        self.zone_after_time()?;
                        self.set_time(hour.value, 0, 0, 0);
                    }
                    _ => return None,
                }
                self.seen.times += 1;
                self.seen.dates += 1;
                self.tell("datetime");
            }
            Some(Token::Unit(unit)) => {
                self.take();
                self.digits(first);
                self.shift_by(Shift::new(unit, second.value)?, 1)?;
                self.tell_shift("hybrid");
            }
            _ => {
                self.zone = self.hours_and_minutes(second, negative)?;
                self.seen.zones += 1;
                self.set_time(first.value, 0, 0, 0);
                self.seen.times += 1;
                self.tell("time");
            }
        }
        Some(())
    }

    /// 이어 적은 숫자들: 해(`2024`), 날짜(`20240305`), 시각(`1430`).
    fn digits(&mut self, number: Integer) {
        if self.seen.dates > 0
            && self.year.digits == 0
            && !self.seen.shift
            && (self.seen.times > 0 || number.digits > 2)
        {
            self.seen.year = true;
            self.year = number;
        } else if number.digits > 4 {
            self.seen.dates += 1;
            self.day = number.value % 100;
            self.month = number.value / 100 % 100;
            self.year = Integer {
                value: number.value / 10_000,
                digits: number.digits - 4,
            };
        } else {
            self.seen.times += 1;
            if number.digits <= 2 {
                self.set_time(number.value, 0, 0, 0);
            } else {
                self.set_time(number.value / 100, number.value % 100, 0, 0);
            }
        }
    }
}

/// 현지의 시각 하나: 유닉스 시간과 그때의 달력, UTC와의 차이.
#[derive(Clone, Copy)]
struct Local {
    epoch: i64,
    civil: Civil,
    weekday: i64,
    offset: i64,
    daylight: bool,
}

/// C의 `mktime`: 달력의 시각을 유닉스 시간으로 바꾼다. 해가 넘치면 `None`이다.
fn make(
    civil: &Civil,
    daylight: Option<bool>,
    guess: &Cell<i64>,
    place_at: &dyn Fn(i64) -> Place,
) -> Option<Local> {
    let epoch = from_local(civil.count()?, daylight, guess, place_at)?;
    let place = place_at(epoch);
    let moment = DateTime::new(
        epoch,
        Zone {
            offset_seconds: place.offset,
            name: String::new(),
        },
    );
    year_fits(moment.year)?;
    Some(Local {
        epoch,
        civil: Civil::of(&moment),
        weekday: i64::from(moment.weekday),
        offset: i64::from(place.offset),
        daylight: place.daylight,
    })
}

/// 12시간제의 시를 24시간제로 바꾼다.
fn full_hour(hour: i64, meridian: Option<bool>) -> Option<i64> {
    match meridian {
        None => (0..24).contains(&hour).then_some(hour),
        Some(afternoon) => (1..=12)
            .contains(&hour)
            .then_some(hour % 12 + if afternoon { 12 } else { 0 }),
    }
}

/// 적힌 시각이 없는 시각일 때의 설명: 어디가 달라졌는지 밑줄로 가리킨다.
fn tell_invalid(trace: &mut Trace, given: &Civil, made: &Civil, zone: Option<i64>) {
    let mark = |same: bool, width: usize| {
        if same {
            String::new()
        } else {
            "-".repeat(width)
        }
    };
    let same = [
        given.year == made.year,
        given.month == made.month,
        given.day == made.day,
        given.hour == made.hour,
        given.minute == made.minute,
        given.second == made.second,
    ];
    trace.say(|| "error: invalid date/time value:".to_string());
    trace.say(|| format!("    user provided time: '{}'", given.text(zone)));
    trace.say(|| format!("       normalized time: '{}'", made.text(zone)));
    trace.say(|| {
        format!(
            "{:33}{:>4} {:>2} {:>2} {:>2} {:>2} {:>2}",
            "",
            mark(same[0], 4),
            mark(same[1], 2),
            mark(same[2], 2),
            mark(same[3], 2),
            mark(same[4], 2),
            mark(same[5], 2)
        )
        .trim_end()
        .to_string()
    });
    trace.say(|| "     possible reasons:".to_string());
    if same == [true, true, true, false, true, true] {
        trace.say(|| "       non-existing due to daylight-saving time;".to_string());
    }
    if !same[1] && !same[2] {
        trace.say(|| "       invalid day/month combination;".to_string());
    }
    trace.say(|| "       numeric values overflow;".to_string());
    trace.say(|| {
        format!(
            "       {}",
            if zone.is_some() {
                "incorrect timezone"
            } else {
                "missing timezone"
            }
        )
    });
}

/// 읽은 것을 gnulib과 같은 순서로 셈한다: 적힌 날짜와 시각 → 요일 → 상대 해·달·날 → 시간대 → 상대 시·분·초.
fn finish(
    reader: &mut Reader<'_>,
    here: &Place,
    guess: &Cell<i64>,
    place_at: &dyn Fn(i64) -> Place,
) -> Option<Moment> {
    let seen = reader.seen;
    let zone = (seen.zones > 0).then_some(reader.zone);
    let day_text = reader.day_text();
    let trace = &mut *reader.trace;
    let parts = [
        (seen.times, "time"),
        (seen.dates, "date"),
        (seen.days, "days"),
        (seen.daylight, "daylight-saving"),
        (seen.local_zones + seen.zones, "time-zone"),
    ];
    if parts.iter().any(|(count, _)| *count > 1) {
        for (_, name) in parts.iter().filter(|(count, _)| *count > 1) {
            trace.say(|| format!("error: seen multiple {name} parts"));
        }
        return None;
    }
    let mut year = reader.year.value;
    if year >= 0 && reader.year.digits == 2 {
        // 두 자리 해: 68까지는 2000년대, 69부터는 1900년대다.
        year += if year < 69 { 2000 } else { 1900 };
        trace.say(|| {
            format!(
                "warning: adjusting year value {} to {year}",
                reader.year.value
            )
        });
    }
    let fits = year_fits(year).is_some();
    if !fits {
        trace.say(|| format!("error: out-of-range year {year}"));
    }
    if !fits
        || i32::try_from(reader.month.saturating_sub(1)).is_err()
        || i32::try_from(reader.day).is_err()
    {
        trace.say(|| "error: year, month, or day overflow".to_string());
        return None;
    }
    let mut given = Civil {
        year,
        month: reader.month,
        day: reader.day,
        hour: 0,
        minute: 0,
        second: 0,
    };
    if seen.times > 0 || seen.shift && seen.dates == 0 && seen.days == 0 {
        let Some(hour) = full_hour(reader.hour, reader.meridian) else {
            let half = match reader.meridian {
                Some(false) => "am",
                Some(true) => "pm",
                None => "",
            };
            trace.say(|| format!("error: invalid hour {}{half}", reader.hour));
            return None;
        };
        (given.hour, given.minute, given.second) = (hour, reader.minute, reader.second);
        let which = if seen.times > 0 {
            "specified"
        } else {
            "current"
        };
        trace.say(|| {
            format!(
                "using {which} time as starting value: '{}'",
                given.time_text()
            )
        });
    } else {
        reader.nanos = 0;
        trace.say(|| "warning: using midnight as starting time: 00:00:00".to_string());
    }
    // 날짜도 시각도 적지 않았으면 지금의 시계로 읽는다 (시계가 겹치는 한 시간 안에서도 지금 쪽이다).
    let daylight = if seen.local_zones > 0 {
        reader.local_daylight
    } else if seen.dates + seen.days + seen.times > 0 {
        None
    } else {
        Some(here.daylight)
    };
    let made = make(&given, daylight, guess, place_at);
    let mut local = match (made, zone) {
        (Some(local), _) if local.civil == given => local,
        // 이곳의 시계에는 없어도 적힌 시간대에는 있는 시각일 수 있다.
        (made, Some(offset)) => {
            let there = |_: i64| Place {
                offset: offset as i32,
                ..Place::default()
            };
            match make(&given, None, guess, &there) {
                Some(local) if local.civil == given => local,
                _ => {
                    let made = made.map_or(given, |local| local.civil);
                    tell_invalid(trace, &given, &made, zone);
                    return None;
                }
            }
        }
        (made, None) => {
            let made = made.map_or(given, |local| local.civil);
            tell_invalid(trace, &given, &made, zone);
            return None;
        }
    };
    if seen.days > 0 && seen.dates == 0 {
        // 그날의 요일에서 가장 가까운 다음 그 요일로 간다.
        let skip = i64::from(reader.ordinal > 0 && local.weekday != reader.weekday);
        let ahead = (reader.weekday - local.weekday).rem_euclid(7);
        let days = (reader.ordinal - skip)
            .checked_mul(7)
            .and_then(|days| days.checked_add(ahead + local.civil.day));
        let moved = days
            .filter(|day| i32::try_from(*day).is_ok())
            .and_then(|day| {
                let civil = Civil { day, ..local.civil };
                make(&civil, None, guess, place_at)
            });
        let Some(moved) = moved else {
            trace.say(|| {
                format!(
                    "error: day '{day_text}' (day ordinal={} number={}) resulted in an invalid date: '{}'",
                    reader.ordinal,
                    reader.weekday,
                    // GNU는 넘친 날을 `int`에 담긴 그대로 적는다.
                    Civil {
                        day: days.map_or(local.civil.day, |days| i64::from(days as i32)),
                        ..local.civil
                    }
                    .text(zone)
                )
            });
            return None;
        };
        local = moved;
        trace.say(|| {
            format!(
                "new start date: '{day_text}' is '{}'",
                local.civil.text(zone)
            )
        });
    }
    if seen.dates == 0 && seen.days == 0 {
        trace.say(|| {
            format!(
                "using current date as starting value: '{}'",
                local.civil.date_text()
            )
        });
    }
    if seen.dates > 0 && seen.days > 0 {
        trace.say(|| format!("warning: day ({day_text}) ignored when explicit dates are given"));
    }
    trace.say(|| format!("starting date/time: '{}'", local.civil.text(zone)));

    let shift = reader.shift;
    if (shift.years, shift.months, shift.days) != (0, 0, 0) {
        if (shift.years, shift.months) != (0, 0) && local.civil.day != 15 {
            trace.say(|| "warning: when adding relative months/years, it is recommended to specify the 15th of the months".to_string());
        }
        if shift.days != 0 && local.civil.hour != 12 {
            trace.say(|| {
                "warning: when adding relative days, it is recommended to specify noon".to_string()
            });
        }
        // GNU처럼 `int`를 넘는 양은 받지 않는다.
        let fits = |value: i64, shift: i64| {
            value
                .checked_add(shift)
                .filter(|sum| i32::try_from(*sum).is_ok())
        };
        let (Some(years), Some(months), Some(day)) = (
            fits(local.civil.year - 1900, shift.years),
            fits(local.civil.month - 1, shift.months),
            fits(local.civil.day, shift.days),
        ) else {
            // GNU가 적는 그대로다: 자기 소스의 줄 번호를 말한다.
            trace.say(|| "error: parse-datetime.y:2170".to_string());
            return None;
        };
        let wanted = Civil {
            year: years + 1900,
            month: months + 1,
            day,
            ..given
        };
        let moved = make(&wanted, daylight, guess, place_at);
        // GNU는 여기서 -1초(1969-12-31 23:59:59)와 `mktime`의 실패를 가리지 못한다.
        let Some(moved) = moved.as_ref().filter(|moved| moved.epoch != -1).copied() else {
            let civil = moved.map_or(wanted, |moved| moved.civil);
            trace.say(|| {
                format!(
                    "error: adding relative date resulted in an invalid date: '{}'",
                    civil.text(zone)
                )
            });
            return None;
        };
        local = moved;
        trace.say(|| {
            format!(
                "after date adjustment ({:+} years, {:+} months, {:+} days),",
                shift.years, shift.months, shift.days
            )
        });
        trace.say(|| format!("    new date/time = '{}'", local.civil.text(zone)));
        if daylight.is_some_and(|daylight| daylight != local.daylight) {
            trace.say(|| "warning: daylight saving time changed after date adjustment".to_string());
        }
        if shift.days == 0
            && (local.civil.day != wanted.day
                || shift.months == 0 && local.civil.month != wanted.month)
        {
            let spaced = |civil: &Civil| {
                format!(
                    "{} {:02} {:02}",
                    year_text(civil.year),
                    civil.month,
                    civil.day
                )
            };
            trace.say(|| "warning: month/year adjustment resulted in shifted dates:".to_string());
            trace.say(|| format!("     adjusted Y M D: {}", spaced(&wanted)));
            trace.say(|| format!("   normalized Y M D: {}", spaced(&local.civil)));
        }
    }
    let mut start = local.epoch;
    if let Some(offset) = zone {
        let Some(moved) = start.checked_sub(offset - local.offset) else {
            trace.say(|| format!("error: timezone {offset} caused time_t overflow"));
            return None;
        };
        start = moved;
    }
    trace.say(|| format!("'{}' = {start} epoch-seconds", local.civil.text(zone)));

    let nanos = i64::from(reader.nanos) + shift.nanos;
    let later = (|| {
        start
            .checked_add(shift.hours.checked_mul(HOUR)?)?
            .checked_add(shift.minutes.checked_mul(60)?)?
            .checked_add(shift.seconds)?
            .checked_add(nanos.div_euclid(BILLION))
    })();
    let Some(later) = later else {
        trace.say(|| "error: adding relative time caused an overflow".to_string());
        return None;
    };
    if (shift.hours, shift.minutes, shift.seconds, shift.nanos) != (0, 0, 0, 0) {
        trace.say(|| {
            format!(
                "after time adjustment ({:+} hours, {:+} minutes, {:+} seconds, {:+} ns),",
                shift.hours, shift.minutes, shift.seconds, shift.nanos
            )
        });
        trace.say(|| format!("    new time = {later} epoch-seconds"));
        if trace.on && place_at(later).daylight != local.daylight {
            trace.say(|| "warning: daylight saving time changed after time adjustment".to_string());
        }
    }
    // 해가 `struct tm`을 넘는지는 GNU처럼 적는 쪽이 본다.
    Some((later, nanos.rem_euclid(BILLION) as u32))
}

/// 현지 약어의 표: 지금의 것과, 앞으로 아홉 달 안에 일광 절약 시간 여부가 달라졌을 때의 것 (GNU와 같다).
fn local_names(
    now: i64,
    here: &Place,
    place_at: &dyn Fn(i64) -> Place,
) -> Vec<(String, Option<bool>)> {
    let other = (1..=3)
        .map(|quarter| place_at(now.saturating_add(quarter * 90 * 86_400)))
        .find(|place| place.daylight != here.daylight);
    match other {
        // 한 약어를 두 시계가 함께 쓰면 어느 쪽인지 알 수 없다.
        Some(place) if place.name == here.name => vec![(place.name, None)],
        Some(place) => vec![
            (here.name.clone(), Some(here.daylight)),
            (place.name, Some(place.daylight)),
        ],
        None => vec![(here.name.clone(), Some(here.daylight))],
    }
}

/// `text`를 읽는다. `now`는 지금, `place_at`은 어느 유닉스 시간에서의 현지 시간이다.
///
/// 일광 절약 시간 여부와 약어까지 알아야 시계가 바뀌는 곳에서 GNU `date`와 같은 쪽을 고르고,
/// 현지 약어(`EST`)를 적은 시각을 가려 받는다. `guess`는 `from_local`의 것이다.
pub fn parse_in(
    text: &str,
    now: Moment,
    guess: &Cell<i64>,
    place_at: &dyn Fn(i64) -> Place,
) -> Option<Moment> {
    parse_traced(text, now, guess, place_at, &mut Trace::default())
}

/// `parse_in`과 같고, 읽은 과정을 `trace`에 적는다.
pub fn parse_traced(
    text: &str,
    now: Moment,
    guess: &Cell<i64>,
    place_at: &dyn Fn(i64) -> Place,
    trace: &mut Trace,
) -> Option<Moment> {
    let here = place_at(now.0);
    let today = Civil::of(&DateTime::new(
        now.0,
        Zone {
            offset_seconds: here.offset,
            name: String::new(),
        },
    ));
    // 빈 글은 `0`을 적은 것과 같다: 오늘 0시.
    let blank = text.bytes().all(|b| b.is_ascii_whitespace() || b == 0x0b);
    let mut reader = Reader {
        text: if blank { b"0" } else { text.as_bytes() },
        at: 0,
        ahead: None,
        local_names: local_names(now.0, &here, place_at),
        trace,
        seen: Seen::default(),
        told: Seen::default(),
        year: Integer {
            value: today.year,
            digits: 0,
        },
        month: today.month,
        day: today.day,
        hour: today.hour,
        minute: today.minute,
        second: today.second,
        nanos: now.1,
        meridian: None,
        zone: 0,
        local_daylight: None,
        ordinal: 0,
        weekday: 0,
        shift: Shift::default(),
        epoch: None,
    };
    if reader.read().is_none() {
        let rest = String::from_utf8_lossy(reader.text.get(reader.at..).unwrap_or_default());
        reader.trace.say(|| {
            if rest.is_empty() {
                "error: parsing failed".to_string()
            } else {
                format!("error: parsing failed, stopped at '{rest}'")
            }
        });
        return None;
    }
    tell_zone(&mut reader);
    let found = match reader.epoch {
        Some(epoch) => epoch,
        None => finish(&mut reader, &here, guess, place_at)?,
    };
    if trace.on {
        tell_result(trace, found, place_at);
    }
    Some(found)
}

/// 어느 시간대로 읽는가.
fn tell_zone(reader: &mut Reader<'_>) {
    if !reader.trace.on {
        return;
    }
    let mut line = "input timezone: ".to_string();
    line.push_str(&if reader.epoch.is_some() {
        "'@timespec' - always UTC".to_string()
    } else if reader.seen.zones > 0 {
        "parsed date/time string".to_string()
    } else {
        match &reader.trace.zone {
            Some(zone) if reader.trace.zone_in_text => format!("TZ=\"{zone}\" in date string"),
            Some(zone) if zone == "UTC0" => "TZ=\"UTC0\" environment value or -u".to_string(),
            Some(zone) => format!("TZ=\"{zone}\" environment value"),
            None => "system default".to_string(),
        }
    });
    if reader.seen.local_zones > 0 && reader.seen.zones == 0 && reader.local_daylight == Some(true)
    {
        line.push_str(", dst");
    }
    if reader.seen.zones > 0 {
        line.push_str(&format!(" ({})", zone_text(reader.zone)));
    }
    reader.trace.say(|| line);
}

fn tell_result(trace: &mut Trace, (seconds, nanos): Moment, place_at: &dyn Fn(i64) -> Place) {
    let zone = match trace.zone.as_deref() {
        None => "system default".to_string(),
        Some("UTC0") => "Universal Time".to_string(),
        Some(zone) => format!("TZ=\"{zone}\" environment value"),
    };
    trace.say(|| format!("timezone: {zone}"));
    trace.say(|| format!("final: {seconds}.{nanos:09} (epoch-seconds)"));
    let mut tell = |offset: i32, zone: String| {
        let moment = DateTime::new(
            seconds,
            Zone {
                offset_seconds: offset,
                name: String::new(),
            },
        );
        if moment.fits() {
            trace.say(|| format!("final: {} (UTC{zone})", Civil::of(&moment).text(None)));
        }
    };
    tell(0, String::new());
    let offset = place_at(seconds).offset;
    tell(offset, zone_text(i64::from(offset)));
}

/// `touch -t`의 꼴: `[[CC]YY]MMDDhhmm[.ss]`. 현지 시각이다.
pub fn parse_stamp(text: &str, now: Moment, place_at: &dyn Fn(i64) -> Place) -> Option<Moment> {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let (main, seconds) = text.split_once('.').unwrap_or((text, "00"));
    if !digits(main) || !digits(seconds) || seconds.len() != 2 {
        return None;
    }
    let number = |range: std::ops::Range<usize>| main[range].parse::<i64>().ok();
    let (year, rest) = match main.len() {
        8 => {
            let zone = Zone {
                offset_seconds: place_at(now.0).offset,
                name: String::new(),
            };
            (DateTime::new(now.0, zone).year, 0)
        }
        10 => {
            let short = number(0..2)?;
            (short + if short >= 69 { 1900 } else { 2000 }, 2)
        }
        12 => (number(0..4)?, 4),
        _ => return None,
    };
    let second: i64 = seconds.parse().ok()?;
    // POSIX는 60초를 다음 분의 0초로 받으라고 한다.
    let leap = i64::from(second == 60);
    let given = Civil {
        year,
        month: number(rest..rest + 2)?,
        day: number(rest + 2..rest + 4)?,
        hour: number(rest + 4..rest + 6)?,
        minute: number(rest + 6..rest + 8)?,
        second: second - leap,
    };
    let local = make(&given, None, &Cell::new(0), place_at)?;
    (local.civil == given).then_some((local.epoch + leap, 0))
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

/// 형식에 `%s`(유닉스 시간)가 있는가. `%`와 `s` 사이에는 채우는 방식과 폭이 올 수 있다.
pub fn tells_epoch(format: &str) -> bool {
    let mut rest = format;
    while let Some(at) = rest.find('%') {
        rest = rest[at + 1..]
            .trim_start_matches(|c: char| c.is_ascii_digit() || "_-0^#+EO".contains(c));
        if rest.starts_with('s') {
            return true;
        }
        rest = rest.strip_prefix('%').unwrap_or(rest);
    }
    false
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

/// 그곳의 시계로 읽은 값(UTC인 것처럼 센 초)을 C의 `mktime`처럼 유닉스 시간으로 바꾼다.
/// `daylight`는 `tm_isdst`다: 적은 시각이 그때의 시계와 어긋나면, 가까운 때에 그런 시계가 있으면 그 차이로,
/// 없으면 한 시간 차이로 센다.
///
/// `guess`는 앞서 찾은 시각의 UTC와의 차이고, 찾을 때마다 바뀐다. 처음은 0이다. glibc는 이것을 프로세스에 하나
/// 두고 먼저 짐작해 보므로, 시계가 되돌아가 두 번 있는 시각은 바로 앞에 읽은 시각과 같은 쪽이 된다.
pub fn from_local(
    local: i64,
    daylight: Option<bool>,
    guess: &Cell<i64>,
    place_at: &dyn Fn(i64) -> Place,
) -> Option<i64> {
    let epoch = search(local, daylight, guess.get(), place_at)?;
    guess.set(local.checked_sub(epoch)?);
    Some(epoch)
}

fn search(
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
        parse_in(text, NOW, &Cell::new(0), &kst).map(|(seconds, _)| seconds)
    }

    #[test]
    fn signed_numbers_after_a_time_are_zones() {
        // `+1`은 시간대로 읽히고 `day`는 하루를 더한다.
        assert_eq!(
            read("2024-03-05 12:00 +1 day"),
            Some(1_709_636_400 + 86_400)
        );
        assert_eq!(read("2024-03-05 12:00 1 day"), Some(NOW.0 + 86_400));
        assert_eq!(read("20240305 +1 day"), Some(NOW.0 + 12 * 3600));
        for wrong in ["noon", "midnight", "12:00 J", "DST"] {
            assert_eq!(read(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn each_step_can_be_explained() {
        let mut trace = Trace::on(None, false);
        let read = parse_traced(
            "2024-03-05 12:00 +0900",
            NOW,
            &Cell::new(0),
            &kst,
            &mut trace,
        );
        let lines = trace.into_lines();
        assert_eq!(read, Some(NOW));
        assert_eq!(lines[0], "parsed date part: (Y-M-D) 2024-03-05");
        assert_eq!(lines[1], "parsed time part: 12:00:00 UTC+09");
        assert!(lines.contains(&"input timezone: parsed date/time string (+09)".to_string()));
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
        let epoch = |text: &str| parse_in(text, NOW, &Cell::new(0), &kst);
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
        let read = |local, flag| from_local(local, flag, &Cell::new(0), &place);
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
        let (epoch, _) = parse_in(text, (1_768_496_400, 0), &Cell::new(0), &eastern)?;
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
