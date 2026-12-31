//! `touch`: 파일의 시각을 바꾼다. 없는 파일은 만든다.

use std::io;
use std::time::{Duration, SystemTime};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use super::{text, unix};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::date_text::{self, Moment};
use crate::domain::options::{Mode, Spec};
use crate::domain::port::Create;

pub(crate) const TOOL: Tool = Tool {
    name: "touch",
    run,
    help: "\
Usage: touch [OPTION]... FILE...
Update the access and modification times of each FILE to the current time.

A FILE argument that does not exist is created empty, unless -c or -h
is supplied.

A FILE argument string of - stands for standard output, whose times
are left as they are.

Mandatory arguments to long options are mandatory for short options too.
  -a                     change only the access time
  -c, --no-create        do not create any files
  -d, --date=STRING      parse STRING and use it instead of current time
  -f                     (ignored)
  -h, --no-dereference   affect each symbolic link instead of any referenced
                         file
  -m                     change only the modification time
  -r, --reference=FILE   use this file's times instead of current time
  -t STAMP               use [[CC]YY]MMDDhhmm[.ss] instead of current time
      --time=WORD        change the specified time:
                           WORD is access, atime, or use: equivalent to -a
                           WORD is modify or mtime: equivalent to -m
      --help     display this help and exit
      --version  output version information and exit

Note that the -d and -t options accept different time-date formats.
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::short("a"),
    Spec::new("c", "no-create"),
    Spec::new("d", "date").value(),
    Spec::short("f"),
    Spec::new("h", "no-dereference"),
    Spec::short("m"),
    Spec::new("r", "reference").value(),
    Spec::short("t").value(),
    Spec::long("time").value(),
];

/// `--time`에 쓸 수 있는 말: 0은 접근 시각, 1은 수정 시각.
const WORDS: &[(&str, usize)] = &[
    ("atime", 0),
    ("access", 0),
    ("use", 0),
    ("mtime", 1),
    ("modify", 1),
];

/// 유닉스 시간을 `SystemTime`으로 바꾼다.
fn system_time((seconds, nanos): Moment) -> Option<SystemTime> {
    if seconds >= 0 {
        SystemTime::UNIX_EPOCH.checked_add(Duration::new(seconds as u64, nanos))
    } else {
        SystemTime::UNIX_EPOCH
            .checked_sub(Duration::from_secs(seconds.unsigned_abs()))?
            .checked_add(Duration::from_nanos(u64::from(nanos)))
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let now = context.clock.now();
    let (mut access, mut modify) = (false, false);
    let mut stamped = None;
    for (key, value) in &parsed.options {
        let value = value.as_deref().unwrap_or_default();
        match *key {
            "a" => access = true,
            "m" => modify = true,
            "t" => {
                let places = date_text::places(context.clock);
                let read = date_text::parse_stamp(value, unix::epoch(now), &places);
                let Some(time) = read.and_then(system_time) else {
                    context.error(format_args!("invalid date format '{value}'"));
                    return Ok(FAILURE);
                };
                stamped = Some((time, time));
            }
            "time" => match text::choose(value, WORDS) {
                Ok(0) => access = true,
                Ok(_) => modify = true,
                Err(problem) => {
                    return Ok(context.usage_error(format_args!(
                        "{problem} argument '{value}' for '--time'\nValid arguments are:\n  \
                         - 'atime', 'access', 'use'\n  - 'mtime', 'modify'"
                    )));
                }
            },
            _ => {}
        }
    }
    if !access && !modify {
        (access, modify) = (true, true);
    }
    let (reference, date) = (parsed.value("reference"), parsed.value("date"));
    if stamped.is_some() && (reference.is_some() || date.is_some()) {
        return Ok(context.usage_error(format_args!(
            "cannot specify times from more than one source"
        )));
    }
    // 링크가 가리키는 파일이 아니라 링크 자체를 다룬다. 없는 파일은 만들지 않는다.
    let on_link = parsed.has("no-dereference");

    // 접근 시각과 수정 시각에 넣을 값.
    let mut times = stamped.unwrap_or((now, now));
    if let Some(reference) = reference {
        match unix::look(context, reference, !on_link) {
            Ok(metadata) => times = (metadata.accessed, metadata.modified),
            Err(error) => {
                context.error(format_args!(
                    "failed to get attributes of '{reference}': {}",
                    describe(&error)
                ));
                return Ok(FAILURE);
            }
        }
    }
    if let Some(text) = date {
        // `-r`과 함께 쓰면 그 파일의 시각에서 셈한다: `1 day`는 그 하루 뒤다.
        let read = |base| {
            context
                .read_date_from(text, unix::epoch(base))
                .and_then(system_time)
        };
        match (read(times.0), read(times.1)) {
            (Some(accessed), Some(modified)) => times = (accessed, modified),
            _ => {
                context.error(format_args!("invalid date format '{text}'"));
                return Ok(FAILURE);
            }
        }
    }
    if parsed.operands.is_empty() {
        return Ok(context.usage_error(format_args!("missing file operand")));
    }

    let create = !parsed.has("no-create");
    let accessed = access.then_some(times.0);
    let modified = modify.then_some(times.1);
    let mut status = ExitStatus::SUCCESS;
    for name in &parsed.operands {
        context.check()?;
        // 표준 출력이 가리키는 파일을 뜻한다.
        if name == "-" {
            if let Err(error) = (context.touch_stdout)(accessed, modified) {
                // 닫혀 있다는 오류는 `-c`면 알리지 않는다.
                if create || error.kind() != io::ErrorKind::Other {
                    context.error(format_args!("setting times of '-': {}", describe(&error)));
                    status = FAILURE;
                }
            }
            continue;
        }
        let path = context.resolve(name);
        let slash = name.ends_with('/');
        let (what, error) = match unix::look(context, name, !on_link) {
            Ok(metadata) => {
                let result = if metadata.is_link() {
                    context.files.set_link_times(&path, accessed, modified)
                } else {
                    context.files.set_times(&path, accessed, modified)
                };
                match result {
                    Ok(()) => continue,
                    Err(error) => ("cannot touch", error),
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if !create {
                    continue;
                }
                if on_link || slash {
                    ("setting times of", error)
                } else {
                    // 그 사이에 다른 프로그램이 만든 파일은 비우지 않는다.
                    let result = context
                        .files
                        .create(&path, Create::Append)
                        .and_then(|_| context.files.set_times(&path, accessed, modified));
                    match result {
                        Ok(()) => continue,
                        Err(error) => ("cannot touch", error),
                    }
                }
            }
            // 만들려고 열어 보지 않는 때에는 GNU도 시각을 바꾸다가 실패한다.
            Err(error)
                if error.kind() == io::ErrorKind::NotADirectory
                    && (on_link || slash || !create) =>
            {
                ("setting times of", error)
            }
            Err(error) => ("cannot touch", error),
        };
        context.error(format_args!("{what} '{name}': {}", describe(&error)));
        status = FAILURE;
    }
    Ok(status)
}
