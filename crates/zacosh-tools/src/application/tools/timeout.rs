//! `timeout`: 명령을 실행하고, 정한 시간이 지나도 끝나지 않으면 끝낸다.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use zacosh_kernel::domain::ExitStatus;

use crate::application::{Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::port::Limit;

pub(crate) const TOOL: Tool = Tool {
    name: "timeout",
    run,
    help: "\
Usage: timeout [OPTION] DURATION COMMAND [ARG]...
  or:  timeout [OPTION]
Start COMMAND, and kill it if still running after DURATION.

Mandatory arguments to long options are mandatory for short options too.
      --preserve-status
                 exit with the same status as COMMAND, even when the
                   command times out
      --foreground
                 when not running timeout directly from a shell prompt,
                   allow COMMAND to read from the TTY and get TTY signals;
                   in this mode, children of COMMAND will not be timed out
  -k, --kill-after=DURATION
                 also send a KILL signal if COMMAND is still running
                   this long after the initial signal was sent
  -s, --signal=SIGNAL
                 specify the signal to be sent on timeout;
                   SIGNAL may be a name like 'HUP' or a number;
                   see 'kill -l' for a list of signals
  -v, --verbose  diagnose to stderr any signal sent upon timeout
      --help     display this help and exit
      --version  output version information and exit

DURATION is a floating point number with an optional suffix:
's' for seconds (the default), 'm' for minutes, 'h' for hours or 'd' for days.
A duration of 0 disables the associated timeout.

If the command times out, and --preserve-status is not set, then exit with
status 124.  Otherwise, exit with the status of COMMAND.  If no signal
is specified, send the TERM signal upon timeout.  The TERM signal kills
any process that does not block or catch that signal.  It may be necessary
to use the KILL (9) signal, since this signal cannot be caught, in which
case the exit status is 128+9 rather than 124.
",
    usage_status: 125,
};

const SPECS: &[Spec] = &[
    Spec::long("preserve-status"),
    Spec::long("foreground"),
    Spec::new("k", "kill-after").value(),
    Spec::new("s", "signal").value(),
    Spec::new("v", "verbose"),
];

const SIGNALS: &[(&str, u8)] = &[
    ("HUP", 1),
    ("INT", 2),
    ("QUIT", 3),
    ("ABRT", 6),
    ("KILL", 9),
    ("USR1", 10),
    ("USR2", 12),
    ("PIPE", 13),
    ("ALRM", 14),
    ("TERM", 15),
    ("CONT", 18),
    ("STOP", 19),
];

fn signal(text: &str) -> Option<u8> {
    if let Ok(number) = text.parse::<u8>() {
        return (1..=64).contains(&number).then_some(number);
    }
    let upper = text.to_ascii_uppercase();
    let name = upper.strip_prefix("SIG").unwrap_or(&upper);
    SIGNALS
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, number)| *number)
}

fn signal_name(number: u8) -> String {
    SIGNALS
        .iter()
        .find(|(_, known)| *known == number)
        .map_or_else(|| number.to_string(), |(name, _)| (*name).to_string())
}

/// `1.5`, `10s`, `2m`, `1h`, `1d`.
fn interval(text: &str) -> Option<Duration> {
    let (number, scale) = match text.as_bytes().last()? {
        b's' => (&text[..text.len() - 1], 1.0),
        b'm' => (&text[..text.len() - 1], 60.0),
        b'h' => (&text[..text.len() - 1], 3600.0),
        b'd' => (&text[..text.len() - 1], 86400.0),
        _ => (text, 1.0),
    };
    if number.is_empty()
        || !number
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
    {
        return None;
    }
    let seconds = number.parse::<f64>().ok()? * scale;
    Duration::try_from_secs_f64(seconds).ok()
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    // 명령의 옵션을 건드리지 않게 첫 피연산자에서 멈춘다.
    let mode = Mode {
        permute: false,
        ..Mode::DEFAULT
    };
    let parsed = match context.parse(SPECS, arguments, mode)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let wanted = match parsed.value("signal") {
        Some(text) => match signal(text) {
            Some(number) => number,
            None => return Ok(context.usage_error(format_args!("'{text}': invalid signal"))),
        },
        None => 15,
    };
    let kill_after = match parsed.value("kill-after") {
        Some(text) => match interval(text) {
            Some(duration) => Some(duration),
            None => {
                return Ok(context.usage_error(format_args!("invalid time interval '{text}'")));
            }
        },
        None => None,
    };
    let [duration, command @ ..] = &parsed.operands[..] else {
        return Ok(context.usage_error(format_args!("missing operand")));
    };
    let Some(after) = interval(duration) else {
        return Ok(context.usage_error(format_args!("invalid time interval '{duration}'")));
    };
    if command.is_empty() {
        return Ok(context.usage_error(format_args!("missing operand after '{duration}'")));
    }
    let (expired, killed) = (AtomicBool::new(false), AtomicBool::new(false));
    let limit = Limit {
        after,
        signal: wanted,
        kill_after,
        expired: &expired,
        killed: &killed,
    };
    let Some(status) = context.run_limited(command, limit)? else {
        context.error(format_args!(
            "failed to run command '{}': No such file or directory",
            command[0]
        ));
        return Ok(ExitStatus::new(127));
    };
    if !expired.load(Ordering::SeqCst) {
        return Ok(status);
    }
    if parsed.has("verbose") {
        context.error(format_args!(
            "sending signal {} to command '{}'",
            signal_name(wanted),
            command[0]
        ));
        if killed.load(Ordering::SeqCst) && wanted != 9 {
            context.error(format_args!(
                "sending signal KILL to command '{}'",
                command[0]
            ));
        }
    }
    Ok(if killed.load(Ordering::SeqCst) {
        // 강제로 끝냈으면 유닉스에서는 `timeout`도 같은 신호로 끝난다.
        ExitStatus::new(137)
    } else if parsed.has("preserve-status") {
        status
    } else {
        ExitStatus::new(124)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intervals_take_a_unit() {
        assert_eq!(interval("1.5"), Some(Duration::from_millis(1500)));
        assert_eq!(interval("2m"), Some(Duration::from_secs(120)));
        assert_eq!(interval("0.1s"), Some(Duration::from_millis(100)));
        assert_eq!(interval("1h"), Some(Duration::from_secs(3600)));
        assert_eq!(interval("1d"), Some(Duration::from_secs(86400)));
        for bad in ["", "x", "s", "-1", "1x", "1e3"] {
            assert_eq!(interval(bad), None, "{bad}");
        }
    }

    #[test]
    fn signals_have_names_and_numbers() {
        assert_eq!(signal("KILL"), Some(9));
        assert_eq!(signal("sigterm"), Some(15));
        assert_eq!(signal("9"), Some(9));
        assert_eq!(signal("BOGUS"), None);
        assert_eq!(signal("0"), None);
        assert_eq!(signal_name(15), "TERM");
    }
}
