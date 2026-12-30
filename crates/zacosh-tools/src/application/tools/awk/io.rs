//! `awk`의 입력: 레코드를 하나씩 꺼낸다.

use std::io::{self, Read};
use std::rc::Rc;

use zacosh_kernel::domain::regex::Regex;

/// 레코드를 나누는 방식 (`RS`).
#[derive(Clone)]
pub(super) enum Separator {
    Byte(u8),
    /// 빈 줄로 나눈다 (`RS = ""`).
    Paragraph,
    Pattern(Rc<Regex>),
}

/// 찾은 레코드와 그것을 끝낸 구분자가 버퍼에서 차지하는 자리. 다음에 읽기 전까지만 쓸 수 있다.
#[derive(Clone, Copy)]
struct Found {
    record: (usize, usize),
    terminator: (usize, usize),
}

/// 입력 하나에서 레코드를 꺼내는 버퍼.
pub(super) struct Records {
    buffer: Vec<u8>,
    at: usize,
    ended: bool,
}

impl Records {
    pub(super) fn new() -> Self {
        Self {
            buffer: Vec::new(),
            at: 0,
            ended: false,
        }
    }

    fn text(&self, range: (usize, usize)) -> Rc<str> {
        let bytes = &self.buffer[range.0..range.1];
        match std::str::from_utf8(bytes) {
            Ok(text) => Rc::from(text),
            Err(_) => Rc::from(String::from_utf8_lossy(bytes).as_ref()),
        }
    }

    /// 다음 레코드와 그것을 끝낸 구분자. 더 없으면 `None`이다.
    /// 구분자가 줄바꿈 하나면 새로 만들지 않고 `newline`을 준다.
    pub(super) fn next(
        &mut self,
        source: &mut dyn Read,
        separator: &Separator,
        newline: &Rc<str>,
    ) -> io::Result<Option<(Rc<str>, Rc<str>)>> {
        // 읽은 앞부분은 버린다. 찾는 동안에는 자리가 밀리면 안 되므로 여기서만 한다.
        if self.at > 0 && self.at >= self.buffer.len() / 2 {
            self.buffer.drain(..self.at);
            self.at = 0;
        }
        let Some(found) = self.find(source, separator)? else {
            return Ok(None);
        };
        let terminator = if self.buffer[found.terminator.0..found.terminator.1] == *b"\n" {
            newline.clone()
        } else {
            self.text(found.terminator)
        };
        Ok(Some((self.text(found.record), terminator)))
    }

    fn fill(&mut self, source: &mut dyn Read) -> io::Result<bool> {
        if self.ended {
            return Ok(false);
        }
        let old = self.buffer.len();
        self.buffer.resize(old + 64 * 1024, 0);
        let count = loop {
            match source.read(&mut self.buffer[old..]) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => {
                    self.buffer.truncate(old);
                    return Err(error);
                }
                Ok(count) => break count,
            }
        };
        self.buffer.truncate(old + count);
        if count == 0 {
            self.ended = true;
        }
        Ok(count > 0)
    }

    /// 다음 레코드와 구분자가 버퍼에서 차지하는 자리.
    fn find(&mut self, source: &mut dyn Read, separator: &Separator) -> io::Result<Option<Found>> {
        match separator {
            Separator::Byte(byte) => {
                let mut searched = self.at;
                loop {
                    if let Some(found) = self.buffer[searched..].iter().position(|b| b == byte) {
                        let end = searched + found;
                        let record = (self.at, end);
                        self.at = end + 1;
                        return Ok(Some(Found {
                            record,
                            terminator: (end, end + 1),
                        }));
                    }
                    let pending = self.buffer.len() - self.at;
                    if !self.fill(source)? {
                        if pending == 0 {
                            return Ok(None);
                        }
                        let end = self.buffer.len();
                        let record = (self.at, end);
                        self.at = end;
                        return Ok(Some(Found {
                            record,
                            terminator: (end, end),
                        }));
                    }
                    searched = self.buffer.len().min(self.at + pending);
                }
            }
            Separator::Paragraph => {
                // 앞의 빈 줄들을 건너뛴다.
                loop {
                    while self.at < self.buffer.len() && self.buffer[self.at] == b'\n' {
                        self.at += 1;
                    }
                    if self.at < self.buffer.len() || !self.fill(source)? {
                        break;
                    }
                }
                if self.at >= self.buffer.len() {
                    return Ok(None);
                }
                let mut searched = self.at;
                loop {
                    let window = &self.buffer[searched..];
                    if let Some(found) = window.windows(2).position(|pair| pair == b"\n\n") {
                        let end = searched + found;
                        let mut after = end;
                        // 이어지는 빈 줄을 모두 구분자로 본다. 버퍼 끝에 걸리면 더 읽어 본다.
                        loop {
                            while after < self.buffer.len() && self.buffer[after] == b'\n' {
                                after += 1;
                            }
                            if after < self.buffer.len() || !self.fill(source)? {
                                break;
                            }
                        }
                        let record = (self.at, end);
                        self.at = after;
                        return Ok(Some(Found {
                            record,
                            terminator: (end, after),
                        }));
                    }
                    let pending = self.buffer.len() - self.at;
                    let before = self.at;
                    if !self.fill(source)? {
                        let total = self.buffer.len();
                        // 끝의 줄바꿈 하나는 구분자다.
                        let end = total - usize::from(self.buffer.last() == Some(&b'\n'));
                        let record = (self.at, end);
                        self.at = total;
                        return Ok(Some(Found {
                            record,
                            terminator: (end, total),
                        }));
                    }
                    let _ = before;
                    searched = (self.at + pending).saturating_sub(1).max(self.at);
                }
            }
            Separator::Pattern(regex) => {
                // 구분자가 어디까지 갈지 모르므로 끝까지 읽은 뒤에 나눈다.
                while self.fill(source)? {}
                if self.at >= self.buffer.len() {
                    return Ok(None);
                }
                let mut from = self.at;
                loop {
                    match regex.find(&self.buffer, from) {
                        Some((start, end)) if end > start => {
                            let record = (self.at, start);
                            self.at = end;
                            return Ok(Some(Found {
                                record,
                                terminator: (start, end),
                            }));
                        }
                        Some((start, _)) if start < self.buffer.len() => from = start + 1,
                        _ => {
                            let end = self.buffer.len();
                            let record = (self.at, end);
                            self.at = end;
                            return Ok(Some(Found {
                                record,
                                terminator: (end, end),
                            }));
                        }
                    }
                }
            }
        }
    }
}
