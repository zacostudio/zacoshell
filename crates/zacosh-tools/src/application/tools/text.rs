//! 글을 다루는 도구들이 함께 쓰는 것: 입력 열기, 줄 단위 읽기, 크기 적는 법.

use std::io::{self, Read, Write};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use crate::application::{FAILURE, ToolContext};

/// 신호가 오면 읽기를 그만두는 파일.
pub(crate) struct Guarded<'a> {
    inner: Box<dyn Read + 'a>,
    interrupted: &'a dyn Fn() -> bool,
}

impl Read for Guarded<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if (self.interrupted)() {
            return Err(io::Error::other("Interrupted"));
        }
        self.inner.read(buffer)
    }
}

/// 이름으로 파일을 연다. 현재 디렉터리는 도구가 넘겨받은 것이다.
pub(crate) fn open<'a>(context: &ToolContext<'a>, name: &str) -> io::Result<Guarded<'a>> {
    open_apart(context, name, None)
}

/// [`open`]과 같되, 번호가 `output`이고 읽을 것이 있는 파일이면 `SAME_FILE` 오류다.
pub(crate) fn open_apart<'a>(
    context: &ToolContext<'a>,
    name: &str,
    output: Option<(u64, u64)>,
) -> io::Result<Guarded<'a>> {
    let inner = context
        .files
        .open_apart(&context.resolve(name), output)
        .map_err(missing_when_unnameable)?;
    // `파일/`은 디렉터리만 뜻한다. 열렸다면 디렉터리가 아니다.
    if name.len() > 1 && name.ends_with('/') {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    Ok(Guarded {
        inner,
        interrupted: context.interrupted,
    })
}

/// Windows가 받지 않는 이름(줄바꿈이나 `?`가 든 이름)의 파일은 있을 수 없다. 읽으려 했다면 Linux처럼 "없다"고 한다.
fn missing_when_unnameable(error: io::Error) -> io::Error {
    if error.kind() == io::ErrorKind::InvalidFilename {
        io::ErrorKind::NotFound.into()
    } else {
        error
    }
}

/// `offset` 바이트부터 읽게 파일을 연다.
pub(crate) fn open_from<'a>(
    context: &ToolContext<'a>,
    name: &str,
    offset: u64,
) -> io::Result<Guarded<'a>> {
    Ok(Guarded {
        inner: context
            .files
            .open_from(&context.resolve(name), offset)
            .map_err(missing_when_unnameable)?,
        interrupted: context.interrupted,
    })
}

/// 피연산자가 없으면 표준 입력(`-`) 하나다.
pub(crate) fn inputs(operands: &[String]) -> Vec<String> {
    if operands.is_empty() {
        vec!["-".to_string()]
    } else {
        operands.to_vec()
    }
}

/// 열지 못한 파일을 알리는 문구.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Opening {
    /// `도구: 이름: 까닭`
    Plain,
    /// `도구: cannot open '이름' for reading: 까닭`
    ForReading,
}

/// 입력 하나를 받아 출력에 쓰는 일. 인자는 입력의 이름, 입력, 표준 출력이다.
pub(crate) type Action<'f> = dyn FnMut(&str, &mut dyn Read, &mut dyn Write) -> io::Result<()> + 'f;

/// 입력마다 `action`을 부른다. `-`는 표준 입력이다. 열거나 읽지 못한 입력은 알리고 다음으로 간다.
pub(crate) fn for_each_input(
    context: &mut ToolContext<'_>,
    names: &[String],
    opening: Opening,
    action: &mut Action<'_>,
) -> io::Result<ExitStatus> {
    let mut status = ExitStatus::SUCCESS;
    for name in names {
        let mut file = if context.is_standard_input(name) {
            None
        } else {
            match open(context, name) {
                Ok(file) => Some(file),
                Err(error) => {
                    match opening {
                        Opening::Plain => {
                            context.error(format_args!("{name}: {}", describe(&error)));
                        }
                        Opening::ForReading => context.error(format_args!(
                            "cannot open '{name}' for reading: {}",
                            describe(&error)
                        )),
                    }
                    status = FAILURE;
                    continue;
                }
            }
        };
        let reader: &mut dyn Read = match &mut file {
            Some(file) => file,
            None => &mut *context.stdin,
        };
        let result = action(name, reader, &mut *context.stdout);
        let shown = if opening == Opening::ForReading {
            format!("error reading '{name}'")
        } else {
            name.clone()
        };
        if !context.settle(&shown, result)? {
            status = FAILURE;
        }
    }
    Ok(status)
}

/// 입력 하나를 통째로 읽는다. `-`는 표준 입력이다.
pub(crate) fn read_all(context: &mut ToolContext<'_>, name: &str) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if context.is_standard_input(name) {
        context.stdin.read_to_end(&mut bytes)?;
    } else {
        open(context, name)?.read_to_end(&mut bytes)?;
    }
    Ok(bytes)
}

/// `--files0-from`의 파일 `list`에 NUL로 나누어 적힌 이름들을 읽는다. `operands`는 함께 적으면 안 되는 이름들이다.
/// 읽지 못했으면 알리고 종료 상태를 준다.
pub(crate) fn listed_names(
    context: &mut ToolContext<'_>,
    list: &str,
    operands: &[String],
) -> io::Result<Result<Vec<String>, ExitStatus>> {
    if let Some(extra) = operands.first() {
        return Ok(Err(context.usage_error(format_args!(
            "extra operand '{extra}'\nfile operands cannot be combined with --files0-from"
        ))));
    }
    let bytes = match read_all(context, list) {
        Ok(bytes) => bytes,
        Err(error) => {
            context.check()?;
            let problem = describe(&error);
            if error.kind() == io::ErrorKind::IsADirectory {
                context.error(format_args!("{list}: read error: {problem}"));
            } else {
                context.error(format_args!("cannot open '{list}' for reading: {problem}"));
            }
            return Ok(Err(FAILURE));
        }
    };
    Ok(Ok(String::from_utf8_lossy(&bytes)
        .split_terminator('\0')
        .map(str::to_string)
        .collect()))
}

/// `list`의 `index`번째(0부터) 이름을 쓸 수 없는 까닭. 쓸 수 있으면 `None`이다.
pub(crate) fn unusable_name(list: &str, index: usize, name: &str) -> Option<String> {
    if name.is_empty() {
        Some(format!(
            "{list}:{}: invalid zero-length file name",
            index + 1
        ))
    } else if list == "-" && name == "-" {
        Some("when reading file names from stdin, no file name of '-' allowed".to_string())
    } else {
        None
    }
}

/// 입력에서 레코드(줄)를 하나씩 꺼낸다. 읽어 둔 것을 들고 있으므로 한 입력에 하나를 쓴다.
pub(crate) struct Lines {
    buffer: Vec<u8>,
    start: usize,
    end: usize,
    ended: bool,
}

/// 한 줄의 길이 한도 (2GiB).
const LINE_LIMIT: usize = 1 << 31;

impl Lines {
    pub(crate) fn new() -> Self {
        Self {
            buffer: vec![0u8; 64 * 1024],
            start: 0,
            end: 0,
            ended: false,
        }
    }

    /// 다음 레코드를 `line`에 담는다. 구분자가 있었으면 그것까지 담는다. 더 없으면 `false`다.
    pub(crate) fn next(
        &mut self,
        reader: &mut dyn Read,
        delimiter: u8,
        line: &mut Vec<u8>,
    ) -> io::Result<bool> {
        line.clear();
        loop {
            let pending = &self.buffer[self.start..self.end];
            if let Some(at) = pending.iter().position(|byte| *byte == delimiter) {
                line.extend_from_slice(&pending[..=at]);
                self.start += at + 1;
                return Ok(true);
            }
            line.extend_from_slice(pending);
            self.start = 0;
            self.end = 0;
            if line.len() > LINE_LIMIT {
                // 도구는 쉘 안에서 돈다. 끝없는 줄에 메모리가 바닥나 쉘까지 죽게 두지 않는다.
                return Err(io::Error::new(io::ErrorKind::OutOfMemory, "line too long"));
            }
            if self.ended {
                return Ok(!line.is_empty());
            }
            let count = loop {
                match reader.read(&mut self.buffer) {
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    result => break result?,
                }
            };
            if count == 0 {
                self.ended = true;
            }
            self.end = count;
        }
    }
}

/// 레코드 끝의 구분자를 뗀 것.
pub(crate) fn chop(line: &[u8], delimiter: u8) -> &[u8] {
    match line.last() {
        Some(last) if *last == delimiter => &line[..line.len() - 1],
        _ => line,
    }
}

/// 바이트들을 글자 단위로 나눈다. UTF-8이 아닌 바이트는 하나가 한 글자다.
pub(crate) fn characters(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let first = *bytes.get(at)?;
        let wanted = match first {
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => 1,
        };
        let length = match bytes.get(at..at + wanted) {
            Some(piece) if std::str::from_utf8(piece).is_ok() => wanted,
            _ => 1,
        };
        let piece = &bytes[at..at + length];
        at += length;
        Some(piece)
    })
}

/// 글자 하나가 화면에서 차지하는 칸 수. UTF-8이 아닌 바이트는 한 칸으로 센다.
pub(crate) fn character_width(character: &[u8]) -> usize {
    match std::str::from_utf8(character) {
        Ok(text) => zacosh_kernel::domain::width::text_width(text),
        Err(_) => 1,
    }
}

/// `10`, `2K`, `1MB`처럼 적은 크기. 곱수는 GNU와 같다: `b`는 512, `K`는 1024, `kB`는 1000 등.
pub(crate) fn size(text: &str) -> Option<u64> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let number: u64 = text[..digits].parse().ok()?;
    let multiplier: u64 = match &text[digits..] {
        "" => 1,
        "b" => 512,
        "kB" | "KB" => 1000,
        "k" | "K" | "KiB" => 1024,
        suffix => {
            let mut letters = suffix.chars();
            let power = "MGTPE".find(letters.next()?)? as u32 + 2;
            match letters.as_str() {
                "B" => 1000u64.checked_pow(power)?,
                "" | "iB" => 1024u64.checked_pow(power)?,
                _ => return None,
            }
        }
    };
    number.checked_mul(multiplier)
}

/// `words`에서 `given`이나 그것으로 시작하는 말을 찾아 그 값을 준다. 값이 다른 말이 여럿 걸리면 모호하다.
pub(crate) fn choose(given: &str, words: &[(&str, usize)]) -> Result<usize, &'static str> {
    if let Some((_, value)) = words.iter().find(|(word, _)| *word == given) {
        return Ok(*value);
    }
    let mut found = words
        .iter()
        .filter(|(word, _)| word.starts_with(given))
        .map(|(_, value)| *value);
    let first = found.next().ok_or("invalid")?;
    if found.all(|value| value == first) {
        Ok(first)
    } else {
        Err("ambiguous")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_read_with_their_delimiters() {
        let mut input: &[u8] = b"one\ntwo\n\nlast";
        let mut lines = Lines::new();
        let mut line = Vec::new();
        let mut seen = Vec::new();
        while lines.next(&mut input, b'\n', &mut line).unwrap() {
            seen.push(String::from_utf8(line.clone()).unwrap());
        }
        assert_eq!(seen, ["one\n", "two\n", "\n", "last"]);
    }

    #[test]
    fn long_lines_span_buffer_refills() {
        let long = vec![b'x'; 200_000];
        let mut text = long.clone();
        text.extend_from_slice(b"\nend\n");
        let mut input: &[u8] = &text;
        let mut lines = Lines::new();
        let mut line = Vec::new();
        assert!(lines.next(&mut input, b'\n', &mut line).unwrap());
        assert_eq!(line.len(), 200_001);
        assert!(lines.next(&mut input, b'\n', &mut line).unwrap());
        assert_eq!(line, b"end\n");
        assert!(!lines.next(&mut input, b'\n', &mut line).unwrap());
    }

    #[test]
    fn characters_follow_utf8_and_tolerate_other_bytes() {
        let pieces: Vec<&[u8]> = characters("a한\u{1F600}".as_bytes()).collect();
        assert_eq!(pieces.len(), 3);
        let broken: Vec<&[u8]> = characters(b"a\xffb\xed").collect();
        assert_eq!(broken, [&b"a"[..], b"\xff", b"b", b"\xed"]);
    }

    #[test]
    fn sizes_take_gnu_suffixes() {
        assert_eq!(size("10"), Some(10));
        assert_eq!(size("2b"), Some(1024));
        assert_eq!(size("1K"), Some(1024));
        assert_eq!(size("1kB"), Some(1000));
        assert_eq!(size("3M"), Some(3 * 1024 * 1024));
        assert_eq!(size("1MB"), Some(1_000_000));
        assert_eq!(size("1GiB"), Some(1 << 30));
        assert_eq!(size("x"), None);
        assert_eq!(size("1Q"), None);
    }
}
