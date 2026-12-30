//! `uniq`: 이어서 되풀이되는 줄을 하나로 줄인다.

use std::io::{self, Read, Write};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use super::text::{self, Lines};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::port::Create;

pub(crate) const TOOL: Tool = Tool {
    name: "uniq",
    run,
    help: "\
Usage: uniq [OPTION]... [INPUT [OUTPUT]]
Filter adjacent matching lines from INPUT (or standard input),
writing to OUTPUT (or standard output).
With no options, matching lines are merged to the first occurrence.

  -c, --count           prefix lines by the number of occurrences
  -d, --repeated        only print duplicate lines, one for each group
  -D                    print all duplicate lines
      --all-repeated[=METHOD]  like -D, but allow separating groups
                                 with an empty line;
                                 METHOD={none(default),prepend,separate}
  -f, --skip-fields=N   avoid comparing the first N fields
  -i, --ignore-case     ignore differences in case when comparing
  -s, --skip-chars=N    avoid comparing the first N characters
  -u, --unique          only print unique lines
  -z, --zero-terminated     line delimiter is NUL, not newline
  -w, --check-chars=N   compare no more than N characters in lines
      --help            display this help and exit
      --version         output version information and exit

A field is a run of blanks (usually spaces and/or TABs), then non-blank
characters.  Fields are skipped before chars.
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("c", "count"),
    Spec::new("d", "repeated"),
    Spec::short("D"),
    Spec::long("all-repeated").optional(),
    Spec::new("f", "skip-fields").value(),
    Spec::new("i", "ignore-case"),
    Spec::new("s", "skip-chars").value(),
    Spec::new("u", "unique"),
    Spec::new("z", "zero-terminated"),
    Spec::new("w", "check-chars").value(),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Separation {
    None,
    Prepend,
    Separate,
}

struct Rules {
    skip_fields: usize,
    skip_characters: usize,
    check_characters: Option<usize>,
    ignore_case: bool,
}

impl Rules {
    /// 줄에서 견줄 부분.
    fn key(&self, line: &[u8]) -> Vec<u8> {
        let mut at = 0;
        for _ in 0..self.skip_fields {
            while at < line.len() && matches!(line[at], b' ' | b'\t') {
                at += 1;
            }
            while at < line.len() && !matches!(line[at], b' ' | b'\t') {
                at += 1;
            }
        }
        let characters = text::characters(&line[at..]).skip(self.skip_characters);
        let mut key = Vec::new();
        for piece in characters.take(self.check_characters.unwrap_or(usize::MAX)) {
            key.extend_from_slice(piece);
        }
        if self.ignore_case {
            key.make_ascii_lowercase();
        }
        key
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let mut rules = Rules {
        skip_fields: 0,
        skip_characters: 0,
        check_characters: None,
        ignore_case: parsed.has("ignore-case"),
    };
    let (mut count, mut repeated, mut unique, mut all) = (false, false, false, false);
    let mut separation = Separation::None;
    let mut end = b'\n';
    for (key, value) in &parsed.options {
        let given = value.as_deref().unwrap_or_default();
        let mut number = |what: &str| -> Result<usize, ExitStatus> {
            given.parse::<usize>().map_err(|_| {
                context.error(format_args!("{given}: invalid number of {what}"));
                FAILURE
            })
        };
        match *key {
            "count" => count = true,
            "repeated" => repeated = true,
            "unique" => unique = true,
            "D" => all = true,
            "all-repeated" => {
                all = true;
                separation = match value.as_deref().unwrap_or("none") {
                    "none" => Separation::None,
                    "prepend" => Separation::Prepend,
                    "separate" => Separation::Separate,
                    word => {
                        return Ok(context.usage_error(format_args!(
                            "invalid argument '{word}' for '--all-repeated'"
                        )));
                    }
                };
            }
            "skip-fields" => match number("fields to skip") {
                Ok(number) => rules.skip_fields = number,
                Err(status) => return Ok(status),
            },
            "skip-chars" => match number("bytes to skip") {
                Ok(number) => rules.skip_characters = number,
                Err(status) => return Ok(status),
            },
            "check-chars" => match number("bytes to compare") {
                Ok(number) => rules.check_characters = Some(number),
                Err(status) => return Ok(status),
            },
            "zero-terminated" => end = 0,
            _ => {}
        }
    }
    if count && all {
        return Ok(context.usage_error(format_args!(
            "printing all duplicated lines and repeat counts is meaningless"
        )));
    }
    if let Some(extra) = parsed.operands.get(2) {
        return Ok(context.usage_error(format_args!("extra operand '{extra}'")));
    }
    let input_name = parsed.operands.first().map_or("-", String::as_str);
    let mut input = if crate::domain::path::is_standard_input(input_name) {
        None
    } else {
        match text::open(context, input_name) {
            Ok(file) => Some(file),
            Err(error) => {
                context.error(format_args!("{input_name}: {}", describe(&error)));
                return Ok(FAILURE);
            }
        }
    };
    let mut output = match parsed.operands.get(1).filter(|name| *name != "-") {
        None => None,
        Some(name) => match context
            .files
            .create(&context.resolve(name), Create::Truncate)
        {
            Ok(file) => Some(file),
            Err(error) => {
                context.error(format_args!("{name}: {}", describe(&error)));
                return Ok(FAILURE);
            }
        },
    };
    let reader: &mut dyn Read = match &mut input {
        Some(file) => file,
        None => &mut *context.stdin,
    };
    let writer: &mut dyn Write = match &mut output {
        Some(file) => file.as_mut(),
        None => &mut *context.stdout,
    };

    // 지금 무리의 줄들. 모든 줄을 쓰는 방식이 아니면 첫 줄만 둔다.
    let mut group: Vec<Vec<u8>> = Vec::new();
    let mut group_key: Vec<u8> = Vec::new();
    let mut group_size = 0u64;
    let mut groups_written = 0u64;
    let mut flush =
        |group: &mut Vec<Vec<u8>>, size: u64, writer: &mut dyn Write| -> io::Result<()> {
            if size == 0 {
                return Ok(());
            }
            let wanted = if all {
                size > 1
            } else {
                match (repeated, unique) {
                    (false, false) => true,
                    (true, false) => size > 1,
                    (false, true) => size == 1,
                    (true, true) => false,
                }
            };
            if wanted {
                if all
                    && (separation == Separation::Prepend
                        || (separation == Separation::Separate && groups_written > 0))
                {
                    writer.write_all(&[end])?;
                }
                groups_written += 1;
                for line in group.iter() {
                    if count {
                        write!(writer, "{size:7} ")?;
                    }
                    writer.write_all(line)?;
                    writer.write_all(&[end])?;
                }
            }
            group.clear();
            Ok(())
        };
    let mut lines = Lines::new();
    let mut line = Vec::new();
    let result = (|| -> io::Result<()> {
        while lines.next(reader, end, &mut line)? {
            let body = text::chop(&line, end);
            let key = rules.key(body);
            if group_size > 0 && key == group_key {
                group_size += 1;
                if all {
                    group.push(body.to_vec());
                }
                continue;
            }
            flush(&mut group, group_size, writer)?;
            group.push(body.to_vec());
            group_key = key;
            group_size = 1;
        }
        flush(&mut group, group_size, writer)?;
        writer.flush()
    })();
    Ok(if context.settle(input_name, result)? {
        ExitStatus::SUCCESS
    } else {
        FAILURE
    })
}
