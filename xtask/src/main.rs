//! 빌드 보조 도구. `cargo dist`, `cargo installer`로 실행한다.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// `./build/`에 복사할 최종 산출물. 실행에 필요한 파일이 늘면 여기에 추가한다.
const ARTIFACTS: &[&str] = &["zacosh.exe"];

fn main() -> ExitCode {
    let task = env::args().nth(1);
    let result = match task.as_deref() {
        Some("dist") => dist(),
        Some("installer") => dist().and_then(|()| installer()),
        _ => Err("usage: cargo dist | cargo installer".to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("xtask: {message}");
            ExitCode::FAILURE
        }
    }
}

/// 릴리스 빌드를 하고 최종 산출물을 `./build/`에 복사한다.
fn dist() -> Result<(), String> {
    let root = workspace_root();
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let status = Command::new(&cargo)
        .current_dir(&root)
        .args([
            "build",
            "--release",
            "--package",
            "zacosh",
            "--bin",
            "zacosh",
        ])
        .status()
        .map_err(|e| format!("failed to run cargo: {e}"))?;
    if !status.success() {
        return Err("release build failed".to_string());
    }

    let release_dir = env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"))
        .join("release");
    let build_dir = root.join("build");
    fs::create_dir_all(&build_dir)
        .map_err(|e| format!("failed to create {}: {e}", build_dir.display()))?;

    for name in ARTIFACTS {
        let from = release_dir.join(name);
        let to = build_dir.join(name);
        fs::copy(&from, &to)
            .map_err(|e| format!("failed to copy {} to {}: {e}", from.display(), to.display()))?;
        println!("{}", to.display());
    }
    link_tools(&build_dir)
}

/// `build/bin/`에 도구 이름의 실행 파일을 만든다. 모두 `zacosh.exe`의 하드 링크라 자리를 더 차지하지 않는다.
///
/// 쉘 안에서는 도구가 함수로 돌기 때문에 이 파일들이 필요 없다. 쉘이 띄운 다른 프로그램(`make`, `git` 등)이
/// `rm`이나 `cp`를 실행 파일로 찾을 때 쓰인다. 쉘은 시작할 때 이 폴더를 `PATH`의 맨 앞에 넣는다.
fn link_tools(build_dir: &Path) -> Result<(), String> {
    let shell = build_dir.join("zacosh.exe");
    let bin = build_dir.join("bin");
    if bin.exists() {
        fs::remove_dir_all(&bin).map_err(|e| format!("failed to clear {}: {e}", bin.display()))?;
    }
    fs::create_dir_all(&bin).map_err(|e| format!("failed to create {}: {e}", bin.display()))?;
    let mut count = 0;
    for name in zacosh_tools::interface::multicall::names() {
        let link = bin.join(format!("{name}.exe"));
        // 하드 링크를 만들 수 없는 파일 시스템이면 복사한다.
        fs::hard_link(&shell, &link)
            .or_else(|_| fs::copy(&shell, &link).map(|_| ()))
            .map_err(|e| format!("failed to create {}: {e}", link.display()))?;
        count += 1;
    }
    // 다른 곳에서 만든 스크립트와 프로그램은 쉘을 `sh`, `bash`로 부른다 (`#!/bin/sh`, `sh -c …`).
    for name in ["sh", "bash"] {
        let link = bin.join(format!("{name}.exe"));
        fs::hard_link(&shell, &link)
            .or_else(|_| fs::copy(&shell, &link).map(|_| ()))
            .map_err(|e| format!("failed to create {}: {e}", link.display()))?;
    }
    println!("{} ({count} tools, sh, bash)", bin.display());
    Ok(())
}

/// 설치 파일을 만든다: `build/zacosh-판-setup.exe`.
///
/// 설치 파일은 `zacosh.exe` 그대로다. 이름에 `setup`이 들어 있으면 쉘이 아니라 설치 프로그램으로 돈다:
/// 자기 자신을 사용자의 폴더에 복사하고 도구 이름들을 만든다. 그래서 따로 묶거나 압축할 것이 없다.
fn installer() -> Result<(), String> {
    let build_dir = workspace_root().join("build");
    let from = build_dir.join("zacosh.exe");
    let to = build_dir.join(format!("zacosh-{}-setup.exe", env!("CARGO_PKG_VERSION")));
    fs::copy(&from, &to)
        .map_err(|e| format!("failed to copy {} to {}: {e}", from.display(), to.display()))?;
    println!("{}", to.display());
    Ok(())
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask는 워크스페이스 루트 바로 아래에 있다")
        .to_path_buf()
}
