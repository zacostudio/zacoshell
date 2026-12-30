//! XML을 앞에서부터 토막으로 읽는다. 패키지 저장소의 목록 파일을 읽는 데 쓴다.
//!
//! 이름공간은 풀지 않고 적힌 이름(`rpm:entry`)을 그대로 준다. DTD는 건너뛴다.

use std::io::{self, Read};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// 여는 꼬리표. `empty`면 `<a/>`처럼 닫는 꼬리표 없이 끝난 것이다(닫는 토막이 따로 오지 않는다).
    Start {
        name: String,
        attributes: Vec<(String, String)>,
        empty: bool,
    },
    End(String),
    /// 꼬리표 사이의 글. 빈칸뿐인 글은 주지 않는다.
    Text(String),
}

impl Event {
    /// 여는 꼬리표의 속성값.
    pub fn attribute(&self, wanted: &str) -> Option<&str> {
        match self {
            Self::Start { attributes, .. } => attributes
                .iter()
                .find(|(name, _)| name == wanted)
                .map(|(_, value)| value.as_str()),
            _ => None,
        }
    }
}

fn corrupt(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("xml: {what}"))
}

/// `&amp;` 같은 표기를 글자로 바꾼다.
fn unescape(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    if !text.contains('&') {
        return text.into_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_ref();
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest.find(';').filter(|end| *end <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let replaced = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .map(|hex| u32::from_str_radix(hex, 16))
                .or_else(|| entity.strip_prefix('#').map(str::parse))
                .and_then(Result::ok)
                .and_then(char::from_u32),
        };
        match replaced {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

pub struct Reader<R> {
    source: R,
    buffer: Vec<u8>,
    at: usize,
    ended: bool,
}

impl<R: Read> Reader<R> {
    pub fn new(source: R) -> Self {
        Self {
            source,
            buffer: Vec::new(),
            at: 0,
            ended: false,
        }
    }

    /// 버퍼를 더 채운다. 더 읽은 것이 없으면 `false`다.
    fn more(&mut self) -> io::Result<bool> {
        if self.ended {
            return Ok(false);
        }
        if self.at > 1 << 16 {
            self.buffer.drain(..self.at);
            self.at = 0;
        }
        let old = self.buffer.len();
        self.buffer.resize(old + (1 << 16), 0);
        let count = loop {
            match self.source.read(&mut self.buffer[old..]) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                result => break result?,
            }
        };
        self.buffer.truncate(old + count);
        self.ended = count == 0;
        Ok(count > 0)
    }

    /// 지금 자리에서 `pattern`이 처음 나오는 곳(지금 자리부터 잰 거리). 필요하면 더 읽는다.
    fn find(&mut self, pattern: &[u8], from: usize) -> io::Result<Option<usize>> {
        let mut searched = from;
        loop {
            let window = &self.buffer[self.at + searched..];
            if let Some(found) = window
                .windows(pattern.len())
                .position(|piece| piece == pattern)
            {
                return Ok(Some(searched + found));
            }
            searched = (self.buffer.len() - self.at)
                .saturating_sub(pattern.len() - 1)
                .max(from);
            if !self.more()? {
                return Ok(None);
            }
        }
    }

    fn starts_with(&mut self, prefix: &[u8]) -> io::Result<bool> {
        while self.buffer.len() - self.at < prefix.len() {
            if !self.more()? {
                return Ok(false);
            }
        }
        Ok(self.buffer[self.at..].starts_with(prefix))
    }

    /// 다음 토막. 끝이면 `None`이다.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> io::Result<Option<Event>> {
        loop {
            if self.at == self.buffer.len() && !self.more()? {
                return Ok(None);
            }
            if self.buffer[self.at] != b'<' {
                let end = self.find(b"<", 0)?.unwrap_or(self.buffer.len() - self.at);
                let raw = &self.buffer[self.at..self.at + end];
                let blank = raw.iter().all(u8::is_ascii_whitespace);
                let text = if blank { String::new() } else { unescape(raw) };
                self.at += end;
                if blank {
                    continue;
                }
                return Ok(Some(Event::Text(text)));
            }
            if self.starts_with(b"<!--")? {
                let end = self
                    .find(b"-->", 4)?
                    .ok_or_else(|| corrupt("an unfinished comment"))?;
                self.at += end + 3;
                continue;
            }
            if self.starts_with(b"<![CDATA[")? {
                let end = self
                    .find(b"]]>", 9)?
                    .ok_or_else(|| corrupt("an unfinished CDATA section"))?;
                let text =
                    String::from_utf8_lossy(&self.buffer[self.at + 9..self.at + end]).into_owned();
                self.at += end + 3;
                return Ok(Some(Event::Text(text)));
            }
            let end = self
                .find(b">", 1)?
                .ok_or_else(|| corrupt("an unfinished tag"))?;
            let tag = &self.buffer[self.at + 1..self.at + end];
            self.at += end + 1;
            match tag.first() {
                Some(b'?' | b'!') => continue,
                Some(b'/') => {
                    let name = String::from_utf8_lossy(&tag[1..]).trim().to_string();
                    return Ok(Some(Event::End(name)));
                }
                None => return Err(corrupt("an empty tag")),
                _ => {}
            }
            let (tag, empty) = match tag.strip_suffix(b"/") {
                Some(tag) => (tag, true),
                None => (tag, false),
            };
            let name_end = tag
                .iter()
                .position(u8::is_ascii_whitespace)
                .unwrap_or(tag.len());
            let name = String::from_utf8_lossy(&tag[..name_end]).into_owned();
            let mut attributes = Vec::new();
            let mut rest = &tag[name_end..];
            loop {
                while rest.first().is_some_and(u8::is_ascii_whitespace) {
                    rest = &rest[1..];
                }
                if rest.is_empty() {
                    break;
                }
                let equals = rest
                    .iter()
                    .position(|byte| *byte == b'=')
                    .ok_or_else(|| corrupt("an attribute without a value"))?;
                let key = String::from_utf8_lossy(&rest[..equals]).trim().to_string();
                rest = &rest[equals + 1..];
                while rest.first().is_some_and(u8::is_ascii_whitespace) {
                    rest = &rest[1..];
                }
                let quote = *rest
                    .first()
                    .filter(|byte| matches!(byte, b'"' | b'\''))
                    .ok_or_else(|| corrupt("an attribute value without quotes"))?;
                let close = rest[1..]
                    .iter()
                    .position(|byte| *byte == quote)
                    .ok_or_else(|| corrupt("an unfinished attribute value"))?;
                attributes.push((key, unescape(&rest[1..1 + close])));
                rest = &rest[close + 2..];
            }
            return Ok(Some(Event::Start {
                name,
                attributes,
                empty,
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(text: &str) -> Vec<Event> {
        // 조금씩만 내주는 읽개로 경계를 넘는 경우도 본다.
        struct Trickle<'a>(&'a [u8]);
        impl Read for Trickle<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                let count = self.0.len().min(buffer.len()).min(7);
                buffer[..count].copy_from_slice(&self.0[..count]);
                self.0 = &self.0[count..];
                Ok(count)
            }
        }
        let mut reader = Reader::new(Trickle(text.as_bytes()));
        let mut out = Vec::new();
        while let Some(event) = reader.next().unwrap() {
            out.push(event);
        }
        out
    }

    fn start(name: &str, attributes: &[(&str, &str)], empty: bool) -> Event {
        Event::Start {
            name: name.to_string(),
            attributes: attributes
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect(),
            empty,
        }
    }

    #[test]
    fn tags_attributes_and_text_are_read() {
        let found = events(
            "<?xml version=\"1.0\"?>\n<!-- a > comment -->\n<a x=\"1\" y='two &amp; &lt;3&gt;'>\n  \
             <rpm:entry name=\"lib(x)\" flags = \"EQ\"/>\n  text &quot;here&#33;&#x21; &unknown; &\n  \
             <![CDATA[<raw> & ]]></a>",
        );
        assert_eq!(
            found,
            [
                start("a", &[("x", "1"), ("y", "two & <3>")], false),
                start("rpm:entry", &[("name", "lib(x)"), ("flags", "EQ")], true),
                Event::Text("\n  text \"here!! &unknown; &\n  ".to_string()),
                Event::Text("<raw> & ".to_string()),
                Event::End("a".to_string()),
            ]
        );
        assert_eq!(found[1].attribute("flags"), Some("EQ"));
        assert_eq!(found[1].attribute("none"), None);
    }

    #[test]
    fn broken_input_is_refused() {
        for text in ["<a", "<a x=1>", "<a x=\"1>", "<!-- never ends", "<a x>"] {
            let mut reader = Reader::new(text.as_bytes());
            let mut failed = false;
            loop {
                match reader.next() {
                    Ok(Some(_)) => {}
                    Ok(None) => break,
                    Err(_) => {
                        failed = true;
                        break;
                    }
                }
            }
            assert!(failed, "{text}");
        }
    }
}
