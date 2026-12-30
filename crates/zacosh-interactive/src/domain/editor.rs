//! 줄 편집기: 키 하나를 받아 줄을 고친다. 키 배열은 bash(readline)의 emacs 모드를 따른다.

use super::buffer::LineBuffer;
use super::history::History;
use super::key::Key;

/// 키 하나를 처리한 결과.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// 계속 편집한다.
    Continue,
    /// 할 수 없는 일이다. 벨을 울린다.
    Bell,
    /// Enter: 줄을 다 썼다.
    Submit(String),
    /// 빈 줄에서 Ctrl+D: 입력의 끝.
    Eof,
    /// Ctrl+C: 쓰던 줄을 버린다.
    Interrupt,
    /// Tab: 자동 완성을 해 달라.
    Complete,
    /// Ctrl+L: 화면을 지우고 다시 그린다.
    ClearScreen,
}

/// 히스토리를 거꾸로 찾는 중의 상태 (Ctrl+R).
#[derive(Debug, Clone)]
struct Search {
    needle: String,
    /// 찾은 줄의 번호.
    found: Option<usize>,
    /// 찾기 전의 줄과 커서, 히스토리 자리. 취소하면 돌아간다.
    origin: (String, usize, usize),
}

/// 한 줄을 편집하는 동안의 상태.
#[derive(Debug)]
pub struct Editor<'h> {
    buffer: LineBuffer,
    history: &'h History,
    /// 보고 있는 히스토리 줄의 번호. 줄 수와 같으면 새로 쓰는 줄이다.
    position: usize,
    /// 히스토리를 오르내리기 전에 쓰던 새 줄.
    draft: String,
    /// 마지막으로 잘라 낸 글 (Ctrl+Y로 붙인다).
    killed: String,
    search: Option<Search>,
}

impl<'h> Editor<'h> {
    pub fn new(history: &'h History) -> Self {
        Self {
            buffer: LineBuffer::new(),
            history,
            position: history.len(),
            draft: String::new(),
            killed: String::new(),
            search: None,
        }
    }

    pub fn buffer(&self) -> &LineBuffer {
        &self.buffer
    }

    pub fn buffer_mut(&mut self) -> &mut LineBuffer {
        &mut self.buffer
    }

    /// 히스토리를 찾는 중이면 프롬프트 자리에 보일 글.
    pub fn search_prompt(&self) -> Option<String> {
        let search = self.search.as_ref()?;
        let failed = if search.found.is_none() && !search.needle.is_empty() {
            "failed "
        } else {
            ""
        };
        Some(format!("({failed}reverse-i-search)`{}': ", search.needle))
    }

    fn keep(&mut self, killed: String) {
        if !killed.is_empty() {
            self.killed = killed;
        }
    }

    fn show_history(&mut self, position: usize) {
        if self.position == self.history.len() {
            self.draft = self.buffer.text();
        }
        self.position = position;
        match self.history.get(position) {
            Some(line) => self.buffer.set(line),
            None => {
                let draft = std::mem::take(&mut self.draft);
                self.buffer.set(&draft);
            }
        }
    }

    fn older(&mut self) -> Outcome {
        if self.position == 0 {
            return Outcome::Bell;
        }
        self.show_history(self.position - 1);
        Outcome::Continue
    }

    fn newer(&mut self) -> Outcome {
        if self.position >= self.history.len() {
            return Outcome::Bell;
        }
        self.show_history(self.position + 1);
        Outcome::Continue
    }

    /// 지금의 찾을 말로 `before`보다 앞의 줄을 찾아 보인다.
    fn find(&mut self, before: usize) -> Outcome {
        let Some(search) = self.search.as_mut() else {
            return Outcome::Continue;
        };
        match self.history.search_backward(&search.needle, before) {
            Some(index) if !search.needle.is_empty() => {
                search.found = Some(index);
                if let Some(line) = self.history.get(index) {
                    self.buffer.set(line);
                    // 커서를 찾은 말의 자리에 둔다.
                    if let Some(at) = line.find(&search.needle) {
                        self.buffer.set_cursor(line[..at].chars().count());
                    }
                }
                self.position = index;
                Outcome::Continue
            }
            _ => {
                let failed = !search.needle.is_empty();
                if failed {
                    search.found = None;
                }
                if failed {
                    Outcome::Bell
                } else {
                    Outcome::Continue
                }
            }
        }
    }

    /// 찾는 중에 온 키를 처리한다. `None`이면 찾기를 끝냈으니 그 키를 보통대로 처리한다.
    fn handle_search(&mut self, key: Key) -> Option<Outcome> {
        let search = self.search.as_mut()?;
        match key {
            Key::Char(character) => {
                search.needle.push(character);
                // 지금 찾은 줄도 다시 후보다.
                let before = search.found.map_or(self.history.len(), |found| found + 1);
                Some(self.find(before))
            }
            Key::Ctrl('r') => {
                let before = search.found.unwrap_or(self.history.len());
                Some(self.find(before))
            }
            Key::Backspace | Key::Ctrl('h') => {
                search.needle.pop();
                Some(self.find(self.history.len()))
            }
            Key::Ctrl('g') => {
                let (text, cursor, position) = search.origin.clone();
                self.search = None;
                self.buffer.set(&text);
                self.buffer.set_cursor(cursor);
                self.position = position;
                Some(Outcome::Continue)
            }
            Key::Resize => Some(Outcome::Continue),
            // 그 밖의 키는 찾은 줄을 받아들이고 그 키의 일을 한다. Escape는 받아들이기만 한다.
            Key::Escape => {
                self.search = None;
                Some(Outcome::Continue)
            }
            _ => {
                self.search = None;
                None
            }
        }
    }

    /// 키 하나를 처리한다.
    pub fn handle(&mut self, key: Key) -> Outcome {
        if let Some(outcome) = self.handle_search(key) {
            return outcome;
        }
        match key {
            Key::Char(character) => self.buffer.insert(character),
            Key::Enter | Key::Ctrl('j' | 'm') => return Outcome::Submit(self.buffer.text()),
            Key::Tab | Key::Ctrl('i') => return Outcome::Complete,
            Key::Ctrl('c') => return Outcome::Interrupt,
            Key::Ctrl('l') => return Outcome::ClearScreen,
            Key::Ctrl('d') => {
                if self.buffer.is_empty() {
                    return Outcome::Eof;
                }
                if !self.buffer.delete_forward() {
                    return Outcome::Bell;
                }
            }
            Key::Backspace | Key::Ctrl('h') => {
                if !self.buffer.delete_back() {
                    return Outcome::Bell;
                }
            }
            Key::Delete => {
                if !self.buffer.delete_forward() {
                    return Outcome::Bell;
                }
            }
            Key::Left | Key::Ctrl('b') => self.buffer.move_left(),
            Key::Right | Key::Ctrl('f') => self.buffer.move_right(),
            Key::Home | Key::Ctrl('a') => self.buffer.move_home(),
            Key::End | Key::Ctrl('e') => self.buffer.move_end(),
            Key::CtrlLeft | Key::Alt('b' | 'B') => self.buffer.move_word_left(),
            Key::CtrlRight | Key::Alt('f' | 'F') => self.buffer.move_word_right(),
            Key::Up | Key::Ctrl('p') => return self.older(),
            Key::Down | Key::Ctrl('n') => return self.newer(),
            Key::Alt('<') => {
                if self.history.is_empty() {
                    return Outcome::Bell;
                }
                self.show_history(0);
            }
            Key::Alt('>') => self.show_history(self.history.len()),
            Key::Ctrl('k') => {
                let killed = self.buffer.kill_to_end();
                self.keep(killed);
            }
            Key::Ctrl('u') => {
                let killed = self.buffer.kill_to_start();
                self.keep(killed);
            }
            Key::Ctrl('w') => {
                let killed = self.buffer.kill_blank_word_back();
                self.keep(killed);
            }
            Key::AltBackspace | Key::CtrlBackspace => {
                let killed = self.buffer.kill_word_back();
                self.keep(killed);
            }
            Key::Alt('d' | 'D') | Key::CtrlDelete => {
                let killed = self.buffer.kill_word_forward();
                self.keep(killed);
            }
            Key::Ctrl('y') => {
                let killed = self.killed.clone();
                self.buffer.insert_text(&killed);
            }
            Key::Ctrl('t') => self.buffer.transpose(),
            Key::Ctrl('r') => {
                self.search = Some(Search {
                    needle: String::new(),
                    found: None,
                    origin: (self.buffer.text(), self.buffer.cursor(), self.position),
                });
            }
            // Alt+.: 앞 명령의 마지막 인자를 넣는다.
            Key::Alt('.' | '_') => {
                let last = self
                    .history
                    .entries()
                    .last()
                    .and_then(|line| line.split_whitespace().next_back());
                match last {
                    Some(word) => self.buffer.insert_text(word),
                    None => return Outcome::Bell,
                }
            }
            Key::Ctrl('g') | Key::Escape | Key::Resize | Key::Other => {}
            Key::Ctrl(_) | Key::Alt(_) => {}
        }
        Outcome::Continue
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::history::HistoryControl;

    fn history(lines: &[&str]) -> History {
        let mut history = History::default();
        for line in lines {
            history.add(line, HistoryControl::default());
        }
        history
    }

    fn type_text(editor: &mut Editor<'_>, text: &str) {
        for character in text.chars() {
            assert_eq!(editor.handle(Key::Char(character)), Outcome::Continue);
        }
    }

    #[test]
    fn typing_and_submitting() {
        let history = History::default();
        let mut editor = Editor::new(&history);
        type_text(&mut editor, "echo 한글");
        editor.handle(Key::Home);
        editor.handle(Key::Delete);
        editor.handle(Key::End);
        editor.handle(Key::Backspace);
        assert_eq!(
            editor.handle(Key::Enter),
            Outcome::Submit("cho 한".to_string())
        );
    }

    #[test]
    fn control_d_is_eof_only_on_an_empty_line() {
        let history = History::default();
        let mut editor = Editor::new(&history);
        assert_eq!(editor.handle(Key::Ctrl('d')), Outcome::Eof);
        type_text(&mut editor, "ab");
        editor.handle(Key::Home);
        assert_eq!(editor.handle(Key::Ctrl('d')), Outcome::Continue);
        assert_eq!(editor.buffer().text(), "b");
        assert_eq!(editor.handle(Key::Ctrl('c')), Outcome::Interrupt);
    }

    #[test]
    fn killing_and_yanking() {
        let history = History::default();
        let mut editor = Editor::new(&history);
        type_text(&mut editor, "one two three");
        editor.handle(Key::Ctrl('w'));
        assert_eq!(editor.buffer().text(), "one two ");
        editor.handle(Key::Home);
        editor.handle(Key::Ctrl('y'));
        assert_eq!(editor.buffer().text(), "threeone two ");
        editor.handle(Key::Ctrl('k'));
        editor.handle(Key::Ctrl('u'));
        assert_eq!(editor.buffer().text(), "");
        editor.handle(Key::Ctrl('y'));
        assert_eq!(editor.buffer().text(), "three");
    }

    #[test]
    fn walking_the_history_keeps_the_draft() {
        let history = history(&["first", "second"]);
        let mut editor = Editor::new(&history);
        type_text(&mut editor, "dra");
        editor.handle(Key::Up);
        assert_eq!(editor.buffer().text(), "second");
        editor.handle(Key::Up);
        assert_eq!(editor.buffer().text(), "first");
        assert_eq!(editor.handle(Key::Up), Outcome::Bell);
        editor.handle(Key::Down);
        editor.handle(Key::Down);
        assert_eq!(editor.buffer().text(), "dra");
        assert_eq!(editor.handle(Key::Down), Outcome::Bell);
        editor.handle(Key::Alt('<'));
        assert_eq!(editor.buffer().text(), "first");
        editor.handle(Key::Alt('>'));
        assert_eq!(editor.buffer().text(), "dra");
    }

    #[test]
    fn reverse_search() {
        let history = history(&["git status", "cargo build", "git push", "ls"]);
        let mut editor = Editor::new(&history);
        type_text(&mut editor, "x");
        editor.handle(Key::Ctrl('r'));
        assert_eq!(
            editor.search_prompt().as_deref(),
            Some("(reverse-i-search)`': ")
        );
        editor.handle(Key::Char('g'));
        editor.handle(Key::Char('i'));
        assert_eq!(editor.buffer().text(), "git push");
        assert_eq!(
            editor.search_prompt().as_deref(),
            Some("(reverse-i-search)`gi': ")
        );
        editor.handle(Key::Ctrl('r'));
        assert_eq!(editor.buffer().text(), "git status");
        assert_eq!(editor.handle(Key::Ctrl('r')), Outcome::Bell);
        assert_eq!(
            editor.search_prompt().as_deref(),
            Some("(failed reverse-i-search)`gi': ")
        );
        // 취소하면 찾기 전의 줄로 돌아간다.
        editor.handle(Key::Ctrl('g'));
        assert_eq!(editor.buffer().text(), "x");
        assert_eq!(editor.search_prompt(), None);
        // 다른 키는 찾은 줄을 받아들이고 그 키의 일을 한다.
        editor.handle(Key::Ctrl('r'));
        editor.handle(Key::Char('c'));
        editor.handle(Key::Char('a'));
        assert_eq!(editor.buffer().text(), "cargo build");
        editor.handle(Key::End);
        type_text(&mut editor, " --release");
        assert_eq!(
            editor.handle(Key::Enter),
            Outcome::Submit("cargo build --release".to_string())
        );
    }

    #[test]
    fn enter_in_a_search_submits_the_found_line() {
        let history = history(&["make test"]);
        let mut editor = Editor::new(&history);
        editor.handle(Key::Ctrl('r'));
        editor.handle(Key::Char('m'));
        assert_eq!(
            editor.handle(Key::Enter),
            Outcome::Submit("make test".to_string())
        );
    }

    #[test]
    fn the_last_argument_of_the_previous_command() {
        let history = history(&["mkdir 새폴더"]);
        let mut editor = Editor::new(&history);
        type_text(&mut editor, "cd ");
        editor.handle(Key::Alt('.'));
        assert_eq!(editor.buffer().text(), "cd 새폴더");
        let empty = History::default();
        assert_eq!(Editor::new(&empty).handle(Key::Alt('.')), Outcome::Bell);
    }
}
