//! 편집 중인 줄을 화면에 그릴 글을 만든다.
//!
//! 터미널에는 가상 터미널 순서(`ESC [ …`)로 쓴다. 매번 편집 영역 전체를 지우고 다시 그린다.
//! 커서의 자리는 글자의 칸 수와 창의 너비로 직접 계산한다. 한글처럼 두 칸을 쓰는 글자가
//! 줄 끝에 걸리면 터미널이 다음 줄로 넘기는 것까지 따라 한다.

use super::buffer::LineBuffer;
use super::width::char_width;

/// 프롬프트에서 화면에 보이지 않는 부분(색 지정 등)의 시작. bash의 `\[`가 이것으로 바뀌어 온다.
pub const INVISIBLE_START: char = '\x01';
/// 보이지 않는 부분의 끝. bash의 `\]`.
pub const INVISIBLE_END: char = '\x02';

/// 화면의 한 자리. 편집 영역의 첫 줄 첫 칸이 (0, 0)이다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Position {
    row: usize,
    column: usize,
}

impl Position {
    /// 칸 수가 `width`인 글자를 하나 놓은 뒤의 자리.
    fn put(&mut self, width: usize, columns: usize) {
        if width == 0 {
            return;
        }
        // 남은 칸에 들어가지 않으면 터미널이 다음 줄 처음에 그린다.
        if self.column + width > columns {
            self.row += 1;
            self.column = 0;
        }
        self.column += width;
    }

    /// 다음 글자가 놓일 자리. 줄을 꽉 채운 뒤라면 다음 줄의 처음이다.
    fn next(self, columns: usize) -> Self {
        if self.column >= columns {
            Self {
                row: self.row + 1,
                column: 0,
            }
        } else {
            self
        }
    }
}

/// 프롬프트를 마지막 줄과 그 앞부분으로 나눈다. 편집하는 동안 다시 그리는 것은 마지막 줄뿐이다.
pub fn split_prompt(prompt: &str) -> (&str, &str) {
    match prompt.rfind('\n') {
        Some(index) => prompt.split_at(index + 1),
        None => ("", prompt),
    }
}

/// 프롬프트에서 화면에 쓸 글. 보이지 않는 부분의 표시만 뺀다.
pub fn printable(prompt: &str) -> String {
    prompt
        .chars()
        .filter(|c| !matches!(*c, INVISIBLE_START | INVISIBLE_END))
        .collect()
}

/// 프롬프트의 글자들이 차지하는 칸을 `position`에 더한다.
/// 표시된 보이지 않는 부분과, 표시가 없어도 알아볼 수 있는 터미널 제어 순서(CSI, OSC)는 세지 않는다.
fn put_prompt(prompt: &str, position: &mut Position, columns: usize) {
    let mut chars = prompt.chars().peekable();
    let mut invisible = false;
    while let Some(character) = chars.next() {
        match character {
            INVISIBLE_START => invisible = true,
            INVISIBLE_END => invisible = false,
            _ if invisible => {}
            '\x1b' => match chars.peek() {
                // CSI: ESC [ 매개변수… 끝 글자(@부터 ~)
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('\x40'..='\x7e').contains(&next) {
                            break;
                        }
                    }
                }
                // OSC: ESC ] … BEL 또는 ESC \
                Some(']') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\x07' || (next == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {
                    chars.next();
                }
            },
            _ => position.put(char_width(character), columns),
        }
    }
}

/// 편집 중인 글자를 화면에 어떻게 보일지. 제어 문자는 `^X` 꼴로 보인다.
fn shown(character: char, out: &mut String) -> usize {
    let code = u32::from(character);
    if code < 0x20 {
        out.push('^');
        out.push(char::from_u32(code + 0x40).unwrap_or('?'));
        2
    } else if code == 0x7f {
        out.push_str("^?");
        2
    } else {
        out.push(character);
        char_width(character)
    }
}

/// 한 번 그릴 것.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// 터미널에 쓸 글.
    pub output: String,
    /// 그린 뒤 커서가 있는 줄. 다음에 그릴 때 `previous_row`로 넘긴다.
    pub cursor_row: usize,
}

/// 프롬프트의 마지막 줄과 편집 중인 줄을 다시 그린다.
///
/// `previous_row`는 지난번에 그린 뒤 커서가 있던 줄이다. 그만큼 올라가서 편집 영역의 처음부터 지우고 그린다.
pub fn frame(prompt: &str, buffer: &LineBuffer, columns: usize, previous_row: usize) -> Frame {
    let columns = columns.max(2);
    let mut output = String::new();
    if previous_row > 0 {
        output.push_str(&format!("\x1b[{previous_row}A"));
    }
    // 줄의 처음으로 가서 화면 끝까지 지운다.
    output.push_str("\r\x1b[J");
    output.push_str(&printable(prompt));
    let mut position = Position { row: 0, column: 0 };
    put_prompt(prompt, &mut position, columns);

    let mut cursor = position.next(columns);
    for (index, character) in buffer.chars().iter().enumerate() {
        if index == buffer.cursor() {
            cursor = position.next(columns);
        }
        let width = shown(*character, &mut output);
        position.put(width, columns);
    }
    if buffer.cursor() >= buffer.len() {
        cursor = position.next(columns);
    }
    // 줄을 꽉 채우고 끝났으면 터미널은 아직 그 줄의 끝에 머문다. 다음 줄로 넘겨 계산과 맞춘다.
    let mut end = position;
    if end.column >= columns {
        output.push_str("\r\n");
        end = Position {
            row: end.row + 1,
            column: 0,
        };
    }
    if end.row > cursor.row {
        output.push_str(&format!("\x1b[{}A", end.row - cursor.row));
    }
    output.push('\r');
    if cursor.column > 0 {
        output.push_str(&format!("\x1b[{}C", cursor.column));
    }
    Frame {
        output,
        cursor_row: cursor.row,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str, cursor: usize) -> LineBuffer {
        let mut buffer = LineBuffer::from_text(text);
        buffer.set_cursor(cursor);
        buffer
    }

    #[test]
    fn a_short_line_stays_on_one_row() {
        let frame = frame("$ ", &at("echo hi", 7), 80, 0);
        assert_eq!(frame.output, "\r\x1b[J$ echo hi\r\x1b[9C");
        assert_eq!(frame.cursor_row, 0);
    }

    #[test]
    fn the_cursor_can_be_in_the_middle() {
        let frame = frame("$ ", &at("echo hi", 4), 80, 0);
        assert!(frame.output.ends_with("\r\x1b[6C"));
    }

    #[test]
    fn wide_characters_take_two_columns() {
        let frame = frame("$ ", &at("한글", 1), 80, 0);
        assert!(frame.output.ends_with("\r\x1b[4C"));
    }

    #[test]
    fn long_lines_wrap() {
        // 너비 10: "$ " + 12글자 = 14칸 → 둘째 줄의 4번째 칸.
        let frame = frame("$ ", &at("abcdefghijkl", 12), 10, 0);
        assert_eq!(frame.cursor_row, 1);
        assert!(frame.output.ends_with("\r\x1b[4C"));
        // 커서가 첫 줄에 있으면 끝에서 한 줄 올라간다.
        let frame = frame_at_start();
        assert_eq!(frame.cursor_row, 0);
        assert!(frame.output.ends_with("\x1b[1A\r\x1b[2C"));
    }

    fn frame_at_start() -> Frame {
        frame("$ ", &at("abcdefghijkl", 0), 10, 0)
    }

    #[test]
    fn a_full_row_moves_to_the_next_one() {
        // "$ " + 8글자 = 꼭 10칸.
        let frame = frame("$ ", &at("abcdefgh", 8), 10, 0);
        assert!(frame.output.ends_with("abcdefgh\r\n\r"));
        assert_eq!(frame.cursor_row, 1);
    }

    #[test]
    fn a_wide_character_that_does_not_fit_wraps_early() {
        // 너비 5: "$ ab" 뒤에 한 칸 남았는데 두 칸짜리가 온다.
        let frame = frame("$ ", &at("ab한", 3), 5, 0);
        assert_eq!(frame.cursor_row, 1);
        assert!(frame.output.ends_with("\r\x1b[2C"));
    }

    #[test]
    fn redrawing_goes_back_to_the_first_row() {
        let frame = frame("$ ", &at("x", 1), 80, 2);
        assert!(frame.output.starts_with("\x1b[2A\r\x1b[J$ x"));
    }

    #[test]
    fn invisible_parts_of_the_prompt_are_not_counted() {
        let prompt = "\x01\x1b[32m\x02user\x01\x1b[0m\x02$ ";
        let frame = frame(prompt, &at("", 0), 80, 0);
        assert_eq!(frame.output, "\r\x1b[J\x1b[32muser\x1b[0m$ \r\x1b[6C");
        // 표시가 없는 색 지정과 창 제목 설정도 세지 않는다.
        let frame = super::frame("\x1b[1;34m~\x1b[0m\x1b]0;title\x07> ", &at("", 0), 80, 0);
        assert!(frame.output.ends_with("\r\x1b[3C"));
    }

    #[test]
    fn control_characters_are_shown_with_a_caret() {
        let frame = frame("", &at("a\tb", 3), 80, 0);
        assert!(frame.output.contains("a^Ib"));
        assert!(frame.output.ends_with("\r\x1b[4C"));
    }

    #[test]
    fn prompts_are_split_at_the_last_newline() {
        assert_eq!(split_prompt("line one\n$ "), ("line one\n", "$ "));
        assert_eq!(split_prompt("$ "), ("", "$ "));
        assert_eq!(printable("\x01\x1b[1m\x02x"), "\x1b[1mx");
    }
}
