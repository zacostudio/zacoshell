//! 구문 오류와 경고.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    /// 오류가 난 곳의 1부터 세는 줄 번호.
    pub line: usize,
    pub message: String,
    /// 입력이 중간에 끊겨서 난 오류다. 뒤에 입력이 더 오면 올바른 프로그램이 될 수 있다.
    /// 대화형 쉘은 이때 다음 줄을 이어서 받는다.
    pub incomplete: bool,
    /// bash처럼 오류가 난 소스 줄을 함께 보여 줄 오류다(예상하지 못한 토큰).
    pub show_source: bool,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ParseError {}

/// 파싱은 성공했지만 알려야 할 것.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseWarning {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ParseWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: warning: {}", self.line, self.message)
    }
}
