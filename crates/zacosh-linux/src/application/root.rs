//! 프로세스마다의 최상위 디렉터리 (`chroot`).
//!
//! 이 계층 안의 경로는 언제나 쉘의 루트에서 본 전체 경로다. 프로그램이 준 경로를 풀기 시작할 때 [`Kernel::root`]를 앞에
//! 붙이고(`base`, `walk_from`), 프로그램에게 보여 줄 때 [`Kernel::shown`]으로 뗀다. 그래서 `chroot`한 프로세스가 무엇을
//! 하든 쉘의 루트 밖으로는 나가지 못한다: `..`은 제 최상위와 쉘의 최상위 어디에서나 멈춘다. `chroot` 전에 열어 둔
//! 디렉터리로 `fchdir`해서 제 최상위 밖으로 나가는 것은 Linux에서도 되는 일이고, 거기서도 쉘의 최상위에서 멈춘다.

use super::files::HERE;
use super::kernel::{Kernel, Outcome};
use crate::domain::errno::Errno;
use crate::domain::port::Kind;
use zacosh_kernel::domain::account;
use zacosh_kernel::domain::mounts::Mount;

impl Kernel {
    /// 전체 경로 `path`가 이 프로세스에게 보이는 이름. 제 최상위 밖이면 `None`이다.
    pub(crate) fn within(&self, path: &str) -> Option<String> {
        if self.root.is_empty() {
            return Some(path.to_string());
        }
        match path.strip_prefix(self.root.as_str())? {
            "" => Some("/".to_string()),
            rest => rest.starts_with('/').then(|| rest.to_string()),
        }
    }

    /// 전체 경로 `path`를 프로그램에게 보여 줄 때의 글. 제 최상위 밖의 것은 커널처럼 전체 경로로 보인다.
    pub(crate) fn shown(&self, path: String) -> String {
        if self.root.is_empty() || !path.starts_with('/') {
            return path;
        }
        // 지워진 파일은 이름 뒤에 표시가 붙어 있다. 앞만 떼므로 그대로 남는다.
        self.within(&path).unwrap_or(path)
    }

    /// `/proc/mounts`에 보일 것들: 제 최상위 안에 붙은 것만, 거기서 본 이름으로.
    pub(crate) fn visible_mounts(&self, mounts: &[Mount]) -> Vec<Mount> {
        mounts
            .iter()
            .filter_map(|mount| {
                Some(Mount {
                    point: self.within(&mount.point)?,
                    ..mount.clone()
                })
            })
            .collect()
    }

    /// `chroot`. 현재 디렉터리는 그대로다.
    pub(crate) fn change_root(&mut self, path: u64) -> Outcome {
        let path = self.read_text(path)?;
        let (path, status) = self.existing(HERE, &path)?;
        if status.kind != Kind::Directory {
            return Err(Errno::ENOTDIR);
        }
        self.may_enter(&path)?;
        if self.user != account::ROOT {
            return Err(Errno::EPERM);
        }
        // 현재 디렉터리를 아직 풀지 않았으면 옛 최상위에서 풀어 둔다.
        let _ = self.real_directory();
        self.root = path.trim_end_matches('/').to_string();
        self.plain.clear();
        self.seen = None;
        Ok(0)
    }
}
