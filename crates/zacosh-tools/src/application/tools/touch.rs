//! `touch`: 파일의 시각을 바꾼다. 없는 파일은 만든다.

use std::io;
use std::time::{Duration, SystemTime};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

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
A FILE argument that does not exist is created empty, unless -c is supplied.

  -a                     change only the access time
  -c, --no-create        do not create any files
  -d, --date=STRING      parse STRING and use it instead of current time
  -h, --no-dereference   (ignored)
  -m                     change only the modification time
  -r, --reference=FILE   use this file's times instead of current time
  -t STAMP               use [[CC]YY]MMDDhhmm[.ss] instead of current time
      --time=WORD        change the specified time: WORD is access, atime,
                         or use: equivalent to -a; modify or mtime: -m
      --help             display this help and exit
      --version          output version information and exit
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

fn moment(time: SystemTime) -> Moment {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(since) => (since.as_secs() as i64, since.subsec_nanos()),
        Err(before) => (-(before.duration().as_secs() as i64), 0),
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let (mut access, mut modify) = (false, false);
    for (key, value) in &parsed.options {
        match (*key, value.as_deref()) {
            ("a", _) => access = true,
            ("m", _) => modify = true,
            ("time", Some("access" | "atime" | "use")) => access = true,
            ("time", Some("modify" | "mtime")) => modify = true,
            ("time", Some(word)) => {
                return Ok(
                    context.usage_error(format_args!("invalid argument '{word}' for '--time'"))
                );
            }
            _ => {}
        }
    }
    if !access && !modify {
        (access, modify) = (true, true);
    }
    if parsed.operands.is_empty() {
        return Ok(context.usage_error(format_args!("missing file operand")));
    }

    let now = context.clock.now();
    let clock = context.clock;
    let offset_at = |epoch: i64| clock.zone_at(epoch).offset_seconds;
    // 접근 시각과 수정 시각에 넣을 값.
    let (accessed, modified) = if let Some(reference) = parsed.value("reference") {
        match context.files.metadata(&context.resolve(reference)) {
            Ok(metadata) => (metadata.accessed, metadata.modified),
            Err(error) => {
                context.error(format_args!(
                    "failed to get attributes of '{reference}': {}",
                    describe(&error)
                ));
                return Ok(FAILURE);
            }
        }
    } else if let Some(text) = parsed.value("date") {
        match date_text::parse(text, moment(now), &offset_at).and_then(system_time) {
            Some(time) => (time, time),
            None => {
                context.error(format_args!("invalid date format '{text}'"));
                return Ok(FAILURE);
            }
        }
    } else if let Some(text) = parsed.value("t") {
        match date_text::parse_stamp(text, moment(now), &offset_at).and_then(system_time) {
            Some(time) => (time, time),
            None => {
                context.error(format_args!("invalid date format '{text}'"));
                return Ok(FAILURE);
            }
        }
    } else {
        (now, now)
    };

    let create = !parsed.has("no-create");
    let mut status = ExitStatus::SUCCESS;
    for name in &parsed.operands {
        context.check()?;
        let path = context.resolve(name);
        let result = match context.files.metadata(&path) {
            Ok(_) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if !create {
                    continue;
                }
                // 그 사이에 다른 프로그램이 만든 파일은 비우지 않는다.
                context.files.create(&path, Create::Append).map(|_| ())
            }
            Err(error) => Err(error),
        }
        .and_then(|()| {
            context.files.set_times(
                &path,
                access.then_some(accessed),
                modify.then_some(modified),
            )
        });
        if let Err(error) = result {
            context.error(format_args!("cannot touch '{name}': {}", describe(&error)));
            status = FAILURE;
        }
    }
    Ok(status)
}
