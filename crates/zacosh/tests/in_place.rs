//! 파일을 바꿔 놓고 지우는 일을 `zacosh.exe`로 확인한다: `sed -i`가 원본의 주인과 권한을 지키는지, 읽기 전용 파일도 디렉터리의 권한대로 바뀌는지.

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

/// `f`는 `chmod`로 쓰기를 막은 파일이다. Windows의 읽기 전용 속성도 걸린다.
const READ_ONLY: &str = "rm -rf f g h; echo a > f; echo b > g; chmod 444 f";

#[test]
fn a_read_only_file_is_replaced_and_removed() {
    let folder = Folder::new("read-only");
    folder.run(0, "chmod 777 .");
    for user in [0, 1000] {
        for (script, left) in [
            ("mv g f; echo $?; cat f", "0|b"),
            ("sed -i s/a/b/ f; echo $?; cat f; stat -c %a f", "0|b|444"),
            ("cp -f g f; echo $?; cat f", "0|b"),
            ("ln -f g f; echo $?; cat f", "0|b"),
            ("rm -f f; echo $?; ls", "0|g"),
            // 같은 파일의 다른 이름은 그대로 막혀 있다.
            (
                "ln f h; mv g f; echo $?; cat f h; stat -c %a h",
                "0|b|a|444",
            ),
            ("ln f h; rm -f f; echo $?; stat -c %a h", "0|444"),
        ] {
            let script = format!("{READ_ONLY}; {script}");
            assert_eq!(folder.run(user, &script), left, "{user}: {script}");
        }
    }
}

#[test]
fn a_file_only_windows_made_read_only_is_replaced_too() {
    let folder = Folder::new("attribute");
    folder.run(0, "chown 1000 .");
    let file = folder.0.join("work/f");
    for script in [
        "echo b > g; mv g f",
        "sed -i s/a/b/ f",
        "echo b > g; cp -f g f",
    ] {
        std::fs::write(&file, "a\n").unwrap();
        let mut permissions = std::fs::metadata(&file).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&file, permissions).unwrap();
        let script = format!("{script}; echo $?; cat f; rm -f f g; ls");
        assert_eq!(folder.run(1000, &script), "0|b", "{script}");
    }
}

#[test]
fn the_folder_decides_who_replaces_a_file() {
    let folder = Folder::new("denied");
    let made = folder.run(
        0,
        "mkdir -m 755 closed; mkdir sticky; chmod 1777 sticky
for d in closed sticky; do for m in 444 666; do echo a > $d/f$m; chmod $m $d/f$m; done; done
chmod 777 .; echo b > g; chmod 666 g",
    );
    assert_eq!(made, "");
    for file in ["closed/f444", "closed/f666", "sticky/f444", "sticky/f666"] {
        for script in ["mv g", "rm -f", "ln -f g", "sed -i s/a/b/"] {
            let output = folder.run(1000, &format!("{script} {file}; echo $?"));
            assert!(
                !output.ends_with("|0") && output != "0",
                "{script} {file}: {output}"
            );
            // 거절된 뒤에도 내용과 권한이 그대로이고, 임시 파일도 남지 않는다.
            let mode = &file[file.len() - 3..];
            let directory = &file[..file.len() - 5];
            let check = format!("cat {file} g; stat -c %a {file}; ls {directory}");
            assert_eq!(
                folder.run(0, &check),
                format!("a|b|{mode}|f444|f666"),
                "{script} {file}"
            );
        }
    }
}

#[test]
fn a_file_that_cannot_be_replaced_stays_read_only() {
    use std::os::windows::fs::OpenOptionsExt;
    let folder = Folder::new("busy");
    for script in ["mv g f", "ln -f g f", "rm -f f"] {
        folder.run(0, READ_ONLY);
        // 지우기를 허락하지 않고 연 파일은 Windows가 덮거나 지우지 못하게 한다.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(folder.0.join("work/f"))
            .unwrap();
        let output = folder.run(0, &format!("{script}; echo $?"));
        assert!(output.ends_with("|1"), "{script}: {output}");
        let found = held.metadata().unwrap();
        assert!(found.permissions().readonly(), "{script}");
    }
}

#[test]
fn visudo_saves_a_read_only_file() {
    let folder = Folder::new("visudo");
    let script = "echo 'root ALL=(ALL) ALL' > s; chmod 440 s
EDITOR='sed -i 1p' visudo -f /work/s; echo $?; s s; cat s
EDITOR='sed -i s/ALL.*//' visudo -f /work/s > /dev/null 2>&1; echo $?; cat s; ls";
    let rule = "root ALL=(ALL) ALL";
    assert_eq!(
        folder.run(0, script),
        format!("0|440 0:0|{rule}|{rule}|1|{rule}|{rule}|s")
    );
}

/// 진짜 Linux 프로그램이 있어야 한다. `ZACOSH_ROOT`에 파이썬이 없으면 건너뛴다.
#[test]
fn linux_programs_replace_read_only_files_as_the_folder_allows() {
    let Some(root) = std::env::var_os("ZACOSH_ROOT").map(PathBuf::from) else {
        return;
    };
    if !root.join("usr/bin/python3").exists() {
        return;
    }
    let program = r"
import ctypes, errno, os, subprocess, sys, tempfile
libc = ctypes.CDLL(None, use_errno=True)
drive, rest = os.environ['SHELL_UNDER_TEST'].split(':', 1)
shell = '/' + drive.lower() + rest.replace('\\', '/')
top = tempfile.mkdtemp(); os.chmod(top, 0o755); os.chdir(top)
def exchange(a, b):
    if libc.renameat2(-100, a.encode(), -100, b.encode(), 2): raise OSError(ctypes.get_errno(), '')
def attempt(call, *names):
    try: call(*names); return 'ok'
    except OSError as e: return errno.errorcode[e.errno]
def make(folder):
    # 쉘의 chmod는 Windows의 읽기 전용 속성까지 건다.
    subprocess.run([shell, '-c', 'cd %s; rm -f *; echo a > a; echo b > b; chmod 444 a b' % folder], check=True)
def all(folder):
    out = []
    for call, names in ((os.rename, 'ba'), (exchange, 'ab'), (os.unlink, 'a')):
        if os.getuid() == 0: make(folder)
        out.append(attempt(call, *[folder + '/' + n for n in names]))
        left = [n + '=' + open(folder + '/' + n).read().strip() for n in sorted(os.listdir(folder))]
        out.append(' '.join(left))
    return out
for folder, mode in (('open', 0o777), ('closed', 0o755), ('sticky', 0o1777)):
    os.mkdir(folder); os.chmod(folder, mode); make(folder)
print(all('open'))
make('closed'); make('sticky'); sys.stdout.flush()
if os.fork() == 0:
    os.setgid(1000); os.setuid(1000)
    print(all('closed')); print(all('sticky')); sys.stdout.flush(); os._exit(0)
os.wait(); os.chdir('/'); subprocess.run([shell, '-c', 'rm -rf ' + top])
";
    let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
        .args(["-c", "exec /usr/bin/python3 -c \"$PROGRAM\" 2>&1"])
        .env("ZACOSH_ROOT", &root)
        .env("ZACOSH_EUID", "0")
        .env("PROGRAM", program)
        // 빌드 폴더에는 도구 폴더가 없어서 `/bin/sh`가 없다.
        .env("SHELL_UNDER_TEST", env!("CARGO_BIN_EXE_zacosh"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).replace('\r', ""),
        "['ok', 'a=b', 'ok', 'a=b b=a', 'ok', 'b=b']
['EACCES', 'a=a b=b', 'EACCES', 'a=a b=b', 'EACCES', 'a=a b=b']
['EPERM', 'a=a b=b', 'EPERM', 'a=a b=b', 'EPERM', 'a=a b=b']
"
    );
}

#[test]
fn a_file_is_not_emptied_by_its_other_name() {
    let folder = Folder::new("names");
    // `l`은 `a`로 가는 링크, `b`와 `d/a`는 `a`의 다른 이름이다.
    let case = |command: &str| {
        folder.run(
            0,
            &format!(
                "mkdir d; printf 'X\\n' > a; ln a b; ln a d/a; ln -s a l; {command}; echo $?; cat a b d/a; cd /work; rm -r a b d l"
            ),
        )
    };
    let same = |source: &str, target: &str| {
        format!("cp: '{source}' and '{target}' are the same file|1|X|X|X")
    };
    for options in ["", "-f", "-p", "-r", "-a", "-u", "-L"] {
        assert_eq!(case(&format!("cp {options} a b")), same("a", "b"));
        assert_eq!(case(&format!("cp {options} a d")), same("a", "d/a"));
    }
    assert_eq!(case("cp l b"), same("l", "b"));
    assert_eq!(case("cp a l"), same("a", "l"));
    assert_eq!(case("cp -r d/. ."), same("d/./a", "././a"));
    assert_eq!(case("cp /dev/stdin b < a"), same("/dev/stdin", "b"));
    assert_eq!(case("cp -l a b"), "0|X|X|X");
    assert_eq!(case("cp -n a b"), "0|X|X|X");
    assert_eq!(case("mv a b"), "mv: 'a' and 'b' are the same file|1|X|X|X");
    assert_eq!(case("ln -f a b"), "0|X|X|X");
    assert_eq!(case("sort -o b a"), "0|X|X|X");
    // 읽는 파일에 읽은 것을 덧붙이면 끝나지 않는다.
    for name in ["a", "b", "l"] {
        assert_eq!(
            case(&format!("cat {name} >> b")),
            format!("cat: {name}: input file is output file|1|X|X|X")
        );
    }
    assert_eq!(
        case("grep X a >> b"),
        "grep: a: input file is also the output|2|X|X|X"
    );
    assert_eq!(
        case("find . -samefile a | sort | tr '\\n' ' '; echo"),
        "./a ./b ./d/a |0|X|X|X"
    );
    assert_eq!(
        case("find -L . -samefile a | sort | tr '\\n' ' '; echo"),
        "./a ./b ./d/a ./l |0|X|X|X"
    );
}

/// `cp -f`는 대상에 쓰지 못할 때만 그것을 지운다. 원본을 읽지 못한 것이면 대상이 그대로 남는다.
#[test]
fn a_forced_copy_keeps_the_target_when_the_source_cannot_be_read() {
    let folder = Folder::new("forced");
    folder.run(0, "chmod 777 .");
    assert_eq!(
        folder.run(
            1000,
            "echo S > a; echo P > b; chmod 0 a; cp -f a b; echo $?; cat b; chmod 600 a; chmod 400 b; cp a b; echo $?; \
             cat b; cp -f a b; echo $?; cat b"
        ),
        "cp: cannot open 'a' for reading: Permission denied|1|P|\
         cp: cannot create regular file 'b': Permission denied|1|P|0|S"
    );
}

/// 링크를 거쳐도 디렉터리를 자기 안에 복사하지 않는다. 막지 못하면 끝나지 않으므로 그때는 10초 뒤에 그 프로세스만 끝낸다.
#[test]
fn a_directory_is_not_copied_into_itself_through_a_link() {
    let folder = Folder::new("itself");
    folder.run(
        0,
        "mkdir -p s/in/deep other a o; echo X > s/f; ln -s s t; ln -s s/in up; ln -s other away; ln -s ../o a/l",
    );
    let run = |command: &str| {
        let mut shell = Command::new(env!("CARGO_BIN_EXE_zacosh"))
            .args(["-c", &format!("cd /work || exit; {command} 2>&1")])
            .env("ZACOSH_ROOT", &folder.0)
            .env("ZACOSH_EUID", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let start = std::time::Instant::now();
        while shell.try_wait().unwrap().is_none() {
            if start.elapsed().as_secs() >= 10 {
                shell.kill().unwrap();
                shell.wait().unwrap();
                panic!("{command}: it does not end");
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let output = shell.wait_with_output().unwrap();
        (
            String::from_utf8_lossy(&output.stdout)
                .trim_end()
                .to_string(),
            output.status.code(),
        )
    };
    for (command, source, target) in [
        ("cp -r s t", "s", "t/s"),
        ("cp -a s t", "s", "t/s"),
        ("cp -R s t/new", "s", "t/new"),
        ("cp -r -t t s", "s", "t/s"),
        ("cp -r s up", "s", "up/s"),
        ("cp -r s up/deep", "s", "up/deep/s"),
        ("cp -r s/. up", "s/.", "up/."),
        ("cp -rL a o", "a/l", "o/a/l"),
        ("cp -r t/ up", "t/", "up/t"),
        ("cp -r t/ t", "t/", "t/t"),
        ("cp -r t/. up", "t/.", "up/."),
        ("cp -rT s up/", "s", "up/"),
        ("cp -rT t/ up/.", "t/", "up/."),
    ] {
        let said = format!("cp: cannot copy a directory, '{source}', into itself, '{target}'");
        assert_eq!(run(command), (said, Some(1)), "{command}");
    }
    assert_eq!(
        run("mv s up"),
        (
            "mv: cannot move 's' to a subdirectory of itself, 'up/s'".to_string(),
            Some(1)
        )
    );
    // 다른 곳으로 가는 링크와 이름이 비슷한 이웃은 된다.
    for command in ["cp -r s away", "cp -r s s2", "cp -rT s t/../s3"] {
        assert_eq!(run(command), (String::new(), Some(0)), "{command}");
    }
    assert_eq!(
        folder.run(0, "find s other s2 s3 | sort | tr '\\n' ' '"),
        "other other/s other/s/f other/s/in other/s/in/deep s s/f s/in s/in/deep s2 s2/f s2/in s2/in/deep s3 s3/f s3/in s3/in/deep "
    );
}

/// `링크/`와 `링크/.`은 링크가 아니라 그것이 가리키는 디렉터리다. 기대하는 값은 GNU `cp` 8.32의 것이다.
#[test]
fn a_link_with_a_slash_is_the_directory_it_leads_to() {
    let folder = Folder::new("slash");
    folder.run(0, "chmod 777 .");
    const COPIED: &str = "f: X|in/|in/g: Y|l -> f";
    // `to`는 복사한 것이 놓일 곳이다. 지우는 것은 이름을 적은 것뿐이다.
    let case = |user: u32, command: &str, to: &str| {
        folder.run(
            user,
            &format!(
                "mkdir -p s/in real d; echo X > s/f; echo Y > s/in/g; ln -s f s/l; ln -s s link; ln -s real t; \
                 ln -s nowhere dead; ln -s s/f file; {command}; echo $?; find link t -maxdepth 0 -printf '%p -> %l\\n'; \
                 [ -L {to} ] && echo link; cd {to} 2> /dev/null && find . -mindepth 1 \\( -type l -printf '%P -> %l\\n' \
                 -o -type d -printf '%P/\\n' -o -printf '%P: ' -exec cat {{}} \\; \\) | sort; \
                 cd /work; rm -r s real d link t dead file; rm -rf new"
            ),
        )
    };
    for user in [0, 1000] {
        for (command, to) in [
            ("cp -r s/. t", "real"),
            ("cp -a s/. t", "real"),
            ("cp -r s/. t/", "real"),
            ("cp -r s/. -t t", "real"),
            ("cp -rT s t/", "real"),
            ("cp -rT link/ t/", "real"),
            ("cp -r s t/", "real/s"),
            ("cp -r link/ new", "new"),
            ("cp -a link/ new", "new"),
            ("cp -rP link/ new", "new"),
            ("cp -r link/. new", "new"),
            ("cp -r link/ d", "d/link"),
            ("cp -r link/. d", "d"),
            ("cd link; cp -r . ../new; cd ..", "new"),
            ("cp -r link/ file t", "real/link"),
        ] {
            assert_eq!(
                case(user, command, to),
                format!("0|link -> s|t -> real|{COPIED}"),
                "{user}: {command}"
            );
        }
        // 빗금이 없으면 링크를 복사한다.
        assert_eq!(
            case(user, "cp -r link new", "new"),
            format!("0|link -> s|t -> real|link|{COPIED}")
        );
        for (command, said) in [
            (
                "cp -r dead/ new",
                "cannot stat 'dead/': No such file or directory",
            ),
            ("cp -r file/ new", "cannot stat 'file/': Not a directory"),
            (
                "cp s/f dead/",
                "cannot create regular file 'dead/': Not a directory",
            ),
            (
                "cp -rT link/ t",
                "cannot overwrite non-directory 't' with directory 'link/'",
            ),
            (
                "cp -rT file t/",
                "cannot overwrite directory 't/' with non-directory",
            ),
        ] {
            assert_eq!(
                case(
                    user,
                    &format!("{command}; echo $?; ls -d new nowhere 2> /dev/null"),
                    "real"
                ),
                format!("cp: {said}|1|2|link -> s|t -> real"),
                "{user}: {command}"
            );
        }
    }
}

/// 링크를 지나 들어간 디렉터리의 `.`은 링크가 아니라 그 디렉터리다. `이름/.`은 지우지도 옮기지도 못한다.
#[test]
fn a_dot_is_the_directory_and_not_the_link_to_it() {
    let folder = Folder::new("dot");
    folder.run(0, "chmod 777 .");
    let case = |user: u32, command: &str| {
        folder.run(
            user,
            &format!(
                "mkdir -p real/in e; echo X > real/a; echo YY > real/in/b; ln -s real link; ln -s e le; ln -s real/a file; \
                 (cd link; {command}); echo $?; \
                 find . | sort | tr '\\n' ' '; rm -rf real link e le file new; ls"
            ),
        )
    };
    let whole = "./e ./file ./le ./link ./real ./real/a ./real/in ./real/in/b ";
    for user in [0, 1000] {
        for (command, said) in [
            ("find . | sort | tr '\\n' ' '", ". ./a ./in ./in/b 0"),
            ("find . -name b", "./in/b|0"),
            ("ls -l | tail -n +2 | cut -c1", "-|d|0"),
            ("ls -ld . | cut -c1", "d|0"),
            ("du -a . | wc -l", "4|0"),
            (
                "stat -c %F . ../link ../link/.",
                "directory|symbolic link|directory|0",
            ),
            ("[ -L . ]", "1"),
            ("cd in; [ -L .. ]", "1"),
            (
                "cd in; find .. | sort | tr '\\n' ' '; ls -ld .. | cut -c1",
                ".. ../a ../in ../in/b d|0",
            ),
            (
                "cd in; rmdir ..",
                "rmdir: failed to remove '..': Directory not empty|1",
            ),
            (
                "cd ..; stat -c %F file/.",
                "stat: cannot statx 'file/.': Not a directory|1",
            ),
            (
                "cd ..; rmdir le/.",
                "rmdir: failed to remove 'le/.': Invalid argument|1",
            ),
            (
                "cd ../le; rmdir .",
                "rmdir: failed to remove '.': Invalid argument|1",
            ),
            (
                "cd ..; rmdir e/.",
                "rmdir: failed to remove 'e/.': Invalid argument|1",
            ),
            (
                "cd ..; find le/. -delete",
                "find: cannot delete 'le/.': Invalid argument|1",
            ),
            ("cd ../le; find . -delete", "0"),
            (
                "cd ..; mv link/. new",
                "mv: cannot move 'link/.' to 'new': Device or resource busy|1",
            ),
            (
                "cd ..; mv real/. new",
                "mv: cannot move 'real/.' to 'new': Device or resource busy|1",
            ),
        ] {
            assert_eq!(
                case(user, command),
                format!("{said}|. {whole}"),
                "{user}: {command}"
            );
        }
        // `-H`는 명령에 적은 링크만 따라간다. 그 안의 링크는 링크로 남는다.
        for (options, kinds) in [
            ("-rH", "directory|symbolic link"),
            ("-aH", "directory|symbolic link"),
            ("-rHP", "symbolic link"),
            ("-rLH", "directory|symbolic link"),
            ("-rHL", "directory|regular file"),
        ] {
            let found = folder.run(
                user,
                &format!(
                    "mkdir s; echo X > s/f; ln -s f s/l; ln -s s t; cp {options} t new; stat -c %F new; \
                     [ -L new ] || stat -c %F new/l; rm -rf s t new; ls"
                ),
            );
            assert_eq!(found, kinds, "{user}: {options}");
        }
    }
}

/// `.`의 주인과 번호와 시각도 링크가 아니라 디렉터리의 것이다. 홈을 `링크/.`으로 적었어도 그 안의 것을 지우지 않는다.
#[test]
fn a_dot_has_the_owner_and_the_number_of_the_directory() {
    let folder = Folder::new("dot-owner");
    let found = folder.run(
        0,
        "mkdir -p real/in; echo X > real/a; ln -s real link; cd link; chown -R 1234 .; \
         stat -c '%u %n' . ../link ../real a in; chown -h 1235 .; stat -c %u ../link ../real a; \
         [ $(stat -c %i .) = $(stat -c %i ../real) ] && echo same; \
         touch -h -d 2001-01-01 .; stat -c %y ../real | cut -c1-4; cd ..; \
         useradd -M -d /work/link/. dotty; userdel -rf dotty 2> /dev/null; echo $?; ls link; cat real/a",
    );
    assert_eq!(
        found,
        "1234 .|0 ../link|1234 ../real|1234 a|1234 in|0|1235|1234|same|2001|12|a|in|X"
    );
}

/// 대상의 다른 데이터 스트림은 원본의 것과 같아진다. 주인과 권한은 그대로다.
#[test]
fn a_copy_has_the_streams_of_its_source_and_no_others() {
    let folder = Folder::new("streams");
    folder.run(0, "chmod 777 .");
    folder.run(
        1000,
        "echo X > s; echo plain > p; echo old > t; cp t u; chmod 604 t u",
    );
    // `join`은 `s:note`를 드라이브 `S:`의 것으로 본다.
    let path = |name: &str| format!("{}/work/{name}", folder.0.display());
    let mark = ":Zone.Identifier";
    for (name, text) in [
        (format!("s{mark}"), "ZoneId=3"),
        ("s:note".to_string(), "new"),
        ("t:note".to_string(), "a longer old text"),
        ("t:left".to_string(), "old"),
        (format!("u{mark}"), "ZoneId=3"),
    ] {
        std::fs::write(path(&name), text).unwrap();
    }
    assert_eq!(
        folder.run(1000, "cp s t && cp s n && cp p u && s t u; cat t n u"),
        "604 1000:1000|604 1000:1000|X|X|plain"
    );
    let read = |name: String| std::fs::read_to_string(path(&name)).ok();
    for name in ["t", "n"] {
        assert_eq!(read(format!("{name}{mark}")).as_deref(), Some("ZoneId=3"));
        assert_eq!(read(format!("{name}:note")).as_deref(), Some("new"));
    }
    assert_eq!(read("t:left".to_string()), None);
    assert_eq!(read(format!("u{mark}")), None);

    // 다른 프로그램이 잡고 있는 스트림은 옮기지 못한다. 그래도 본문과 나머지는 옮기고, `-f`여도 대상을 지우지 않는다.
    use std::os::windows::fs::OpenOptionsExt;
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(path("s:note"))
        .unwrap();
    assert_eq!(
        folder.run(1000, "cp -f s u; echo $?; s u; cat u"),
        "cp: cannot copy all other data streams of 's' to 'u'; the content itself is copied|1|604 1000:1000|X"
    );
    assert_eq!(read(format!("u{mark}")).as_deref(), Some("ZoneId=3"));
    drop(held);
}

#[test]
fn tools_write_to_devices() {
    let folder = Folder::new("devices");
    let run = |command: &str| {
        folder.run(
            0,
            &format!("echo X > a; ln -sf /dev/null l; {command}; echo $?; find l -printf '%l\\n'"),
        )
    };
    for device in ["/dev/null", "l", "/dev/zero"] {
        for command in [
            format!("cp a {device}"),
            format!("cp -f a {device}"),
            format!("sort -o {device} a"),
            format!("sed -n 'w {device}' a"),
            format!("tee {device} < a > /dev/null"),
            format!("tee -a {device} < a > /dev/null"),
        ] {
            assert_eq!(run(&command), "0|/dev/null", "{command}");
        }
    }
    for device in ["/dev/stdout", "/dev/stderr", "/dev/fd/1"] {
        assert_eq!(run(&format!("cp a {device}")), "X|0|/dev/null", "{device}");
    }
    assert_eq!(
        run("cp a /dev/full"),
        "cp: error writing '/dev/full': No space left on device|1|/dev/null"
    );
    assert_eq!(run("cp /dev/null b; stat -c %s b"), "0|0|/dev/null");
}

/// `ZACOSH_ROOT`에 `..`이나 `.`이 들어 있어도 보통 사용자가 자기 파일을 만들고 지운다.
#[test]
fn a_root_written_in_a_roundabout_way_works() {
    let folder = Folder::new("roundabout");
    assert_eq!(folder.run(0, "chmod 777 ."), "");
    let plain = folder.0.to_string_lossy().into_owned();
    let name = folder.0.file_name().unwrap().to_string_lossy().into_owned();
    for root in [
        format!(r"{plain}\work\.."),
        format!(r"{plain}\..\{name}"),
        format!(r"{plain}\."),
        plain.replace('\\', "/") + "//work/..",
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
            .args([
                "-c",
                "{ cd /work; echo x > f; cp f g; mkdir d; mv g d; cat d/g; rm -r f d; ls; } 2>&1",
            ])
            .env("ZACOSH_ROOT", &root)
            .env("ZACOSH_EUID", "1000")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stdout).replace('\r', "");
        assert_eq!(said, "x\n", "{root}");
    }
}

/// 적힌 주인을 Windows가 보여 주지 않는 것은 `root`의 것으로 본다. 적힌 것이 없는 파일은 그대로 쓴다.
#[test]
fn what_hides_its_owner_is_closed() {
    let folder = Folder::new("hidden");
    let made = folder.run(
        0,
        "chmod 777 .; mkdir shut; echo in > shut/in; chmod 666 shut/in; chmod 700 shut; \
         echo a > f; chmod 600 f",
    );
    assert_eq!(made, "");
    let plain = folder.0.join("work/plain");
    std::fs::write(&plain, "p\n").unwrap();
    let me = std::env::var("USERNAME").unwrap();
    let hide = |name: &str, how: [&str; 2]| {
        let done = Command::new("icacls")
            .arg(folder.0.join("work").join(name))
            .args(how)
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(done.success(), "{name}");
    };
    for name in ["shut", "f"] {
        hide(name, ["/deny", &format!("{me}:(REA)")]);
    }
    let said = folder.run(
        1000,
        "cat shut/in; (echo x >> f); tee f < /dev/null; cat plain",
    );
    let root = folder.run(0, "echo b >> f && echo c > shut/new && echo done");
    for name in ["shut", "f"] {
        hide(name, ["/remove:d", &me]);
    }
    assert_eq!(
        said,
        "cat: shut/in: Permission denied|zacosh: line 2: f: Permission denied|tee: f: Permission denied|p"
    );
    assert_eq!(root, "done");
    assert_eq!(folder.run(0, "cat f shut/new"), "a|b|c");
}
