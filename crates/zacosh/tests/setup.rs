//! 설치 파일을 실제로 돌려 본다: 설치 → 설치된 쉘 실행 → 제거.
//!
//! 사용자의 진짜 설정은 건드리지 않는다. 폴더(`LOCALAPPDATA`, `APPDATA`)는 임시 폴더로, 레지스트리는
//! `ZACOSH_SETUP_REGISTRY`로 시험용 키 아래로 돌린다.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use zacosh_win32::registry::{self, Value};

struct Rehearsal {
    folder: PathBuf,
    key: String,
}

impl Rehearsal {
    fn new(name: &str) -> Self {
        let folder =
            std::env::temp_dir().join(format!("zacosh-setup-{name}-{}", std::process::id()));
        fs::create_dir_all(folder.join("download")).unwrap();
        Self {
            folder,
            key: format!("Software\\zacosh-test-{name}-{}", std::process::id()),
        }
    }

    fn run(&self, program: &Path, arguments: &[&str]) -> Output {
        Command::new(program)
            .args(arguments)
            .env("LOCALAPPDATA", self.folder.join("local"))
            .env("APPDATA", self.folder.join("roaming"))
            .env("ZACOSH_SETUP_REGISTRY", &self.key)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("실행할 수 있어야 한다")
    }

    /// 내려받은 설치 파일인 척하는 복사본.
    fn setup_file(&self) -> PathBuf {
        let path = self
            .folder
            .join("download")
            .join("zacosh-0.0.0-setup (1).exe");
        fs::copy(env!("CARGO_BIN_EXE_zacosh"), &path).unwrap();
        path
    }

    fn path_setting(&self) -> Option<Value> {
        registry::read(&format!("{}\\Environment", self.key), "Path").unwrap()
    }

    fn installed_folder(&self) -> Option<Value> {
        registry::read(
            &format!(
                "{}\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\zacosh",
                self.key
            ),
            "InstallLocation",
        )
        .unwrap()
    }
}

impl Drop for Rehearsal {
    fn drop(&mut self) {
        let _ = registry::remove_key(&self.key);
        let _ = fs::remove_dir_all(&self.folder);
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn it_installs_runs_and_removes_itself() {
    let rehearsal = Rehearsal::new("whole");
    let setup = rehearsal.setup_file();
    let home = rehearsal
        .folder
        .join("local")
        .join("Programs")
        .join("zacosh");
    let shell = home.join("zacosh.exe");
    // 사용자의 `Path`에 다른 것이 이미 있다.
    registry::write(
        &format!("{}\\Environment", rehearsal.key),
        "Path",
        &Value::Expandable("%USERPROFILE%\\tools".to_string()),
    )
    .unwrap();

    // 물어볼 사람이 없으면 `--yes` 없이는 아무것도 하지 않는다.
    let output = rehearsal.run(&setup, &[]);
    assert_eq!(output.status.code(), Some(1), "{}", text(&output.stdout));
    assert!(!home.exists());

    let output = rehearsal.run(&setup, &["--yes"]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stdout));
    assert!(text(&output.stdout).contains("is installed."));
    assert!(shell.is_file());
    for tool in ["ls", "grep", "sh", "bash"] {
        assert!(
            home.join("bin").join(format!("{tool}.exe")).is_file(),
            "{tool}"
        );
    }
    assert_eq!(
        rehearsal.path_setting(),
        Some(Value::Expandable(format!(
            "%USERPROFILE%\\tools;{}",
            home.display()
        )))
    );
    assert_eq!(
        rehearsal.installed_folder(),
        Some(Value::Text(home.display().to_string()))
    );
    let fragment = rehearsal
        .folder
        .join("local\\Microsoft\\Windows Terminal\\Fragments\\zacosh\\zacosh.json");
    assert!(
        fs::read_to_string(&fragment)
            .unwrap()
            .contains("zacosh.exe")
    );
    let shortcut = rehearsal
        .folder
        .join("roaming\\Microsoft\\Windows\\Start Menu\\Programs\\ZacoShell.lnk");
    assert!(shortcut.is_file());

    // 설치된 것이 쉘로도 도구로도 돈다.
    let output = rehearsal.run(&shell, &["-c", "echo installed; basename /a/b"]);
    assert_eq!(text(&output.stdout), "installed\nb\n");
    let output = rehearsal.run(
        &home.join("bin").join("basename.exe"),
        &["/x/y.txt", ".txt"],
    );
    assert_eq!(text(&output.stdout), "y\n");

    // 이미 설치되어 있으면 업데이트만 한다: 파일만 바꾸고 `Path`와 바로 가기는 건드리지 않는다.
    fs::remove_file(&shortcut).unwrap();
    let output = rehearsal.run(&setup, &[]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stdout));
    let said = text(&output.stdout);
    assert!(said.contains("Updating in:"), "{said}");
    assert!(said.contains("ZacoShell is updated to"), "{said}");
    assert!(!said.contains("PATH."), "{said}");
    assert!(!shortcut.exists());
    assert!(shell.is_file());

    // 설치된 것이 아닌 복사본은 제거를 하지 않는다.
    let output = rehearsal.run(
        Path::new(env!("CARGO_BIN_EXE_zacosh")),
        &["--uninstall", "-y"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stdout).contains("not the installed one"));
    assert!(shell.is_file());

    // 사용자가 둔 파일은 제거가 건드리지 않는다.
    fs::write(home.join("notes.txt"), "mine").unwrap();
    let output = rehearsal.run(&shell, &["--uninstall", "--yes"]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stdout));
    assert!(text(&output.stdout).contains("zacosh is removed."));
    assert!(!text(&output.stdout).contains("could not be removed"));
    assert!(!shell.exists());
    assert!(!home.join("bin").exists());
    assert_eq!(fs::read_to_string(home.join("notes.txt")).unwrap(), "mine");
    assert!(!fragment.exists());
    assert!(!shortcut.exists());
    assert_eq!(
        rehearsal.path_setting(),
        Some(Value::Expandable("%USERPROFILE%\\tools".to_string()))
    );
    assert_eq!(rehearsal.installed_folder(), None);
}

#[test]
fn options_choose_the_folder_and_what_to_leave_out() {
    let rehearsal = Rehearsal::new("options");
    let setup = rehearsal.setup_file();
    let home = rehearsal.folder.join("한글 폴더").join("zacosh");
    let output = rehearsal.run(
        &setup,
        &[
            "--dir",
            &home.display().to_string(),
            "--no-path",
            "--no-terminal",
            "--no-shortcut",
            "-y",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stdout));
    assert!(home.join("zacosh.exe").is_file());
    assert_eq!(rehearsal.path_setting(), None);
    assert!(!rehearsal.folder.join("local").join("Microsoft").exists());
    assert!(!rehearsal.folder.join("roaming").exists());

    let output = rehearsal.run(&setup, &["--wrong"]);
    assert_eq!(output.status.code(), Some(2));
    let output = rehearsal.run(&setup, &["--help"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(text(&output.stdout).starts_with("Usage: zacosh-setup"));

    let output = rehearsal.run(&home.join("zacosh.exe"), &["--uninstall", "-y"]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stdout));
    assert!(!home.exists());
}

#[test]
fn an_update_waits_for_running_programs_of_the_installed_version() {
    let rehearsal = Rehearsal::new("waits");
    let setup = rehearsal.setup_file();
    let home = rehearsal.folder.join("home");
    let folder = home.display().to_string();
    let install = [
        "--dir",
        folder.as_str(),
        "--no-path",
        "--no-terminal",
        "--no-shortcut",
        "-y",
    ];
    let output = rehearsal.run(&setup, &install);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stdout));
    let shell = home.join("zacosh.exe");
    let busy = |seconds: &str| {
        Command::new(&shell)
            .args(["-c", &format!("sleep {seconds}")])
            .env("LOCALAPPDATA", rehearsal.folder.join("local"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    };

    // 돌고 있는 것이 끝날 때까지 기다린 다음에 파일을 바꾼다.
    let mut child = busy("3");
    let id = child.id().to_string();
    let started = std::time::Instant::now();
    let output = rehearsal.run(&setup, &install);
    let took = started.elapsed();
    let said = text(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "{said}");
    assert!(said.contains("still running:"), "{said}");
    assert!(said.contains(&id), "{said}");
    assert!(said.contains("ended:"), "{said}");
    assert!(
        took >= std::time::Duration::from_secs(2),
        "{took:?}\n{said}"
    );
    assert!(
        child.try_wait().unwrap().is_some(),
        "기다린 프로세스는 끝나 있다"
    );
    // 비켜 둔 파일이 남지 않는다: 아무도 쓰고 있지 않을 때 바꿨다.
    assert!(!home.join("zacosh.exe.old0").exists());

    // `--no-wait`이면 기다리지 않고, 쓰이는 파일을 비켜 두고 바꾼다.
    let mut child = busy("30");
    let started = std::time::Instant::now();
    let mut arguments = install.to_vec();
    arguments.push("--no-wait");
    let output = rehearsal.run(&setup, &arguments);
    let took = started.elapsed();
    let said = text(&output.stdout);
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(output.status.code(), Some(0), "{said}");
    assert!(!said.contains("still running:"), "{said}");
    assert!(took < std::time::Duration::from_secs(20), "{took:?}");

    let output = rehearsal.run(&shell, &["--uninstall", "-y"]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stdout));
}
