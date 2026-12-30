//! 명령 히스토리.

/// `HISTCONTROL`이 정하는, 히스토리에 넣지 않을 줄.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HistoryControl {
    /// 공백으로 시작하는 줄은 넣지 않는다 (`ignorespace`).
    pub ignore_space: bool,
    /// 바로 앞의 줄과 같으면 넣지 않는다 (`ignoredups`).
    pub ignore_duplicates: bool,
    /// 같은 줄이 앞에 있으면 그것을 지우고 넣는다 (`erasedups`).
    pub erase_duplicates: bool,
}

impl HistoryControl {
    /// `HISTCONTROL`의 값(`ignoreboth:erasedups`)을 읽는다.
    pub fn parse(value: &str) -> Self {
        let mut control = Self::default();
        for word in value.split(':') {
            match word {
                "ignorespace" => control.ignore_space = true,
                "ignoredups" => control.ignore_duplicates = true,
                "ignoreboth" => {
                    control.ignore_space = true;
                    control.ignore_duplicates = true;
                }
                "erasedups" => control.erase_duplicates = true,
                _ => {}
            }
        }
        control
    }
}

/// 입력한 줄들. 오래된 것이 앞이다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct History {
    entries: Vec<String>,
    /// 기억하는 줄 수의 한도 (`HISTSIZE`).
    limit: usize,
}

impl Default for History {
    fn default() -> Self {
        Self::new(Self::DEFAULT_LIMIT)
    }
}

impl History {
    /// bash의 기본 `HISTSIZE`.
    pub const DEFAULT_LIMIT: usize = 500;

    pub const fn new(limit: usize) -> Self {
        Self {
            entries: Vec::new(),
            limit,
        }
    }

    pub fn entries(&self) -> &[String] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<&str> {
        self.entries.get(index).map(String::as_str)
    }

    pub fn set_limit(&mut self, limit: usize) {
        self.limit = limit;
        self.trim();
    }

    fn trim(&mut self) {
        if self.entries.len() > self.limit {
            let excess = self.entries.len() - self.limit;
            self.entries.drain(..excess);
        }
    }

    /// 마지막 항목을 바꾼다. 여러 줄에 걸친 명령이 한 줄씩 늘어날 때 쓴다.
    pub fn replace_last(&mut self, line: &str) {
        if let Some(last) = self.entries.last_mut() {
            *last = line.trim_end_matches(['\r', '\n']).to_string();
        }
    }

    /// 줄을 넣는다. `control`에 걸리거나 빈 줄이면 넣지 않고 `false`를 돌려준다.
    pub fn add(&mut self, line: &str, control: HistoryControl) -> bool {
        let line = line.trim_end_matches(['\r', '\n']);
        if line.trim().is_empty()
            || (control.ignore_space && line.starts_with([' ', '\t']))
            || (control.ignore_duplicates && self.entries.last().is_some_and(|last| last == line))
        {
            return false;
        }
        if control.erase_duplicates {
            self.entries.retain(|entry| entry != line);
        }
        self.entries.push(line.to_string());
        self.trim();
        true
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// `index`번째 줄을 지운다 (`history -d`). 없으면 `false`.
    pub fn remove(&mut self, index: usize) -> bool {
        if index < self.entries.len() {
            self.entries.remove(index);
            true
        } else {
            false
        }
    }

    /// `before`보다 앞의 줄들 가운데 `needle`이 들어 있는 가장 최근 것의 번호 (Ctrl+R).
    pub fn search_backward(&self, needle: &str, before: usize) -> Option<usize> {
        let before = before.min(self.entries.len());
        (0..before)
            .rev()
            .find(|index| self.entries[*index].contains(needle))
    }

    /// 히스토리 파일의 내용을 읽어 뒤에 붙인다. 파일은 한 줄에 명령 하나다.
    /// bash가 시각을 적어 둔 줄(`#1700000000`)은 건너뛴다.
    pub fn load(&mut self, text: &str) {
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            let timestamp = line.len() > 1
                && line.starts_with('#')
                && line[1..].bytes().all(|b| b.is_ascii_digit());
            if !line.is_empty() && !timestamp {
                self.entries.push(line.to_string());
            }
        }
        self.trim();
    }

    /// 히스토리 파일에 쓸 내용. 마지막 `limit`줄만 쓴다 (`HISTFILESIZE`).
    pub fn dump(&self, limit: usize) -> String {
        let skip = self.entries.len().saturating_sub(limit);
        let mut text = String::new();
        for entry in &self.entries[skip..] {
            text.push_str(entry);
            text.push('\n');
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_is_read_from_histcontrol() {
        let control = HistoryControl::parse("ignoreboth:erasedups");
        assert!(control.ignore_space && control.ignore_duplicates && control.erase_duplicates);
        assert_eq!(HistoryControl::parse(""), HistoryControl::default());
        assert!(HistoryControl::parse("ignoredups").ignore_duplicates);
    }

    #[test]
    fn adding_respects_the_control() {
        let mut history = History::default();
        let both = HistoryControl::parse("ignoreboth");
        assert!(history.add("ls", both));
        assert!(!history.add("ls", both));
        assert!(!history.add(" secret", both));
        assert!(!history.add("   ", both));
        assert!(history.add("pwd", both));
        assert!(history.add("ls", both));
        assert_eq!(history.entries(), ["ls", "pwd", "ls"]);
        assert!(history.add("pwd", HistoryControl::parse("erasedups")));
        assert_eq!(history.entries(), ["ls", "ls", "pwd"]);
    }

    #[test]
    fn the_limit_drops_the_oldest() {
        let mut history = History::new(2);
        for line in ["a", "b", "c"] {
            history.add(line, HistoryControl::default());
        }
        assert_eq!(history.entries(), ["b", "c"]);
        history.set_limit(1);
        assert_eq!(history.entries(), ["c"]);
    }

    #[test]
    fn searching_backward() {
        let mut history = History::default();
        for line in ["git status", "cargo build", "git push", "ls"] {
            history.add(line, HistoryControl::default());
        }
        assert_eq!(history.search_backward("git", history.len()), Some(2));
        assert_eq!(history.search_backward("git", 2), Some(0));
        assert_eq!(history.search_backward("git", 0), None);
        assert_eq!(history.search_backward("nope", history.len()), None);
        assert_eq!(history.search_backward("", history.len()), Some(3));
    }

    #[test]
    fn loading_and_dumping() {
        let mut history = History::default();
        history.load("echo 한글\r\n#1700000000\n\nls -l\n#not a timestamp\n");
        assert_eq!(
            history.entries(),
            ["echo 한글", "ls -l", "#not a timestamp"]
        );
        assert_eq!(history.dump(2), "ls -l\n#not a timestamp\n");
        assert_eq!(history.dump(100).lines().count(), 3);
    }
}
