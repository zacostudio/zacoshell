//! `wc`: 줄, 낱말, 글자, 바이트를 센다.

use std::io::{self, Read, Write};

use zacosh_kernel::domain::ExitStatus;

use super::text::{self, Opening};
use crate::application::{Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::port::Kind;

pub(crate) const TOOL: Tool = Tool {
    name: "wc",
    run,
    help: "\
Usage: wc [OPTION]... [FILE]...
  or:  wc [OPTION]... --files0-from=F
Print newline, word, and byte counts for each FILE, and a total line if
more than one FILE is specified.  A word is a non-zero-length sequence of
characters delimited by white space.
With no FILE, or when FILE is -, read standard input.

The options below may be used to select which counts are printed, always in
the following order: newline, word, character, byte, maximum line length.
  -c, --bytes            print the byte counts
  -m, --chars            print the character counts
      --files0-from=F    read input from the files specified by
                           NUL-terminated names in file F;
                           If F is - then read names from standard input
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
    Spec::long("files0-from").value(),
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
    let nothing_chosen = parsed.options.iter().all(|(key, _)| *key == "files0-from");
    let columns = [
        chosen("lines") || nothing_chosen,
        chosen("words") || nothing_chosen,
        chosen("chars"),
        chosen("bytes") || nothing_chosen,
        chosen("max-line-length"),
    ];
    let list = parsed.value("files0-from");
    let names = match list {
        Some(list) => match text::listed_names(context, list, &parsed.operands)? {
            Ok(names) => names,
            Err(status) => return Ok(status),
        },
        None => text::inputs(&parsed.operands),
    };
    let shown = columns.iter().filter(|column| **column).count();
    // 이름을 파이프로 받으면 GNU는 파일이 몇 개인지 모르는 채로 적기 시작한다.
    let unknown = list == Some("-") && (context.stdin_size)().is_none();
    let width = if unknown || names.is_empty() || shown == 1 && names.len() == 1 {
        1
    } else {
        column_width(context, &names)
    };
    let write = |counts: &Counts, label: Option<&str>, output: &mut dyn Write| {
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
        writeln!(output, "{line}")
    };
    let bytewise = context.counts_bytes();
    let mut total = Counts::default();
    // 파일 하나를 셀 때마다 적는다. 읽지 못한 파일의 오류가 앞 파일의 줄 뒤에 온다.
    let mut count_file = |name: &str, reader: &mut dyn Read, output: &mut dyn Write| {
        let mut counts = count(reader, columns[4])?;
        if bytewise {
            counts.characters = counts.bytes;
        }
        total.lines += counts.lines;
        total.words += counts.words;
        total.characters += counts.characters;
        total.bytes += counts.bytes;
        total.widest = total.widest.max(counts.widest);
        write(
            &counts,
            (list.is_some() || !parsed.operands.is_empty()).then_some(name),
            output,
        )
    };
    let mut status = ExitStatus::SUCCESS;
    match list {
        None => status = text::for_each_input(context, &names, Opening::Plain, &mut count_file)?,
        Some(list) => {
            for (index, name) in names.iter().enumerate() {
                if let Some(problem) = text::unusable_name(list, index, name) {
                    context.error(format_args!("{problem}"));
                    status = ExitStatus::new(1);
                    continue;
                }
                let one = std::slice::from_ref(name);
                let result = text::for_each_input(context, one, Opening::Plain, &mut count_file)?;
                if !result.is_success() {
                    status = result;
                }
            }
        }
    }
    if names.len() > 1 {
        write(&total, Some("total"), &mut *context.stdout)?;
    }
    Ok(status)
}

/// 수를 맞추어 적을 폭. GNU처럼 읽기 전에 정한다: 파일들의 크기를 더한 수의 자릿수이고, 파이프나
/// 디렉터리처럼 크기를 미리 알 수 없는 것이 있으면 적어도 일곱 칸이다.
fn column_width(context: &ToolContext<'_>, names: &[String]) -> usize {
    let mut least = 1;
    let mut size = 0u64;
    for name in names {
        if context.is_standard_input(name) {
            match (context.stdin_size)() {
                Some(bytes) => size = size.saturating_add(bytes),
                None => least = 7,
            }
            continue;
        }
        match context.files.metadata(&context.resolve(name)) {
            Ok(metadata) if metadata.kind == Kind::File => {
                size = size.saturating_add(metadata.size);
            }
            Ok(_) => least = 7,
            Err(_) => {}
        }
    }
    size.to_string().len().max(least)
}
