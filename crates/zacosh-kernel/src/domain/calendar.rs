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

/// 형식을 채우는 방식. 둘은 폭과 플래그, 연도를 다루는 법이 조금씩 다르다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dialect {
    /// glibc의 `strftime`: `printf '%(…)T'`, `awk`, `find`.
    Libc,
    /// gnulib의 `nstrftime`: coreutils(`date`, `ls`, `du`). 나노초를 안다.
    Gnulib { nanos: u32 },
}

/// `%` 뒤에 적힌 것 하나.
struct Directive {
    /// `-`, `_`, `0`, `+` 가운데 마지막에 적힌 것.
    flag: Option<char>,
    upper: bool,
    swap: bool,
    width: Option<usize>,
    /// `E`나 `O`.
    modifier: Option<char>,
    /// `%:z`의 쌍점 수.
    colons: usize,
    /// 글이 여기서 끝났으면 `None`이다.
    conversion: Option<char>,
    /// 형식 글에서 차지하는 바이트 수.
    length: usize,
}

impl Directive {
    /// `text`는 `%`로 시작한다.
    fn read(text: &str, gnulib: bool) -> Self {
        let bytes = text.as_bytes();
        let (mut flag, mut upper, mut swap) = (None, false, false);
        let mut at = 1;
        while let Some(byte) = bytes.get(at) {
            match byte {
                b'-' | b'_' | b'0' => flag = Some(char::from(*byte)),
                b'+' if gnulib => flag = Some('+'),
                b'^' => upper = true,
                b'#' => swap = true,
                _ => break,
            }
            at += 1;
        }
        let mut width = None;
        while let Some(digit) = bytes.get(at).filter(|byte| byte.is_ascii_digit()) {
            // C의 `int`를 넘는 폭은 그 끝값이다.
            width = Some((width.unwrap_or(0) * 10 + usize::from(digit - b'0')).min(0x7fff_ffff));
            at += 1;
        }
        let modifier = match bytes.get(at) {
            Some(b'E') => Some('E'),
            Some(b'O') => Some('O'),
            _ => None,
        };
        at += usize::from(modifier.is_some());
        let colons = if gnulib {
            bytes[at..].iter().take_while(|byte| **byte == b':').count()
        } else {
            0
        };
        // 쌍점은 `z` 앞에서만 뜻이 있다. 아니면 첫 쌍점까지가 모르는 지시자다.
        let colons = if bytes.get(at + colons) == Some(&b'z') {
            colons
        } else {
            0
        };
        let conversion = text[at + colons..].chars().next();
        Self {
            flag,
            upper,
            swap,
            width,
            modifier,
            colons,
            conversion,
            length: at + colons + conversion.map_or(0, char::len_utf8),
        }
    }

    /// 이 지시자가 받지 않는 `E`·`O` 수식어나 쌍점인가 (GNU date와 gawk으로 하나하나 확인했다).
    fn refused(&self, conversion: char) -> bool {
        // `%:z`의 쌍점은 셋까지다.
        if self.colons > 3 {
            return true;
        }
        match self.modifier {
            Some('E') => "aAbBhdDeFgGHIjklmMNSUVWw".contains(conversion),
            Some('O') => "aAcDFxXY".contains(conversion),
            _ => false,
        }
    }
}

/// 수 하나를 채우는 데 드는 것.
struct Number {
    value: u64,
    negative: bool,
    /// 폭을 적지 않았을 때의 자릿수.
    digits: usize,
    /// 플래그가 없을 때 빈칸으로 채운다 (`%e`).
    spaced: bool,
}

impl Number {
    fn new(value: impl Into<i64>, digits: usize) -> Self {
        let value = value.into();
        Self {
            value: value.unsigned_abs(),
            negative: value < 0,
            digits,
            spaced: false,
        }
    }

    fn spaced(value: impl Into<i64>, digits: usize) -> Self {
        Self {
            spaced: true,
            ..Self::new(value, digits)
        }
    }

    /// 부호까지 `field`자리에 맞춘다.
    fn fill(&self, flag: Option<char>, field: usize, plus: bool) -> String {
        let sign = match (self.negative, plus) {
            (true, _) => "-",
            (false, true) => "+",
            (false, false) => "",
        };
        let text = self.value.to_string();
        let missing = field.saturating_sub(sign.len() + text.len());
        match flag.or(self.spaced.then_some('_')) {
            Some('-') => format!("{sign}{text}"),
            Some('_') => format!("{}{sign}{text}", " ".repeat(missing)),
            _ => format!("{sign}{}{text}", "0".repeat(missing)),
        }
    }

    /// 폭은 기본 자릿수보다 넓을 때만 듣고, `-`는 폭을 빈칸으로 채운다.
    fn libc(&self, directive: &Directive) -> String {
        let width = directive.width.unwrap_or(0);
        let text = self.fill(directive.flag, self.digits.max(width), false);
        format!("{text:>width$}")
    }

    /// 폭을 적으면 그것이 자릿수다. `-`는 폭도 채우지 않는다.
    fn gnulib(&self, directive: &Directive) -> String {
        let field = directive.width.unwrap_or(self.digits);
        self.fill(directive.flag, field, false)
    }

    /// gnulib의 연도(기본 네 자리)와 세기, 연도의 끝 두 자리. `+`는 수가 제 자릿수를 넘거나 폭을 그보다
    /// 넓게 주었을 때만 부호를 적는다.
    fn gnulib_year(&self, flag: Option<char>, width: Option<usize>) -> String {
        let limit = if self.digits == 2 { 99 } else { 9999 };
        let plus = flag == Some('+')
            && (self.value > limit || width.is_some_and(|width| width > self.digits));
        self.fill(flag, width.unwrap_or(self.digits), plus)
    }
}

/// 지시자 하나가 내는 것.
enum Piece {
    Number(Number),
    /// 글. 대소문자를 바꾸고 폭을 채운다.
    Text(String),
    /// 다 채운 것.
    Done(String),
}

impl DateTime {
    /// 유닉스 시간을 `zone`의 현지 시각으로 나눈다.
    pub fn new(epoch: i64, zone: Zone) -> Self {
        // 끝값 근처에서도 넘치지 않게 한다. 그런 해는 [`DateTime::fits`]가 거른다.
        let local = epoch.saturating_add(i64::from(zone.offset_seconds));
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

    /// C의 `struct tm`에 들어가는 해인가. 이 밖의 시각은 GNU 도구가 받지 않는다.
    pub fn fits(&self) -> bool {
        i32::try_from(self.year - 1900).is_ok()
    }

    /// glibc의 `strftime`처럼 형식을 채운다.
    ///
    /// `printf '%(…)T'`, `awk`, `find`가 쓰는 꼴이다. 연도를 네 자리로 채우지 않는다.
    pub fn format(&self, format: &str) -> String {
        self.fill(format, Dialect::Libc)
    }

    /// coreutils(gnulib의 `nstrftime`)처럼 형식을 채운다. `date`와 `ls --time-style=+…`가 쓰는 꼴이다.
    ///
    /// [`DateTime::format`]과 다른 점: 연도를 네 자리로 채우고, `+` 플래그와 `%N`, `%q`, `%:z`를 알고,
    /// `%F`는 다섯 자리가 넘는 연도 앞에 `+`를 붙인다.
    pub fn format_gnulib(&self, format: &str, nanos: u32) -> String {
        self.fill(format, Dialect::Gnulib { nanos })
    }

    fn fill(&self, format: &str, dialect: Dialect) -> String {
        let mut out = String::with_capacity(format.len() * 2);
        let mut rest = format;
        while let Some(at) = rest.find('%') {
            out.push_str(&rest[..at]);
            rest = &rest[at..];
            let directive = Directive::read(rest, dialect != Dialect::Libc);
            let (written, after) = rest.split_at(directive.length);
            self.directive(&mut out, &directive, written, dialect);
            rest = after;
        }
        out.push_str(rest);
        out
    }

    /// 지시자 하나를 채운다. `written`은 적힌 그대로의 글이다.
    fn directive(&self, out: &mut String, directive: &Directive, written: &str, dialect: Dialect) {
        let gnulib = dialect != Dialect::Libc;
        let (mut upper, mut lower) = (directive.upper, false);
        // `#`: 이름은 대문자로, 대문자뿐인 말(`PM`, `KST`)은 소문자로. 수와 날짜에는 뜻이 없다.
        match directive.conversion {
            Some('b' | 'B' | 'h') if directive.swap => upper = true,
            Some('a' | 'A') if directive.swap && directive.modifier.is_none() => upper = true,
            Some('p' | 'Z') if directive.swap => lower = true,
            Some('P') => lower = true,
            _ => {}
        }
        let known = directive
            .conversion
            .filter(|conversion| !directive.refused(*conversion))
            .and_then(|conversion| {
                match dialect {
                    Dialect::Gnulib { nanos } => self.gnulib_piece(conversion, directive, nanos),
                    Dialect::Libc => None,
                }
                .or_else(|| self.piece(conversion, directive))
            });
        let text = match known {
            Some(Piece::Done(text)) => return out.push_str(&text),
            Some(Piece::Number(number)) if !gnulib => return out.push_str(&number.libc(directive)),
            // gnulib은 `O`가 붙은 수를 libc에 맡기고, 폭은 글처럼 채운다.
            Some(Piece::Number(number)) if directive.modifier != Some('O') || number.negative => {
                return out.push_str(&number.gnulib(directive));
            }
            Some(Piece::Number(number)) => number.fill(None, number.digits, false),
            Some(Piece::Text(text)) => text,
            // 모르는 지시자는 적힌 그대로 내보낸다.
            None => written.to_string(),
        };
        let text = match (lower, upper) {
            (true, _) => text.to_lowercase(),
            (false, true) => text.to_uppercase(),
            (false, false) => text,
        };
        let width = if gnulib && directive.flag == Some('-') {
            0
        } else {
            directive.width.unwrap_or(0)
        };
        let fill = if matches!(directive.flag, Some('0' | '+')) {
            '0'
        } else {
            ' '
        };
        let missing = width.saturating_sub(text.chars().count());
        out.extend(std::iter::repeat_n(fill, missing));
        out.push_str(&text);
    }

    /// 두 꼴이 같이 아는 지시자.
    fn piece(&self, conversion: char, directive: &Directive) -> Option<Piece> {
        // libc는 연도를 `int`로 셈해서 2147483647년을 넘으면 음수가 된다.
        let wrapped = |year: i64| i64::from(year as i32);
        let number = |value: u32, digits| Piece::Number(Number::new(value, digits));
        let iso_weekday = (self.weekday + 6) % 7;
        Some(match conversion {
            'a' => Piece::Text(WEEKDAYS[self.weekday as usize][..3].to_string()),
            'A' => Piece::Text(WEEKDAYS[self.weekday as usize].to_string()),
            'b' | 'h' => Piece::Text(MONTHS[self.month as usize - 1][..3].to_string()),
            'B' => Piece::Text(MONTHS[self.month as usize - 1].to_string()),
            'c' => Piece::Text(self.format("%a %b %e %H:%M:%S %Y")),
            'C' => Piece::Number(Number::new(wrapped(self.year).div_euclid(100), 1)),
            'd' => number(self.day, 2),
            'D' | 'x' => Piece::Text(self.format("%m/%d/%y")),
            'e' => Piece::Number(Number::spaced(self.day, 2)),
            'F' => Piece::Text(self.format("%Y-%m-%d")),
            'g' => {
                let year = wrapped(self.iso_week().0);
                Piece::Number(Number::new(year.rem_euclid(100), 2))
            }
            'G' => Piece::Number(Number::new(wrapped(self.iso_week().0), 1)),
            'H' => number(self.hour, 2),
            'I' => number(self.hour12(), 2),
            'j' => number(self.year_day + 1, 3),
            'k' => Piece::Number(Number::spaced(self.hour, 2)),
            'l' => Piece::Number(Number::spaced(self.hour12(), 2)),
            'm' => number(self.month, 2),
            'M' => number(self.minute, 2),
            'n' => Piece::Text("\n".to_string()),
            'p' | 'P' => Piece::Text(if self.hour < 12 { "AM" } else { "PM" }.to_string()),
            'r' => Piece::Text(self.format("%I:%M:%S %p")),
            'R' => Piece::Text(self.format("%H:%M")),
            // libc는 이 수의 폭을 글처럼 채운다.
            's' => Piece::Text(self.epoch.to_string()),
            'S' => number(self.second, 2),
            't' => Piece::Text("\t".to_string()),
            'T' | 'X' => Piece::Text(self.format("%H:%M:%S")),
            'u' => number(iso_weekday + 1, 1),
            'U' => number((self.year_day + 7 - self.weekday) / 7, 2),
            'V' => number(self.iso_week().1, 2),
            'w' => number(self.weekday, 1),
            'W' => number((self.year_day + 7 - iso_weekday) / 7, 2),
            'y' => Piece::Number(Number::new(self.year.rem_euclid(100), 2)),
            'Y' => Piece::Number(Number::new(wrapped(self.year), 1)),
            'z' => {
                // libc는 부호와 수를 따로따로 폭에 맞춘다.
                let width = match directive.flag {
                    Some('0') => "0".repeat(directive.width.unwrap_or(0).saturating_sub(1)),
                    _ => " ".repeat(directive.width.unwrap_or(0).saturating_sub(1)),
                };
                let minutes = self.zone.offset_seconds.unsigned_abs() / 60;
                let clock = Number::new(minutes / 60 * 100 + minutes % 60, 4).libc(directive);
                Piece::Done(format!("{width}{}{clock}", self.zone_sign()))
            }
            'Z' => Piece::Text(self.zone.name.clone()),
            '%' => Piece::Text("%".to_string()),
            _ => return None,
        })
    }

    fn zone_sign(&self) -> char {
        if self.zone.offset_seconds < 0 {
            '-'
        } else {
            '+'
        }
    }

    /// gnulib이 libc와 다르게 채우거나 혼자 아는 지시자. 나머지는 `None`이다.
    fn gnulib_piece(&self, conversion: char, directive: &Directive, nanos: u32) -> Option<Piece> {
        let (value, negative) = (self.year.unsigned_abs(), self.year < 0);
        let (flag, width) = (directive.flag, directive.width);
        // `E`가 붙은 연도와, 음수가 아닌 수에 `O`가 붙은 것은 libc의 `strftime`에 맡긴다.
        let by_libc = match (conversion, directive.modifier) {
            ('Y' | 'C' | 'y', Some('E')) | ('y' | 'g', Some('O')) => true,
            ('C', Some('O')) => !negative,
            ('G', Some('O')) => self.iso_week().0 >= 0,
            _ => false,
        };
        // `O`가 붙은 `%z`와 `%q`도 libc에 맡겨지지만, libc가 모르는 글자는 적힌 그대로 돌아온다. 쌍점이 있으면
        // gnulib이 libc에 첫 쌍점까지만 넘긴다.
        if directive.modifier == Some('O') {
            match conversion {
                'q' => return Some(Piece::Text("%Oq".to_string())),
                'z' if self.zone_sign() == '+' => {
                    return Some(Piece::Text(match directive.colons {
                        0 => self.format("%z"),
                        _ => "%O:".to_string(),
                    }));
                }
                _ => {}
            }
        }
        if by_libc {
            return Some(Piece::Text(self.format(&format!("%{conversion}"))));
        }
        let field = |value: u64, negative: bool, digits: usize| Number {
            value,
            negative,
            digits,
            spaced: false,
        };
        let year = |value, negative, digits| {
            Piece::Done(field(value, negative, digits).gnulib_year(flag, width))
        };
        Some(match conversion {
            'Y' => year(value, negative, 4),
            // 기원전의 세기는 0 쪽으로 자르고 부호를 따로 적는다 (-1년은 `-0`).
            'C' => year(value / 100, negative, 2),
            'y' => year(value % 100, false, 2),
            'G' => {
                let iso = self.iso_week().0;
                year(iso.unsigned_abs(), iso < 0, 4)
            }
            'g' => {
                // gnulib의 셈을 그대로 옮겼다. 1900년부터 센 해의 나머지에 주 때문에 생긴 차이를 더한다.
                let iso = self.iso_week().0;
                let rest = ((self.year - 1900) % 100 + (iso - self.year)) % 100;
                let rest = match rest {
                    0.. => rest,
                    _ if iso < 0 => -rest,
                    _ => rest + 100,
                };
                year(rest.unsigned_abs(), false, 2)
            }
            'D' => {
                let short = field(value % 100, false, 2).gnulib_year(flag, None);
                Piece::Text(self.format("%m/%d/") + &short)
            }
            'F' => {
                // 플래그도 폭도 없으면 `%+4Y-%m-%d`다. 폭은 `-%m-%d`의 여섯 글자를 뺀 만큼이 연도의 것이다.
                let (flag, width) = match (flag, width) {
                    (None, None) => (Some('+'), 4),
                    _ => (flag, width.unwrap_or(0).saturating_sub(6)),
                };
                let year = field(value, negative, 4).gnulib_year(flag, Some(width));
                Piece::Text(year + &self.format("-%m-%d"))
            }
            's' => Piece::Done(Number::new(self.epoch, 1).gnulib(directive)),
            'q' => Piece::Number(Number::new((self.month - 1) / 3 + 1, 1)),
            'N' => Piece::Done(nanoseconds(nanos, flag, width)),
            'z' => self.gnulib_offset(directive),
            _ => return None,
        })
    }

    /// `%z`, `%:z`(시:분), `%::z`(시:분:초), `%:::z`(필요한 만큼). 폭에는 부호가 든다.
    fn gnulib_offset(&self, directive: &Directive) -> Piece {
        let total = self.zone.offset_seconds.unsigned_abs();
        let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
        let (text, digits) = match directive.colons {
            0 => ((hours * 100 + minutes).to_string(), 5),
            1 => (format!("{hours}:{minutes:02}"), 6),
            2 => (format!("{hours}:{minutes:02}:{seconds:02}"), 9),
            3 if seconds != 0 => (format!("{hours}:{minutes:02}:{seconds:02}"), 9),
            3 if minutes != 0 => (format!("{hours}:{minutes:02}"), 6),
            _ => (hours.to_string(), 3),
        };
        let sign = self.zone_sign();
        let missing = directive
            .width
            .unwrap_or(digits)
            .saturating_sub(1 + text.len());
        Piece::Done(match directive.flag {
            Some('-') => format!("{sign}{text}"),
            Some('_') => format!("{}{sign}{text}", " ".repeat(missing)),
            _ => format!("{sign}{}{text}", "0".repeat(missing)),
        })
    }
}

/// `%N`. 폭을 주면 앞에서부터 그만큼 적는다 (`%3N`은 밀리초). `-`는 끝의 0을 빼고, `_`는 빈칸으로 바꾼다.
fn nanoseconds(nanos: u32, flag: Option<char>, width: Option<usize>) -> String {
    let width = width.unwrap_or(9);
    let digits = format!("{nanos:09}");
    let digits = &digits[..width.min(9)];
    let trimmed = &digits[..digits.trim_end_matches('0').len().max(1).min(digits.len())];
    match flag {
        Some('-') => trimmed.to_string(),
        Some('_') => format!("{trimmed:<width$}"),
        _ => format!("{digits:0<width$}"),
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
        let show = |epoch| utc(epoch).format_gnulib("%F|%Y|%C|%y|%G|%g|%c|%x|%D", 0);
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
            old.format_gnulib("%-Y|%_Y|%5Y|%_5Y|%+Y|%+5Y|%-_6Y|%_-6Y|%EY|%05EY|%_5EY", 0),
            "99|  99|00099|   99|0099|+0099|    99|99|99|00099|   99"
        );
        assert_eq!(
            old.format_gnulib("%-F|%+F|%5F|%10F|%_10F|%012F|%+12F|%-12F|%12D|%-12D", 0),
            "99-03-01|99-03-01|99-03-01|0099-03-01|  99-03-01|000099-03-01|+00099-03-01|99-03-01|    03/01/99|03/01/99"
        );
        let far = utc(327_403_382_400);
        assert_eq!(
            far.format_gnulib("%+Y|%+C|%+3y|%+G|%-F|%+F|%10F", 0),
            "+12345|+123|+45|+12345|12345-01-01|+12345-01-01|12345-01-01"
        );
        assert_eq!(
            utc(1_104_537_600).format_gnulib("%_D|%-D|%+D", 0),
            "01/01/ 5|01/01/5|01/01/05"
        );
    }

    #[test]
    fn gnulib_writes_refused_directives_as_they_are() {
        let time = utc(0);
        assert_eq!(
            time.format_gnulib("%OY|%EF|%12EF|%EEY|%Ed|%Od|%5!|%+!|%#c", 0),
            "%OY|%EF|       %12EF|%EEY|%Ed|01|  %5!|%+!|Thu Jan  1 00:00:00 1970"
        );
        // 끝나지 않은 지시자도 적힌 그대로다. 폭은 듣는다.
        assert_eq!(time.format_gnulib("%+5", 0), "00%+5");
        assert_eq!(time.format_gnulib("a%5", 0), "a   %5");
        assert_eq!(time.format_gnulib("%-5E", 0), "%-5E");
        assert_eq!(time.format_gnulib("%", 0), "%");
        // 쌍점은 `z`의 것이다.
        assert_eq!(time.format_gnulib("%:Y|%5:Y|%::d", 0), "%:Y|  %5:Y|%::d");
        // `O`가 붙은 수는 libc가 적고, 폭은 빈칸으로 채운다.
        assert_eq!(
            utc(-59_037_897_600).format_gnulib("%OC|%OG|%5Oy|%5Od|%05Od|%-5Od|%#Ed|%#Q", 0),
            "0|99|   99|   01|00001|01|%#Ed|%#Q"
        );
    }

    #[test]
    fn gnulib_offsets_quarters_and_nanoseconds() {
        let at = |offset_seconds: i32, format: &str| {
            let name = "XXX".to_string();
            let zone = Zone {
                offset_seconds,
                name,
            };
            DateTime::new(0, zone).format_gnulib(format, 0)
        };
        let format = "%z|%6z|%_z|%-z|%_10z|%-10z|%:z|%_:z|%-:z|%9:z|%::z|%:::z|%_:::z|%6:::z";
        assert_eq!(
            at(32_400, format),
            "+0900|+00900| +900|+900|      +900|+900|+09:00| +9:00|+9:00|+00009:00|+09:00:00|+09| +9|+00009"
        );
        assert_eq!(
            at(-12_600, "%z|%-z|%:::z|%-:::z"),
            "-0330|-330|-03:30|-3:30"
        );
        assert_eq!(at(20_730, "%:z|%:::z"), "+05:45|+05:45:30");
        assert_eq!(at(-1800, "%-z|%_z|%_:z"), "-30|  -30| -0:30");
        assert_eq!(at(0, "%::::z|%:Ez"), "%::::z|%:Ez");
        assert_eq!(
            utc(1_122_854_400).format_gnulib("%q|%5q|%Oq", 0),
            "3|00003|%Oq"
        );
        assert_eq!(
            utc(0).format_gnulib("%-5Oq|%5Oq|%05Oq|%^Oq", 0),
            "%Oq|  %Oq|00%Oq|%OQ"
        );
        // `O`는 음수가 아닌 차이에서만 libc에 맡긴다.
        assert_eq!(
            at(32_400, "%-Oz|%8Oz|%08Oz|%O:z|%E:z"),
            "+0900|   +0900|000+0900|%O:|+09:00"
        );
        assert_eq!(
            at(-12_600, "%-Oz|%8Oz|%O:z|%O::::z"),
            "-330|-0000330|-03:30|%O::::z"
        );
        let nanos = |nanos| utc(0).format_gnulib("%N|%-N|%_N|%3N|%-3N|%_3N|%12N|%_12N", nanos);
        assert_eq!(
            nanos(123_450_000),
            "123450000|12345|12345    |123|123|123|123450000000|12345       "
        );
        assert_eq!(
            nanos(0),
            "000000000|0|0        |000|0|0  |000000000000|0           "
        );
    }

    /// 기댓값은 모두 gawk(glibc 2.28)의 `strftime`이 내는 것이다.
    #[test]
    fn libc_widths_and_modifiers() {
        let time = utc(1_704_112_496);
        assert_eq!(
            time.format("%1d|%-3d|%_3d|%03e|%12s|%012s|%5z|%05z|%-z|%_z|%5Od"),
            "01|  1|  1|001|  1704112496|001704112496|    +00000|0000+00000|+0|+   0|00001"
        );
        assert_eq!(
            time.format("%#p|%^P|%#c|%#a|%Ed|%#Eb|%OY|%5Q|%5|%:z|%N"),
            "pm|pm|Mon Jan  1 12:34:56 2024|MON|%Ed|%#EB|%OY|  %5Q|  %5|%:z|%N"
        );
        assert_eq!(utc(-59_037_897_600).format("%C|%3C|%EC"), "0|000|0");
        assert_eq!(utc(-62_198_755_200).format("%C|%_3C|%y"), "-1| -1|99");
        assert_eq!(
            utc(67_768_036_160_186_096).format("%Y|%g"),
            "-2147481749|51"
        );
    }

    #[test]
    fn years_outside_struct_tm_do_not_fit() {
        assert!(utc(67_768_036_191_676_799).fits() && !utc(67_768_036_191_676_800).fits());
        assert!(utc(-67_768_040_609_740_800).fits() && !utc(-67_768_040_609_740_801).fits());
        assert!(!utc(i64::MAX).fits() && !utc(i64::MIN).fits());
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
