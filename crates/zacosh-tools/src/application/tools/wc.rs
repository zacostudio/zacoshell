//! `wc`: 줄, 낱말, 글자, 바이트를 센다.

use std::io::{self, Read};

use zacosh_kernel::domain::ExitStatus;

use super::text::{self, Opening};
use crate::application::{Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "wc",
    run,
    help: "\
Usage: wc [OPTION]... [FILE]...
Print newline, word, and byte counts for each FILE, and a total line if
more than one FILE is specified.  A word is a non-zero-length sequence of
characters delimited by white space.
With no FILE, or when FILE is -, read standard input.

The options below may be used to select which counts are printed, always in
the following order: newline, word, character, byte, maximum line length.
  -c, --bytes            print the byte counts
  -m, --chars            print the character counts
  -l, --lines            print the newline counts
  -L, --max-line-length  print the maximum display width
  -w, --words            print the word counts
      --help             display this help and exit
      --version          output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("c", "bytes"),
    Spec::new("m", "chars"),
    Spec::new("l", "lines"),
    Spec::new("L", "max-line-length"),
    Spec::new("w", "words"),
];

#[derive(Default, Clone, Copy)]
struct Counts {
    lines: u64,
    words: u64,
    characters: u64,
    bytes: u64,
    widest: u64,
}

fn count(reader: &mut dyn Read, measure_width: bool) -> io::Result<Counts> {
    let mut counts = Counts::default();
    let mut in_word = false;
    // 폭을 잴 때만 지금 줄을 모아 둔다.
    let mut line: Vec<u8> = Vec::new();
    let close_line = |line: &mut Vec<u8>, counts: &mut Counts| {
        let mut width = 0u64;
        for character in text::characters(line) {
            match character {
                b"\t" => width = (width / 8 + 1) * 8,
                b"\r" | b"\x0c" => {
                    counts.widest = counts.widest.max(width);
                    width = 0;
                }
                [byte] if byte.is_ascii_control() => {}
                _ => width += text::character_width(character) as u64,
            }
        }
        counts.widest = counts.widest.max(width);
        line.clear();
    };
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        counts.bytes += read as u64;
        for &byte in &buffer[..read] {
            if byte == b'\n' {
                counts.lines += 1;
            }
            if !(0x80..0xC0).contains(&byte) {
                counts.characters += 1;
            }
            let space = matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c);
            if !space && !in_word {
                counts.words += 1;
            }
            in_word = !space;
            if measure_width {
                if byte == b'\n' {
                    close_line(&mut line, &mut counts);
                } else {
                    line.push(byte);
                }
            }
        }
    }
    if measure_width {
        close_line(&mut line, &mut counts);
    }
    Ok(counts)
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let chosen = |key: &str| parsed.has(key);
    let nothing_chosen = parsed.options.is_empty();
    let columns = [
        chosen("lines") || nothing_chosen,
        chosen("words") || nothing_chosen,
        chosen("chars"),
        chosen("bytes") || nothing_chosen,
        chosen("max-line-length"),
    ];
    let names = text::inputs(&parsed.operands);
    let mut rows: Vec<(Counts, Option<String>)> = Vec::new();
    let status = text::for_each_input(context, &names, Opening::Plain, &mut |name, reader, _| {
        let counts = count(reader, columns[4])?;
        let label = (!parsed.operands.is_empty()).then(|| name.to_string());
        rows.push((counts, label));
        Ok(())
    })?;

    let mut total = Counts::default();
    for (counts, _) in &rows {
        total.lines += counts.lines;
        total.words += counts.words;
        total.characters += counts.characters;
        total.bytes += counts.bytes;
        total.widest = total.widest.max(counts.widest);
    }
    // 폭은 GNU처럼 정한다: 수 하나만 적으면 맞추지 않고, 아니면 전체 바이트 수의 자릿수에 맞춘다.
    // 표준 입력처럼 크기를 미리 알 수 없는 것이 있으면 적어도 일곱 칸이다.
    let shown = columns.iter().filter(|column| **column).count();
    let width = if shown == 1 && names.len() == 1 {
        1
    } else {
        let digits = total.bytes.to_string().len();
        if names.iter().any(|name| name == "-") {
            digits.max(7)
        } else {
            digits
        }
    };
    if names.len() > 1 {
        rows.push((total, Some("total".to_string())));
    }
    for (counts, label) in &rows {
        let values = [
            counts.lines,
            counts.words,
            counts.characters,
            counts.bytes,
            counts.widest,
        ];
        let mut line = String::new();
        for (value, _) in values.iter().zip(columns).filter(|(_, wanted)| *wanted) {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(&format!("{value:>width$}"));
        }
        if let Some(label) = label {
            line.push(' ');
            line.push_str(label);
        }
        writeln!(context.stdout, "{line}")?;
    }
    Ok(status)
}
