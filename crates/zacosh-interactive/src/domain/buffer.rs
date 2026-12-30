//! 편집 중인 한 줄: 글자들과 커서.

use super::width::char_width;

/// 편집 중인 줄. 커서는 글자 사이의 자리이고 0부터 글자 수까지다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LineBuffer {
    chars: Vec<char>,
    cursor: usize,
}

/// 단어를 이루는 글자인가 (Alt+B, Alt+F, Alt+D가 보는 단어). readline처럼 글자와 숫자다.
fn is_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

impl LineBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    /// 글로 채우고 커서를 끝에 둔다.
    pub fn from_text(text: &str) -> Self {
        let chars: Vec<char> = text.chars().collect();
        let cursor = chars.len();
        Self { chars, cursor }
    }

    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    pub fn chars(&self) -> &[char] {
        &self.chars
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    pub fn len(&self) -> usize {
        self.chars.len()
    }

    /// 줄을 바꾸고 커서를 끝에 둔다.
    pub fn set(&mut self, text: &str) {
        *self = Self::from_text(text);
    }

    /// 커서를 옮긴다. 범위를 벗어나면 끝에 둔다.
    pub fn set_cursor(&mut self, cursor: usize) {
        self.cursor = cursor.min(self.chars.len());
    }

    pub fn insert(&mut self, character: char) {
        self.chars.insert(self.cursor, character);
        self.cursor += 1;
    }

    pub fn insert_text(&mut self, text: &str) {
        let before = self.chars.len();
        self.chars.splice(self.cursor..self.cursor, text.chars());
        self.cursor += self.chars.len() - before;
    }

    /// `position`에서 왼쪽으로 한 글자 간 자리. 결합 문자는 앞 글자와 한 덩어리로 건넌다.
    fn before(&self, position: usize) -> usize {
        let mut position = position;
        while position > 0 {
            position -= 1;
            if char_width(self.chars[position]) > 0 {
                break;
            }
        }
        position
    }

    /// `position`에서 오른쪽으로 한 글자 간 자리.
    fn after(&self, position: usize) -> usize {
        let mut position = (position + 1).min(self.chars.len());
        while position < self.chars.len() && char_width(self.chars[position]) == 0 {
            position += 1;
        }
        position
    }

    pub fn move_left(&mut self) {
        self.cursor = self.before(self.cursor);
    }

    pub fn move_right(&mut self) {
        self.cursor = self.after(self.cursor);
    }

    pub fn move_home(&mut self) {
        self.cursor = 0;
    }

    pub fn move_end(&mut self) {
        self.cursor = self.chars.len();
    }

    /// 왼쪽 단어의 첫 글자 자리.
    fn word_start(&self) -> usize {
        let mut position = self.cursor;
        while position > 0 && !is_word(self.chars[position - 1]) {
            position -= 1;
        }
        while position > 0 && is_word(self.chars[position - 1]) {
            position -= 1;
        }
        position
    }

    /// 오른쪽 단어의 끝 다음 자리.
    fn word_end(&self) -> usize {
        let mut position = self.cursor;
        while position < self.chars.len() && !is_word(self.chars[position]) {
            position += 1;
        }
        while position < self.chars.len() && is_word(self.chars[position]) {
            position += 1;
        }
        position
    }

    pub fn move_word_left(&mut self) {
        self.cursor = self.word_start();
    }

    pub fn move_word_right(&mut self) {
        self.cursor = self.word_end();
    }

    /// `from..to`를 지우고 지운 글을 돌려준다. 커서는 `from`에 놓인다.
    fn remove(&mut self, from: usize, to: usize) -> String {
        let removed: String = self.chars.drain(from..to).collect();
        self.cursor = from;
        removed
    }

    /// 커서 앞의 글자를 지운다. 지웠으면 `true`.
    pub fn delete_back(&mut self) -> bool {
        let from = self.before(self.cursor);
        let changed = from != self.cursor;
        self.remove(from, self.cursor);
        changed
    }

    /// 커서 자리의 글자를 지운다. 지웠으면 `true`.
    pub fn delete_forward(&mut self) -> bool {
        let to = self.after(self.cursor);
        let changed = to != self.cursor;
        self.remove(self.cursor, to);
        changed
    }

    /// 커서부터 줄 끝까지 잘라 낸다 (Ctrl+K).
    pub fn kill_to_end(&mut self) -> String {
        self.remove(self.cursor, self.chars.len())
    }

    /// 줄 처음부터 커서까지 잘라 낸다 (Ctrl+U).
    pub fn kill_to_start(&mut self) -> String {
        self.remove(0, self.cursor)
    }

    /// 커서 앞의, 공백으로 나뉜 단어를 잘라 낸다 (Ctrl+W).
    pub fn kill_blank_word_back(&mut self) -> String {
        let mut from = self.cursor;
        while from > 0 && self.chars[from - 1].is_whitespace() {
            from -= 1;
        }
        while from > 0 && !self.chars[from - 1].is_whitespace() {
            from -= 1;
        }
        self.remove(from, self.cursor)
    }

    /// 커서 앞의 단어를 잘라 낸다 (Alt+Backspace).
    pub fn kill_word_back(&mut self) -> String {
        self.remove(self.word_start(), self.cursor)
    }

    /// 커서 뒤의 단어를 잘라 낸다 (Alt+D).
    pub fn kill_word_forward(&mut self) -> String {
        self.remove(self.cursor, self.word_end())
    }

    /// 커서 양쪽의 두 글자를 맞바꾼다 (Ctrl+T). 줄 끝에서는 마지막 두 글자를 바꾼다.
    pub fn transpose(&mut self) {
        if self.chars.len() < 2 || self.cursor == 0 {
            return;
        }
        let right = if self.cursor == self.chars.len() {
            self.cursor - 1
        } else {
            self.cursor
        };
        self.chars.swap(right - 1, right);
        self.cursor = right + 1;
    }

    /// `from..to`를 `text`로 바꾸고 커서를 그 뒤에 둔다 (자동 완성).
    pub fn replace(&mut self, from: usize, to: usize, text: &str) {
        let to = to.min(self.chars.len());
        let from = from.min(to);
        self.chars.drain(from..to);
        self.cursor = from;
        self.insert_text(text);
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
    fn inserting_and_deleting() {
        let mut buffer = LineBuffer::new();
        buffer.insert_text("echo 한글");
        buffer.insert('!');
        assert_eq!((buffer.text().as_str(), buffer.cursor()), ("echo 한글!", 8));
        assert!(buffer.delete_back());
        buffer.move_home();
        assert!(!buffer.delete_back());
        assert!(buffer.delete_forward());
        assert_eq!(buffer.text(), "cho 한글");
        buffer.move_end();
        assert!(!buffer.delete_forward());
    }

    #[test]
    fn combining_characters_stay_with_their_base() {
        // e + 결합 악센트 + x
        let mut buffer = LineBuffer::from_text("e\u{0301}x");
        buffer.move_left();
        assert_eq!(buffer.cursor(), 2);
        buffer.move_left();
        assert_eq!(buffer.cursor(), 0);
        buffer.move_right();
        assert_eq!(buffer.cursor(), 2);
        assert!(buffer.delete_back());
        assert_eq!(buffer.text(), "x");
    }

    #[test]
    fn moving_by_words() {
        let mut buffer = at("git commit -m 'fix: 버그'", 0);
        buffer.move_word_right();
        assert_eq!(buffer.cursor(), 3);
        buffer.move_word_right();
        assert_eq!(buffer.cursor(), 10);
        buffer.move_end();
        buffer.move_word_left();
        assert_eq!(
            buffer
                .text()
                .chars()
                .skip(buffer.cursor())
                .collect::<String>(),
            "버그'"
        );
    }

    #[test]
    fn killing() {
        let mut buffer = at("one two  three", 9);
        assert_eq!(buffer.kill_blank_word_back(), "two  ");
        assert_eq!(buffer.text(), "one three");
        assert_eq!(buffer.kill_to_end(), "three");
        assert_eq!(buffer.kill_to_start(), "one ");
        assert!(buffer.is_empty());

        let mut buffer = at("path/to/file.txt", 16);
        assert_eq!(buffer.kill_word_back(), "txt");
        buffer.move_home();
        assert_eq!(buffer.kill_word_forward(), "path");
        assert_eq!(buffer.text(), "/to/file.");
    }

    #[test]
    fn transposing() {
        let mut buffer = at("abc", 3);
        buffer.transpose();
        assert_eq!(buffer.text(), "acb");
        let mut buffer = at("abc", 1);
        buffer.transpose();
        assert_eq!((buffer.text().as_str(), buffer.cursor()), ("bac", 2));
        let mut buffer = at("abc", 0);
        buffer.transpose();
        assert_eq!(buffer.text(), "abc");
    }

    #[test]
    fn replacing_a_range() {
        let mut buffer = at("cd Doc", 6);
        buffer.replace(3, 6, "Documents/");
        assert_eq!(
            (buffer.text().as_str(), buffer.cursor()),
            ("cd Documents/", 13)
        );
    }
}
