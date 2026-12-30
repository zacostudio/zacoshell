//! 필드 분할: 확장 결과를 `IFS`의 글자에서 나눠 명령의 인자(필드)들로 만든다.

use zacosh_kernel::domain::pattern::PatternPiece;

/// `IFS`가 설정되지 않았을 때의 값.
pub const DEFAULT_IFS: &str = " \t\n";

/// 단어를 확장해 얻은 조각.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Text {
        text: String,
        /// 따옴표 안에서 왔다. 글롭 문자를 글자 그대로 보고, 비어 있어도 필드를 만든다.
        quoted: bool,
        /// 따옴표 밖의 확장 결과다. `IFS`로 나눈다.
        split: bool,
    },
    /// 반드시 필드가 나뉘는 자리 (`"$@"`의 매개변수 사이).
    Break,
}

impl Item {
    pub fn quoted(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            quoted: true,
            split: false,
        }
    }

    /// 따옴표 밖의 글자 그대로인 부분. 나누지 않지만 글롭 문자는 살아 있다.
    pub fn literal(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            quoted: false,
            split: false,
        }
    }

    /// 따옴표 밖의 확장 결과.
    pub fn expanded(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            quoted: false,
            split: true,
        }
    }
}

/// 필드 하나. 조각마다 글롭 문자를 해석할지(`literal`이 거짓) 여부를 지닌다.
pub type Field = Vec<PatternPiece>;

/// 필드의 글자만 이어 붙인다 (따옴표 제거가 끝난 최종 문자열).
pub fn field_text(field: &Field) -> String {
    field.iter().map(|piece| piece.text.as_str()).collect()
}

#[derive(Default)]
struct Splitter {
    fields: Vec<Field>,
    current: Option<Field>,
    /// 바로 앞에서 `IFS` 공백이 필드를 끝냈다. 뒤따르는 구분자가 빈 필드를 또 만들지 않게 한다.
    ended_by_whitespace: bool,
}

impl Splitter {
    fn end_field(&mut self) {
        if let Some(field) = self.current.take() {
            self.fields.push(field);
        }
    }

    fn push(&mut self, text: &str, literal: bool) {
        self.ended_by_whitespace = false;
        let field = self.current.get_or_insert_default();
        match field.last_mut() {
            Some(last) if last.literal == literal => last.text.push_str(text),
            _ => field.push(PatternPiece {
                text: text.to_string(),
                literal,
            }),
        }
    }
}

/// 조각들을 필드로 나눈다.
///
/// `IFS`의 공백류(공백, 탭, 줄바꿈)는 여러 개가 이어져도 구분자 하나이고 앞뒤의 것은 버린다.
/// 그 밖의 `IFS` 글자는 하나하나가 구분자여서 연달아 오면 빈 필드가 생긴다.
pub fn split(items: &[Item], ifs: &str) -> Vec<Field> {
    let is_ifs_whitespace = |c: char| matches!(c, ' ' | '\t' | '\n') && ifs.contains(c);
    let mut splitter = Splitter::default();
    for item in items {
        match item {
            Item::Break => {
                splitter.end_field();
                splitter.ended_by_whitespace = false;
            }
            Item::Text {
                text,
                quoted,
                split: false,
            } => {
                if *quoted || !text.is_empty() {
                    splitter.push(text, *quoted);
                }
            }
            Item::Text { text, .. } => {
                let mut buffer = [0u8; 4];
                for c in text.chars() {
                    if is_ifs_whitespace(c) {
                        if splitter.current.is_some() {
                            splitter.end_field();
                            splitter.ended_by_whitespace = true;
                        }
                    } else if ifs.contains(c) {
                        match splitter.current.take() {
                            Some(field) => splitter.fields.push(field),
                            None if splitter.ended_by_whitespace => {}
                            None => splitter.fields.push(Field::new()),
                        }
                        splitter.ended_by_whitespace = false;
                    } else {
                        splitter.push(c.encode_utf8(&mut buffer), false);
                    }
                }
            }
        }
    }
    splitter.end_field();
    splitter.fields
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(items: &[Item], ifs: &str) -> Vec<String> {
        split(items, ifs).iter().map(field_text).collect()
    }

    #[test]
    fn whitespace_runs_are_one_separator() {
        let items = [Item::expanded("  a  b\t\nc  ")];
        assert_eq!(texts(&items, DEFAULT_IFS), ["a", "b", "c"]);
        assert_eq!(
            texts(&[Item::expanded("   ")], DEFAULT_IFS),
            Vec::<String>::new()
        );
        assert_eq!(
            texts(&[Item::expanded("")], DEFAULT_IFS),
            Vec::<String>::new()
        );
    }

    #[test]
    fn literal_and_quoted_text_is_not_split() {
        let items = [
            Item::literal("a b"),
            Item::quoted(" c "),
            Item::expanded("d e"),
            Item::literal("f"),
        ];
        assert_eq!(texts(&items, DEFAULT_IFS), ["a b c d", "ef"]);
    }

    #[test]
    fn quoted_empty_text_makes_a_field_but_unquoted_does_not() {
        assert_eq!(texts(&[Item::quoted("")], DEFAULT_IFS), [""]);
        assert_eq!(
            texts(&[Item::literal("")], DEFAULT_IFS),
            Vec::<String>::new()
        );
        assert_eq!(
            texts(&[Item::expanded("a "), Item::quoted("")], DEFAULT_IFS),
            ["a", ""]
        );
    }

    #[test]
    fn breaks_always_separate_fields() {
        let items = [
            Item::quoted("a b"),
            Item::Break,
            Item::quoted(""),
            Item::Break,
            Item::quoted("c"),
        ];
        assert_eq!(texts(&items, DEFAULT_IFS), ["a b", "", "c"]);
        assert_eq!(
            texts(&[Item::Break, Item::Break], DEFAULT_IFS),
            Vec::<String>::new()
        );
    }

    #[test]
    fn non_whitespace_separators_keep_empty_fields() {
        assert_eq!(texts(&[Item::expanded("a:b::c")], ":"), ["a", "b", "", "c"]);
        assert_eq!(texts(&[Item::expanded(":a:")], ":"), ["", "a"]);
        assert_eq!(texts(&[Item::expanded("a b")], ":"), ["a b"]);
        assert_eq!(texts(&[Item::expanded("a : b")], " :"), ["a", "b"]);
        assert_eq!(texts(&[Item::expanded("a :: b")], " :"), ["a", "", "b"]);
        assert_eq!(
            texts(&[Item::expanded(" a,b ,, c ")], ", "),
            ["a", "b", "", "c"]
        );
    }

    #[test]
    fn an_empty_ifs_disables_splitting() {
        assert_eq!(texts(&[Item::expanded(" a b ")], ""), [" a b "]);
    }

    #[test]
    fn fields_remember_which_parts_may_be_patterns() {
        let fields = split(
            &[
                Item::literal("*."),
                Item::quoted("*"),
                Item::expanded("x y?"),
            ],
            DEFAULT_IFS,
        );
        assert_eq!(
            fields,
            vec![
                vec![
                    PatternPiece::pattern("*."),
                    PatternPiece::literal("*"),
                    PatternPiece::pattern("x"),
                ],
                vec![PatternPiece::pattern("y?")],
            ]
        );
    }
}
