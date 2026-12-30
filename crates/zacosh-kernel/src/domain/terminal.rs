//! 터미널을 프로그램에게 내주는 일의 규칙.

/// `ZACOSH_NO_PTY`의 값 `listed`가 프로그램 `program`(경로나 이름)을 가리키는가.
///
/// 가리키면 그 프로그램은 가상 콘솔 없이 띄운다: 글쇠를 예전처럼 직접 받는다. Ctrl+Z를 제 일(되돌리기,
/// 입력의 끝)에 쓰는 프로그램을 적는다. 값이 `1`이나 `*`이면 모든 프로그램이고, 아니면 빈칸·쉼표·쌍점으로
/// 나눈 프로그램 이름들이다 (`.exe`는 있어도 없어도 된다. 대소문자는 가리지 않는다).
pub fn keeps_keys(listed: &str, program: &str) -> bool {
    let program = program.replace('\\', "/").to_ascii_lowercase();
    let file = program.rsplit('/').next().unwrap_or(&program);
    let stem = file.strip_suffix(".exe").unwrap_or(file);
    listed
        .split([' ', ',', ':'])
        .filter(|entry| !entry.is_empty())
        .any(|entry| {
            let entry = entry.to_ascii_lowercase();
            matches!(entry.as_str(), "1" | "*") || entry == file || entry == stem
        })
}

#[cfg(test)]
mod tests {
    use super::keeps_keys;

    #[test]
    fn programs_are_named_with_or_without_the_extension() {
        assert!(keeps_keys("edit python", "C:\\Windows\\System32\\Edit.exe"));
        assert!(keeps_keys("python.exe,edit", "/c/Python/python.exe"));
        assert!(!keeps_keys("edit", "/c/Windows/System32/cmd.exe"));
        assert!(!keeps_keys("", "cmd.exe"));
    }

    #[test]
    fn one_or_a_star_means_every_program() {
        assert!(keeps_keys("1", "cmd.exe"));
        assert!(keeps_keys("*", "/usr/bin/anything"));
        assert!(!keeps_keys("0", "cmd.exe"));
    }
}
