//! `date`: 시각을 정해진 모양으로 보여 준다.

use std::io;
use std::time::SystemTime;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::calendar::{DateTime, Zone, zone_from_tz};
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::zonefile::ZoneFile;

use super::{text, unix};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::date_text;
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "date",
    run,
    help: "\
Usage: date [OPTION]... [+FORMAT]
  or:  date [-u|--utc|--universal] [MMDDhhmm[[CC]YY][.ss]]
Display the current time in the given FORMAT, or set the system date.

Mandatory arguments to long options are mandatory for short options too.
  -d, --date=STRING          display time described by STRING, not 'now'
      --debug                annotate the parsed date,
                              and warn about questionable usage to stderr
  -f, --file=DATEFILE        like --date; once for each line of DATEFILE
  -I[FMT], --iso-8601[=FMT]  output date/time in ISO 8601 format.
                               FMT='date' for date only (the default),
                               'hours', 'minutes', 'seconds', or 'ns'
                               for date and time to the indicated precision.
                               Example: 2006-08-14T02:34:56-06:00
  -R, --rfc-email            output date and time in RFC 5322 format.
                               Example: Mon, 14 Aug 2006 02:34:56 -0600
      --rfc-3339=FMT         output date/time in RFC 3339 format.
                               FMT='date', 'seconds', or 'ns'
                               for date and time to the indicated precision.
                               Example: 2006-08-14 02:34:56-06:00
  -r, --reference=FILE       display the last modification time of FILE
  -s, --set=STRING           set time described by STRING
  -u, --utc, --universal     print or set Coordinated Universal Time (UTC)
      --help     display this help and exit
      --version  output version information and exit

FORMAT controls the output.  Interpreted sequences are:

  %%   a literal %
  %a   locale's abbreviated weekday name (e.g., Sun)
  %A   locale's full weekday name (e.g., Sunday)
  %b   locale's abbreviated month name (e.g., Jan)
  %B   locale's full month name (e.g., January)
  %c   locale's date and time (e.g., Thu Mar  3 23:05:25 2005)
  %C   century; like %Y, except omit last two digits (e.g., 20)
  %d   day of month (e.g., 01)
  %D   date; same as %m/%d/%y
  %e   day of month, space padded; same as %_d
  %F   full date; like %+4Y-%m-%d
  %g   last two digits of year of ISO week number (see %G)
  %G   year of ISO week number (see %V); normally useful only with %V
  %h   same as %b
  %H   hour (00..23)
  %I   hour (01..12)
  %j   day of year (001..366)
  %k   hour, space padded ( 0..23); same as %_H
  %l   hour, space padded ( 1..12); same as %_I
  %m   month (01..12)
  %M   minute (00..59)
  %n   a newline
  %N   nanoseconds (000000000..999999999)
  %p   locale's equivalent of either AM or PM; blank if not known
  %P   like %p, but lower case
  %q   quarter of year (1..4)
  %r   locale's 12-hour clock time (e.g., 11:11:04 PM)
  %R   24-hour hour and minute; same as %H:%M
  %s   seconds since 1970-01-01 00:00:00 UTC
  %S   second (00..60)
  %t   a tab
  %T   time; same as %H:%M:%S
  %u   day of week (1..7); 1 is Monday
  %U   week number of year, with Sunday as first day of week (00..53)
  %V   ISO week number, with Monday as first day of week (01..53)
  %w   day of week (0..6); 0 is Sunday
  %W   week number of year, with Monday as first day of week (00..53)
  %x   locale's date representation (e.g., 12/31/99)
  %X   locale's time representation (e.g., 23:13:48)
  %y   last two digits of year (00..99)
  %Y   year
  %z   +hhmm numeric time zone (e.g., -0400)
  %:z  +hh:mm numeric time zone (e.g., -04:00)
  %::z  +hh:mm:ss numeric time zone (e.g., -04:00:00)
  %:::z  numeric time zone with : to necessary precision (e.g., -04, +05:30)
  %Z   alphabetic time zone abbreviation (e.g., EDT)

By default, date pads numeric fields with zeroes.
The following optional flags may follow '%':

  -  (hyphen) do not pad the field
  _  (underscore) pad with spaces
  0  (zero) pad with zeros
  +  pad with zeros, and put '+' before future years with >4 digits
  ^  use upper case if possible
  #  use opposite case if possible

After any flags comes an optional field width, as a decimal number;
then an optional modifier, which is either
E to use the locale's alternate representations if available, or
O to use the locale's alternate numeric symbols if available.

Examples:
Convert seconds since the epoch (1970-01-01 UTC) to a date
  $ date --date='@2147483647'

Show the time on the west coast of the US (use tzselect(1) to find TZ)
  $ TZ='America/Los_Angeles' date

Show the local time for 9AM next Friday on the west coast of the US
  $ date --date='TZ=\"America/Los_Angeles\" 09:00 next Fri'
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("d", "date").value(),
    Spec::long("debug"),
    Spec::new("f", "file").value(),
    Spec::new("I", "iso-8601").optional(),
    Spec::new("R", "rfc-email"),
    Spec::long("rfc-2822"),
    Spec::long("rfc-822"),
    Spec::long("rfc-3339").value(),
    Spec::new("r", "reference").value(),
    Spec::new("s", "set").value(),
    Spec::new("u", "utc"),
    Spec::long("universal"),
];

/// 시간대의 차이를 `+09:00`처럼 적는다. `colons`는 `%:z`의 쌍점 수다.
fn offset_text(seconds: i32, colons: usize) -> String {
    let sign = if seconds < 0 { '-' } else { '+' };
    let total = seconds.unsigned_abs();
    let (hours, minutes, rest) = (total / 3600, total / 60 % 60, total % 60);
    match colons {
        1 => format!("{sign}{hours:02}:{minutes:02}"),
        2 => format!("{sign}{hours:02}:{minutes:02}:{rest:02}"),
        _ if rest != 0 => format!("{sign}{hours:02}:{minutes:02}:{rest:02}"),
        _ if minutes != 0 => format!("{sign}{hours:02}:{minutes:02}"),
        _ => format!("{sign}{hours:02}"),
    }
}

/// 형식을 채운다. 달력 쪽이 모르는 `%N`(나노초)과 `%:z`는 여기서 채운다.
fn render(format: &str, moment: &DateTime, nanos: u32) -> String {
    let chars: Vec<char> = format.chars().collect();
    let mut out = String::new();
    let mut at = 0;
    while at < chars.len() {
        if chars[at] != '%' {
            out.push(chars[at]);
            at += 1;
            continue;
        }
        let start = at;
        at += 1;
        while at < chars.len() && matches!(chars[at], '-' | '_' | '0' | '^' | '#' | '+') {
            at += 1;
        }
        let flags_end = at;
        let mut width: Option<usize> = None;
        while let Some(digit) = chars.get(at).and_then(|c| c.to_digit(10)) {
            width = Some(width.unwrap_or(0) * 10 + digit as usize);
            at += 1;
        }
        let mut colons = 0;
        while chars.get(at) == Some(&':') {
            colons += 1;
            at += 1;
        }
        // `E`·`O` 수식어는 하나만 읽고, 뜻은 달력 쪽이 안다.
        let modifier = chars.get(at).copied().filter(|c| matches!(c, 'E' | 'O'));
        if modifier.is_some() {
            at += 1;
        }
        match chars.get(at) {
            None => {
                out.extend(&chars[start..]);
                break;
            }
            Some('N') if modifier != Some('E') => {
                let digits = format!("{nanos:09}");
                if chars[start + 1..flags_end].contains(&'-') {
                    out.push_str(&nanos.to_string());
                } else {
                    // 폭을 주면 앞에서부터 그만큼만 적는다 (`%3N`은 밀리초).
                    let width = width.unwrap_or(9);
                    out.push_str(&digits[..width.min(9)]);
                    out.push_str(&"0".repeat(width.saturating_sub(9)));
                }
            }
            Some('z') if colons > 0 => {
                out.push_str(&offset_text(moment.zone.offset_seconds, colons));
            }
            Some(_) => {
                let directive: String = chars[start..=at].iter().filter(|c| **c != ':').collect();
                out.push_str(&moment.format_gnulib(&directive));
            }
        }
        at += 1;
    }
    out
}

/// 시간대 자료가 놓이는 곳.
const ZONES: &str = "/usr/share/zoneinfo";

/// 이름이 가리키는 시간대 파일을 읽는다. 자료가 없거나 그런 이름이 없으면 `None`이다.
fn zone_named(context: &ToolContext<'_>, tz: &str) -> Option<ZoneFile> {
    use std::io::Read;
    let name = tz.strip_prefix(':').unwrap_or(tz);
    // 자료 폴더 안의 파일만 읽는다.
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
    if name.len() > 255 || !name.split('/').all(|part| plain(part) && !device(part)) {
        return None;
    }
    let mut bytes = Vec::new();
    // 시간대 파일은 몇 KB다. 그보다 훨씬 큰 것은 시간대 파일이 아니다.
    context
        .files
        .open(&context.resolve(&format!("{ZONES}/{name}")))
        .ok()?
        .take(1 << 20)
        .read_to_end(&mut bytes)
        .ok()?;
    ZoneFile::parse(&bytes)
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let utc = parsed.has("utc") || parsed.has("universal");
    // `TZ`가 있으면 그 시간대, 없으면 Windows에 설정된 시간대다.
    let fixed = if utc {
        Some(Zone {
            offset_seconds: 0,
            name: "UTC".to_string(),
        })
    } else {
        context.variable("TZ").and_then(zone_from_tz)
    };
    // `TZ=Europe/Berlin` 같은 지역 이름은 시간대 자료가 설치되어 있으면(`dnf install tzdata`) 그 파일로 안다.
    // 자료에 있는 이름이 먼저다 (`EST5EDT`도 자료에 있고, 거기에는 일광 절약 시간이 적혀 있다). 다음은
    // 규칙까지 적힌 POSIX 글(`CET-1CEST,M3.5.0,M10.5.0/3`)이다.
    let named = match context.variable("TZ") {
        Some(tz) if !utc => zone_named(context, tz).or_else(|| ZoneFile::from_posix(tz)),
        _ => None,
    };
    let clock = context.clock;
    let zone_at = |epoch: i64| match (&named, &fixed) {
        (Some(file), _) => file.zone_at(epoch),
        (None, Some(zone)) => zone.clone(),
        (None, None) => clock.zone_at(epoch),
    };
    // 글로 적은 날짜를 읽을 때 쓰는 현지 시간. 시간대 파일이 없으면(Windows의 시간대) 일광 절약 시간인지는
    // 반년 앞뒤보다 시계가 앞서 있는가로 안다.
    let place_at = |epoch: i64| {
        let zone = zone_at(epoch);
        let daylight = match (&named, &fixed) {
            (Some(file), _) => file.daylight_at(epoch),
            (None, Some(_)) => false,
            (None, None) => {
                const HALF_YEAR: i64 = 182 * 86_400;
                [-HALF_YEAR, HALF_YEAR].into_iter().any(|shift| {
                    clock.zone_at(epoch.saturating_add(shift)).offset_seconds < zone.offset_seconds
                })
            }
        };
        date_text::Place {
            offset: zone.offset_seconds,
            daylight,
            name: zone.name,
        }
    };

    let mut format: Option<String> = None;
    let mut choose = |context: &mut ToolContext<'_>, wanted: String| -> Option<ExitStatus> {
        if format.is_some() {
            return Some(context.usage_error(format_args!("multiple output formats specified")));
        }
        format = Some(wanted);
        None
    };
    for (name, value) in &parsed.options {
        let wanted = match *name {
            "iso-8601" => match value.as_deref().unwrap_or("date") {
                "date" => "%Y-%m-%d",
                "hours" => "%Y-%m-%dT%H%:z",
                "minutes" => "%Y-%m-%dT%H:%M%:z",
                "seconds" => "%Y-%m-%dT%H:%M:%S%:z",
                "ns" => "%Y-%m-%dT%H:%M:%S,%N%:z",
                other => {
                    return Ok(context
                        .usage_error(format_args!("invalid argument '{other}' for '--iso-8601'")));
                }
            },
            "rfc-email" | "rfc-2822" | "rfc-822" => "%a, %d %b %Y %H:%M:%S %z",
            "rfc-3339" => match value.as_deref().unwrap_or("") {
                "date" => "%Y-%m-%d",
                "seconds" => "%Y-%m-%d %H:%M:%S%:z",
                "ns" => "%Y-%m-%d %H:%M:%S.%N%:z",
                other => {
                    return Ok(context
                        .usage_error(format_args!("invalid argument '{other}' for '--rfc-3339'")));
                }
            },
            "set" => {
                // 시계를 바꾸는 것은 Windows를 바꾸는 일이라 하지 않는다.
                context.error(format_args!("cannot set date: Operation not permitted"));
                return Ok(FAILURE);
            }
            _ => continue,
        };
        if let Some(status) = choose(context, wanted.to_string()) {
            return Ok(status);
        }
    }
    for operand in &parsed.operands {
        match operand.strip_prefix('+') {
            Some(wanted) => {
                if let Some(status) = choose(context, wanted.to_string()) {
                    return Ok(status);
                }
            }
            None if parsed.operands.len() > 1 => {
                let extra = &parsed.operands[parsed.operands.len() - 1];
                return Ok(context.usage_error(format_args!("extra operand '{extra}'")));
            }
            None => {
                context.error(format_args!("invalid date '{operand}'"));
                return Ok(FAILURE);
            }
        }
    }
    let format = format.unwrap_or_else(|| "%a %b %e %H:%M:%S %Z %Y".to_string());

    let now = unix::epoch(context.clock.now());
    let sources = ["date", "file", "reference"]
        .into_iter()
        .filter(|key| parsed.has(key))
        .count();
    if sources > 1 {
        return Ok(context.usage_error(format_args!(
            "the options to specify dates for printing are mutually exclusive"
        )));
    }
    let mut status = ExitStatus::SUCCESS;
    let mut moments: Vec<(i64, u32)> = Vec::new();
    if let Some(wanted) = parsed.value("date") {
        match date_text::parse_in(wanted, now, &place_at) {
            Some(moment) => moments.push(moment),
            None => {
                context.error(format_args!("invalid date '{wanted}'"));
                return Ok(FAILURE);
            }
        }
    } else if let Some(name) = parsed.value("reference") {
        match context.files.metadata(&context.resolve(name)) {
            Ok(metadata) => moments.push(unix::epoch(metadata.modified)),
            Err(error) => {
                context.error(format_args!("{name}: {}", describe(&error)));
                return Ok(FAILURE);
            }
        }
    } else if let Some(name) = parsed.value("file") {
        let name = name.to_string();
        let bytes = match text::read_all(context, &name) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => return Err(error),
            Err(error) => {
                context.error(format_args!("{name}: {}", describe(&error)));
                return Ok(FAILURE);
            }
        };
        for line in String::from_utf8_lossy(&bytes).lines() {
            match date_text::parse_in(line, now, &place_at) {
                Some(moment) => moments.push(moment),
                None => {
                    context.error(format_args!("invalid date '{line}'"));
                    status = FAILURE;
                }
            }
        }
    } else {
        moments.push(now);
    }
    for (seconds, nanos) in moments {
        let moment = DateTime::new(seconds, zone_at(seconds));
        let line = render(&format, &moment, nanos);
        context.stdout.write_all(format!("{line}\n").as_bytes())?;
    }
    let _ = SystemTime::UNIX_EPOCH;
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nanoseconds_and_colon_offsets_are_filled_here() {
        let zone = Zone {
            offset_seconds: 9 * 3600,
            name: "KST".to_string(),
        };
        let moment = DateTime::new(1_709_615_229, zone);
        assert_eq!(
            render("%Y-%m-%dT%H:%M:%S%:z", &moment, 0),
            "2024-03-05T14:07:09+09:00"
        );
        assert_eq!(
            render("%s.%N %3N|%::z|%:::z|%z", &moment, 123_456_789),
            "1709615229.123456789 123|+09:00:00|+09|+0900"
        );
        assert_eq!(render("100%% %Z %", &moment, 0), "100% KST %");
        assert_eq!(
            render("%EY %OY %EN %O3 %E", &moment, 0),
            "2024 %OY %EN %O3 %E"
        );
        assert_eq!(offset_text(-(5 * 3600 + 1800), 3), "-05:30");
    }
}
