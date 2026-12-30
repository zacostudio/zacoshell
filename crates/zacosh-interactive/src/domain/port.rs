//! 대화형 컨텍스트의 포트: 터미널, 완성 후보의 출처, 히스토리 파일.

use std::io;

use super::key::Key;

/// 키를 읽고 글을 쓰는 터미널. 구현은 Win32 콘솔 하나이고, 테스트에서는 적어 둔 키를 돌려주는 대역을 쓴다.
pub trait Terminal {
    /// 편집을 시작한다: 키를 하나씩 받는 모드로 바꾼다.
    fn enter(&mut self) -> io::Result<()>;
    /// 편집을 끝낸다: 터미널을 `enter` 전으로 되돌린다.
    fn leave(&mut self) -> io::Result<()>;
    /// 다음 키를 기다려 읽는다.
    fn read_key(&mut self) -> io::Result<Key>;
    /// 글을 쓴다. 가상 터미널 순서(`ESC [ …`)가 들어 있을 수 있다.
    fn write(&mut self, text: &str) -> io::Result<()>;
    /// 창의 칸 수.
    fn columns(&self) -> usize;
}

/// 완성 후보 하나.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Candidate {
    /// 단어를 대신할 글 (따옴표로 막기 전). 디렉터리는 `/`로 끝난다.
    pub replacement: String,
    /// 목록에 보일 이름.
    pub display: String,
    /// 뒤에 더 이어 쓸 수 있는 후보인가 (디렉터리). 아니면 완성한 뒤 공백을 넣는다.
    pub open: bool,
}

/// 완성 후보를 대는 쪽. 쉘의 상태(명령 이름, 변수, 지금 디렉터리)를 아는 조립 루트가 구현한다.
pub trait CandidateSource {
    /// `word`로 시작하는 후보들. `command`는 명령 이름이 올 자리인가이다.
    fn candidates(&self, word: &str, command: bool) -> Vec<Candidate>;
}

/// 히스토리 파일을 읽고 쓰는 곳.
pub trait HistoryStore {
    /// 파일의 내용. 없으면 빈 글이다.
    fn read(&self, path: &str) -> io::Result<String>;
    fn write(&self, path: &str, text: &str) -> io::Result<()>;
}
