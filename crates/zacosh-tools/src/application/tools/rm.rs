//! `rm`: 파일과 디렉터리를 지운다.

use std::io;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use super::transfer;
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Parsed, Spec};
use crate::domain::path::{base_name, is_root, join, normalize};
use crate::domain::port::{Kind, Metadata};

pub(crate) const TOOL: Tool = Tool {
    name: "rm",
    run,
    help: "\
Usage: rm [OPTION]... [FILE]...
Remove (unlink) the FILE(s).

  -f, --force           ignore nonexistent files and arguments, never prompt
  -i                    prompt before every removal
  -I                    prompt once before removing more than three files, or
                          when removing recursively
      --interactive[=WHEN]  prompt according to WHEN: never, once (-I), or
                          always (-i); without WHEN, prompt always
      --no-preserve-root  do not treat '/' specially
      --preserve-root   do not remove '/', a drive root or a folder of the system
                          such as /c/Windows or /c/Users, nor a file in one
                          (default)
  -r, -R, --recursive   remove directories and their contents recursively
  -d, --dir             remove empty directories
  -v, --verbose         explain what is being done
      --help            display this help and exit
      --version         output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("f", "force"),
    Spec::short("i"),
    Spec::short("I"),
    Spec::long("interactive").optional(),
    Spec::long("no-preserve-root"),
    Spec::long("preserve-root").optional(),
    Spec::long("one-file-system"),
    Spec::new("r", "recursive"),
    Spec::short("R"),
    Spec::new("d", "dir"),
    Spec::new("v", "verbose"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ask {
    Never,
    Once,
    Always,
}

struct Options {
    force: bool,
    ask: Ask,
    recursive: bool,
    empty_directories: bool,
    verbose: bool,
    preserve_root: bool,
}

fn options(parsed: &Parsed) -> Result<Options, String> {
    let mut options = Options {
        force: false,
        ask: Ask::Never,
        recursive: false,
        empty_directories: false,
        verbose: false,
        preserve_root: true,
    };
    // 뒤에 온 것이 앞의 것을 덮는다: `-f` 뒤의 `-i`는 묻고, `-i` 뒤의 `-f`는 묻지 않는다.
    for (key, value) in &parsed.options {
        match (*key, value.as_deref()) {
            ("force", _) => (options.force, options.ask) = (true, Ask::Never),
            ("i", _) | ("interactive", None | Some("always" | "yes")) => {
                (options.force, options.ask) = (false, Ask::Always);
            }
            ("I", _) | ("interactive", Some("once")) => {
                (options.force, options.ask) = (false, Ask::Once);
            }
            ("interactive", Some("never" | "no" | "none")) => options.ask = Ask::Never,
            ("interactive", Some(other)) => {
                return Err(format!("invalid argument '{other}' for '--interactive'"));
            }
            ("recursive" | "R", _) => options.recursive = true,
            ("dir", _) => options.empty_directories = true,
            ("verbose", _) => options.verbose = true,
            ("no-preserve-root", _) => options.preserve_root = false,
            _ => {}
        }
    }
    Ok(options)
}

fn describe_kind(metadata: &Metadata) -> &'static str {
    match metadata.kind {
        Kind::Directory => "directory",
        Kind::Link => "symbolic link",
        Kind::Character => "character special file",
        Kind::Pipe => "fifo",
        Kind::Socket => "socket",
        Kind::File if metadata.size == 0 => "regular empty file",
        Kind::File => "regular file",
    }
}

/// 하나를 지운다. 성공했으면 `true`다. 실패는 알리고 `false`를 돌려준다.
fn remove(context: &mut ToolContext<'_>, options: &Options, name: &str) -> io::Result<bool> {
    context.check()?;
    let path = context.resolve(name);
    let metadata = match context.files.link_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if options.force && error.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(error) => {
            context.error(format_args!("cannot remove '{name}': {}", describe(&error)));
            return Ok(false);
        }
    };
    let kind = describe_kind(&metadata);
    if metadata.is_directory() && !options.recursive && !options.empty_directories {
        context.error(format_args!("cannot remove '{name}': Is a directory"));
        return Ok(false);
    }
    // `-r` 없이 적은 것 하나도 시스템 폴더의 것이면 지우지 않는다. `-r`은 들어서기 전에 가렸다.
    if !options.recursive
        && options.preserve_root
        && transfer::refuses_one(context, format_args!("cannot remove '{name}'"), name)
    {
        return Ok(false);
    }
    if metadata.is_directory() {
        let mut complete = true;
        if options.recursive {
            let mut entries = match context.files.read_directory(&path) {
                Ok(entries) => entries,
                Err(error) => {
                    context.error(format_args!("cannot remove '{name}': {}", describe(&error)));
                    return Ok(false);
                }
            };
            if !entries.is_empty()
                && options.ask == Ask::Always
                && !context.confirm(format_args!("descend into directory '{name}'?"))?
            {
                return Ok(true);
            }
            entries.sort_by(|a, b| a.name.cmp(&b.name));
            for entry in entries {
                let name = &join(name, &entry.name);
                // 물을 것이 없는 파일은 무엇인지 다시 열어 보지 않고 지운다.
                let silent = entry.is_file
                    && options.ask == Ask::Never
                    && (options.force
                        || !context.stdin_terminal
                        || transfer::closed_to_write(context, &context.resolve(name)).is_none());
                complete &= if silent {
                    context.check()?;
                    unlink(context, options, name, false)?
                } else {
                    remove(context, options, name)?
                };
            }
        }
        if !complete {
            return Ok(false);
        }
        if options.ask == Ask::Always
            && !context.confirm(format_args!("remove {kind} '{name}'?"))?
        {
            return Ok(true);
        }
        return match context.files.remove_directory(&path) {
            Ok(()) => {
                if options.verbose {
                    writeln!(context.stdout, "removed directory '{name}'")?;
                }
                Ok(true)
            }
            Err(error) => {
                context.error(format_args!("cannot remove '{name}': {}", describe(&error)));
                Ok(false)
            }
        };
    }

    // 쓸 수 없는 파일은 터미널에서는 물어보고, 아니면 그냥 지운다. Windows에서 읽기 전용으로 둔 것은 `root`에게도 묻는다.
    let question = if options.ask == Ask::Always {
        Some(format!("remove {kind} '{name}'?"))
    } else if !options.force
        && context.stdin_terminal
        && (metadata.readonly && !metadata.is_link()
            || transfer::write_protected(context, &path, &metadata).is_some())
    {
        Some(format!("remove write-protected {kind} '{name}'?"))
    } else {
        None
    };
    if let Some(question) = question
        && !context.confirm(format_args!("{question}"))?
    {
        return Ok(true);
    }
    unlink(
        context,
        options,
        name,
        metadata.is_link() && metadata.directory_link,
    )
}

/// 디렉터리가 아닌 것 하나를 묻지 않고 지운다. `directory_link`는 디렉터리로 가는 링크인가이다.
fn unlink(
    context: &mut ToolContext<'_>,
    options: &Options,
    name: &str,
    directory_link: bool,
) -> io::Result<bool> {
    let path = context.resolve(name);
    let result = if directory_link {
        context.files.remove_directory(&path)
    } else {
        context.files.remove_file(&path)
    };
    match result {
        Ok(()) => {
            if options.verbose {
                writeln!(context.stdout, "removed '{name}'")?;
            }
            Ok(true)
        }
        // 그사이에 다른 프로그램이 지웠다.
        Err(error) if options.force && error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => {
            context.error(format_args!("cannot remove '{name}': {}", describe(&error)));
            Ok(false)
        }
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let options = match options(&parsed) {
        Ok(options) => options,
        Err(message) => return Ok(context.usage_error(format_args!("{message}"))),
    };
    if parsed.operands.is_empty() {
        return Ok(if options.force {
            ExitStatus::SUCCESS
        } else {
            context.usage_error(format_args!("missing operand"))
        });
    }
    let count = parsed.operands.len();
    if options.ask == Ask::Once && (options.recursive || count > 3) {
        let noun = if count == 1 { "argument" } else { "arguments" };
        let how = if options.recursive {
            " recursively"
        } else {
            ""
        };
        if !context.confirm(format_args!("remove {count} {noun}{how}?"))? {
            return Ok(ExitStatus::SUCCESS);
        }
    }
    if options.recursive || count > 1 {
        context.files.stay();
    }
    let mut status = ExitStatus::SUCCESS;
    for name in &parsed.operands {
        let base = base_name(name);
        if base == "." || base == ".." {
            context.error(format_args!(
                "refusing to remove '.' or '..' directory: skipping '{name}'"
            ));
            status = FAILURE;
            continue;
        }
        let path = context.resolve(name);
        // 링크는 링크만 지우므로 어디를 가리키든 괜찮다.
        if options.recursive
            && options.preserve_root
            && transfer::refuses_whole(context, name, false)
        {
            status = FAILURE;
            continue;
        }
        if options.recursive && options.preserve_root && is_root(&normalize(&path)) {
            context.error(format_args!(
                "it is dangerous to operate recursively on '{name}'"
            ));
            context.error(format_args!(
                "use --no-preserve-root to override this failsafe"
            ));
            status = FAILURE;
            continue;
        }
        if !remove(context, &options, name)? {
            status = FAILURE;
        }
    }
    Ok(status)
}

#[cfg(test)]
mod tests {
    use std::io::{self, Read, Write};
    use std::sync::Mutex;
    use std::time::SystemTime;

    use zacosh_kernel::domain::protected::Guard;

    use crate::application::{Standard, find, run};
    use crate::domain::path::normalize;
    use crate::domain::port::{Create, Entry, Files, Kind, Metadata, System, Unavailable};

    /// 무엇이든 있는 디렉터리라고 답하고, 지우라는 요청을 받아 적기만 하는 파일 시스템.
    #[derive(Default)]
    struct Recorder {
        removed: Mutex<Vec<String>>,
    }

    impl Recorder {
        fn note(&self, path: &str) -> io::Result<()> {
            self.removed.lock().unwrap().push(path.to_string());
            Ok(())
        }
    }

    impl Files for Recorder {
        fn metadata(&self, path: &str) -> io::Result<Metadata> {
            self.link_metadata(path)
        }
        fn link_metadata(&self, path: &str) -> io::Result<Metadata> {
            Ok(Metadata {
                kind: if path.ends_with(".txt") {
                    Kind::File
                } else {
                    Kind::Directory
                },
                size: 0,
                room: 0,
                marks: None,
                modified: SystemTime::UNIX_EPOCH,
                accessed: SystemTime::UNIX_EPOCH,
                created: SystemTime::UNIX_EPOCH,
                readonly: false,
                directory_link: false,
            })
        }
        fn open(&self, path: &str) -> io::Result<Box<dyn Read>> {
            Unavailable.open(path)
        }
        fn create(&self, path: &str, how: Create) -> io::Result<Box<dyn Write>> {
            Unavailable.create(path, how)
        }
        fn read_directory(&self, path: &str) -> io::Result<Vec<Entry>> {
            let names: &[&str] = match path {
                "C:/work" => &["a.txt", "kept", "own", "plain"],
                "C:/work/own" => &["b.txt", "me"],
                "C:/work/own/me" | "C:/work/kept" | "C:/work/plain" => &["c.txt"],
                _ => &[],
            };
            let entry = |name: &&str| Entry {
                name: name.to_string(),
                is_file: false,
            };
            Ok(names.iter().map(entry).collect())
        }
        fn create_directory(&self, path: &str) -> io::Result<()> {
            Unavailable.create_directory(path)
        }
        fn remove_file(&self, path: &str) -> io::Result<()> {
            self.note(path)
        }
        fn remove_directory(&self, path: &str) -> io::Result<()> {
            self.note(path)
        }
        fn rename(&self, from: &str, to: &str) -> io::Result<()> {
            self.note(&format!("{from} -> {to}"))
        }
        fn copy_file(&self, from: &str, to: &str) -> io::Result<u64> {
            Unavailable.copy_file(from, to)
        }
        fn hard_link(&self, original: &str, link: &str) -> io::Result<()> {
            Unavailable.hard_link(original, link)
        }
        fn symbolic_link(&self, target: &str, link: &str, directory: bool) -> io::Result<()> {
            Unavailable.symbolic_link(target, link, directory)
        }
        fn read_link(&self, path: &str) -> io::Result<String> {
            Unavailable.read_link(path)
        }
        fn set_times(
            &self,
            path: &str,
            accessed: Option<SystemTime>,
            modified: Option<SystemTime>,
        ) -> io::Result<()> {
            Unavailable.set_times(path, accessed, modified)
        }
        fn set_readonly(&self, path: &str, readonly: bool) -> io::Result<()> {
            Unavailable.set_readonly(path, readonly)
        }
        fn canonical(&self, path: &str) -> io::Result<String> {
            Unavailable.canonical(path)
        }
        fn same_file(&self, _: &str, _: &str, _: [bool; 2]) -> bool {
            false
        }
        /// `C:/work/kept`은 안까지, `C:/work/own/me`는 자신만 지킬 폴더다. `C:/work/way`는 지킬 폴더로 가는 링크다.
        fn guard(&self, path: &str, follow: bool) -> Guard {
            let path = normalize(path);
            match path.as_str() {
                "C:/work/own" => Guard::Above,
                "C:/work/own/me" => Guard::Itself,
                "C:/work/way" if follow => Guard::Within,
                _ if path.starts_with("C:/work/kept") => Guard::Within,
                _ => Guard::Free,
            }
        }
    }

    fn rm(arguments: &[&str]) -> (u8, Vec<String>, String) {
        tool("rm", arguments)
    }

    /// 도구를 `C:/work/dir`에서 실행하고 (종료 상태, 지우려 한 경로들, 표준 오류)를 돌려준다.
    fn tool(name: &str, arguments: &[&str]) -> (u8, Vec<String>, String) {
        let recorder = Recorder::default();
        let arguments: Vec<String> = arguments.iter().map(|a| a.to_string()).collect();
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let status = run(
            find(name).unwrap(),
            &arguments,
            Standard {
                stdin: &mut io::empty(),
                stdout: &mut stdout,
                stderr: &mut stderr,
                stdin_terminal: false,
                stdout_terminal: false,
                stdin_size: &|| None,
                touch_stdout: &|_, _| Ok(()),
                descriptors: &crate::domain::port::NoDescriptors,
                interrupted: &|| false,
                commands: &Unavailable,
            },
            System {
                files: &recorder,
                ..System::UNAVAILABLE
            },
            "C:/work/dir",
            // 드라이브의 뿌리는 `root`만 지울 수 있다.
            &[("ZACOSH_EUID".to_string(), "0".to_string())],
        );
        let removed = recorder.removed.lock().unwrap().clone();
        (status.code(), removed, String::from_utf8(stderr).unwrap())
    }

    #[test]
    fn roots_are_never_removed_recursively() {
        for root in [
            "/",
            "C:/",
            "C:\\",
            "c:",
            "//",
            "/.",
            "C:/work/..",
            "../..",
            "D:/x/..",
        ] {
            let (status, removed, stderr) = rm(&["-rf", root]);
            assert_eq!(status, 1, "{root}");
            assert!(removed.is_empty(), "{root}: tried to remove {removed:?}");
            assert!(
                stderr.contains("dangerous") || stderr.contains("refusing"),
                "{root}: {stderr}"
            );
        }
    }

    #[test]
    fn protected_folders_are_never_removed_recursively() {
        // 쉘이 `kept/*`를 펼쳐 하나씩 넘긴 것도 막는다.
        for name in [
            "../kept",
            "../kept/a",
            "../kept/a/b.txt",
            "../own",
            "../own/me",
        ] {
            let (status, removed, stderr) = rm(&["-rf", name, "x"]);
            assert_eq!(status, 1, "{name}");
            assert_eq!(removed, ["C:/work/dir/x"], "{name}");
            assert!(stderr.contains("dangerous"), "{name}: {stderr}");
        }
        let (status, removed, _) = rm(&["-r", "../own/me/x"]);
        assert_eq!(
            (status, removed),
            (0, vec!["C:/work/dir/../own/me/x".to_string()])
        );
        let (_, removed, _) = rm(&["-rf", "--no-preserve-root", "../kept/a"]);
        assert_eq!(removed, ["C:/work/dir/../kept/a"]);
    }

    /// 링크를 지나 적은 `.`은 그 폴더다. 링크만 보고 괜찮다고 하지 않는다.
    #[test]
    fn a_dot_behind_a_link_does_not_get_past_the_protection() {
        for (tool_name, arguments) in [
            ("chown", &["-R", "1234", "../way/."][..]),
            ("chown", &["-Rh", "1234", "../way/."]),
            ("chown", &["-R", "1234", "../way/x/.."]),
            ("chgrp", &["-R", "1234", "../way/."]),
            ("chmod", &["-R", "700", "../way/."]),
        ] {
            let (status, _, stderr) = tool(tool_name, arguments);
            assert_eq!(status, 1, "{tool_name} {arguments:?}");
            assert!(
                stderr.contains("dangerous"),
                "{tool_name} {arguments:?}: {stderr}"
            );
        }
    }

    #[test]
    fn a_single_file_of_a_system_folder_is_kept() {
        for (tool_name, arguments) in [
            ("rm", &["../kept/c.txt"][..]),
            ("rm", &["-f", "../kept/c.txt", "../kept/d.txt"]),
            ("rm", &["-d", "../kept/empty"]),
            ("find", &["../kept/c.txt", "-exec", "rm", "-f", "{}", ";"]),
        ] {
            let (_, removed, stderr) = tool(tool_name, arguments);
            assert!(removed.is_empty(), "{arguments:?}: {removed:?}");
            assert!(
                stderr.contains(": Operation not permitted\n")
                    && stderr.contains("use --no-preserve-root to override"),
                "{stderr}"
            );
        }
        let (status, removed, stderr) = rm(&["../kept/c.txt", "../plain/c.txt", "../own/b.txt"]);
        assert_eq!(status, 1);
        assert_eq!(
            removed,
            ["C:/work/dir/../plain/c.txt", "C:/work/dir/../own/b.txt"]
        );
        assert_eq!(
            stderr,
            "rm: cannot remove '../kept/c.txt': Operation not permitted\n\
             rm: '../kept/c.txt' belongs to a system folder; use --no-preserve-root to override this failsafe\n"
        );
        let (status, removed, _) = rm(&["--no-preserve-root", "../kept/c.txt"]);
        assert_eq!(
            (status, removed),
            (0, vec!["C:/work/dir/../kept/c.txt".to_string()])
        );
        // 디렉터리라서 못 지우는 것은 그렇다고 말한다.
        let (_, _, stderr) = rm(&["../kept/a"]);
        assert_eq!(stderr, "rm: cannot remove '../kept/a': Is a directory\n");
    }

    #[test]
    fn mv_keeps_files_of_a_system_folder() {
        // 받아 적는 파일 시스템은 모든 것이 있다고 하므로 대상은 늘 파일이다.
        let (status, moved, stderr) = tool("mv", &["../kept/c.txt", "new.txt"]);
        assert_eq!((status, moved.len()), (1, 0));
        assert!(
            stderr.starts_with(
                "mv: cannot move '../kept/c.txt' to 'new.txt': Operation not permitted\n"
            ) && stderr.contains("use --no-preserve-root to override"),
            "{stderr}"
        );
        let (status, moved, _) = tool("mv", &["--no-preserve-root", "../kept/c.txt", "new.txt"]);
        assert_eq!((status, moved.len()), (0, 1));
        // 옮겨 놓는 것은 막지 않는다.
        let (status, moved, _) = tool("mv", &["a.txt", "../kept/c.txt"]);
        assert_eq!((status, moved.len()), (0, 1));
        // 폴더는 그 옵션으로도 옮기지 않는다.
        let (status, moved, _) = tool("mv", &["--no-preserve-root", "-T", "../kept/a", "new"]);
        assert_eq!((status, moved.len()), (1, 0));
    }

    #[test]
    fn install_replaces_nothing_in_a_system_folder() {
        for arguments in [
            &["a.txt", "../kept/c.txt"][..],
            &["-b", "a.txt", "../kept/c.txt"],
            &["--backup=t", "a.txt", "../kept/c.txt"],
            &["-T", "a.txt", "../kept/c.txt"],
            &["-t", "../kept", "c.txt"],
            &["-D", "a.txt", "../kept/c.txt"],
        ] {
            let (status, changed, stderr) = tool("install", arguments);
            assert_eq!(
                (status, changed.len()),
                (1, 0),
                "{arguments:?}: {changed:?}"
            );
            assert_eq!(stderr.lines().count(), 2, "{arguments:?}: {stderr}");
            assert!(
                stderr.starts_with(
                    "install: cannot replace '../kept/c.txt': Operation not permitted\n"
                ),
                "{arguments:?}: {stderr}"
            );
        }
        // 다른 폴더의 것이면 그런 말을 하지 않는다. 받아 적는 파일 시스템에서는 원본을 읽을 수 없어 대상은 그대로다.
        let (_, changed, stderr) = tool("install", &["a.txt", "../plain/c.txt"]);
        assert_eq!(changed.len(), 0);
        assert!(
            stderr.starts_with("install: cannot open 'a.txt' for reading: "),
            "{stderr}"
        );
    }

    #[test]
    fn find_deletes_around_protected_folders() {
        // 위에서 시작하면 지킬 폴더에 들어가지 않고, 폴더마다 한 번 알린다.
        let (status, removed, stderr) = tool("find", &["C:/work", "-name", "*.txt", "-delete"]);
        assert_eq!(status, 1);
        assert_eq!(
            removed,
            ["C:/work/a.txt", "C:/work/own/b.txt", "C:/work/plain/c.txt"]
        );
        assert_eq!(
            stderr.lines().collect::<Vec<_>>(),
            [
                "find: cannot delete 'C:/work/kept': Operation not permitted",
                "find: 'C:/work/kept' is a system folder, inside one or above one",
                "find: cannot delete 'C:/work/own/me': Operation not permitted",
                "find: 'C:/work/own/me' is a system folder, inside one or above one",
            ]
        );
        // 자신만 지킬 폴더에서 시작하면 그 안의 것은 지운다. 자신은 남는다.
        let (status, removed, _) = tool("find", &["C:/work/own/me", "-delete"]);
        assert_eq!(status, 1);
        assert_eq!(removed, ["C:/work/own/me/c.txt"]);
        // 안까지 지킬 폴더는 거기서 시작해도, 들어가지 말라고 해도 지우지 않는다.
        for arguments in [
            &["C:/work/kept", "-delete"][..],
            &["C:/work/kept", "-maxdepth", "0", "-delete"],
            &["C:/work/kept/c.txt", "-delete"],
        ] {
            let (status, removed, stderr) = tool("find", arguments);
            assert_eq!((status, removed.len()), (1, 0), "{arguments:?}");
            assert_eq!(stderr.lines().count(), 2, "{stderr}");
        }
        // 지우지 않는 `find`는 아무것도 묻지 않는다.
        let (status, _, stderr) = tool("find", &["C:/work", "-name", "c.txt"]);
        assert_eq!((status, stderr.as_str()), (0, ""));
    }

    #[test]
    fn dot_and_dot_dot_are_refused() {
        for name in [".", "..", "./", "../", "sub/.", "sub/..", "./.", r"sub\.."] {
            let (status, removed, stderr) = rm(&["-rf", name]);
            assert_eq!(status, 1, "{name}");
            assert!(removed.is_empty(), "{name}: tried to remove {removed:?}");
            assert!(
                stderr.starts_with("rm: refusing to remove '.' or '..' directory"),
                "{name}: {stderr}"
            );
        }
    }

    #[test]
    fn the_root_can_be_named_only_with_the_override() {
        // 안전장치를 끄면 요청이 파일 시스템까지 간다. 여기서는 받아 적기만 한다.
        let (_, removed, _) = rm(&["-rf", "--no-preserve-root", "/"]);
        assert_eq!(removed, ["C:/"]);
    }

    #[test]
    fn ordinary_names_are_removed_under_the_current_directory() {
        let (status, removed, stderr) = rm(&["-r", "build", "sub/out"]);
        assert_eq!((status, stderr.as_str()), (0, ""));
        assert_eq!(removed, ["C:/work/dir/build", "C:/work/dir/sub/out"]);
        let (status, removed, _) = rm(&["build"]);
        assert_eq!(status, 1, "디렉터리는 -r 없이 지우지 않는다");
        assert!(removed.is_empty());
    }
}
