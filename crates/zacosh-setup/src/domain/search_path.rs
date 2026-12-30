//! 사용자의 `Path`(세미콜론으로 나눈 폴더들)에 폴더를 더하고 뺀다.

fn same(entry: &str, folder: &str) -> bool {
    let tidy = |text: &str| {
        text.trim()
            .trim_matches('"')
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    tidy(entry) == tidy(folder)
}

/// `folder`를 끝에 더한 `Path`. 이미 있으면 `None`이다.
pub fn with(path: &str, folder: &str) -> Option<String> {
    if path.split(';').any(|entry| same(entry, folder)) {
        return None;
    }
    let kept = path.trim_end_matches(';');
    Some(if kept.is_empty() {
        folder.to_string()
    } else {
        format!("{kept};{folder}")
    })
}

/// `folder`를 뺀 `Path`. 없었으면 `None`이다. 다른 항목은 적힌 그대로 둔다.
pub fn without(path: &str, folder: &str) -> Option<String> {
    if !path.split(';').any(|entry| same(entry, folder)) {
        return None;
    }
    let kept: Vec<&str> = path
        .split(';')
        .filter(|entry| !same(entry, folder))
        .collect();
    Some(kept.join(";"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_added_once() {
        assert_eq!(with("", "C:\\z"), Some("C:\\z".to_string()));
        assert_eq!(
            with("C:\\a;%B%\\b", "C:\\z"),
            Some("C:\\a;%B%\\b;C:\\z".to_string())
        );
        assert_eq!(with("C:\\a;", "C:\\z"), Some("C:\\a;C:\\z".to_string()));
        assert_eq!(with("C:\\a;c:/Z/;C:\\b", "C:\\z"), None);
        assert_eq!(with("\"C:\\z\"", "C:\\z"), None);
    }

    #[test]
    fn a_folder_is_taken_out() {
        assert_eq!(
            without("C:\\a;C:\\z;%B%", "c:\\Z\\"),
            Some("C:\\a;%B%".to_string())
        );
        assert_eq!(without("C:\\z", "C:\\z"), Some(String::new()));
        assert_eq!(without("C:\\a;C:\\zz", "C:\\z"), None);
    }
}
