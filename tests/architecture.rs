//! DDD 배치 규칙 검사.
//!
//! 1. 크레이트 사이의 의존: 각 크레이트의 `[dependencies]`가 허용 목록 안에 있다.
//! 2. 파일 위치: 계층이 있는 크레이트의 소스는 `lib.rs`이거나 계층 폴더 안에 있다.
//! 3. 계층 사이의 의존: 각 계층은 허용된 계층과 크레이트만 참조한다.
//! 4. `unsafe` 금지 설정: `zacosh-win32`를 뺀 모든 크레이트가 워크스페이스 lint를 상속한다.

use std::fs;
use std::path::{Path, PathBuf};

const LAYERS: [&str; 4] = ["domain", "application", "infrastructure", "interface"];

struct CrateRule {
    name: &'static str,
    /// 이 크레이트가 가질 수 있는 계층. 비어 있으면 계층 규칙을 적용하지 않는다.
    layers: &'static [&'static str],
    /// `[dependencies]`에 올 수 있는 크레이트.
    dependencies: &'static [&'static str],
}

/// `crates/` 아래의 모든 크레이트. 새 크레이트는 여기에 등록해야 한다.
const CRATES: &[CrateRule] = &[
    CrateRule {
        name: "zacosh-kernel",
        layers: &["domain"],
        dependencies: &[],
    },
    CrateRule {
        name: "zacosh-syntax",
        layers: &["domain", "application"],
        dependencies: &["zacosh-kernel"],
    },
    CrateRule {
        name: "zacosh-execution",
        layers: &LAYERS,
        dependencies: &["zacosh-kernel", "zacosh-syntax", "zacosh-win32"],
    },
    CrateRule {
        name: "zacosh-interactive",
        layers: &LAYERS,
        dependencies: &["zacosh-kernel", "zacosh-win32"],
    },
    CrateRule {
        name: "zacosh-tools",
        layers: &LAYERS,
        dependencies: &["zacosh-kernel", "zacosh-win32"],
    },
    CrateRule {
        name: "zacosh-linux",
        layers: &LAYERS,
        dependencies: &["zacosh-kernel", "zacosh-win32"],
    },
    CrateRule {
        name: "zacosh-setup",
        layers: &["domain", "application", "infrastructure"],
        dependencies: &["zacosh-win32"],
    },
    CrateRule {
        name: "zacosh-win32",
        layers: &[],
        dependencies: &["windows-sys"],
    },
    CrateRule {
        name: "zacosh",
        layers: &[],
        dependencies: &[
            "zacosh-kernel",
            "zacosh-syntax",
            "zacosh-execution",
            "zacosh-interactive",
            "zacosh-tools",
            "zacosh-linux",
            "zacosh-setup",
        ],
    },
];

/// 계층 안에서 참조할 수 있는 같은 크레이트의 계층.
fn allowed_layers(layer: &str) -> &'static [&'static str] {
    match layer {
        "domain" => &["domain"],
        "application" => &["domain", "application"],
        "infrastructure" => &["domain", "infrastructure"],
        "interface" => &["application", "interface"],
        _ => unreachable!("알 수 없는 계층: {layer}"),
    }
}

/// 계층 안에서 참조할 수 있는 다른 크레이트.
/// `application`은 다른 컨텍스트가 공개한 애플리케이션 API(`zacosh_syntax`)를 쓸 수 있다.
fn allowed_crates(layer: &str) -> &'static [&'static str] {
    match layer {
        "domain" | "interface" => &["zacosh_kernel"],
        "application" => &["zacosh_kernel", "zacosh_syntax"],
        "infrastructure" => &["zacosh_kernel", "zacosh_win32"],
        _ => unreachable!("알 수 없는 계층: {layer}"),
    }
}

/// 계층 규칙으로 참조를 통제하는 크레이트 이름(소스 코드 표기).
const CONTROLLED_CRATES: [&str; 9] = [
    "zacosh_kernel",
    "zacosh_linux",
    "zacosh_setup",
    "zacosh_syntax",
    "zacosh_execution",
    "zacosh_interactive",
    "zacosh_tools",
    "zacosh_win32",
    "windows_sys",
];

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn rust_files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            found.push(path);
        }
    }
}

/// `Cargo.toml`의 `[dependencies]` 구역에 적힌 크레이트 이름.
fn dependency_names(manifest: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut in_dependencies = false;
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_dependencies = line == "[dependencies]";
        } else if in_dependencies && !line.is_empty() && !line.starts_with('#') {
            let end = line.find(['=', '.', ' ']).unwrap_or(line.len());
            names.push(line[..end].to_string());
        }
    }
    names
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `code` 안에서 `word`가 식별자 경계에 맞춰 나오는지 본다.
fn mentions(code: &str, word: &str) -> bool {
    code.match_indices(word).any(|(start, _)| {
        let before = code[..start].chars().next_back();
        let after = code[start + word.len()..].chars().next();
        !before.is_some_and(is_ident_char) && !after.is_some_and(is_ident_char)
    })
}

/// `prefix`(예: `crate::`) 바로 뒤에 오는 식별자들.
fn idents_after<'a>(code: &'a str, prefix: &str) -> Vec<&'a str> {
    code.match_indices(prefix)
        .filter(|(start, _)| {
            !code[..*start]
                .chars()
                .next_back()
                .is_some_and(is_ident_char)
        })
        .map(|(start, _)| {
            let rest = &code[start + prefix.len()..];
            let end = rest.find(|c| !is_ident_char(c)).unwrap_or(rest.len());
            &rest[..end]
        })
        .collect()
}

/// 한 소스 파일의 계층 규칙 위반을 모은다. `layer`는 파일이 속한 계층이다.
fn layer_violations(layer: &str, source: &str) -> Vec<String> {
    let mut violations = Vec::new();
    for (index, line) in source.lines().enumerate() {
        // 줄 주석은 검사하지 않는다.
        let code = line.split("//").next().unwrap_or("");
        let at = index + 1;

        for target in idents_after(code, "crate::") {
            if LAYERS.contains(&target) && !allowed_layers(layer).contains(&target) {
                violations.push(format!(
                    "line {at}: `{layer}` must not use `crate::{target}`"
                ));
            }
        }
        for target in idents_after(code, "super::") {
            if LAYERS.contains(&target) {
                violations.push(format!(
                    "line {at}: refer to layers as `crate::{target}`, not `super::{target}`"
                ));
            }
        }
        for name in CONTROLLED_CRATES {
            if mentions(code, name) && !allowed_crates(layer).contains(&name) {
                violations.push(format!("line {at}: `{layer}` must not use `{name}`"));
            }
        }
    }
    violations
}

#[test]
fn every_crate_is_registered() {
    let crates_dir = workspace_root().join("crates");
    let mut on_disk: Vec<String> = fs::read_dir(&crates_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    on_disk.sort();
    let mut registered: Vec<&str> = CRATES.iter().map(|rule| rule.name).collect();
    registered.sort();
    assert_eq!(on_disk, registered, "crates/ 와 CRATES 표가 다르다");
}

#[test]
fn crate_dependencies_follow_the_rules() {
    let mut violations = Vec::new();
    for rule in CRATES {
        let manifest = read(
            &workspace_root()
                .join("crates")
                .join(rule.name)
                .join("Cargo.toml"),
        );
        for dependency in dependency_names(&manifest) {
            if !rule.dependencies.contains(&dependency.as_str()) {
                violations.push(format!("{} must not depend on {dependency}", rule.name));
            }
        }
        let forbids_unsafe = manifest
            .replace("\r\n", "\n")
            .contains("[lints]\nworkspace = true");
        if rule.name != "zacosh-win32" && !forbids_unsafe {
            violations.push(format!("{} must inherit the workspace lints", rule.name));
        }
    }
    assert!(violations.is_empty(), "\n{}", violations.join("\n"));
}

#[test]
fn sources_are_placed_in_layers_and_respect_layer_dependencies() {
    let mut violations = Vec::new();
    for rule in CRATES.iter().filter(|rule| !rule.layers.is_empty()) {
        let src = workspace_root().join("crates").join(rule.name).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        for file in files {
            let relative = file.strip_prefix(&src).unwrap();
            let shown = format!("{}/src/{}", rule.name, relative.display()).replace('\\', "/");
            let mut parts = relative.components();
            let first = parts
                .next()
                .unwrap()
                .as_os_str()
                .to_string_lossy()
                .into_owned();
            if parts.next().is_none() {
                if first != "lib.rs" {
                    violations.push(format!("{shown}: must be inside a layer directory"));
                }
                continue;
            }
            if !rule.layers.contains(&first.as_str()) {
                violations.push(format!(
                    "{shown}: `{first}` is not a layer of {}",
                    rule.name
                ));
                continue;
            }
            for violation in layer_violations(&first, &read(&file)) {
                violations.push(format!("{shown}: {violation}"));
            }
        }
    }
    assert!(violations.is_empty(), "\n{}", violations.join("\n"));
}

// 아래는 검사기 자체가 위반을 잡아내는지 확인한다.

#[test]
fn checker_flags_layer_violations() {
    let flagged = |layer: &str, source: &str| !layer_violations(layer, source).is_empty();

    assert!(flagged(
        "domain",
        "use crate::infrastructure::win32_process;"
    ));
    assert!(flagged("domain", "use crate::application::run;"));
    assert!(flagged(
        "domain",
        "let h = zacosh_win32::wide::to_wide_null(x);"
    ));
    assert!(flagged(
        "application",
        "use crate::infrastructure::Launcher;"
    ));
    assert!(flagged(
        "application",
        "use windows_sys::Win32::Foundation::HANDLE;"
    ));
    assert!(flagged("infrastructure", "use crate::application::run;"));
    assert!(flagged(
        "interface",
        "use crate::domain::model::ShellState;"
    ));
    assert!(flagged("interface", "use crate::infrastructure::Launcher;"));
    assert!(flagged(
        "application",
        "use super::domain::model::ShellState;"
    ));
}

#[test]
fn checker_accepts_allowed_references() {
    let clean = |layer: &str, source: &str| layer_violations(layer, source).is_empty();

    assert!(clean(
        "domain",
        "use crate::domain::model::Job;\nuse zacosh_kernel::domain::ExitStatus;"
    ));
    assert!(clean(
        "application",
        "use crate::domain::port::ProcessLauncher;\nuse zacosh_syntax::application::parse;"
    ));
    assert!(clean(
        "infrastructure",
        "use crate::domain::port::ProcessLauncher;\nuse zacosh_win32::Win32Error;"
    ));
    assert!(clean(
        "interface",
        "use crate::application::run_command_string;"
    ));
    // 주석과 다른 식별자의 일부는 위반이 아니다.
    assert!(clean(
        "domain",
        "// zacosh_win32는 infrastructure에서만 쓴다"
    ));
    assert!(clean(
        "domain",
        "let my_zacosh_win32_like = 1; use mycrate::infrastructure;"
    ));
}

#[test]
fn dependency_names_reads_only_the_dependencies_table() {
    let manifest = "[package]\nname = \"x\"\n\n[dependencies]\n# 주석\nzacosh-kernel.workspace = true\nwindows-sys = { workspace = true }\n\n[lints]\nworkspace = true\n";
    assert_eq!(dependency_names(manifest), ["zacosh-kernel", "windows-sys"]);
}
