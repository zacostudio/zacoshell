//! 할당 꼴 단어(`이름=값`, `이름+=값`, `이름[첨자]=값`, `[키]=값`)를 나눈다.

use super::is_name_char;
use crate::domain::ast::{ArrayElement, Assignment, AssignmentValue, Word, WordPart};

/// `이름[첨자]?(=|+=)값` 꼴이면 할당으로 나눈다. 아니면 단어를 그대로 돌려준다.
pub(super) fn split_assignment(word: Word) -> Result<Assignment, Word> {
    let Some(WordPart::Literal(first)) = word.parts.first() else {
        return Err(word);
    };
    let name_length = first.chars().take_while(|c| is_name_char(*c)).count();
    if name_length == 0 || first.starts_with(|c: char| c.is_ascii_digit()) {
        return Err(word);
    }
    match split_after_name(&word, name_length) {
        Some((index, append, value)) => Ok(Assignment {
            name: first[..name_length].to_string(),
            index,
            append,
            value: AssignmentValue::Scalar(value),
        }),
        None => Err(word),
    }
}

/// 배열 리터럴의 원소 하나. `[키]=값` 꼴이면 키를 떼어 낸다.
pub(super) fn split_array_element(word: Word) -> ArrayElement {
    match split_after_name(&word, 0) {
        Some((Some(key), false, value)) => ArrayElement {
            key: Some(key),
            value,
        },
        _ => ArrayElement {
            key: None,
            value: word,
        },
    }
}

/// 첫 글자 조각의 `start` 바이트부터 `[첨자]?(=|+=)`를 읽어 (첨자, 덧붙임 여부, 값)을 돌려준다.
fn split_after_name(word: &Word, start: usize) -> Option<(Option<Word>, bool, Word)> {
    let WordPart::Literal(first) = word.parts.first()? else {
        return None;
    };
    let mut rest = &first[start..];
    let mut rest_part = 0;
    let mut index = None;
    if let Some(after_bracket) = rest.strip_prefix('[') {
        let mut parts = Vec::new();
        let mut depth = 0usize;
        let mut text = after_bracket;
        let mut at_part = 0;
        'search: loop {
            let mut current = String::new();
            for (at, c) in text.char_indices() {
                match c {
                    '[' => depth += 1,
                    ']' if depth == 0 => {
                        if !current.is_empty() {
                            parts.push(WordPart::Literal(current));
                        }
                        rest = &text[at + 1..];
                        rest_part = at_part;
                        break 'search;
                    }
                    ']' => depth -= 1,
                    _ => {}
                }
                current.push(c);
            }
            if !current.is_empty() {
                parts.push(WordPart::Literal(current));
            }
            // 따옴표나 확장 조각은 통째로 첨자에 넣고, 다음 글자 조각에서 `]`를 계속 찾는다.
            loop {
                at_part += 1;
                match word.parts.get(at_part)? {
                    WordPart::Literal(next) => {
                        text = next;
                        break;
                    }
                    other => parts.push(other.clone()),
                }
            }
        }
        index = Some(Word { parts });
    }
    let (append, value_text) = match rest.strip_prefix("+=") {
        Some(value) => (true, value),
        None => (false, rest.strip_prefix('=')?),
    };
    let mut value = Vec::new();
    if !value_text.is_empty() {
        value.push(WordPart::Literal(value_text.to_string()));
    }
    value.extend(word.parts[rest_part + 1..].iter().cloned());
    Some((index, append, Word { parts: value }))
}

/// 산술식 단어를 따옴표 밖의 `;`에서 나눈다 (`for ((a; b; c))`).
pub(super) fn split_on_semicolons(word: Word) -> Vec<Word> {
    let mut pieces = vec![Vec::new()];
    for part in word.parts {
        match part {
            WordPart::Literal(text) => {
                let mut segments = text.split(';');
                let push = |piece: &mut Vec<WordPart>, segment: &str| {
                    if !segment.is_empty() {
                        piece.push(WordPart::Literal(segment.to_string()));
                    }
                };
                push(
                    pieces.last_mut().expect("조각이 하나 이상 있다"),
                    segments.next().unwrap_or(""),
                );
                for segment in segments {
                    pieces.push(Vec::new());
                    push(pieces.last_mut().expect("방금 넣었다"), segment);
                }
            }
            other => pieces
                .last_mut()
                .expect("조각이 하나 이상 있다")
                .push(other),
        }
    }
    pieces.into_iter().map(|parts| Word { parts }).collect()
}
