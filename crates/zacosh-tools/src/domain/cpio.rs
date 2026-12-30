//! cpio 묶음 읽기 ("newc" 꼴). RPM 패키지의 내용이 이 형식이다.

use std::io::{self, Read};

fn corrupt(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("cpio: {what}"))
}

/// 묶음 안의 한 항목.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// 적힌 그대로의 이름 (RPM에서는 `./usr/bin/…`).
    pub name: String,
    /// 종류와 권한 (`st_mode`).
    pub mode: u32,
    pub inode: u32,
    pub links: u32,
    pub modified: u32,
    pub size: u64,
}

/// 묶음을 앞에서부터 차례로 읽는다. [`Archive::next`]로 항목을 얻고, 그 내용은 `Read`로 읽는다.
pub struct Archive<R> {
    source: R,
    /// 지금 항목에서 아직 읽지 않은 내용과, 그 뒤의 채움 바이트.
    left: u64,
    padding: u64,
    done: bool,
}

impl<R: Read> Archive<R> {
    pub fn new(source: R) -> Self {
        Self {
            source,
            left: 0,
            padding: 0,
            done: false,
        }
    }

    /// 안쪽 읽개를 돌려준다.
    pub fn into_inner(self) -> R {
        self.source
    }

    fn skip(&mut self, count: u64) -> io::Result<()> {
        let skipped = io::copy(&mut (&mut self.source).take(count), &mut io::sink())?;
        if skipped != count {
            return Err(corrupt("the archive is cut short"));
        }
        Ok(())
    }

    /// 다음 항목. 읽지 않은 앞 항목의 내용은 건너뛴다. 끝이면 `None`이다.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> io::Result<Option<Entry>> {
        if self.done {
            return Ok(None);
        }
        self.skip(self.left + self.padding)?;
        self.left = 0;
        self.padding = 0;
        let mut header = [0u8; 110];
        self.source.read_exact(&mut header).map_err(|error| {
            if error.kind() == io::ErrorKind::UnexpectedEof {
                corrupt("the archive is cut short")
            } else {
                error
            }
        })?;
        if &header[..6] != b"070701" && &header[..6] != b"070702" {
            return Err(corrupt("not a cpio archive in the new ASCII format"));
        }
        let field = |index: usize| {
            let text = &header[6 + index * 8..14 + index * 8];
            std::str::from_utf8(text)
                .ok()
                .and_then(|text| u32::from_str_radix(text, 16).ok())
                .ok_or_else(|| corrupt("a header field is not a number"))
        };
        let (inode, mode, links, modified) = (field(0)?, field(1)?, field(4)?, field(5)?);
        let size = u64::from(field(6)?);
        let name_size = field(11)? as usize;
        if name_size == 0 || name_size > 8192 {
            return Err(corrupt("a name has an impossible length"));
        }
        let mut name = vec![0; name_size];
        self.source.read_exact(&mut name)?;
        name.pop();
        // 머리와 이름을 합쳐 4바이트 단위로 맞춘다. 내용도 그렇다.
        self.skip(((110 + name_size).next_multiple_of(4) - (110 + name_size)) as u64)?;
        let name = String::from_utf8_lossy(&name).into_owned();
        if name == "TRAILER!!!" {
            self.done = true;
            return Ok(None);
        }
        self.left = size;
        self.padding = size.next_multiple_of(4) - size;
        Ok(Some(Entry {
            name,
            mode,
            inode,
            links,
            modified,
            size,
        }))
    }
}

impl<R: Read> Read for Archive<R> {
    /// 지금 항목의 내용을 읽는다.
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let want = (buffer.len() as u64).min(self.left) as usize;
        if want == 0 {
            return Ok(0);
        }
        let count = self.source.read(&mut buffer[..want])?;
        if count == 0 {
            return Err(corrupt("the archive is cut short"));
        }
        self.left -= count as u64;
        Ok(count)
    }
}

/// 항목 하나를 묶음 꼴로 적는다 (시험과 도구에서 쓴다).
pub fn write_entry(out: &mut Vec<u8>, entry: &Entry, content: &[u8]) {
    let fields = [
        entry.inode,
        entry.mode,
        0,
        0,
        entry.links,
        entry.modified,
        content.len() as u32,
        0,
        0,
        0,
        0,
        entry.name.len() as u32 + 1,
        0,
    ];
    let start = out.len();
    out.extend_from_slice(b"070701");
    for field in fields {
        out.extend_from_slice(format!("{field:08X}").as_bytes());
    }
    out.extend_from_slice(entry.name.as_bytes());
    out.push(0);
    out.resize(start + (out.len() - start).next_multiple_of(4), 0);
    out.extend_from_slice(content);
    out.resize(start + (out.len() - start).next_multiple_of(4), 0);
}

/// 묶음의 끝 표시.
pub fn write_trailer(out: &mut Vec<u8>) {
    let entry = Entry {
        name: "TRAILER!!!".to_string(),
        mode: 0,
        inode: 0,
        links: 1,
        modified: 0,
        size: 0,
    };
    write_entry(out, &entry, b"");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, mode: u32, inode: u32) -> Entry {
        Entry {
            name: name.to_string(),
            mode,
            inode,
            links: 1,
            modified: 1_700_000_000,
            size: 0,
        }
    }

    #[test]
    fn entries_and_their_contents_are_read_in_order() {
        let mut bytes = Vec::new();
        write_entry(&mut bytes, &entry("./usr/bin", 0o040755, 1), b"");
        write_entry(
            &mut bytes,
            &entry("./usr/bin/tool", 0o100755, 2),
            b"#!/bin/sh\necho hi\n",
        );
        write_entry(&mut bytes, &entry("./usr/bin/link", 0o120777, 3), b"tool");
        write_entry(&mut bytes, &entry("./etc/odd", 0o100644, 4), b"12345");
        write_trailer(&mut bytes);
        let mut archive = Archive::new(bytes.as_slice());
        let first = archive.next().unwrap().unwrap();
        assert_eq!(
            (first.name.as_str(), first.mode, first.size),
            ("./usr/bin", 0o040755, 0)
        );
        let second = archive.next().unwrap().unwrap();
        assert_eq!((second.name.as_str(), second.size), ("./usr/bin/tool", 18));
        let mut content = String::new();
        archive.read_to_string(&mut content).unwrap();
        assert_eq!(content, "#!/bin/sh\necho hi\n");
        // 내용을 읽지 않고 넘어가도 된다.
        let third = archive.next().unwrap().unwrap();
        assert_eq!(
            (third.name.as_str(), third.mode & 0o170000),
            ("./usr/bin/link", 0o120000)
        );
        let fourth = archive.next().unwrap().unwrap();
        let mut content = Vec::new();
        archive.read_to_end(&mut content).unwrap();
        assert_eq!(
            (fourth.name.as_str(), content.as_slice()),
            ("./etc/odd", b"12345".as_slice())
        );
        assert_eq!(archive.next().unwrap(), None);
        assert_eq!(archive.next().unwrap(), None);
    }

    #[test]
    fn damaged_archives_are_refused() {
        let mut bytes = Vec::new();
        write_entry(&mut bytes, &entry("./a", 0o100644, 1), b"content");
        assert!(Archive::new(&bytes[..50]).next().is_err());
        let mut archive = Archive::new(&bytes[..bytes.len() - 6]);
        archive.next().unwrap().unwrap();
        assert!(archive.read_to_end(&mut Vec::new()).is_err());
        // 끝 표시 없이 끝나면 잘린 것이다.
        let mut archive = Archive::new(bytes.as_slice());
        archive.next().unwrap().unwrap();
        assert!(archive.next().is_err());
        assert!(Archive::new(b"not a cpio archive, just text that is long enough to fill one whole header of 110 bytes, really it is long".as_slice()).next().is_err());
    }
}
