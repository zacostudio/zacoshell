//! `date`: 시각을 정해진 모양으로 보여 준다.

use std::io;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::calendar::DateTime;
use zacosh_kernel::domain::io_text::describe;

use super::{text, unix};
use crate::application::zone::ZonedClock;
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::date_text::{self, Moment};
use crate::domain::options::{Mode, Parsed, Spec};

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

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    // `-u`는 GNU처럼 `TZ`를 바꾸어 놓고 돈다.
    if parsed.has("utc") || parsed.has("universal") {
        let clock = ZonedClock::new(context.system_clock, context.files, Some("UTC0"));
        let mut universal = context.with_clock(&clock);
        return show(&mut universal, &parsed);
    }
    show(context, &parsed)
}

fn show(context: &mut ToolContext<'_>, parsed: &Parsed) -> io::Result<ExitStatus> {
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
                let wanted = value.as_deref().unwrap_or("");
                if read(context, parsed, wanted).is_none() {
                    context.error(format_args!("invalid date '{wanted}'"));
                    return Ok(FAILURE);
                }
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
    if let Some(wanted) = parsed.value("date") {
        match read(context, parsed, wanted) {
            Some(moment) => write(context, &format, moment, &mut status)?,
            None => {
                context.error(format_args!("invalid date '{wanted}'"));
                return Ok(FAILURE);
            }
        }
    } else if let Some(name) = parsed.value("reference") {
        match context.files.metadata(&context.resolve(name)) {
            Ok(metadata) => {
                write(
                    context,
                    &format,
                    unix::epoch(metadata.modified),
                    &mut status,
                )?;
            }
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
        for whole in String::from_utf8_lossy(&bytes).split_inclusive('\n') {
            context.check()?;
            let line = whole.strip_suffix('\n').unwrap_or(whole);
            // GNU처럼 줄바꿈까지 읽는다. 설명에 그대로 보인다.
            match read(context, parsed, whole) {
                Some(moment) => write(context, &format, moment, &mut status)?,
                None => {
                    context.error(format_args!("invalid date '{line}'"));
                    status = FAILURE;
                }
            }
        }
    } else {
        write(context, &format, now, &mut status)?;
    }
    Ok(status)
}

/// 사람이 적은 날짜를 읽는다. `--debug`면 어떻게 읽었는지 표준 오류에 설명한다.
fn read(context: &mut ToolContext<'_>, parsed: &Parsed, text: &str) -> Option<Moment> {
    if !parsed.has("debug") {
        return context.read_date(text);
    }
    let zone = if parsed.has("utc") || parsed.has("universal") {
        Some("UTC0".to_string())
    } else {
        context.variable("TZ").map(str::to_string)
    };
    let (moment, lines) = context.explain_date(text, zone);
    for line in lines {
        // GNU는 설명을 적을 때 표준 출력을 먼저 내보내지 않는다. 오류를 알릴 때만 그렇게 한다.
        let _ = writeln!(context.stderr, "date: {line}");
    }
    moment
}

/// 한 줄을 적는다. 해가 C의 `struct tm`에 들어가지 않는 시각은 GNU처럼 오류다.
fn write(
    context: &mut ToolContext<'_>,
    format: &str,
    (seconds, nanos): Moment,
    status: &mut ExitStatus,
) -> io::Result<()> {
    let moment = DateTime::new(seconds, context.clock.zone_at(seconds));
    if !moment.fits() || !context.clock.reaches(seconds) {
        context.error(format_args!("time '{seconds}' is out of range"));
        *status = FAILURE;
        return Ok(());
    }
    let line = moment.format_gnulib(format, nanos);
    if date_text::tells_epoch(format) {
        // C의 `strftime`은 `%s`를 `mktime`으로 셈한다. 다음 줄은 이 시각의 차이로 먼저 짐작한다.
        let offset = context.clock.zone_at(seconds).offset_seconds;
        context.zone_guess.set(i64::from(offset));
    }
    writeln!(context.stdout, "{line}")
}
