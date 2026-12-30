//! 자동 완성: 커서 앞의 단어를 찾고, 후보를 줄에 넣을 글로 바꾸고, 후보 목록을 짠다.

use super::width::text_width;

/// 완성할 단어.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// 단어가 시작하는 글자 자리. 여기부터 커서까지를 후보로 바꾼다.
    pub start: usize,
    /// 따옴표와 백슬래시를 벗긴, 지금까지 쓴 단어.
    pub word: String,
    /// 명령 이름이 올 자리인가.
    pub command: bool,
    /// 커서가 따옴표 안에 있으면 그 따옴표.
    pub quote: Option<char>,
}

/// 그 뒤에 다시 명령이 오는 낱말.
const COMMAND_PREFIXES: &[&str] = &[
    "if", "then", "else", "elif", "while", "until", "do", "!", "{", "time", "exec", "command",
    "builtin", "sudo", "xargs", "nohup", "env",
];

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !name.starts_with(|c: char| c.is_ascii_digit())
    })
}

/// 커서 앞의 글에서 완성할 단어를 찾는다.
pub fn locate(chars: &[char], cursor: usize) -> Target {
    let cursor = cursor.min(chars.len());
    let mut start = 0;
    let mut word = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    // 지금 단어가 명령 자리에 있는가, 다음 단어가 명령 자리인가.
    let mut command = true;
    let mut next_command = true;
    let mut after_redirect = false;
    let mut index = 0;
    let begin = |in_word: &mut bool, start: &mut usize, word: &mut String, at: usize| {
        if !*in_word {
            *in_word = true;
            *start = at;
            word.clear();
        }
    };
    while index < cursor {
        let character = chars[index];
        match quote {
            Some('\'') => {
                if character == '\'' {
                    quote = None;
                } else {
                    word.push(character);
                }
            }
            Some(_) => match character {
                '"' => quote = None,
                '\\' if index + 1 < cursor
                    && matches!(chars[index + 1], '"' | '\\' | '$' | '`') =>
                {
                    index += 1;
                    word.push(chars[index]);
                }
                _ => word.push(character),
            },
            None => match character {
                ' ' | '\t' | '\n' => {
                    if in_word {
                        in_word = false;
                        if after_redirect {
                            after_redirect = false;
                        } else if command {
                            next_command =
                                is_assignment(&word) || COMMAND_PREFIXES.contains(&word.as_str());
                        }
                    }
                }
                ';' | '|' | '&' | '(' | ')' => {
                    in_word = false;
                    after_redirect = false;
                    next_command = true;
                }
                '<' | '>' => {
                    in_word = false;
                    after_redirect = true;
                }
                _ => {
                    if !in_word {
                        command = next_command && !after_redirect;
                        if !after_redirect {
                            next_command = false;
                        }
                    }
                    begin(&mut in_word, &mut start, &mut word, index);
                    match character {
                        '\'' | '"' => quote = Some(character),
                        '\\' if index + 1 < cursor => {
                            index += 1;
                            word.push(chars[index]);
                        }
                        '\\' => {}
                        _ => word.push(character),
                    }
                }
            },
        }
        index += 1;
    }
    if in_word {
        Target {
            start,
            word,
            command,
            quote,
        }
    } else {
        Target {
            start: cursor,
            word: String::new(),
            command: next_command && !after_redirect,
            quote: None,
        }
    }
}

/// 후보를 줄에 넣을 글로 바꾼다. 쉘이 다시 읽으면 후보 그대로가 되게 특수 문자를 막는다.
/// `quote`가 있으면 그 따옴표를 열고 시작한다. 닫지는 않는다.
pub fn quoted(candidate: &str, quote: Option<char>) -> String {
    let mut text = String::new();
    match quote {
        Some('\'') => {
            text.push('\'');
            text.push_str(&candidate.replace('\'', "'\\''"));
        }
        Some(_) => {
            text.push('"');
            for character in candidate.chars() {
                if matches!(character, '"' | '\\' | '$' | '`') {
                    text.push('\\');
                }
                text.push(character);
            }
        }
        None => {
            for (index, character) in candidate.chars().enumerate() {
                let special = matches!(
                    character,
                    ' ' | '\t'
                        | '\\'
                        | '\''
                        | '"'
                        | '$'
                        | '`'
                        | '&'
                        | ';'
                        | '('
                        | ')'
                        | '<'
                        | '>'
                        | '|'
                        | '*'
                        | '?'
                        | '['
                        | ']'
                        | '!'
                        | '{'
                        | '}'
                ) || (index == 0 && matches!(character, '#' | '~'));
                if special {
                    text.push('\\');
                }
                text.push(character);
            }
        }
    }
    text
}

/// 후보들이 함께 시작하는 부분. Windows의 파일 이름처럼 대소문자를 가리지 않고 견준다.
/// 글자는 첫 후보의 것을 쓴다.
pub fn common_prefix<'a>(candidates: impl IntoIterator<Item = &'a str>) -> String {
    let mut candidates = candidates.into_iter();
    let Some(first) = candidates.next() else {
        return String::new();
    };
    let mut prefix: Vec<char> = first.chars().collect();
    for candidate in candidates {
        let same = prefix
            .iter()
            .zip(candidate.chars())
            .take_while(|(a, b)| a.to_lowercase().eq(b.to_lowercase()))
            .count();
        prefix.truncate(same);
    }
    prefix.into_iter().collect()
}

/// 후보 목록을 여러 단으로 짠다. bash처럼 위에서 아래로 채운다. 줄은 `\n`으로 끝난다.
pub fn listing(names: &[String], columns: usize) -> String {
    if names.is_empty() {
        return String::new();
    }
    let widest = names.iter().map(|name| text_width(name)).max().unwrap_or(0);
    let cell = widest + 2;
    let per_row = (columns / cell).max(1);
    let rows = names.len().div_ceil(per_row);
    let mut text = String::new();
    for row in 0..rows {
        let mut line = String::new();
        for column in 0..per_row {
            let Some(name) = names.get(column * rows + row) else {
                break;
            };
            line.push_str(name);
            line.push_str(&" ".repeat(cell - text_width(name)));
        }
        text.push_str(line.trim_end());
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(text: &str) -> Target {
        let chars: Vec<char> = text.chars().collect();
        locate(&chars, chars.len())
    }

    #[test]
    fn the_first_word_is_a_command() {
        let found = target("gi");
        assert_eq!(
            (found.start, found.word.as_str(), found.command),
            (0, "gi", true)
        );
        let found = target("");
        assert_eq!(
            (found.start, found.word.as_str(), found.command),
            (0, "", true)
        );
        let found = target("git ");
        assert_eq!(
            (found.start, found.word.as_str(), found.command),
            (4, "", false)
        );
        let found = target("git sta");
        assert_eq!(
            (found.start, found.word.as_str(), found.command),
            (4, "sta", false)
        );
    }

    #[test]
    fn commands_follow_operators_and_keywords() {
        assert!(target("ls | gr").command);
        assert!(target("a && b; c").command);
        assert!(target("if tr").command);
        assert!(target("x=1 mak").command);
        assert!(target("$(ec").command);
        assert!(target("sudo ap").command);
        assert!(!target("echo hi > ou").command);
        assert!(!target("echo x").command);
        assert!(target("> out ca").command);
        assert!(!target("cat < in fi").command);
    }

    #[test]
    fn quotes_and_escapes_are_removed_from_the_word() {
        let found = target("cat my\\ fi");
        assert_eq!(
            (found.start, found.word.as_str(), found.quote),
            (4, "my fi", None)
        );
        let found = target("cat \"my fi");
        assert_eq!(
            (found.start, found.word.as_str(), found.quote),
            (4, "my fi", Some('"'))
        );
        let found = target("cat 'it");
        assert_eq!((found.word.as_str(), found.quote), ("it", Some('\'')));
        let found = target("cat 'a b' c");
        assert_eq!(
            (found.start, found.word.as_str(), found.quote),
            (10, "c", None)
        );
        let found = target("cat dir/'sub di");
        assert_eq!(
            (found.start, found.word.as_str(), found.quote),
            (4, "dir/sub di", Some('\''))
        );
    }

    #[test]
    fn only_the_text_before_the_cursor_counts() {
        let chars: Vec<char> = "echo abc def".chars().collect();
        let found = locate(&chars, 7);
        assert_eq!((found.start, found.word.as_str()), (5, "ab"));
    }

    #[test]
    fn candidates_are_quoted_for_the_shell() {
        assert_eq!(quoted("my file (1).txt", None), "my\\ file\\ \\(1\\).txt");
        assert_eq!(quoted("한글 문서", None), "한글\\ 문서");
        assert_eq!(quoted("~x", None), "\\~x");
        assert_eq!(quoted("a~b#c", None), "a~b#c");
        assert_eq!(quoted("a \"b\" $c", Some('"')), "\"a \\\"b\\\" \\$c");
        assert_eq!(quoted("it's", Some('\'')), "'it'\\''s");
    }

    #[test]
    fn common_prefixes_ignore_case() {
        assert_eq!(
            common_prefix(["Documents/", "documentation/", "Doc.txt"]),
            "Doc"
        );
        assert_eq!(common_prefix(["한글.txt", "한글.md"]), "한글.");
        assert_eq!(common_prefix(["abc"]), "abc");
        assert_eq!(common_prefix(["abc", "xyz"]), "");
        assert_eq!(common_prefix(std::iter::empty()), "");
    }

    #[test]
    fn listings_fill_columns_downward() {
        let names: Vec<String> = ["a", "bb", "ccc", "d", "e"].map(String::from).to_vec();
        assert_eq!(listing(&names, 10), "a    d\nbb   e\nccc\n");
        assert_eq!(listing(&names, 80), "a    bb   ccc  d    e\n");
        assert_eq!(listing(&names, 3), "a\nbb\nccc\nd\ne\n");
        assert_eq!(listing(&[], 80), "");
        let wide: Vec<String> = ["한글", "ab"].map(String::from).to_vec();
        assert_eq!(listing(&wide, 80), "한글  ab\n");
    }
}
