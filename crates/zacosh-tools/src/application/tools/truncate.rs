//! `truncate`: 파일의 길이를 줄이거나 늘린다.

use std::io;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use super::ls::always_quoted;
use super::units;
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::port::{Create, Kind};

pub(crate) const TOOL: Tool = Tool {
    name: "truncate",
    run,
    help: "\
Usage: truncate OPTION... FILE...
Shrink or extend the size of each FILE to the specified size

A FILE argument that does not exist is created.

If a FILE is larger than the specified size, the extra data is lost.
If a FILE is shorter, it is extended and the sparse extended part (hole)
reads as zero bytes.

Mandatory arguments to long options are mandatory for short options too.
  -c, --no-create        do not create any files
  -o, --io-blocks        treat SIZE as number of IO blocks instead of bytes
  -r, --reference=RFILE  base size on RFILE
  -s, --size=SIZE        set or adjust the file size by SIZE bytes
      --help     display this help and exit
      --version  output version information and exit

The SIZE argument is an integer and optional unit (example: 10K is 10*1024).
Units are K,M,G,T,P,E,Z,Y (powers of 1024) or KB,MB,... (powers of 1000).
Binary prefixes can be used, too: KiB=K, MiB=M, and so on.

SIZE may also be prefixed by one of the following modifying characters:
'+' extend by, '-' reduce by, '<' at most, '>' at least,
'/' round down to multiple of, '%' round up to multiple of.
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("c", "no-create"),
    Spec::new("o", "io-blocks"),
    Spec::new("r", "reference").value(),
    Spec::new("s", "size").value(),
];

/// `-o`가 세는 단위 (`st_blksize`).
const IO_BLOCK: i64 = 4096;

/// 적은 크기를 지금 크기에 어떻게 쓰는가.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Relation {
    /// 그 크기로 한다.
    Exactly,
    /// `+`, `-`: 더한다.
    Change,
    /// `<`
    AtMost,
    /// `>`
    AtLeast,
    /// `/`: 그 배수로 줄인다.
    Down,
    /// `%`: 그 배수로 늘린다.
    Up,
}

#[derive(Debug, PartialEq, Eq)]
enum Problem {
    /// 오류 문구.
    Number(String),
    TwoModifiers,
}

/// `-s`의 값을 읽는다.
fn size(text: &str) -> Result<(Relation, i64), Problem> {
    let space = |c: char| c.is_ascii_whitespace() || c == '\x0b';
    let text = text.trim_start_matches(space);
    let mut relation = match text.chars().next() {
        Some('<') => Relation::AtMost,
        Some('>') => Relation::AtLeast,
        Some('/') => Relation::Down,
        Some('%') => Relation::Up,
        _ => Relation::Exactly,
    };
    let number = if relation == Relation::Exactly {
        text
    } else {
        text[1..].trim_start_matches(space)
    };
    if number.starts_with(['+', '-']) {
        if relation != Relation::Exactly {
            return Err(Problem::TwoModifiers);
        }
        relation = Relation::Change;
    }
    let value = units::signed(number).map_err(|too_large| {
        let why = if too_large {
            ": Value too large for defined data type"
        } else {
            ""
        };
        Problem::Number(format!("Invalid number: '{number}'{why}"))
    })?;
    if value == 0 && matches!(relation, Relation::Down | Relation::Up) {
        return Err(Problem::Number("division by zero".to_string()));
    }
    Ok((relation, value))
}

/// 지금 크기가 `current`인 것의 새 크기. 셀 수 없이 크면 `None`이다.
fn wanted(relation: Relation, value: i64, current: i64) -> Option<u64> {
    let wanted = match relation {
        Relation::Exactly => value,
        Relation::Change => current.checked_add(value)?,
        Relation::AtMost => current.min(value),
        Relation::AtLeast => current.max(value),
        Relation::Down => current - current % value,
        Relation::Up => match current % value {
            0 => current,
            over => current.checked_add(value - over)?,
        },
    };
    Some(wanted.max(0) as u64)
}

struct Job {
    relation: Relation,
    value: i64,
    /// 파일마다의 크기 대신 셈의 바탕으로 쓸 크기 (`-r`).
    base: Option<i64>,
    blocks: bool,
    create: bool,
}

/// 파일 하나의 길이를 바꾼다. 실패하면 오류 문구를 돌려준다.
fn change(context: &ToolContext<'_>, job: &Job, name: &str) -> Result<(), String> {
    let shown = always_quoted(name);
    let unopened = |error: io::Error| {
        Err(format!(
            "cannot open {shown} for writing: {}",
            describe(&error)
        ))
    };
    let path = context.resolve(name);
    // 만들라고 연 `이름/`은 무엇이든 디렉터리의 이름이다.
    let slash = name.ends_with('/');
    let plain = if slash {
        path.trim_end_matches('/')
    } else {
        &path
    };
    match context.files.metadata(plain) {
        // 기다리지 않고 여므로 읽는 쪽이 없는 파이프는 열지 못한다.
        Ok(found)
            if matches!(found.kind, Kind::Pipe | Kind::Socket) && !path.starts_with("/dev/") =>
        {
            return Err(format!(
                "cannot open {shown} for writing: No such device or address"
            ));
        }
        Ok(found) if slash && !found.is_directory() && !job.create => {
            return unopened(io::ErrorKind::NotADirectory.into());
        }
        Ok(found) if found.is_directory() || slash => {
            return unopened(io::ErrorKind::IsADirectory.into());
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if !job.create {
                return Ok(());
            }
            if slash {
                return unopened(io::ErrorKind::IsADirectory.into());
            }
        }
        Err(error) => return unopened(error),
    }
    // 있는 것이면 여는 것만으로는 아무것도 바뀌지 않는다.
    if job.create
        && let Err(error) = context.files.create(&path, Create::Append)
    {
        return unopened(error);
    }
    let value = if job.blocks {
        match job.value.checked_mul(IO_BLOCK) {
            Some(value) => value,
            None => {
                return Err(format!(
                    "overflow in {} * {IO_BLOCK} byte blocks for file {shown}",
                    job.value
                ));
            }
        }
    } else {
        job.value
    };
    // 열지 못했으면 아무것도 묻지 않는다.
    let mut asked = None;
    let result = context.files.resize(&path, &mut |size| {
        let current = job.base.unwrap_or(i64::try_from(size).unwrap_or(i64::MAX));
        let length = wanted(job.relation, value, current);
        asked = Some(length);
        length
    });
    match (result, asked) {
        (_, Some(None)) => Err(format!("overflow extending size of file {shown}")),
        (Ok(()), _) => Ok(()),
        (Err(error), Some(Some(length))) => Err(format!(
            "failed to truncate {shown} at {length} bytes: {}",
            describe(&error)
        )),
        // `-c`면 그사이에 없어진 것도 괜찮다.
        (Err(error), None) if !job.create && error.kind() == io::ErrorKind::NotFound => Ok(()),
        (Err(error), None) => unopened(error),
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let mut given = None;
    for (_, value) in parsed.options.iter().filter(|(key, _)| *key == "size") {
        given = match size(value.as_deref().unwrap_or_default()) {
            Ok(size) => Some(size),
            Err(Problem::Number(message)) => {
                context.error(format_args!("{message}"));
                return Ok(FAILURE);
            }
            Err(Problem::TwoModifiers) => {
                return Ok(
                    context.usage_error(format_args!("multiple relative modifiers specified"))
                );
            }
        };
    }
    let (reference, blocks) = (parsed.value("reference"), parsed.has("io-blocks"));
    let relative = given.is_some_and(|(relation, _)| relation != Relation::Exactly);
    let misuse = if reference.is_none() && given.is_none() {
        Some("you must specify either '--size' or '--reference'")
    } else if reference.is_some() && given.is_some() && !relative {
        Some("you must specify a relative '--size' with '--reference'")
    } else if blocks && given.is_none() {
        Some("'--io-blocks' was specified but '--size' was not")
    } else if parsed.operands.is_empty() {
        Some("missing file operand")
    } else {
        None
    };
    if let Some(misuse) = misuse {
        return Ok(context.usage_error(format_args!("{misuse}")));
    }
    let base = match reference {
        None => None,
        Some(name) => match context.files.metadata(&context.resolve(name)) {
            Ok(found) => Some(match found.kind {
                Kind::File => i64::try_from(found.size).unwrap_or(i64::MAX),
                Kind::Pipe | Kind::Socket => {
                    context.error(format_args!(
                        "cannot get the size of {}: Illegal seek",
                        always_quoted(name)
                    ));
                    return Ok(FAILURE);
                }
                _ => 0,
            }),
            Err(error) => {
                context.error(format_args!(
                    "cannot stat {}: {}",
                    always_quoted(name),
                    describe(&error)
                ));
                return Ok(FAILURE);
            }
        },
    };
    let (relation, value) = given.unwrap_or((Relation::Exactly, base.unwrap_or_default()));
    let job = Job {
        relation,
        value,
        base,
        blocks,
        create: !parsed.has("no-create"),
    };
    let mut status = ExitStatus::SUCCESS;
    for name in &parsed.operands {
        context.check()?;
        if let Err(message) = change(context, &job, name) {
            context.error(format_args!("{message}"));
            status = FAILURE;
        }
    }
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 기댓값은 GNU coreutils 8.32의 것이다.
    #[test]
    fn sizes_and_their_modifiers() {
        let after = |text: &str, current| match size(text) {
            Ok((relation, value)) => wanted(relation, value, current),
            Err(problem) => panic!("{text}: {problem:?}"),
        };
        for (text, current, expected) in [
            ("5", 10, 5),
            ("+3", 5, 8),
            ("-2", 8, 6),
            ("-99", 8, 0),
            ("<4", 6, 4),
            ("<4", 3, 3),
            (">9", 4, 9),
            ("/4", 9, 8),
            ("%5", 8, 10),
            ("%5", 10, 10),
            ("< 3", 7, 3),
            (" 7", 0, 7),
            ("KiB", 0, 1024),
            ("+1KB", 1, 1001),
            ("2KD", 0, 2000),
            ("2m", 0, 2 << 20),
            ("010", 0, 10),
        ] {
            assert_eq!(after(text, current), Some(expected), "{text}");
        }
        assert_eq!(after("+9223372036854775807", 5), None);
        for text in ["", "x", "1z", "1.5", "1K5", "0x10", "1B", "1b", "+K"] {
            assert_eq!(
                size(text),
                Err(Problem::Number(format!("Invalid number: '{text}'"))),
            );
        }
        for text in ["1Z", "+1Z", "8E", "9223372036854775808"] {
            assert!(
                matches!(size(text), Err(Problem::Number(why)) if why.ends_with("data type")),
                "{text}"
            );
        }
        assert_eq!(size(">+3"), Err(Problem::TwoModifiers));
        assert!(size("/0").is_err() && size("%0").is_err());
    }
}
