//! `cat`: 파일들을 이어서 표준 출력에 쓴다.

use std::io::{self, Read, Write};

use zacosh_kernel::domain::ExitStatus;

use super::text;
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::port::SAME_FILE;

pub(crate) const TOOL: Tool = Tool {
    name: "cat",
    run,
    help: "\
Usage: cat [OPTION]... [FILE]...
Concatenate FILE(s) to standard output.
With no FILE, or when FILE is -, read standard input.

  -A, --show-all           equivalent to -vET
  -b, --number-nonblank    number nonempty output lines, overrides -n
  -e                       equivalent to -vE
  -E, --show-ends          display $ at end of each line
  -n, --number             number all output lines
  -s, --squeeze-blank      suppress repeated empty output lines
  -t                       equivalent to -vT
  -T, --show-tabs          display TAB characters as ^I
  -u                       (ignored)
  -v, --show-nonprinting   use ^ and M- notation, except for LFD and TAB
      --help               display this help and exit
      --version            output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("A", "show-all"),
    Spec::new("b", "number-nonblank"),
    Spec::short("e"),
    Spec::new("E", "show-ends"),
    Spec::new("n", "number"),
    Spec::new("s", "squeeze-blank"),
    Spec::short("t"),
    Spec::new("T", "show-tabs"),
    Spec::short("u"),
    Spec::new("v", "show-nonprinting"),
];

#[derive(Default)]
struct Style {
    number: bool,
    number_nonblank: bool,
    squeeze: bool,
    ends: bool,
    tabs: bool,
    nonprinting: bool,
}

impl Style {
    fn is_plain(&self) -> bool {
        !(self.number
            || self.number_nonblank
            || self.squeeze
            || self.ends
            || self.tabs
            || self.nonprinting)
    }
}

/// 파일을 넘어가며 이어지는 상태. 줄 번호는 파일이 바뀌어도 이어진다.
struct Progress {
    line: u64,
    at_line_start: bool,
    /// 바로 앞에 이어진 빈 줄의 수.
    blank_run: u32,
}

fn transform(
    reader: &mut dyn Read,
    writer: &mut dyn Write,
    style: &Style,
    progress: &mut Progress,
) -> io::Result<()> {
    let mut buffer = vec![0u8; 64 * 1024];
    let mut out = Vec::with_capacity(buffer.len() * 2);
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            return Ok(());
        }
        out.clear();
        for &byte in &buffer[..count] {
            if progress.at_line_start {
                if byte == b'\n' {
                    progress.blank_run += 1;
                    if style.squeeze && progress.blank_run > 1 {
                        continue;
                    }
                } else {
                    progress.blank_run = 0;
                }
                if style.number_nonblank {
                    if byte != b'\n' {
                        progress.line += 1;
                        write!(out, "{:6}\t", progress.line)?;
                    }
                } else if style.number {
                    progress.line += 1;
                    write!(out, "{:6}\t", progress.line)?;
                }
            }
            progress.at_line_start = byte == b'\n';
            match byte {
                b'\n' => {
                    if style.ends {
                        out.push(b'$');
                    }
                    out.push(b'\n');
                }
                b'\t' if style.tabs => out.extend_from_slice(b"^I"),
                b'\t' => out.push(b'\t'),
                _ if style.nonprinting => {
                    let low = byte & 0x7f;
                    if byte >= 0x80 {
                        out.extend_from_slice(b"M-");
                    }
                    match low {
                        0..=31 => out.extend_from_slice(&[b'^', low + 64]),
                        127 => out.extend_from_slice(b"^?"),
                        _ => out.push(low),
                    }
                }
                _ => out.push(byte),
            }
        }
        writer.write_all(&out)?;
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let mut style = Style::default();
    for (key, _) in &parsed.options {
        match *key {
            "show-all" => (style.nonprinting, style.ends, style.tabs) = (true, true, true),
            "number-nonblank" => style.number_nonblank = true,
            "e" => (style.nonprinting, style.ends) = (true, true),
            "show-ends" => style.ends = true,
            "number" => style.number = true,
            "squeeze-blank" => style.squeeze = true,
            "t" => (style.nonprinting, style.tabs) = (true, true),
            "show-tabs" => style.tabs = true,
            "show-nonprinting" => style.nonprinting = true,
            _ => {}
        }
    }
    let mut progress = Progress {
        line: 0,
        at_line_start: true,
        blank_run: 0,
    };
    let standard_input = ["-".to_string()];
    let names = if parsed.operands.is_empty() {
        &standard_input[..]
    } else {
        &parsed.operands[..]
    };
    let mut status = ExitStatus::SUCCESS;
    let output = context.output_number();
    for name in names {
        let opened = if !context.is_standard_input(name) {
            text::open_apart(context, name, output).map(Some)
        } else if context.input_is(output) {
            Err(io::Error::from_raw_os_error(SAME_FILE))
        } else {
            Ok(None)
        };
        let mut file = match opened {
            Ok(file) => file,
            Err(error) if error.raw_os_error() == Some(SAME_FILE) => {
                context.error(format_args!("{name}: input file is output file"));
                status = FAILURE;
                continue;
            }
            Err(error) => {
                context.settle(name, Err(error))?;
                status = FAILURE;
                continue;
            }
        };
        let reader: &mut dyn Read = match &mut file {
            Some(file) => file,
            None => &mut *context.stdin,
        };
        let result = if style.is_plain() {
            io::copy(reader, &mut *context.stdout).map(|_| ())
        } else {
            transform(reader, &mut *context.stdout, &style, &mut progress)
        };
        if !context.settle(name, result)? {
            status = FAILURE;
        }
    }
    Ok(status)
}
