//! `tests/cases/` 아래의 모든 `.spec` 사례를 쉘에 실행한다.
//!
//! 쉘은 같은 프로세스 안에서 `zacosh::run`으로 호출한다.

use std::fs;
use std::path::{Path, PathBuf};

use zacosh_spec::{Outcome, SpecCase, parse, run_cases};

fn spec_files(dir: &Path, found: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            spec_files(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "spec") {
            found.push(path);
        }
    }
}

/// 스펙이 쓰는 파일들이 있는 폴더. 쉘은 여기를 현재 디렉터리로 삼아 실행된다.
fn fixtures() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .to_string_lossy()
        .replace('\\', "/")
}

/// 쉘 안에서 그 폴더가 보이는 꼴: Linux처럼 보이는 가상 경로 (`/c/Users/…`).
/// 출력에 섞인 것을 `<fixtures>`, `<scratch>`로 바꿔 비교한다.
/// Windows 프로그램에 넘어간 `\`로 쓴 경로는 `<fixtures:windows>`, `<scratch:windows>`가 된다.
fn shown(path: &str) -> String {
    zacosh_kernel::domain::vpath::Mounts::default().to_virtual(path)
}

/// 스펙이 파일을 만들어 보는 빈 폴더. 환경 변수 `SCRATCH`로 알려 준다.
fn scratch() -> String {
    Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("spec-scratch")
        .to_string_lossy()
        .replace('\\', "/")
}

/// 실행 결과가 PC마다 달라지지 않도록 환경을 고정한다.
/// `PATH`에는 보조 프로그램 폴더, 픽스처 폴더, `System32`만 둔다.
fn environment() -> Vec<(String, String)> {
    let helper = Path::new(env!("CARGO_BIN_EXE_zacosh-test-args"))
        .parent()
        .expect("실행 파일은 폴더 안에 있다")
        .to_string_lossy()
        .into_owned();
    let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    let pairs = [
        (
            "Path",
            format!(r"{helper};{};{system_root}\System32", fixtures()),
        ),
        ("PATHEXT", ".COM;.EXE;.BAT;.CMD".to_string()),
        ("SystemRoot", system_root.clone()),
        ("ComSpec", format!(r"{system_root}\System32\cmd.exe")),
        ("USERPROFILE", r"C:\Users\tester".to_string()),
        ("EXPORTED", "from environment".to_string()),
        ("SCRATCH", scratch()),
    ];
    pairs
        .into_iter()
        .map(|(name, value)| (name.to_string(), value))
        .collect()
}

fn run_in_shell(case: &SpecCase) -> Outcome {
    let args = ["-c".to_string(), case.script.clone()];
    let captured = zacosh::run_captured(&args, environment(), fixtures(), 4242)
        .unwrap_or_else(|error| panic!("{}: cannot run the shell: {error}", case.name));
    // 출력에 섞인 픽스처 폴더의 절대 경로는 `<fixtures>`로 바꿔 비교한다. 자식이 쓴 CRLF는 LF로 본다.
    let normalize = |bytes: &[u8]| {
        String::from_utf8_lossy(bytes)
            .replace("\r\n", "\n")
            .replace(&shown(&fixtures()), "<fixtures>")
            .replace(&shown(&scratch()), "<scratch>")
            // Windows 프로그램이 `/`로 적어 낸 경로와, 환경 변수에 Windows 꼴로 든 경로.
            .replace(&fixtures(), "<fixtures>")
            .replace(&scratch(), "<scratch>")
            .replace(&fixtures().replace('/', "\\"), "<fixtures:windows>")
            .replace(&scratch().replace('/', "\\"), "<scratch:windows>")
    };
    Outcome {
        stdout: normalize(&captured.stdout),
        stderr: normalize(&captured.stderr),
        exit: captured.status.code(),
    }
}

#[test]
fn all_spec_cases_pass() {
    let cases_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("cases");
    let mut files = Vec::new();
    spec_files(&cases_dir, &mut files);
    files.sort();
    assert!(
        !files.is_empty(),
        "no .spec files under {}",
        cases_dir.display()
    );

    // 지난 실행이 남긴 파일을 지우고 빈 폴더에서 시작한다.
    let _ = fs::remove_dir_all(scratch());
    fs::create_dir_all(scratch()).unwrap_or_else(|e| panic!("{}: {e}", scratch()));

    let mut total = 0;
    let mut failures = Vec::new();
    for file in &files {
        let text = fs::read_to_string(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        let cases = parse(&text).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        assert!(!cases.is_empty(), "{}: no cases", file.display());
        total += cases.len();
        for failure in run_cases(&cases, run_in_shell) {
            failures.push(format!("{}: {failure}", file.display()));
        }
    }

    assert!(
        failures.is_empty(),
        "{} of {total} spec cases failed:\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}
