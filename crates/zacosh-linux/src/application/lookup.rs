//! Windows 프로그램을 확장자 없는 이름으로 찾기.
//!
//! Linux의 쉘과 `make`, `which`는 `PATH`의 폴더마다 `폴더/이름`이 있는지 물어서 명령을 찾는다. 거기에는 `.exe`로
//! 답해야 `notepad`를 찾는다. 작업하는 폴더의 `f`를 묻는데 옆의 `f.exe`로 답하면 `make`는 만들 것이 없다고 하고
//! `install`은 있던 파일을 잃는다. 어떤 시스템 콜로 묻는지로는 둘을 가를 수 없다: bash와 `make`가 명령을 찾으며
//! 처음 부르는 것은 `[ -e f ]`나 만들 것을 볼 때와 같은 `stat`이다. 그래서 다음 가운데 하나일 때만 `.exe`로 답한다.
//!
//! - 묻는 폴더가 프로그램의 `PATH`에 있다. 프로그램은 도는 중에 `PATH`를 바꾸므로 시작할 때 받은 것과 함께 지금의
//!   것도 보는데, 그것은 프로그램의 메모리에만 있다. 전에 쓰던 `PATH`의 글이 메모리에 남아 있으면 그것도 센다.
//! - `/`가 든 경로를 실행할 수 있는지 묻는다 (`[ -x "$JAVA_HOME/bin/java" ]`, git이 보는 `.git/hooks/pre-commit`). `execve`는 그 `.exe`를 실행한다.
//! - `make`가 지금 띄우려는 명령의 경로다 (`./tool`). `make`가 만들 것을 볼 때는 `PATH`의 폴더에서도 적힌 그대로 답한다.

use super::files::{Last, parted};
use super::kernel::Kernel;
use crate::domain::port::Status;

/// 한 번에 읽어 살피는 크기.
const BLOCK: usize = 1 << 18;
/// 힙이 이보다 크면 여기까지만 본다.
const LIMIT: u64 = 1 << 27;

/// 메모리 한 덩이에서 `PATH`로 보이는 것.
#[derive(Debug, Default, PartialEq, Eq)]
struct Seen {
    /// 환경 변수 꼴의 `PATH=…`이 있는 자리들.
    variables: Vec<u64>,
    /// 이름만 적은 `PATH`가 있는 자리들.
    names: Vec<u64>,
}

/// 할당한 메모리는 16바이트에 맞춰 시작하므로 그런 자리만 본다 (`VPATH=…`의 뒷부분은 걸리지 않는다).
fn look(block: &[u8]) -> Seen {
    let mut seen = Seen::default();
    for (offset, chunk) in (0..).step_by(16).zip(block.as_chunks::<16>().0) {
        match chunk {
            [b'P', b'A', b'T', b'H', b'=', ..] => seen.variables.push(offset),
            [b'P', b'A', b'T', b'H', 0, ..] => seen.names.push(offset),
            _ => {}
        }
    }
    seen
}

/// 덩이 안의 8바이트 수들과 그 자리.
fn words(block: &[u8]) -> impl Iterator<Item = (u64, u64)> + '_ {
    (0..)
        .step_by(8)
        .zip(block.as_chunks::<8>().0)
        .map(|(offset, word)| (offset, u64::from_le_bytes(*word)))
}

/// 경로를 늘어놓은 값 `list`에 `folder`가 있는가. 빈 칸과 `.`은 현재 폴더다. 메모리에서 찾은 것이라 `PATH`가 아닐 수도
/// 있으므로, 경로가 하나도 없는 글은 세지 않는다.
fn lists(list: &str, folder: &str) -> bool {
    let plain = |entry: &str| match entry.trim_end_matches('/') {
        "" if entry.is_empty() => ".".to_string(),
        entry => entry.to_string(),
    };
    let folder = plain(folder);
    list.contains('/') && list.split(':').any(|entry| plain(entry) == folder)
}

impl Kernel {
    /// 프로그램이 있는지 묻거나 읽으려고 준 이름 `asked`(손님 메모리의 `address`에 있다)를 푼 것이 `path`인데 그런
    /// 파일이 없다. Windows 프로그램을 확장자 없이 부른 것이면(`/c/Windows/System32/notepad`) 그 `.exe`를 준다.
    /// `runs`면 실행할 수 있는지 묻는 것이다.
    ///
    /// 만들고 지우고 이름을 바꾸는 일에는 쓰지 않는다.
    pub(super) fn program_asked(
        &mut self,
        asked: &str,
        address: u64,
        path: &str,
        runs: bool,
    ) -> Option<(String, Status)> {
        if !asked.contains('/') || !self.root.is_empty() || Last::of(asked) != Last::Name {
            return None;
        }
        let make = self.is("make") || self.is("gmake");
        let folder = parted(asked).0;
        // 힘든 일(`.exe`가 있는지 보기)을 하기 전에 물을 만한 꼴인지 본다. `PATH`에 상대 경로가 있으면 bash는 `bin/이름`,
        // 다른 것들은 `./이름`으로 묻는다.
        let fits = if make {
            self.is_allocation(address, asked.len())
        } else {
            runs || asked.starts_with('/') || folder == "." || self.is_bash()
        };
        if !fits || !self.host.is_windows_place(path) {
            return None;
        }
        let program = self.host.windows_program(path)?;
        let full = asked.starts_with('/');
        let wanted = runs
            || full && self.host.keeps_programs(folder)
            || self.searches_now(folder)
            || make && self.is_command(asked);
        if !wanted {
            return None;
        }
        let status = self.status_of(&program).ok()?;
        Some((program, status))
    }

    /// 힙의 `address`가 할당한 메모리의 시작인가: 바로 앞에 그 크기가 적혀 있다 (glibc의 `malloc`).
    /// `make`는 만들 것들의 이름을 한 덩이에 모아 두고, 명령의 이름은 그때그때 할당한다.
    fn is_allocation(&self, address: u64, length: usize) -> bool {
        let (start, end) = self.heap;
        address.is_multiple_of(16)
            && (start + 16..end).contains(&address)
            && self
                .read_u64(address - 8)
                .is_ok_and(|size| size & !7 > length as u64 + 8 && size & !7 <= end - address + 16)
    }

    /// `asked`가 지금 띄우려는 명령인가: 그 글로 시작하는 인자들의 배열이 힙에 있다. 인자들의 글은 한 덩이에 차례로
    /// 이어져 있다. 물을 때 준 글은 그것을 베낀 것이라 주소로는 찾을 수 없다.
    fn is_command(&self, asked: &str) -> bool {
        let (start, end) = self.heap;
        let end = end.min(start.saturating_add(LIMIT));
        let text = [asked.as_bytes(), &[0]].concat();
        let (head, rest) = text.split_at(text.len().min(8));
        let mut texts = Vec::new();
        self.any_block(start, end, |at, block| {
            let starts = block
                .chunks(16)
                .zip((at..).step_by(16))
                .filter(|(chunk, _)| chunk.starts_with(head))
                .map(|(_, address)| address);
            texts.extend(starts.filter(|address| {
                self.is_allocation(*address, asked.len())
                    && self
                        .read_bytes(address + head.len() as u64, rest.len())
                        .is_ok_and(|more| more == rest)
            }));
            false
        });
        !texts.is_empty()
            && self.any_block(start, end, |at, block| {
                words(block)
                    .filter(|(_, word)| texts.contains(word))
                    .any(|(offset, word)| {
                        self.read_u64(at + offset + 8)
                            .is_ok_and(|next| next == 0 || next == word + text.len() as u64)
                    })
            })
    }

    /// 이 프로그램의 지금 `PATH`에 `folder`가 있는가. 힙에서 찾는다.
    ///
    /// 환경 변수는 `PATH=…`으로 놓여 있다: 쉘이 내보낸 것, `setenv`로 바꾼 것, `make`가 명령을 띄우려고 만든 것.
    /// `make`는 명령을 띄울 때만 그것을 만들므로, 만들 것이 있는지 볼 때는 보이지 않는다. bash는 명령을 찾은 뒤에야
    /// 환경을 만든다. 대신 변수마다 이름의 주소와 값의 주소를 나란히 둔다.
    ///
    /// 없는 이름 옆에 `.exe`가 있을 때만 부르므로 드문 일이다.
    fn searches_now(&self, folder: &str) -> bool {
        let (start, end) = self.heap;
        let end = end.min(start.saturating_add(LIMIT));
        let listed = |kernel: &Self, address: u64| {
            kernel
                .read_text_long(address)
                .is_ok_and(|list| lists(&list, folder))
        };
        let mut names = Vec::new();
        let found = self.any_block(start, end, |at, block| {
            let seen = look(block);
            names.extend(
                seen.names
                    .iter()
                    .map(|offset| at + offset)
                    .filter(|address| self.is_allocation(*address, 4)),
            );
            seen.variables
                .iter()
                .map(|offset| at + offset)
                .any(|address| self.is_allocation(address, 5) && listed(self, address + 5))
        });
        if found || names.is_empty() || !self.is_bash() {
            return found;
        }
        self.any_block(start, end, |at, block| {
            words(block)
                .filter(|(_, word)| names.contains(word))
                .any(|(offset, _)| {
                    self.read_u64(at + offset + 8)
                        .is_ok_and(|value| listed(self, value))
                })
        })
    }

    /// `start`부터 `end`까지를 나누어 읽어 `wanted`에 준다. 참이 나오면 그만둔다.
    fn any_block(&self, start: u64, end: u64, mut wanted: impl FnMut(u64, &[u8]) -> bool) -> bool {
        let mut at = start.next_multiple_of(16);
        while at < end {
            let length = (end - at).min(BLOCK as u64);
            if self
                .read_bytes(at, length as usize)
                .is_ok_and(|block| wanted(at, &block))
            {
                return true;
            }
            at += length;
        }
        false
    }

    fn is_bash(&self) -> bool {
        ["bash", "rbash", "sh"].iter().any(|name| self.is(name))
    }

    /// 도는 프로그램의 이름이 `name`인가.
    fn is(&self, name: &str) -> bool {
        parted(&self.executable).1 == name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_variable_is_found_where_it_is_allocated() {
        let mut block = vec![0u8; 96];
        block[16..26].copy_from_slice(b"PATH=/c/a\0");
        block[32..43].copy_from_slice(b"VPATH=/c/b\0");
        block[48..53].copy_from_slice(b"PATH\0");
        // 할당의 시작이 아닌 곳.
        block[72..77].copy_from_slice(b"PATH=");
        block[80..90].copy_from_slice(b"PATHEXT=x\0");
        assert_eq!(
            look(&block),
            Seen {
                variables: vec![16],
                names: vec![48]
            }
        );
    }

    #[test]
    fn a_list_holds_the_folder_as_it_is_written() {
        assert!(lists("/usr/bin:/c/a", "/c/a"));
        assert!(lists("/c/a/:/usr/bin", "/c/a"));
        assert!(lists("/c/a", "/c/a/"));
        assert!(!lists("/c/a/b:/usr/bin", "/c/a"));
        assert!(!lists("/c/a", "."));
        assert!(!lists("", "."));
        assert!(lists("bin:/usr/bin", "bin"));
        for list in [".:/usr/bin", ":/usr/bin", "/usr/bin:"] {
            assert!(lists(list, "."), "{list}");
        }
    }
}
