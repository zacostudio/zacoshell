//! 값을 쉘이 다시 읽을 수 있는 꼴로 적는다. `set`, `declare -p`, `set -x`, `${x@Q}`가 쓴다.

use zacosh_kernel::domain::raw_bytes;

/// 제어 문자가 있어서 `$'...'`로 적어야 하는가.
fn needs_ansi_c(text: &str) -> bool {
    text.chars()
        .any(|c| c.is_control() || raw_bytes::byte_of(c).is_some())
}

/// `$'...'` 꼴. 제어 문자를 이스케이프로 적는다.
pub fn ansi_c(text: &str) -> String {
    let mut out = String::from("$'");
    for c in text.chars() {
        match c {
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\x1b' => out.push_str("\\E"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x0b' => out.push_str("\\v"),
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            c if c.is_control() => out.push_str(&format!("\\{:03o}", c as u32)),
            c => match raw_bytes::byte_of(c) {
                Some(byte) => out.push_str(&format!("\\{byte:03o}")),
                None => out.push(c),
            },
        }
    }
    out.push('\'');
    out
}

/// 작은따옴표로 감싼다. 제어 문자가 있으면 `$'...'`로 적는다 (`${x@Q}`).
pub fn single(text: &str) -> String {
    if needs_ansi_c(text) {
        ansi_c(text)
    } else {
        plain_single(text)
    }
}

/// 무엇이 들어 있든 작은따옴표로 감싼다 (`alias`).
pub fn plain_single(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// 백슬래시로 글자마다 보호한다 (`printf %q`). 빈 문자열은 `''`이다.
pub fn backslash(text: &str) -> String {
    if text.is_empty() {
        return "''".to_string();
    }
    if needs_ansi_c(text) {
        return ansi_c(text);
    }
    let mut out = String::new();
    for (index, c) in text.chars().enumerate() {
        // 쉼표는 중괄호 확장 때문에 bash가 함께 보호한다.
        if is_meta(c) || c == ',' || (index == 0 && matches!(c, '~' | '#')) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// 따옴표 없이 적으면 쉘이 달리 읽는 글자가 있는가.
fn has_shell_meta(text: &str) -> bool {
    text.starts_with(['~', '#']) || text.chars().any(is_meta)
}

/// 따옴표 없이 적으면 쉘이 달리 읽는 글자인가.
fn is_meta(c: char) -> bool {
    {
        {
            matches!(c, ' ' | '\t' | '\n')
                || matches!(
                    c,
                    '\'' | '"'
                        | '\\'
                        | '|'
                        | '&'
                        | ';'
                        | '('
                        | ')'
                        | '<'
                        | '>'
                        | '!'
                        | '{'
                        | '}'
                        | '*'
                        | '['
                        | ']'
                        | '?'
                        | '^'
                        | '$'
                        | '`'
                )
        }
    }
}

/// 필요할 때만 따옴표로 감싼다 (`set`의 출력). 빈 문자열은 그대로 빈 문자열이다.
pub fn if_needed(text: &str) -> String {
    if needs_ansi_c(text) {
        ansi_c(text)
    } else if has_shell_meta(text) {
        single(text)
    } else {
        text.to_string()
    }
}

/// 명령의 인자 하나를 적는다 (`set -x`의 출력). 빈 문자열은 `''`이다.
pub fn argument(text: &str) -> String {
    if text.is_empty() {
        "''".to_string()
    } else {
        if_needed(text)
    }
}

/// 큰따옴표로 감싼다 (`declare -p`). 제어 문자나 UTF-8이 아닌 바이트가 있으면 `$'...'`로 적는다.
pub fn double(text: &str) -> String {
    if needs_ansi_c(text) {
        return ansi_c(text);
    }
    let mut out = String::from("\"");
    for c in text.chars() {
        if matches!(c, '"' | '$' | '`' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_quoted_the_way_bash_prints_them() {
        assert_eq!(if_needed("plain"), "plain");
        assert_eq!(if_needed(""), "");
        assert_eq!(if_needed("a b"), "'a b'");
        assert_eq!(if_needed("q's"), "'q'\\''s'");
        assert_eq!(if_needed("t\tb\n"), "$'t\\tb\\n'");
        assert_eq!(if_needed("~x"), "'~x'");
        assert_eq!(if_needed("x~"), "x~");
        assert_eq!(if_needed("b=c"), "b=c");
        assert_eq!(argument(""), "''");
        assert_eq!(argument("{a}"), "'{a}'");
        assert_eq!(argument("a,b"), "a,b");
        assert_eq!(single("a"), "'a'");
        assert_eq!(double("q's"), "\"q's\"");
        assert_eq!(double("a\"$`\\"), "\"a\\\"\\$\\`\\\\\"");
        assert_eq!(double("t\tb"), "$'t\\tb'");
    }
}
