//! 유스케이스: 프롬프트를 보이고 한 줄을 편집해서 받는다.

use std::io;

use crate::domain::completion;
use crate::domain::editor::{Editor, Outcome};
use crate::domain::history::History;
use crate::domain::key::Key;
use crate::domain::port::{CandidateSource, Terminal};
use crate::domain::render::{self, printable, split_prompt};

/// 한 줄을 읽은 결과.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Read {
    Line(String),
    /// 빈 줄에서 Ctrl+D.
    Eof,
    /// Ctrl+C로 줄을 버렸다.
    Interrupted,
}

/// 프롬프트를 보이고 한 줄을 읽는다. 끝나면 터미널을 원래 모드로 되돌린다.
pub fn read_line(
    terminal: &mut dyn Terminal,
    prompt: &str,
    history: &History,
    source: &dyn CandidateSource,
) -> io::Result<Read> {
    terminal.enter()?;
    let result = edit(terminal, prompt, history, source);
    let left = terminal.leave();
    let read = result?;
    left?;
    Ok(read)
}

fn edit(
    terminal: &mut dyn Terminal,
    prompt: &str,
    history: &History,
    source: &dyn CandidateSource,
) -> io::Result<Read> {
    let (head, last) = split_prompt(prompt);
    let head = printable(head).replace('\n', "\r\n");
    terminal.write(&head)?;
    let mut editor = Editor::new(history);
    // 지난번에 그린 뒤 커서가 있던 줄. 다시 그릴 때 그만큼 올라간다.
    let mut cursor_row = 0;
    // 잇달아 누른 Tab의 수. 두 번째에 후보 목록을 보인다.
    let mut tabs = 0;
    loop {
        let search = editor.search_prompt();
        let shown_prompt = search.as_deref().unwrap_or(last);
        let frame = render::frame(
            shown_prompt,
            editor.buffer(),
            terminal.columns(),
            cursor_row,
        );
        terminal.write(&frame.output)?;
        cursor_row = frame.cursor_row;

        let key = terminal.read_key()?;
        if !matches!(key, Key::Tab | Key::Ctrl('i')) {
            tabs = 0;
        }
        let outcome = editor.handle(key);
        match outcome {
            Outcome::Continue => {}
            Outcome::Bell => terminal.write("\x07")?,
            Outcome::ClearScreen => {
                terminal.write("\x1b[H\x1b[2J")?;
                terminal.write(&head)?;
                cursor_row = 0;
            }
            Outcome::Complete => {
                tabs += 1;
                match complete(&mut editor, source, tabs, terminal.columns()) {
                    // 줄이 바뀌었다. Tab을 처음부터 다시 센다.
                    None => tabs = 0,
                    Some(Some(list)) => {
                        finish(terminal, &editor, last, cursor_row)?;
                        terminal.write(&list.replace('\n', "\r\n"))?;
                        cursor_row = 0;
                    }
                    Some(None) => terminal.write("\x07")?,
                }
            }
            Outcome::Submit(line) => {
                finish(terminal, &editor, last, cursor_row)?;
                return Ok(Read::Line(line));
            }
            Outcome::Interrupt => {
                let frame = end_frame(&editor, last, terminal.columns(), cursor_row);
                terminal.write(&frame)?;
                terminal.write("^C\r\n")?;
                return Ok(Read::Interrupted);
            }
            Outcome::Eof => {
                terminal.write("\r\n")?;
                return Ok(Read::Eof);
            }
        }
    }
}

/// 줄을 마지막으로 한 번 그리되 커서를 끝에 둔다. 찾는 중이었어도 진짜 프롬프트로 그린다.
fn end_frame(editor: &Editor<'_>, prompt: &str, columns: usize, cursor_row: usize) -> String {
    let mut buffer = editor.buffer().clone();
    buffer.move_end();
    render::frame(prompt, &buffer, columns, cursor_row).output
}

/// 편집을 끝낸 줄을 화면에 남기고 다음 줄로 간다.
fn finish(
    terminal: &mut dyn Terminal,
    editor: &Editor<'_>,
    prompt: &str,
    cursor_row: usize,
) -> io::Result<()> {
    let frame = end_frame(editor, prompt, terminal.columns(), cursor_row);
    terminal.write(&frame)?;
    terminal.write("\r\n")
}

/// Tab: 커서 앞의 단어를 완성한다.
///
/// 줄을 고쳤으면 `None`. 고치지 못했으면 `Some`: 보여 줄 후보 목록이 있으면 그 글, 없으면 벨이다.
fn complete(
    editor: &mut Editor<'_>,
    source: &dyn CandidateSource,
    tabs: usize,
    columns: usize,
) -> Option<Option<String>> {
    let cursor = editor.buffer().cursor();
    let target = completion::locate(editor.buffer().chars(), cursor);
    let mut candidates = source.candidates(&target.word, target.command);
    candidates.sort();
    candidates.dedup_by(|a, b| a.replacement == b.replacement);
    match candidates.as_slice() {
        [] => Some(None),
        [only] => {
            let mut text = completion::quoted(&only.replacement, target.quote);
            if !only.open {
                // 다 된 단어다. 따옴표를 닫고 한 칸 띈다.
                text.extend(target.quote);
                text.push(' ');
            }
            editor.buffer_mut().replace(target.start, cursor, &text);
            None
        }
        many => {
            let prefix = completion::common_prefix(many.iter().map(|c| c.replacement.as_str()));
            if prefix.chars().count() > target.word.chars().count() {
                let text = completion::quoted(&prefix, target.quote);
                editor.buffer_mut().replace(target.start, cursor, &text);
                return None;
            }
            // 더 채울 것이 없다. 두 번째 Tab에 후보를 보인다.
            if tabs < 2 {
                return Some(None);
            }
            let names: Vec<String> = many.iter().map(|c| c.display.clone()).collect();
            Some(Some(completion::listing(&names, columns)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::history::HistoryControl;
    use crate::domain::port::Candidate;
    use std::collections::VecDeque;

    /// 적어 둔 키를 돌려주고 쓴 글을 모으는 터미널.
    struct Script {
        keys: VecDeque<Key>,
        written: String,
        raw: bool,
    }

    impl Script {
        fn new(keys: impl IntoIterator<Item = Key>) -> Self {
            Self {
                keys: keys.into_iter().collect(),
                written: String::new(),
                raw: false,
            }
        }
    }

    impl Terminal for Script {
        fn enter(&mut self) -> io::Result<()> {
            self.raw = true;
            Ok(())
        }
        fn leave(&mut self) -> io::Result<()> {
            self.raw = false;
            Ok(())
        }
        fn read_key(&mut self) -> io::Result<Key> {
            self.keys
                .pop_front()
                .ok_or_else(|| io::ErrorKind::UnexpectedEof.into())
        }
        fn write(&mut self, text: &str) -> io::Result<()> {
            self.written.push_str(text);
            Ok(())
        }
        fn columns(&self) -> usize {
            40
        }
    }

    /// 파일 몇 개와 명령 몇 개를 아는 후보 출처.
    struct Names;

    impl CandidateSource for Names {
        fn candidates(&self, word: &str, command: bool) -> Vec<Candidate> {
            let names: &[(&str, bool)] = if command {
                &[("echo", false), ("exit", false), ("git", false)]
            } else {
                &[
                    ("Documents/", true),
                    ("Downloads/", true),
                    ("my file.txt", false),
                ]
            };
            names
                .iter()
                .filter(|(name, _)| name.to_lowercase().starts_with(&word.to_lowercase()))
                .map(|(name, open)| Candidate {
                    replacement: name.to_string(),
                    display: name.to_string(),
                    open: *open,
                })
                .collect()
        }
    }

    fn keys(text: &str) -> Vec<Key> {
        text.chars().map(Key::Char).collect()
    }

    fn run(keys: Vec<Key>, history: &History) -> (io::Result<Read>, Script) {
        let mut terminal = Script::new(keys);
        let read = read_line(&mut terminal, "$ ", history, &Names);
        (read, terminal)
    }

    #[test]
    fn a_typed_line_is_returned_and_the_terminal_restored() {
        let mut typed = keys("echo 한글");
        typed.push(Key::Enter);
        let (read, terminal) = run(typed, &History::default());
        assert_eq!(read.unwrap(), Read::Line("echo 한글".to_string()));
        assert!(!terminal.raw);
        assert!(terminal.written.ends_with("$ echo 한글\r\x1b[11C\r\n"));
    }

    #[test]
    fn eof_and_interrupt() {
        let (read, _) = run(vec![Key::Ctrl('d')], &History::default());
        assert_eq!(read.unwrap(), Read::Eof);
        let mut typed = keys("abc");
        typed.push(Key::Ctrl('c'));
        let (read, terminal) = run(typed, &History::default());
        assert_eq!(read.unwrap(), Read::Interrupted);
        assert!(terminal.written.ends_with("^C\r\n"));
    }

    #[test]
    fn the_terminal_is_restored_when_reading_fails() {
        let (read, terminal) = run(keys("ab"), &History::default());
        assert!(read.is_err());
        assert!(!terminal.raw);
    }

    #[test]
    fn history_is_reachable_with_the_arrow_keys() {
        let mut history = History::default();
        history.add("make test", HistoryControl::default());
        let (read, _) = run(vec![Key::Up, Key::Enter], &history);
        assert_eq!(read.unwrap(), Read::Line("make test".to_string()));
    }

    #[test]
    fn a_single_candidate_completes_the_word() {
        let mut typed = keys("gi");
        typed.extend([Key::Tab, Key::Enter]);
        let (read, _) = run(typed, &History::default());
        assert_eq!(read.unwrap(), Read::Line("git ".to_string()));

        let mut typed = keys("cat my");
        typed.extend([Key::Tab, Key::Enter]);
        let (read, _) = run(typed, &History::default());
        assert_eq!(read.unwrap(), Read::Line("cat my\\ file.txt ".to_string()));

        let mut typed = keys("cat \"my");
        typed.extend([Key::Tab, Key::Enter]);
        let (read, _) = run(typed, &History::default());
        assert_eq!(
            read.unwrap(),
            Read::Line("cat \"my file.txt\" ".to_string())
        );
    }

    #[test]
    fn several_candidates_extend_to_the_common_prefix_then_list() {
        // "d" → "Do" (공통 부분), 그다음 Tab 두 번에 목록.
        let mut typed = keys("cd d");
        typed.extend([
            Key::Tab,
            Key::Tab,
            Key::Tab,
            Key::Char('c'),
            Key::Tab,
            Key::Enter,
        ]);
        let (read, terminal) = run(typed, &History::default());
        assert_eq!(read.unwrap(), Read::Line("cd Documents/".to_string()));
        assert!(terminal.written.contains("Documents/  Downloads/\r\n"));
        assert!(terminal.written.contains('\x07'));
    }

    #[test]
    fn no_candidates_ring_the_bell() {
        let mut typed = keys("zz");
        typed.extend([Key::Tab, Key::Enter]);
        let (read, terminal) = run(typed, &History::default());
        assert_eq!(read.unwrap(), Read::Line("zz".to_string()));
        assert!(terminal.written.contains('\x07'));
    }

    #[test]
    fn earlier_prompt_lines_are_written_once() {
        let mut terminal = Script::new(vec![Key::Char('x'), Key::Enter]);
        let read = read_line(&mut terminal, "top\n> ", &History::default(), &Names);
        assert_eq!(read.unwrap(), Read::Line("x".to_string()));
        assert_eq!(terminal.written.matches("top").count(), 1);
        assert!(terminal.written.starts_with("top\r\n\r\x1b[J> "));
    }
}
