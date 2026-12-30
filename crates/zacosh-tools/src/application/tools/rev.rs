//! `rev`: 줄마다 글자의 순서를 뒤집는다.

use std::io;

use zacosh_kernel::domain::ExitStatus;

use super::text::{self, Lines, Opening};
use crate::application::{Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "rev",
    run,
    help: "\
Usage: rev [FILE]...
Reverse the characters of every line of each FILE.
With no FILE, or when FILE is -, read standard input.

      --help     display this help and exit
      --version  output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[];

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let names = text::inputs(&parsed.operands);
    text::for_each_input(context, &names, Opening::Plain, &mut |_, reader, writer| {
        let mut lines = Lines::new();
        let mut line = Vec::new();
        let mut out = Vec::new();
        // 글자마다의 자리. 줄마다 새로 잡지 않게 밖에 둔다.
        let mut pieces: Vec<(usize, usize)> = Vec::new();
        while lines.next(reader, b'\n', &mut line)? {
            let body = text::chop(&line, b'\n');
            out.clear();
            if body.is_ascii() {
                // 흔한 경우: 바이트가 곧 글자다.
                out.extend(body.iter().rev());
            } else {
                pieces.clear();
                pieces.extend(text::characters(body).map(|piece| {
                    let start = piece.as_ptr() as usize - body.as_ptr() as usize;
                    (start, start + piece.len())
                }));
                for (start, end) in pieces.iter().rev() {
                    out.extend_from_slice(&body[*start..*end]);
                }
            }
            if body.len() < line.len() {
                out.push(b'\n');
            }
            writer.write_all(&out)?;
        }
        Ok(())
    })
}
