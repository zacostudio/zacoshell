//! `comm`: 정렬된 두 파일을 줄 단위로 견준다.

use std::cmp::Ordering;
use std::io::{self, Read};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use super::text::{self, Guarded, Lines};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "comm",
    run,
    help: "\
Usage: comm [OPTION]... FILE1 FILE2
Compare sorted files FILE1 and FILE2 line by line.
When FILE1 or FILE2 (not both) is -, read standard input.

With no options, produce three-column output.  Column one contains
lines unique to FILE1, column two contains lines unique to FILE2,
and column three contains lines common to both files.

  -1              suppress column 1 (lines unique to FILE1)
  -2              suppress column 2 (lines unique to FILE2)
  -3              suppress column 3 (lines that appear in both files)
      --check-order     check that the input is correctly sorted
      --nocheck-order   do not check that the input is correctly sorted
      --output-delimiter=STR  separate columns with STR
      --total           output a summary
  -z, --zero-terminated    line delimiter is NUL, not newline
      --help            display this help and exit
      --version         output version information and exit

Lines are compared byte by byte, as with LC_ALL=C.
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::short("1"),
    Spec::short("2"),
    Spec::short("3"),
    Spec::long("check-order"),
    Spec::long("nocheck-order"),
    Spec::long("output-delimiter").value(),
    Spec::long("total"),
    Spec::new("z", "zero-terminated"),
];

/// 두 입력 가운데 하나. 줄을 하나 미리 읽어 둔다.
struct Side<'a> {
    file: Option<Guarded<'a>>,
    lines: Lines,
    current: Option<Vec<u8>>,
    previous: Option<Vec<u8>>,
    disordered: bool,
}

impl Side<'_> {
    fn advance(&mut self, stdin: &mut dyn Read, end: u8) -> io::Result<()> {
        let mut line = Vec::new();
        let reader: &mut dyn Read = match &mut self.file {
            Some(file) => file,
            None => stdin,
        };
        let got = self.lines.next(reader, end, &mut line)?;
        self.previous = self.current.take();
        if got {
            let body = text::chop(&line, end).to_vec();
            if self
                .previous
                .as_ref()
                .is_some_and(|previous| *previous > body)
            {
                self.disordered = true;
            }
            self.current = Some(body);
        }
        Ok(())
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    match parsed.operands.as_slice() {
        [] => return Ok(context.usage_error(format_args!("missing operand"))),
        [only] => {
            return Ok(context.usage_error(format_args!("missing operand after '{only}'")));
        }
        [_, _] => {}
        [_, _, extra, ..] => {
            return Ok(context.usage_error(format_args!("extra operand '{extra}'")));
        }
    }
    let show = [!parsed.has("1"), !parsed.has("2"), !parsed.has("3")];
    let check = !parsed.has("nocheck-order");
    let delimiter = parsed
        .value("output-delimiter")
        .unwrap_or("\t")
        .as_bytes()
        .to_vec();
    let end = if parsed.has("zero-terminated") {
        0
    } else {
        b'\n'
    };

    let mut sides: Vec<Side<'_>> = Vec::new();
    for name in &parsed.operands[..2] {
        let file = if crate::domain::path::is_standard_input(name) {
            None
        } else {
            match text::open(context, name) {
                Ok(file) => Some(file),
                Err(error) => {
                    context.error(format_args!("{name}: {}", describe(&error)));
                    return Ok(FAILURE);
                }
            }
        };
        sides.push(Side {
            file,
            lines: Lines::new(),
            current: None,
            previous: None,
            disordered: false,
        });
    }
    let mut totals = [0u64; 3];
    let mut reported = [false; 2];
    let mut out = Vec::new();
    let result = (|| -> io::Result<()> {
        for side in &mut sides {
            side.advance(&mut *context.stdin, end)?;
        }
        loop {
            let order = match (&sides[0].current, &sides[1].current) {
                (None, None) => break,
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (Some(first), Some(second)) => first.cmp(second),
            };
            let column = match order {
                Ordering::Less => 0,
                Ordering::Greater => 1,
                Ordering::Equal => 2,
            };
            totals[column] += 1;
            if show[column] {
                out.clear();
                for _ in show[..column].iter().filter(|shown| **shown) {
                    out.extend_from_slice(&delimiter);
                }
                let source = if column == 1 { 1 } else { 0 };
                out.extend_from_slice(sides[source].current.as_deref().unwrap_or_default());
                out.push(end);
                context.stdout.write_all(&out)?;
            }
            for (index, side) in sides.iter_mut().enumerate() {
                let moves = match order {
                    Ordering::Less => index == 0,
                    Ordering::Greater => index == 1,
                    Ordering::Equal => true,
                };
                if moves {
                    side.advance(&mut *context.stdin, end)?;
                }
            }
        }
        Ok(())
    })();
    for (index, side) in sides.iter().enumerate() {
        if check && side.disordered && !reported[index] {
            reported[index] = true;
            context.error(format_args!("file {} is not in sorted order", index + 1));
        }
    }
    if !context.settle("read error", result)? {
        return Ok(FAILURE);
    }
    if parsed.has("total") {
        let delimiter = String::from_utf8_lossy(&delimiter).into_owned();
        let mut line = String::new();
        for (count, _) in totals.iter().zip(show).filter(|(_, shown)| *shown) {
            line.push_str(&count.to_string());
            line.push_str(&delimiter);
        }
        line.push_str("total");
        context.stdout.write_all(line.as_bytes())?;
        context.stdout.write_all(&[end])?;
    }
    Ok(if reported.contains(&true) {
        context.error(format_args!("input is not in sorted order"));
        FAILURE
    } else {
        ExitStatus::SUCCESS
    })
}
