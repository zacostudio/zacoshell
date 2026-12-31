//! 설치가 바깥에 시키는 일들.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// 사용자의 설정에 적는 값.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Setting {
    Text(String),
    /// `%이름%`을 풀어 쓰는 글. 사용자의 `Path`가 이 꼴이다.
    Expandable(String),
    Number(u32),
}

/// 설치 폴더의 실행 파일로 돌고 있는 프로세스.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Running {
    pub id: u32,
    /// 실행 파일의 이름 (`zacosh.exe`, `ls.exe`).
    pub name: String,
    /// 이 설치 프로그램을 띄운 쪽이다 (그 쉘, 그 쉘을 띄운 쉘…). 설치가 끝나기 전에는 끝날 수 없다.
    pub launcher: bool,
}

/// 쉬는 동안 있었던 일.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pause {
    Quiet,
    /// 사용자가 Enter를 눌렀다.
    Enter,
    /// 입력이 끝나 있다: Enter를 누를 사람이 없다.
    NoInput,
}

pub trait System {
    /// 환경 변수. 없거나 비었으면 `None`이다.
    fn variable(&self, name: &str) -> Option<String>;
    /// 지금 돌고 있는 실행 파일.
    fn own_path(&self) -> io::Result<PathBuf>;
    /// 경로를 드라이브부터 적은 온전한 꼴로 바꾼다.
    fn absolute(&self, path: &Path) -> io::Result<PathBuf>;

    fn exists(&self, path: &Path) -> bool;
    fn size(&self, path: &Path) -> io::Result<u64>;
    fn make_folders(&mut self, path: &Path) -> io::Result<()>;
    fn copy(&mut self, from: &Path, to: &Path) -> io::Result<()>;
    /// 같은 파일에 이름을 하나 더 붙인다 (하드 링크).
    fn link(&mut self, from: &Path, to: &Path) -> io::Result<()>;
    fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()>;
    fn write(&mut self, path: &Path, content: &[u8]) -> io::Result<()>;
    fn remove_file(&mut self, path: &Path) -> io::Result<()>;
    /// 지금 돌고 있는 실행 파일을 지운다. 프로세스는 끝날 때까지 그대로 돈다.
    fn remove_running(&mut self, path: &Path) -> io::Result<()>;
    /// 빈 폴더를 지운다. 비어 있지 않으면 실패한다.
    fn remove_empty_folder(&mut self, path: &Path) -> io::Result<()>;
    /// 폴더 안의 이름들. 폴더가 없으면 비어 있다.
    fn names(&self, folder: &Path) -> Vec<String>;

    /// 사용자의 설정(레지스트리)을 읽는다. 없으면 `None`이다.
    fn setting(&self, key: &str, name: &str) -> io::Result<Option<Setting>>;
    fn set(&mut self, key: &str, name: &str, value: &Setting) -> io::Result<()>;
    fn unset(&mut self, key: &str, name: &str) -> io::Result<()>;
    /// 키를 그 아래의 것까지 지운다.
    fn forget(&mut self, key: &str) -> io::Result<()>;
    /// 환경 변수가 바뀌었다고 열려 있는 프로그램들에게 알린다.
    fn announce_environment(&mut self);

    /// `folder` 안의 실행 파일로 돌고 있는 프로세스들. 이 프로그램 자신은 뺀다.
    fn running(&self, folder: &Path) -> Vec<Running>;
    /// Enter를 기다리기 시작한다. 그 전에 눌러 둔 것은 버린다.
    fn listen(&mut self);
    /// 그만큼 쉰다. 그사이 사용자가 Enter를 눌렀는지 알려 준다.
    fn pause(&mut self, time: Duration) -> Pause;

    fn say(&mut self, text: &str);
    /// 화면이 로고를 그릴 수 있는 터미널이면 색을 쓸지(`Some(true)`) 말지를 답한다. 터미널이 아니면 `None`이다.
    fn screen(&mut self) -> Option<bool>;
    /// 한 줄을 받는다. 입력이 끝났으면 `None`이다.
    fn ask(&mut self, prompt: &str) -> Option<String>;
    /// 콘솔 창을 이 프로그램 혼자 쓰고 있다 (탐색기에서 두 번 눌러 띄웠다).
    fn alone_in_console(&self) -> bool;
}
