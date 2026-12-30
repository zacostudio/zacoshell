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

/// 명령줄 하나를 인자들로 나눈다 (Microsoft C 런타임의 규칙). 0번은 프로그램 이름이다.
pub fn split_command_line(line: &str) -> Vec<String> {
    let mut arguments = Vec::new();
    let mut characters = line.chars().peekable();
    // 프로그램 이름: 따옴표는 묶기만 하고 백슬래시는 글자 그대로다.
    let (mut name, mut quoted) = (String::new(), false);
    while let Some(c) = characters.next_if(|c| quoted || !matches!(c, ' ' | '\t')) {
        if c == '"' {
            quoted = !quoted;
        } else {
            name.push(c);
        }
    }
    arguments.push(name);
    loop {
        while characters.next_if(|c| matches!(c, ' ' | '\t')).is_some() {}
        if characters.peek().is_none() {
            return arguments;
        }
        let (mut argument, mut quoted, mut backslashes) = (String::new(), false, 0usize);
        while let Some(c) = characters.next_if(|c| quoted || !matches!(c, ' ' | '\t')) {
            match c {
                '\\' => backslashes += 1,
                '"' => {
                    argument.extend(std::iter::repeat_n('\\', backslashes / 2));
                    if backslashes % 2 == 1 {
                        argument.push('"');
                    } else if quoted && characters.next_if_eq(&'"').is_some() {
                        // 따옴표 안의 `""`는 따옴표 한 글자다.
                        argument.push('"');
                    } else {
                        quoted = !quoted;
                    }
                    backslashes = 0;
                }
                _ => {
                    argument.extend(std::iter::repeat_n('\\', backslashes));
                    argument.push(c);
                    backslashes = 0;
                }
            }
        }
        argument.extend(std::iter::repeat_n('\\', backslashes));
        arguments.push(argument);
    }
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

    #[test]
    fn a_command_line_is_split_the_way_the_c_runtime_does() {
        let split = |line: &str| split_command_line(line);
        assert_eq!(
            split(r#""C:\Program Files\a b.exe" -x "c d" e"#),
            [r"C:\Program Files\a b.exe", "-x", "c d", "e"]
        );
        assert_eq!(
            split(r#"p a\\b "a\\\\" \"q\" "x""y""#),
            ["p", r"a\\b", r"a\\", "\"q\"", "x\"y"]
        );
        assert_eq!(split("p  "), ["p"]);
        assert_eq!(split(r#"p """#), ["p", ""]);
        // 만든 명령줄을 나누면 처음의 인자들이 된다.
        let original = ["prog", "a b", r#"q"x"#, r"tail\", "", r#"\\"z"#];
        assert_eq!(split(&build_command_line(&original)), original);
    }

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
