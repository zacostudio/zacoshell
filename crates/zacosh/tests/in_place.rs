//! 파일을 새로 써서 바꿔 놓는 `sed -i`가 원본의 주인과 권한을 지키는지 `zacosh.exe`로 확인한다.

use std::path::PathBuf;
use std::process::{Command, Stdio};

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("zacosh-in-place-{name}-{}", std::process::id()));
        std::fs::create_dir_all(path.join("work")).unwrap();
        Self(path)
    }

    /// 이 폴더를 루트로 삼아 `/work`에서 돌린다.
    fn run(&self, user: u32, script: &str) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
            .args([
                "-c",
                &format!(
                    "cd /work || exit; s() {{ stat -c '%a %u:%g' \"$@\"; }}\n{{ {script}\n}} 2>&1"
                ),
            ])
            .env("ZACOSH_ROOT", &self.0)
            .env("ZACOSH_EUID", user.to_string())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout)
            .replace('\r', "")
            .lines()
            .collect::<Vec<_>>()
            .join("|")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn sed_keeps_the_mode_and_the_owner() {
    let folder = Folder::new("root");
    // setuid 비트도 GNU sed처럼 남는다.
    for mode in ["755", "600", "4755", "2711"] {
        let script = format!(
            "echo a > f; chown 1000:7 f; chmod {mode} f; sed -i s/a/b/ f; s f; cat f; rm -f f"
        );
        assert_eq!(folder.run(0, &script), format!("{mode} 1000:7|b"));
    }
    let script = "echo a > f; chown 5:7 f; chmod 640 f; sed -i.old s/a/b/ f; s f f.old; cat f f.old
umask 077; echo a > g; chmod 755 g; sed -i s/a/b/ g; s g; ls";
    assert_eq!(
        folder.run(0, script),
        "640 5:7|640 5:7|b|a|755 0:0|f|f.old|g"
    );
}

#[test]
fn a_file_of_another_user_becomes_the_callers() {
    let folder = Folder::new("user");
    folder.run(0, "chmod 777 .; echo a > f; chmod 644 f");
    assert_eq!(
        folder.run(1000, "sed -i s/a/b/ f; s f; cat f"),
        "644 1000:1000|b"
    );
}

#[test]
fn nobody_else_reads_the_temporary_file() {
    let folder = Folder::new("private");
    // 이름 붙은 파이프를 읽는 동안 sed는 멈춰 있고, 임시 파일에는 이미 쓰인 줄이 있다.
    let script = "echo secret > f; chmod 600 f; mkfifo p; sed -i 'r p' f & n=0
until [ -e sed?????* ] || [ $((n += 1)) -gt 100 ]; do sleep 0.02; done; sleep 0.1
stat -c %a sed?????*; echo more > p; wait; s f; cat f";
    assert_eq!(folder.run(0, script), "600|600 0:0|secret|more");
}
