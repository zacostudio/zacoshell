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
    /// 앞의 두 줄: 바로 앞의 것과 그 앞의 것.
    previous: [Option<Vec<u8>>; 2],
}

impl Side<'_> {
    /// 다음 줄을 읽는다. 방금 읽은 줄이 앞줄보다 작으면(차례가 틀렸으면) `true`다.
    fn advance(&mut self, stdin: &mut dyn Read, end: u8) -> io::Result<bool> {
        let mut line = Vec::new();
        let reader: &mut dyn Read = match &mut self.file {
            Some(file) => file,
            None => stdin,
        };
        let got = self.lines.next(reader, end, &mut line)?;
        self.previous.swap(0, 1);
        self.previous[0] = self.current.take();
        if got {
            self.current = Some(text::chop(&line, end).to_vec());
            return Ok(self.previous[0] > self.current && self.previous[0].is_some());
        }
        // 다 읽었다. 짝 없는 줄이 있는 줄 모르고 지나친 앞의 두 줄을 다시 본다.
        Ok(self.previous[1].is_some() && self.previous[1] > self.previous[0])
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
    // 뒤에 적은 것이 이긴다. 따로 적지 않으면 짝 없는 줄이 나온 뒤부터만 차례를 본다.
    let order_option = parsed
        .options
        .iter()
        .rev()
        .find(|(name, _)| matches!(*name, "check-order" | "nocheck-order"))
        .map(|(name, _)| *name);
    let check = order_option != Some("nocheck-order");
    let strict = order_option == Some("check-order");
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
            previous: [None, None],
        });
    }
    let mut totals = [0u64; 3];
    let mut reported = [false; 2];
    let mut out = Vec::new();
    let mut unpaired = false;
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
            unpaired |= order != Ordering::Equal;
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
                if moves
                    && side.advance(&mut *context.stdin, end)?
                    && check
                    && (strict || unpaired)
                    && !reported[index]
                {
                    reported[index] = true;
                    context.error(format_args!("file {} is not in sorted order", index + 1));
                    if strict {
                        return Ok(());
                    }
                }
            }
        }
        Ok(())
    })();
    if !context.settle("read error", result)? {
        return Ok(FAILURE);
    }
    if strict && reported.contains(&true) {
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
