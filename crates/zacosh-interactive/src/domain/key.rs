//! 줄 편집기가 아는 키.

/// 키 입력 하나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// 글자를 넣는 키.
    Char(char),
    Enter,
    Tab,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    Escape,
    /// Ctrl과 함께 누른 글자 키. 글자는 소문자다 (`Ctrl('a')`).
    Ctrl(char),
    /// Alt와 함께 누른 글자 키. 대소문자를 구별한다 (`Alt('b')`, `Alt('<')`).
    Alt(char),
    CtrlLeft,
    CtrlRight,
    CtrlDelete,
    CtrlBackspace,
    AltBackspace,
    /// 창의 크기가 바뀌었다. 화면을 다시 그린다.
    Resize,
    /// 편집기가 쓰지 않는 키.
    Other,
}
