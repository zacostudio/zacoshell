//! 경로명 확장(글롭): `*.txt`, `src/*/mod.rs` 같은 필드를 일치하는 파일 이름들로 바꾼다.
//!
//! Windows에 맞춘 점:
//! - 파일 이름은 대소문자를 구분하지 않고 일치시킨다.
//! - 결과는 대소문자를 무시하고 정렬한다.
//! - 디렉터리 구분자는 `/`만 인식한다. `\`는 패턴의 이스케이프 문자다.

use zacosh_kernel::domain::pattern::{Pattern, PatternPiece};

use crate::domain::port::{DirectoryEntry, FileSystem};
use crate::domain::service::path;

/// 경로명 확장을 바꾸는 쉘 옵션.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GlobOptions {
    /// `shopt -s dotglob`: `.`으로 시작하는 이름도 일치한다.
    pub dotglob: bool,
    /// `shopt -s globstar`: `**`가 디렉터리를 몇 단계든 내려간다.
    pub globstar: bool,
}

/// `**`가 내려가는 깊이의 한계. 정션이 만든 순환에서 끝없이 돌지 않게 한다.
const MAX_GLOBSTAR_DEPTH: usize = 64;

/// 필드에 살아 있는 글롭 문자가 있는가. `+(a|b)` 같은 확장 글롭도 센다.
pub fn has_pattern(field: &[PatternPiece]) -> bool {
    // 닫히지 않은 `[`는 bash처럼 여느 글자다. 가장 흔한 것이 명령 이름 `[`다.
    let mut opened = false;
    let mut closes = |text: &str| {
        text.chars().any(|c| match c {
            '[' => {
                opened = true;
                false
            }
            ']' => opened,
            _ => false,
        })
    };
    field.iter().any(|piece| {
        !piece.literal
            && (piece.text.contains(['*', '?'])
                || closes(&piece.text)
                || ["+(", "@(", "!("]
                    .iter()
                    .any(|open| piece.text.contains(open)))
    })
}

fn sorted_entries(files: &dyn FileSystem, directory: &str) -> Vec<DirectoryEntry> {
    let mut entries = files.read_directory(directory).unwrap_or_default();
    entries.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    entries
}

/// `**`: `shown`(출력에 쓸 경로, 비었거나 `/`로 끝난다) 아래의 모든 것을 깊이 우선으로 모은다.
fn descend(
    shown: &str,
    real: &str,
    directories_only: bool,
    options: GlobOptions,
    files: &dyn FileSystem,
    depth: usize,
    found: &mut Vec<(String, String)>,
) {
    if depth > MAX_GLOBSTAR_DEPTH {
        return;
    }
    for entry in sorted_entries(files, real) {
        if entry.name.starts_with('.') && !options.dotglob {
            continue;
        }
        let path = format!("{}/{}", real.trim_end_matches('/'), entry.name);
        let name = format!("{shown}{}", entry.name);
        if entry.is_directory {
            found.push((name.clone(), path.clone()));
            // bash처럼 링크를 따라 내려가지는 않는다.
            if entry.is_link {
                continue;
            }
            let below = format!("{name}/");
            descend(
                &below,
                &path,
                directories_only,
                options,
                files,
                depth + 1,
                found,
            );
        } else if !directories_only {
            found.push((name, path));
        }
    }
}

/// 필드를 경로명 확장한다. 글롭 문자가 없거나 일치하는 파일이 없으면 `None`이다.
/// 이때 부르는 쪽은 bash처럼 필드를 글자 그대로 쓴다.
pub fn expand(
    field: &[PatternPiece],
    directory: &str,
    files: &dyn FileSystem,
    options: GlobOptions,
) -> Option<Vec<String>> {
    if !has_pattern(field) {
        return None;
    }
    let components = split_components(field);
    let texts: Vec<String> = components
        .iter()
        .map(|component| component.iter().map(|p| p.text.as_str()).collect())
        .collect();

    // 절대 경로의 뿌리(`C:/`, `/`, `//server/share/`)는 패턴이 될 수 없다.
    let (root, skip) = if texts.len() > 3 && texts[0].is_empty() && texts[1].is_empty() {
        (Some(format!("//{}/{}/", texts[2], texts[3])), 4)
    } else if texts[0].is_empty() && texts.len() > 1 {
        (Some("/".to_string()), 1)
    } else if texts[0].len() == 2 && texts[0].ends_with(':') && texts.len() > 1 {
        (Some(format!("{}/", texts[0])), 1)
    } else {
        (None, 0)
    };
    // (출력에 쓸 경로, 실제로 열어 볼 절대 경로)
    let mut found: Vec<(String, String)> = match &root {
        Some(root) => vec![(root.clone(), path::resolve(directory, root))],
        None => vec![(String::new(), directory.to_string())],
    };

    let rest = &components[skip..];
    let trailing_slash = rest.last().is_some_and(|last| last.is_empty());
    let names: Vec<&Vec<PatternPiece>> = rest.iter().filter(|c| !c.is_empty()).collect();
    let mut descended = false;
    for (index, component) in names.iter().enumerate() {
        let last = index + 1 == names.len();
        let must_be_directory = !last || trailing_slash;
        if options.globstar
            && matches!(component.as_slice(), [piece] if !piece.literal && piece.text == "**")
        {
            let mut next = Vec::new();
            for (shown, real) in &found {
                // 0단계: `a/**/x`는 `a/x`에도 일치하고, `a/**`는 `a/` 자신도 낸다.
                if !last || !shown.is_empty() {
                    next.push((shown.clone(), real.clone()));
                }
                let mut below = Vec::new();
                descend(
                    shown,
                    real,
                    must_be_directory,
                    options,
                    files,
                    0,
                    &mut below,
                );
                next.extend(below.into_iter().map(|(shown, real)| {
                    let shown = if last { shown } else { format!("{shown}/") };
                    (shown, real)
                }));
            }
            if next.is_empty() {
                return None;
            }
            found = next;
            descended = true;
            continue;
        }
        let pattern = Pattern::ignoring_case(component);
        let mut next = Vec::new();
        for (shown, real) in &found {
            let join = |name: &str| {
                let real = format!("{}/{name}", real.trim_end_matches('/'));
                (format!("{shown}{name}"), path::resolve(directory, &real))
            };
            if let Some(name) = pattern.literal_text() {
                let (shown, real) = join(&name);
                let exists = files.is_directory(&real)
                    || (!must_be_directory && (files.is_file(&real) || files.is_link(&real)));
                if exists {
                    next.push((shown, real));
                }
                continue;
            }
            for entry in sorted_entries(files, real) {
                // 숨김 파일(`.`으로 시작)은 패턴이 `.`으로 시작할 때만 일치한다 (`dotglob`이면 언제나).
                let hidden = entry.name.starts_with('.')
                    && !options.dotglob
                    && !pattern.starts_with_literal_dot();
                if hidden
                    || (must_be_directory && !entry.is_directory)
                    || !pattern.matches(&entry.name)
                {
                    continue;
                }
                next.push(join(&entry.name));
            }
        }
        if next.is_empty() {
            return None;
        }
        found = next
            .into_iter()
            .map(|(shown, real)| {
                if index + 1 < names.len() {
                    (format!("{shown}/"), real)
                } else {
                    (shown, real)
                }
            })
            .collect();
    }
    let mut results: Vec<String> = found
        .into_iter()
        .map(|(shown, _)| {
            // `a/**/`의 0단계는 이미 `a/`다.
            if trailing_slash && !shown.ends_with('/') {
                format!("{shown}/")
            } else {
                shown
            }
        })
        .collect();
    // `**`가 낀 결과는 bash처럼 전체를 한 번에 정렬한다.
    if descended {
        results.sort_by(|a, b| {
            a.to_lowercase()
                .cmp(&b.to_lowercase())
                .then_with(|| a.cmp(b))
        });
        results.dedup();
    }
    (!results.is_empty()).then_some(results)
}

/// 필드를 `/`에서 경로 요소로 나눈다. 따옴표 안의 `/`도 구분자다.
fn split_components(field: &[PatternPiece]) -> Vec<Vec<PatternPiece>> {
    let mut components = vec![Vec::new()];
    for piece in field {
        let mut parts = piece.text.split('/');
        let push = |components: &mut Vec<Vec<PatternPiece>>, text: &str| {
            if !text.is_empty() {
                components
                    .last_mut()
                    .expect("요소가 하나 이상 있다")
                    .push(PatternPiece {
                        text: text.to_string(),
                        literal: piece.literal,
                    });
            }
        };
        push(&mut components, parts.next().unwrap_or(""));
        for part in parts {
            components.push(Vec::new());
            push(&mut components, part);
        }
    }
    components
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unclosed_bracket_is_an_ordinary_character() {
        let is = |text: &str| has_pattern(&[PatternPiece::pattern(text)]);
        assert!(!is("[") && !is("a[b") && !is("]") && !is("]["));
        assert!(is("[a]") && is("[]") && is("[*"));
        let pieces = [
            PatternPiece::pattern("["),
            PatternPiece::literal("a"),
            PatternPiece::pattern("]"),
        ];
        assert!(has_pattern(&pieces));
        assert!(!has_pattern(&[
            PatternPiece::pattern("["),
            PatternPiece::literal("]")
        ]));
    }
    use std::io;

    /// 정해 둔 파일들만 있는 파일 시스템 대역. 디렉터리는 파일 경로에서 알아낸다.
    struct Tree(&'static [&'static str]);

    impl Tree {
        fn children(&self, directory: &str) -> Vec<DirectoryEntry> {
            let prefix = format!("{}/", directory.trim_end_matches('/'));
            let mut entries: Vec<DirectoryEntry> = Vec::new();
            for file in self.0 {
                // Windows 파일 시스템처럼 대소문자를 구분하지 않고 찾는다.
                if !file.to_lowercase().starts_with(&prefix.to_lowercase()) {
                    continue;
                }
                let rest = &file[prefix.len()..];
                let (name, is_directory) = match rest.split_once('/') {
                    Some((name, _)) => (name, true),
                    None => (rest, false),
                };
                if !entries.iter().any(|e| e.name == name) {
                    entries.push(DirectoryEntry {
                        is_link: false,
                        name: name.to_string(),
                        is_directory,
                    });
                }
            }
            entries
        }
    }

    impl FileSystem for Tree {
        fn is_file(&self, path: &str) -> bool {
            self.0.iter().any(|f| f.eq_ignore_ascii_case(path))
        }
        fn is_directory(&self, path: &str) -> bool {
            let prefix = format!("{}/", path.trim_end_matches('/')).to_lowercase();
            self.0.iter().any(|f| f.to_lowercase().starts_with(&prefix))
        }
        fn read(&self, _: &str) -> io::Result<Vec<u8>> {
            Err(io::ErrorKind::NotFound.into())
        }
        fn read_prefix(&self, _: &str, _: usize) -> io::Result<Vec<u8>> {
            Err(io::ErrorKind::NotFound.into())
        }
        fn read_directory(&self, path: &str) -> io::Result<Vec<DirectoryEntry>> {
            Ok(self.children(path))
        }
    }

    const TREE: Tree = Tree(&[
        "/c/work/b.txt",
        "/c/work/A.txt",
        "/c/work/c.rs",
        "/c/work/.hidden.txt",
        "/c/work/src/main.rs",
        "/c/work/src/lib.rs",
        "/c/work/src/deep/mod.rs",
        "/c/work/docs/guide.md",
        "/c/work/sp ace/x y.txt",
        "/c/other/z.txt",
    ]);

    fn glob(pattern: &str) -> Option<Vec<String>> {
        expand(
            &[PatternPiece::pattern(pattern)],
            "/c/work",
            &TREE,
            GlobOptions::default(),
        )
    }

    fn glob_with(pattern: &str, options: GlobOptions) -> Vec<String> {
        expand(&[PatternPiece::pattern(pattern)], "/c/work", &TREE, options)
            .unwrap_or_else(|| panic!("{pattern}: 일치하는 것이 없다"))
    }

    #[test]
    fn dotglob_matches_hidden_names() {
        let options = GlobOptions {
            dotglob: true,
            globstar: false,
        };
        assert_eq!(
            glob_with("*.txt", options),
            [".hidden.txt", "A.txt", "b.txt"]
        );
    }

    #[test]
    fn globstar_descends_into_directories() {
        let options = GlobOptions {
            dotglob: false,
            globstar: true,
        };
        assert_eq!(
            glob_with("**/*.rs", options),
            ["c.rs", "src/deep/mod.rs", "src/lib.rs", "src/main.rs"]
        );
        assert_eq!(glob_with("src/**/", options), ["src/", "src/deep/"]);
        assert_eq!(
            glob_with("src/**", options),
            [
                "src/",
                "src/deep",
                "src/deep/mod.rs",
                "src/lib.rs",
                "src/main.rs"
            ]
        );
        assert_eq!(
            glob_with("**/", options),
            ["docs/", "sp ace/", "src/", "src/deep/"]
        );
        // 옵션이 꺼져 있으면 `**`는 `*`와 같다.
        assert_eq!(found("**/*.rs"), ["src/lib.rs", "src/main.rs"]);
    }

    #[test]
    fn extended_globs_expand_too() {
        assert_eq!(found("@(A|c).*"), ["A.txt", "c.rs"]);
        assert_eq!(found("!(*.txt)"), ["c.rs", "docs", "sp ace", "src"]);
    }

    fn found(pattern: &str) -> Vec<String> {
        glob(pattern).unwrap_or_else(|| panic!("{pattern}: 일치하는 것이 없다"))
    }

    #[test]
    fn names_in_the_current_directory_sorted_ignoring_case() {
        assert_eq!(found("*.txt"), ["A.txt", "b.txt"]);
        assert_eq!(found("*.TXT"), ["A.txt", "b.txt"]);
        assert_eq!(found("?.rs"), ["c.rs"]);
        assert_eq!(found("[ab].txt"), ["A.txt", "b.txt"]);
        assert_eq!(
            found("*"),
            ["A.txt", "b.txt", "c.rs", "docs", "sp ace", "src"]
        );
    }

    #[test]
    fn hidden_files_need_an_explicit_dot() {
        assert_eq!(found(".*"), [".hidden.txt"]);
        assert_eq!(found(".h*"), [".hidden.txt"]);
        assert!(!found("*").contains(&".hidden.txt".to_string()));
    }

    #[test]
    fn patterns_in_several_path_components() {
        assert_eq!(found("src/*.rs"), ["src/lib.rs", "src/main.rs"]);
        assert_eq!(found("*/*.rs"), ["src/lib.rs", "src/main.rs"]);
        assert_eq!(found("*/*/*.rs"), ["src/deep/mod.rs"]);
        assert_eq!(found("s*/deep/m*"), ["src/deep/mod.rs"]);
        assert_eq!(found("./s*"), ["./sp ace", "./src"]);
        assert_eq!(found("../o*/*.txt"), ["../other/z.txt"]);
        assert_eq!(found("SRC/*.rs"), ["SRC/lib.rs", "SRC/main.rs"]);
    }

    #[test]
    fn a_trailing_slash_selects_directories() {
        assert_eq!(found("*/"), ["docs/", "sp ace/", "src/"]);
        assert_eq!(found("s*/"), ["sp ace/", "src/"]);
        assert_eq!(glob("*.txt/"), None);
    }

    #[test]
    fn absolute_patterns_keep_their_root() {
        assert_eq!(found("/c/work/*.rs"), ["/c/work/c.rs"]);
        assert_eq!(found("/c/o*/*"), ["/c/other/z.txt"]);
        // Windows 꼴로 적은 패턴은 적은 꼴대로 나온다.
        assert_eq!(found("C:/work/*.rs"), ["C:/work/c.rs"]);
        assert_eq!(found("C:/o*/*"), ["C:/other/z.txt"]);
    }

    #[test]
    fn no_match_and_no_pattern_give_none() {
        assert_eq!(glob("*.nope"), None);
        assert_eq!(glob("nope/*.rs"), None);
        assert_eq!(glob("plain.txt"), None);
        assert_eq!(glob(""), None);
    }

    #[test]
    fn quoted_pieces_match_literally() {
        let field = [PatternPiece::literal("sp ace/"), PatternPiece::pattern("*")];
        assert_eq!(
            expand(&field, "/c/work", &TREE, GlobOptions::default()).unwrap(),
            ["sp ace/x y.txt"]
        );
        let field = [PatternPiece::literal("*"), PatternPiece::pattern(".txt")];
        assert_eq!(
            expand(&field, "/c/work", &TREE, GlobOptions::default()),
            None
        );
    }
}
