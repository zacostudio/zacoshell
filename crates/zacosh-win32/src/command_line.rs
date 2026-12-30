//! 인자 목록을 Windows 명령줄 문자열 하나로 조립한다.
//!
//! Windows 프로세스는 인자 배열이 아니라 문자열 하나를 받고 스스로 분해한다.
//! 여기서는 대부분의 프로그램이 쓰는 Microsoft C 런타임의 분해 규칙에 맞춰 인용한다.

/// C 런타임 규칙으로 인자 하나를 인용해 `out`에 덧붙인다.
pub fn push_quoted_argument(out: &mut String, argument: &str) {
    let needs_quotes = argument.is_empty()
        || argument
            .chars()
            .any(|c| matches!(c, ' ' | '\t' | '\n' | '\x0b' | '"'));
    if !needs_quotes {
        out.push_str(argument);
        return;
    }
    out.push('"');
    let mut backslashes = 0;
    for c in argument.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                // 따옴표 앞의 백슬래시는 두 배로 늘리고 따옴표 자체도 이스케이프한다.
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    // 닫는 따옴표 앞의 백슬래시도 두 배로 늘려야 따옴표가 이스케이프되지 않는다.
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
}

/// 인자 목록(프로그램 이름 포함)을 명령줄 하나로 만든다.
pub fn build_command_line<S: AsRef<str>>(arguments: &[S]) -> String {
    let mut line = String::new();
    for (index, argument) in arguments.iter().enumerate() {
        if index > 0 {
            line.push(' ');
        }
        push_quoted_argument(&mut line, argument.as_ref());
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quoted(argument: &str) -> String {
        let mut out = String::new();
        push_quoted_argument(&mut out, argument);
        out
    }

    #[test]
    fn plain_arguments_are_left_alone() {
        assert_eq!(quoted("abc"), "abc");
        assert_eq!(quoted(r"C:\dir\file.txt"), r"C:\dir\file.txt");
        assert_eq!(quoted("a\\"), "a\\");
    }

    #[test]
    fn empty_and_spaced_arguments_are_quoted() {
        assert_eq!(quoted(""), "\"\"");
        assert_eq!(quoted("a b"), "\"a b\"");
        assert_eq!(quoted("a\tb"), "\"a\tb\"");
    }

    #[test]
    fn quotes_and_the_backslashes_before_them_are_escaped() {
        assert_eq!(quoted(r#"a"b"#), r#""a\"b""#);
        assert_eq!(quoted(r#"a\"b"#), r#""a\\\"b""#);
        assert_eq!(quoted(r"a b\"), r#""a b\\""#);
        assert_eq!(quoted(r"a\b c"), r#""a\b c""#);
    }

    #[test]
    fn arguments_are_joined_with_spaces() {
        assert_eq!(
            build_command_line(&["prog", "a b", "", "c"]),
            "prog \"a b\" \"\" c"
        );
    }
}
