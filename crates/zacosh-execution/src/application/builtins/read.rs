//! `read`: 한 줄을 읽어 변수에 나눠 담는다.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::raw_bytes;

use super::{BuiltinContext, BuiltinResult, FAILURE};
use crate::domain::model::is_variable_name;
use crate::domain::port::{Descriptor, read_to_end};
use crate::domain::service::field_splitting::DEFAULT_IFS;

/// 읽은 글자와, 백슬래시로 보호되어 구분자로 치지 않는지.
type Marked = Vec<(char, bool)>;

/// 바이트 하나를 읽으려 한 결과.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Got {
    Byte(u8),
    /// 입력의 끝이거나 읽기 오류.
    End,
    /// 제한 시간이 지났다 (`-t`).
    TimedOut,
    /// 기다리는 동안 쉘이 신호를 받았다 (Ctrl+C).
    Interrupted,
}

/// 입력을 한 바이트씩 주는 곳.
struct Source<'a> {
    stream: &'a Descriptor,
    /// 콘솔에서 키를 하나씩 받는다.
    by_character: bool,
    deadline: Option<Instant>,
    /// 받은 글자의 아직 주지 않은 바이트들.
    queue: VecDeque<u8>,
}

impl Source<'_> {
    /// 신호가 왔는지 보려고 이 간격으로 깨어난다.
    const SLICE: Duration = Duration::from_millis(100);

    fn next(&mut self, context: &BuiltinContext<'_>) -> Got {
        if let Some(byte) = self.queue.pop_front() {
            return Got::Byte(byte);
        }
        if !self.by_character {
            let mut buffer = [0u8; 1];
            loop {
                let interrupted = || context.state.pending_signal(context.signals).is_some();
                let read = match self.deadline {
                    Some(deadline) => self.stream.read_before(&mut buffer, deadline),
                    // 콘솔 앞에서 기다리다가 Ctrl+C가 오면 그만둔다.
                    None => match self.stream.read_unless(&mut buffer, &interrupted) {
                        Ok(None) => return Got::Interrupted,
                        read => read,
                    },
                };
                return match read {
                    Ok(Some(1)) => Got::Byte(buffer[0]),
                    Ok(None) => Got::TimedOut,
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    _ => Got::End,
                };
            }
        }
        loop {
            let wait = match self.deadline {
                Some(deadline) => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Got::TimedOut;
                    }
                    remaining.min(Self::SLICE)
                }
                None => Self::SLICE,
            };
            match self.stream.read_character(wait) {
                Some(Ok(Some(character))) => {
                    // Enter는 CR 하나로 온다.
                    let character = if character == '\r' { '\n' } else { character };
                    let mut encoded = [0u8; 4];
                    self.queue
                        .extend(character.encode_utf8(&mut encoded).as_bytes());
                    if let Some(byte) = self.queue.pop_front() {
                        return Got::Byte(byte);
                    }
                }
                Some(Ok(None)) => {
                    if context.state.pending_signal(context.signals).is_some() {
                        return Got::Interrupted;
                    }
                }
                _ => return Got::End,
            }
        }
    }
}

pub fn read(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let mut raw = false;
    let mut delimiter = Some(b'\n');
    let mut limit: Option<usize> = None;
    let mut exact = false;
    let mut prompt = String::new();
    let mut silent = false;
    let mut timeout: Option<f64> = None;
    let mut fd = 0;
    let mut array: Option<String> = None;
    let mut index = 0;
    while let Some(argument) = arguments.get(index) {
        if argument == "--" {
            index += 1;
            break;
        }
        if !argument.starts_with('-') || argument.len() == 1 {
            break;
        }
        index += 1;
        let flags: Vec<char> = argument[1..].chars().collect();
        let mut position = 0;
        while position < flags.len() {
            let flag = flags[position];
            position += 1;
            if !"rsedpntuNai".contains(flag) {
                context.error("read", format_args!("-{flag}: invalid option"));
                context.raw(
                    "read: usage: read [-Eers] [-a array] [-d delim] [-i text] [-n nchars] [-N nchars] [-p prompt] [-t timeout] [-u fd] [name ...]",
                );
                return Ok(ExitStatus::SHELL_ERROR);
            }
            if "rse".contains(flag) {
                // `-e`(줄 편집)는 받아만 둔다.
                raw |= flag == 'r';
                silent |= flag == 's';
                continue;
            }
            // 값을 받는 옵션: 같은 인자의 나머지(`-n5`)나 다음 인자(`-n 5`)가 값이다.
            let value: String = if position < flags.len() {
                flags[position..].iter().collect()
            } else if let Some(next) = arguments.get(index) {
                index += 1;
                next.clone()
            } else {
                context.error("read", format_args!("-{flag}: option requires an argument"));
                return Ok(ExitStatus::SHELL_ERROR);
            };
            position = flags.len();
            match flag {
                'd' => delimiter = Some(value.bytes().next().unwrap_or(0)),
                'p' => prompt = value,
                'n' | 'N' => match value.parse::<usize>() {
                    Ok(count) => {
                        limit = Some(count);
                        exact = flag == 'N';
                    }
                    Err(_) => {
                        context.error("read", format_args!("{value}: invalid number"));
                        return Ok(FAILURE);
                    }
                },
                'u' => match value.parse::<u32>() {
                    Ok(number) => fd = number,
                    Err(_) => {
                        context.error(
                            "read",
                            format_args!("{value}: invalid file descriptor specification"),
                        );
                        return Ok(FAILURE);
                    }
                },
                't' => match value.parse::<f64>() {
                    Ok(seconds) if seconds >= 0.0 && seconds.is_finite() => {
                        timeout = Some(seconds);
                    }
                    _ => {
                        context.error(
                            "read",
                            format_args!("{value}: invalid timeout specification"),
                        );
                        return Ok(FAILURE);
                    }
                },
                'i' => {}
                _ => array = Some(value),
            }
        }
    }
    let names = &arguments[index..];
    for name in names.iter().chain(&array) {
        if !is_variable_name(name) {
            context.error("read", format_args!("`{name}': not a valid identifier"));
            return Ok(FAILURE);
        }
    }
    let Some(stream) = context.state.descriptors.get(fd).cloned() else {
        context.error(
            "read",
            format_args!("{fd}: invalid file descriptor: Bad file descriptor"),
        );
        return Ok(FAILURE);
    };
    if !prompt.is_empty() && stream.is_terminal() {
        let _ = context.stderr.write_all(prompt.as_bytes());
        let _ = context.stderr.flush();
    }
    if exact {
        delimiter = None;
    }
    // 콘솔에서 읽을 때: `-n`, `-d`, `-t`는 Enter를 기다리지 않고 키를 하나씩 받는다.
    // 그때는 콘솔이 메아리를 치지 않으므로 받은 글자를 직접 보여 준다. `-s`는 보여 주지 않는다.
    let terminal = stream.is_terminal();
    let deadline = timeout.map(|seconds| Instant::now() + Duration::from_secs_f64(seconds));
    let mut source = Source {
        stream: &stream,
        by_character: terminal
            && (limit.is_some() || delimiter != Some(b'\n') || deadline.is_some())
            && stream.read_character(Duration::ZERO).is_some(),
        deadline,
        queue: VecDeque::new(),
    };
    let saved_mode = (terminal && silent && !source.by_character)
        .then(|| stream.adjust_input(false, true))
        .flatten();
    let by_character = source.by_character;
    let mut ended = Got::End;

    // 한 바이트씩 읽는다. 구분자 뒤의 입력은 다음 명령의 몫이라 미리 읽어 둘 수 없다.
    let mut bytes: Vec<u8> = Vec::new();
    let mut escaped_at: Vec<usize> = Vec::new();
    let bytewise = context.state.counts_bytes();
    let mut complete = false;
    let mut pending_escape = false;
    let mut count = 0;
    loop {
        if limit.is_some_and(|limit| count >= limit) {
            complete = true;
            break;
        }
        let byte = match source.next(context) {
            Got::Byte(byte) => byte,
            other => {
                ended = other;
                break;
            }
        };
        if by_character {
            match byte {
                // Ctrl+D: 빈 줄이면 입력의 끝이다.
                0x04 if bytes.is_empty() => break,
                // Backspace: 마지막 글자를 지운다.
                0x08 | 0x7f if limit.is_none() => {
                    let text = String::from_utf8_lossy(&bytes).into_owned();
                    if let Some(last) = text.chars().next_back() {
                        bytes.truncate(text.len() - last.len_utf8());
                        escaped_at.retain(|at| *at < bytes.len());
                        count = count.saturating_sub(1);
                        if !silent {
                            let erase = if last.is_ascii() {
                                "\x08 \x08"
                            } else {
                                "\x08\x08  \x08\x08"
                            };
                            let _ = context.stderr.write_all(erase.as_bytes());
                            let _ = context.stderr.flush();
                        }
                    }
                    continue;
                }
                _ => {}
            }
        }
        if pending_escape {
            pending_escape = false;
            // 백슬래시와 줄바꿈은 줄 잇기다. 둘 다 버린다.
            if byte != b'\n' {
                escaped_at.push(bytes.len());
                bytes.push(byte);
                count += 1;
            } else if bytes.last() == Some(&b'\r') {
                bytes.pop();
            }
            continue;
        }
        if !raw && byte == b'\\' {
            pending_escape = true;
            continue;
        }
        if delimiter == Some(byte) {
            complete = true;
            break;
        }
        // 값은 0인 바이트를 담지 못한다. bash처럼 말없이 버린다.
        if byte == 0 {
            continue;
        }
        bytes.push(byte);
        count += 1;
        // 여러 바이트로 된 글자는 끝까지 읽어야 한 글자다.
        let following = match byte {
            _ if bytewise => 0,
            0xc0..=0xdf => 1,
            0xe0..=0xef => 2,
            0xf0..=0xf7 => 3,
            _ => 0,
        };
        let start = bytes.len() - 1;
        for _ in 0..following {
            match source.next(context) {
                Got::Byte(byte) => bytes.push(byte),
                _ => break,
            }
        }
        if by_character && !silent {
            let _ = context.stderr.write_all(&bytes[start..]);
            let _ = context.stderr.flush();
        }
    }
    if let Some(saved) = saved_mode {
        stream.restore_input(saved);
    }
    // 키를 하나씩 받았으면 Enter의 줄바꿈도 직접 보여 준다. `-s`에서는 bash처럼 보이지 않는다.
    if by_character && !silent && complete && delimiter == Some(b'\n') && limit.is_none() {
        let _ = context.stderr.write_all(b"\n");
        let _ = context.stderr.flush();
    }
    let timed_out = ended == Got::TimedOut;
    if ended == Got::Interrupted {
        // Ctrl+C. 신호의 처리는 실행기가 다음 명령 앞에서 한다.
        return Ok(ExitStatus::new(130));
    }
    // Windows의 텍스트는 줄이 CRLF로 끝난다. 줄 끝의 CR은 줄바꿈의 일부로 보고 버린다.
    if delimiter == Some(b'\n') && complete && bytes.last() == Some(&b'\r') {
        bytes.pop();
    }

    // 바이트 위치로 적어 둔 보호 표시를 글자에 옮긴다.
    let text = raw_bytes::text(&bytes);
    let mut marked: Marked = Vec::new();
    if text.len() == bytes.len() {
        for (offset, c) in text.char_indices() {
            marked.push((c, escaped_at.contains(&offset)));
        }
    } else {
        marked.extend(text.chars().map(|c| (c, false)));
    }

    let status = if complete {
        ExitStatus::SUCCESS
    } else if timed_out {
        // bash는 제한 시간이 지나면 128보다 큰 값(SIGALRM, 142)으로 끝낸다.
        ExitStatus::new(142)
    } else {
        FAILURE
    };
    let ifs = context.state.get("IFS").unwrap_or(DEFAULT_IFS).to_string();
    if let Some(name) = array {
        // `-a`: 나눈 값 전부를 배열에 담는다.
        let literal = split(&marked, &ifs, 0, true)
            .into_iter()
            .map(|value| (None, value))
            .collect();
        if let Err(error) = context.state.assign_array(&name, literal, false) {
            context.message(error);
            return Ok(FAILURE);
        }
        return Ok(status);
    }
    let values: Vec<(String, String)> = if names.is_empty() {
        let line: String = marked.iter().map(|(c, _)| *c).collect();
        vec![("REPLY".to_string(), line)]
    } else if exact {
        let line: String = marked.iter().map(|(c, _)| *c).collect();
        let mut values = vec![(names[0].clone(), line)];
        values.extend(names[1..].iter().map(|name| (name.clone(), String::new())));
        values
    } else {
        names
            .iter()
            .cloned()
            .zip(split(&marked, &ifs, names.len(), false))
            .collect()
    };
    for (name, value) in values {
        if let Err(error) = context.state.set(&name, value) {
            context.message(error);
            return Ok(FAILURE);
        }
    }
    Ok(status)
}

/// `mapfile`과 `readarray`: 입력의 줄들을 배열에 담는다.
pub fn mapfile(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let mut trim = false;
    let mut delimiter = b'\n';
    let (mut limit, mut skip, mut origin) = (usize::MAX, 0usize, 0i64);
    let mut fd = 0;
    let mut index = 0;
    while let Some(argument) = arguments.get(index) {
        if !argument.starts_with('-') || argument.len() == 1 {
            break;
        }
        index += 1;
        if argument == "--" {
            break;
        }
        if argument == "-t" {
            trim = true;
            continue;
        }
        let flag = argument.chars().nth(1).unwrap_or('-');
        let value = if argument.len() > 2 {
            argument[2..].to_string()
        } else if let Some(next) = arguments.get(index) {
            index += 1;
            next.clone()
        } else {
            context.error(
                "mapfile",
                format_args!("-{flag}: option requires an argument"),
            );
            return Ok(ExitStatus::SHELL_ERROR);
        };
        let number = value.parse::<i64>();
        match (flag, number) {
            ('d', _) => delimiter = value.bytes().next().unwrap_or(0),
            ('n', Ok(count)) => {
                limit = usize::try_from(count)
                    .ok()
                    .filter(|n| *n > 0)
                    .unwrap_or(usize::MAX)
            }
            ('s', Ok(count)) => skip = usize::try_from(count).unwrap_or(0),
            ('O', Ok(start)) => origin = start,
            ('u', Ok(number)) => fd = u32::try_from(number).unwrap_or(0),
            // 콜백(`-C`, `-c`)은 지원하지 않는다.
            ('n' | 's' | 'O' | 'u', Err(_)) => {
                context.error("mapfile", format_args!("{value}: invalid number"));
                return Ok(FAILURE);
            }
            _ => {
                context.error("mapfile", format_args!("-{flag}: invalid option"));
                context.raw(
                    "mapfile: usage: mapfile [-d delim] [-n count] [-O origin] [-s count] [-t] [-u fd] [array]",
                );
                return Ok(ExitStatus::SHELL_ERROR);
            }
        }
    }
    let name = arguments.get(index).map_or("MAPFILE", String::as_str);
    if !is_variable_name(name) {
        context.error("mapfile", format_args!("`{name}': not a valid identifier"));
        return Ok(FAILURE);
    }
    let Some(stream) = context.state.descriptors.get(fd).cloned() else {
        context.error(
            "mapfile",
            format_args!("{fd}: invalid file descriptor: Bad file descriptor"),
        );
        return Ok(FAILURE);
    };
    let bytes = read_to_end(&*stream).unwrap_or_default();
    let mut literal = Vec::new();
    let mut lines = bytes.split_inclusive(|byte| *byte == delimiter).skip(skip);
    let mut next = origin;
    while literal.len() < limit
        && let Some(line) = lines.next()
    {
        let mut line = line.to_vec();
        let ended = line.last() == Some(&delimiter);
        if ended {
            line.pop();
        }
        // Windows의 CRLF는 줄바꿈 하나로 본다.
        if delimiter == b'\n' && ended && line.last() == Some(&b'\r') {
            line.pop();
        }
        if ended && !trim {
            line.push(delimiter);
        }
        // 값은 0인 바이트에서 끝난다.
        let end = line.iter().position(|byte| *byte == 0);
        let line = &line[..end.unwrap_or(line.len())];
        literal.push((Some(next.to_string()), raw_bytes::text(line)));
        next += 1;
    }
    // `-O`가 없으면 배열을 비우고 채운다.
    let append = origin != 0;
    if let Err(error) = context.state.assign_array(name, literal, append) {
        context.message(error);
        return Ok(FAILURE);
    }
    Ok(ExitStatus::SUCCESS)
}

/// 줄을 `IFS`로 나눠 `count`개의 값으로 만든다. 마지막 값이 나머지를 모두 가진다.
/// `all`이 참이면 수를 정하지 않고 끝까지 나눈다.
fn split(line: &Marked, ifs: &str, count: usize, all: bool) -> Vec<String> {
    let is_space =
        |entry: &(char, bool)| !entry.1 && ifs.contains(entry.0) && entry.0.is_whitespace();
    let is_delimiter = |entry: &(char, bool)| !entry.1 && ifs.contains(entry.0);
    let text = |entries: &[(char, bool)]| entries.iter().map(|(c, _)| *c).collect::<String>();
    let mut values = Vec::with_capacity(count);
    let mut at = 0;
    while at < line.len() && is_space(&line[at]) {
        at += 1;
    }
    while (all && at < line.len()) || (!all && values.len() + 1 < count) {
        let start = at;
        while at < line.len() && !is_delimiter(&line[at]) {
            at += 1;
        }
        values.push(text(&line[start..at]));
        // 구분자 하나를 넘긴다: 공백들, 공백 아닌 구분자 하나, 다시 공백들.
        while at < line.len() && is_space(&line[at]) {
            at += 1;
        }
        if at < line.len() && is_delimiter(&line[at]) && !is_space(&line[at]) {
            at += 1;
            while at < line.len() && is_space(&line[at]) {
                at += 1;
            }
        }
    }
    if all {
        return values;
    }
    // 마지막 값: 끝의 공백을 떼고, 남은 것이 "필드 하나와 구분자 하나"뿐이면 그 구분자도 뗀다.
    let mut end = line.len();
    while end > at && is_space(&line[end - 1]) {
        end -= 1;
    }
    let rest = &line[at..end];
    let delimiters = rest.iter().filter(|entry| is_delimiter(entry)).count();
    let rest = match rest.split_last() {
        Some((last, before)) if delimiters == 1 && is_delimiter(last) => {
            let mut end = before.len();
            while end > 0 && is_space(&before[end - 1]) {
                end -= 1;
            }
            &before[..end]
        }
        _ => rest,
    };
    values.push(text(rest));
    values
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(line: &str, ifs: &str, count: usize) -> Vec<String> {
        let marked: Marked = line.chars().map(|c| (c, false)).collect();
        split(&marked, ifs, count, false)
    }

    #[test]
    fn the_last_variable_takes_the_rest() {
        assert_eq!(fields("  a  b  c  ", " \t\n", 2), ["a", "b  c"]);
        assert_eq!(fields("a", " \t\n", 3), ["a", "", ""]);
        assert_eq!(fields("a:b:c", ":", 2), ["a", "b:c"]);
        assert_eq!(fields("a::c", ":", 3), ["a", "", "c"]);
        assert_eq!(fields("a : b", " :", 2), ["a", "b"]);
        assert_eq!(fields("x:y:", ":", 2), ["x", "y"]);
        assert_eq!(fields("x:y:z:", ":", 2), ["x", "y:z:"]);
    }

    #[test]
    fn protected_characters_do_not_split() {
        let marked: Marked = vec![
            ('a', false),
            (' ', true),
            ('b', false),
            (' ', false),
            ('c', false),
        ];
        assert_eq!(split(&marked, " ", 2, false), ["a b", "c"]);
        assert_eq!(split(&marked, " ", 0, true), ["a b", "c"]);
    }
}
