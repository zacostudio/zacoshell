//! 로고: 큰 글자로 쓴 `ZACO`. 쉘이 처음 뜰 때와 설치 화면 맨 위에 보여 준다.

pub const LOGO: [&str; 6] = [
    "███████╗ █████╗  ██████╗ ██████╗ ",
    "╚══███╔╝██╔══██╗██╔════╝██╔═══██╗",
    "  ███╔╝ ███████║██║     ██║   ██║",
    " ███╔╝  ██╔══██║██║     ██║   ██║",
    "███████╗██║  ██║╚██████╗╚██████╔╝",
    "╚══════╝╚═╝  ╚═╝ ╚═════╝ ╚═════╝ ",
];

/// 로고와 그 아래 한 줄(`Shell v판 · 덧붙일 말`). `colour`면 로고는 초록, 아래 줄은 흐리게 칠한다.
pub fn banner(version: &str, note: &str, colour: bool) -> String {
    let (green, dim, plain) = if colour {
        ("\x1b[38;5;42m", "\x1b[2m", "\x1b[0m")
    } else {
        ("", "", "")
    };
    let mut text = String::from("\n");
    for line in LOGO {
        text.push_str(&format!("{green}{line}{plain}\n"));
    }
    text.push_str(&format!("{dim}Shell v{version} · {note}{plain}\n"));
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_banner_names_the_version() {
        let plain = banner("1.2.3", "setup", false);
        assert!(plain.ends_with("Shell v1.2.3 · setup\n"));
        assert!(!plain.contains('\x1b'));
        assert_eq!(plain.lines().count(), 8);
        assert!(banner("1.2.3", "setup", true).contains("\x1b[38;5;42m"));
    }
}
