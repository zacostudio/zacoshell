//! 여럿이 쓰는 폴더에 남이 놓은 것과, Windows 꼴로 적은 경로의 권한을 `zacosh.exe`로 확인한다.
//!
//! 모두 이 테스트가 만든 루트 안에서 한다. 준비는 `root`로, 확인은 1000번 사용자로 한다.

use std::path::PathBuf;
use std::process::{Command, Stdio};

struct Root(PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Root {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("zacosh-shared-{name}-{}", std::process::id()));
        std::fs::create_dir_all(root.join("srv")).unwrap();
        let root = Self(root);
        let made = root.run(
            0,
            "mkdir -m 700 priv; echo secret > priv/s; echo own > own; chmod 600 own; echo pub > pub
mkdir -m 777 open; mkdir -m 1777 sticky; chmod 1777 sticky; echo t > target; chmod 666 target; cd sticky
echo theirs > reg; chown 1500 reg; chmod 666 reg
ln -s ../target foreign; chown -h 1500 foreign; ln -s ../target roots",
        );
        assert_eq!(made, "");
        root
    }

    /// 출력과 오류. 오류의 앞머리(`…: line N: `)와 루트의 이름은 뺀다.
    fn run(&self, user: u32, script: &str) -> String {
        let srv = self.0.join("srv").to_string_lossy().replace('\\', "/");
        let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
            .args(["-c", &format!("exec 2>&1; cd /srv; {script}")])
            .env("ZACOSH_ROOT", &self.0)
            .env("ZACOSH_EUID", user.to_string())
            .env("W", &srv)
            .env("S", &srv[2..])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout).replace('\r', "");
        let lines: Vec<&str> = text
            .lines()
            .map(|line| line.rsplit_once(": ").map_or(line, |(_, reason)| reason))
            .collect();
        lines.join("|")
    }
}

const DENIED: &str = "Permission denied";

#[test]
fn a_path_written_the_windows_way_meets_the_same_permissions() {
    let root = Root::new("spellings");
    for top in ["/srv", "$W", "//?/$W", "//./$W", "//?/UNC/localhost/c\\$$S"] {
        // 관리용 공유는 C 드라이브일 때만 본다.
        if top.contains("UNC") && !root.0.to_string_lossy().starts_with("C:") {
            continue;
        }
        for command in [
            "cat \"T/priv/s\"",
            "cat < \"T/priv/s\"",
            "echo x > \"T/priv/s\"",
            "echo x | tee \"T/priv/new\" > /dev/null",
            "rm -f \"T/priv/s\"",
            "mv \"T/priv/s\" open/",
            "chmod 777 \"T/priv/s\"",
            "cat \"T/own\"",
        ] {
            let command = command.replace('T', top);
            assert_eq!(root.run(1000, &command), DENIED, "{command}");
        }
        let command = "cat \"T/pub\"; [ -r \"T/priv/s\" ] || echo no; echo n > \"T/open/n\"; cat open/n; rm \"T/open/n\"";
        let command = command.replace('T', top);
        assert_eq!(root.run(1000, &command), "pub|no|n", "{command}");
    }
    assert_eq!(root.run(1000, "cat \"$W/own::\\$DATA\""), DENIED);
    assert_eq!(root.run(1000, "cat \"$W/priv./s\""), DENIED);
    assert_eq!(root.run(0, "cat \"//?/$W/priv/s\" own"), "secret|own");
}

#[test]
fn links_and_files_of_others_in_a_shared_folder_are_left_alone() {
    let root = Root::new("planted");
    for command in [
        "cat sticky/foreign",
        "cat < sticky/foreign",
        "echo x > sticky/foreign",
        "echo x | tee sticky/reg > /dev/null",
    ] {
        assert_eq!(root.run(1000, command), DENIED, "{command}");
    }
    // `root`도 따라가지 않는다. 링크의 주인은 따라간다.
    assert_eq!(root.run(0, "cat sticky/foreign"), DENIED);
    assert_eq!(root.run(1500, "cat sticky/foreign"), "t");
    // 폴더 주인의 링크, 읽기, 링크 자체를 보는 것, 만들지 않고 여는 `cp`는 된다.
    let allowed = "cat sticky/roots sticky/reg; [ -L sticky/foreign ] && echo link; cp pub sticky/reg; cat target sticky/reg";
    assert_eq!(root.run(1000, allowed), "t|theirs|link|t|pub");
}

#[test]
fn a_redirection_does_not_reuse_a_file_of_another_user() {
    let root = Root::new("reused");
    for command in ["echo x > sticky/reg", "echo x >> sticky/reg"] {
        assert_eq!(root.run(1000, command), DENIED, "{command}");
        assert_eq!(root.run(0, command), DENIED, "{command}");
    }
    let mine = "cat sticky/reg; echo a > sticky/mine; echo b >> sticky/mine; cat sticky/mine; rm sticky/mine";
    assert_eq!(root.run(1000, mine), "theirs|a|b");
}

#[test]
fn a_link_is_made_where_a_file_can_be_made() {
    let root = Root::new("links");
    let script = "ln -s ../pub open/l && cat open/l; ln -s pub l; mkdir d; ln target open/hard && cat open/hard";
    assert_eq!(root.run(1000, script), format!("pub|{DENIED}|{DENIED}|t"));
}
