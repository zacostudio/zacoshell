//! Windows Terminal에 프로필을 더하는 조각 파일.
//!
//! Windows Terminal은 `%LOCALAPPDATA%\Microsoft\Windows Terminal\Fragments\<앱>\*.json`을 읽어 거기 적힌
//! 프로필을 목록에 더한다. 사용자의 설정 파일은 건드리지 않는다.

/// 프로필을 알아보는 번호. 판이 바뀌어도 같아야 사용자가 고친 설정이 이어진다.
const PROFILE: &str = "{a1d78ced-4879-4313-838b-39778bec828d}";

fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            control if (control as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", control as u32))
            }
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// 프로필 목록에 보이는 아이콘. 실행 파일에 든 것과 같다. 조각 파일 옆에 [`ICON_NAME`]으로 놓는다.
pub const ICON: &[u8] = include_bytes!("../../../zacosh/zacosh.ico");
pub const ICON_NAME: &str = "zacosh.ico";

/// `shell`(설치한 `zacosh.exe`의 경로)을 띄우는 프로필 하나가 든 조각 파일의 내용. `icon`은 아이콘 파일의
/// 경로다.
pub fn fragment(shell: &str, icon: &str) -> String {
    format!(
        "{{\n  \"profiles\": [\n    {{\n      \"guid\": {},\n      \"name\": \"ZacoShell\",\n      \"commandline\": {},\n      \"icon\": {},\n      \"startingDirectory\": \"%USERPROFILE%\"\n    }}\n  ]\n}}\n",
        quoted(PROFILE),
        quoted(&format!("\"{shell}\"")),
        quoted(icon),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_path_is_escaped() {
        let text = fragment("C:\\Users\\한 글\\zacosh.exe", "C:\\x\\zacosh.ico");
        assert!(text.contains(r#""icon": "C:\\x\\zacosh.ico","#), "{text}");
        assert!(ICON.starts_with(&[0, 0, 1, 0]));
        assert!(
            text.contains(r#""commandline": "\"C:\\Users\\한 글\\zacosh.exe\"","#),
            "{text}"
        );
        assert!(text.contains(r#""name": "ZacoShell""#));
        assert_eq!(text.matches('{').count(), text.matches('}').count());
    }
}
