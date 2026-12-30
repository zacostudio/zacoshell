//! `expand`: 탭을 공백으로 바꾼다.

use std::io;

use zacosh_kernel::domain::ExitStatus;

use super::text::{self, Lines, Opening};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "expand",
    run,
    help: "\
Usage: expand [OPTION]... [FILE]...
Convert tabs in each FILE to spaces, writing to standard output.
With no FILE, or when FILE is -, read standard input.

  -i, --initial    do not convert tabs after non blanks
  -t, --tabs=N     have tabs N characters apart, not 8
  -t, --tabs=LIST  use comma separated list of tab positions
      --help       display this help and exit
      --version    output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[Spec::new("i", "initial"), Spec::new("t", "tabs").value()];

/// 탭 자리. 하나면 그 간격으로 되풀이되고, 여럿이면 그 자리들이다.
pub(crate) struct Stops {
    interval: usize,
    list: Vec<usize>,
}

impl Stops {
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let mut list = Vec::new();
        for word in text.split([',', ' ']).filter(|word| !word.is_empty()) {
            match word.parse::<usize>() {
                Ok(stop) => list.push(stop),
                Err(_) => return Err(format!("tab size contains invalid character(s): '{word}'")),
            }
        }
        match list.as_slice() {
            [] => Ok(Self {
                interval: 8,
                list: Vec::new(),
            }),
            [0] => Err("tab size cannot be 0".to_string()),
            [interval] => Ok(Self {
                interval: *interval,
                list: Vec::new(),
            }),
            _ if list.windows(2).any(|pair| pair[0] >= pair[1]) => {
                Err("tab sizes must be ascending".to_string())
            }
            _ => Ok(Self { interval: 0, list }),
        }
    }

    /// `column` 다음의 탭 자리. 자리 목록을 지났으면 한 칸만 간다.
    pub(crate) fn next(&self, column: usize) -> usize {
        if self.list.is_empty() {
            return (column / self.interval + 1) * self.interval;
        }
        self.list
            .iter()
            .copied()
            .find(|stop| *stop > column)
            .unwrap_or(column + 1)
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    // `-4`처럼 적은 탭 간격을 `-t 4`로 읽는다.
    let arguments: Vec<String> = arguments
        .iter()
        .flat_map(|argument| match argument.strip_prefix('-') {
            Some(digits)
                if !digits.is_empty()
                    && digits.bytes().all(|b| b.is_ascii_digit() || b == b',') =>
            {
                vec!["-t".to_string(), digits.to_string()]
            }
            _ => vec![argument.clone()],
        })
        .collect();
    let parsed = match context.parse(SPECS, &arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let stops = match Stops::parse(parsed.value("tabs").unwrap_or_default()) {
        Ok(stops) => stops,
        Err(message) => {
            context.error(format_args!("{message}"));
            return Ok(FAILURE);
        }
    };
    let initial = parsed.has("initial");
    let names = text::inputs(&parsed.operands);
    text::for_each_input(context, &names, Opening::Plain, &mut |_, reader, writer| {
        let mut lines = Lines::new();
        let mut line = Vec::new();
        let mut out = Vec::new();
        while lines.next(reader, b'\n', &mut line)? {
            out.clear();
            let mut column = 0usize;
            let mut convert = true;
            for piece in text::characters(&line) {
                match piece {
                    b"\t" if convert => {
                        let next = stops.next(column);
                        out.resize(out.len() + (next - column), b' ');
                        column = next;
                    }
                    b"\x08" => {
                        column = column.saturating_sub(1);
                        out.push(8);
                    }
                    _ => {
                        if initial && piece != b" " && piece != b"\t" {
                            convert = false;
                        }
                        column += if piece == b"\t" {
                            stops.next(column) - column
                        } else {
                            text::character_width(piece)
                        };
                        out.extend_from_slice(piece);
                    }
                }
            }
            writer.write_all(&out)?;
        }
        Ok(())
    })
}
