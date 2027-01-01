//! 실행기가 직접 처리하는 내장 명령: `eval`, `.`, `source`, `command`, `builtin`, `exec`, `type`.
//!
//! 다른 명령을 실행하거나 명령을 찾아야 해서 쉘 상태만으로는 할 수 없는 것들이다.

use std::mem;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::descriptor::Opened;
use zacosh_kernel::domain::vpath;

use super::{Exec, Executor, FAILURE, Lookup, NOT_FOUND};
use crate::application::builtins;
use crate::application::conditional;
use crate::application::context::{Interrupt, print_error, print_output};
use crate::application::run_source::{self, Frame};
use crate::domain::model::CallFrame;
use crate::domain::port::read_to_end;
use crate::domain::service::path;

use crate::application::builtins::KEYWORDS;

/// 명령 이름이 가리키는 것.
enum Kind {
    Alias(String),
    Keyword,
    Function,
    Builtin,
    File(String),
}

impl Executor<'_> {
    /// 이름이 실행기가 직접 처리하는 내장 명령이면 실행한다.
    pub(super) fn run_special(&mut self, arguments: &[String], line: usize) -> Option<Exec> {
        let rest = &arguments[1..];
        Some(match arguments[0].as_str() {
            "eval" => self.eval(rest, line),
            "." | "source" => self.source(&arguments[0], rest, line),
            "command" => self.command(rest, line),
            "builtin" => self.builtin(rest, line),
            "exec" => self.exec(rest, line),
            "type" => self.type_command(rest, line),
            _ => return None,
        })
    }

    /// `eval`: 인자를 이어 붙여 지금 쉘에서 실행한다.
    fn eval(&mut self, arguments: &[String], line: usize) -> Exec {
        let arguments = match arguments {
            [first, rest @ ..] if first == "--" => rest,
            all => all,
        };
        let source = arguments.join(" ");
        let frame = Frame {
            name: self.name,
            syntax_prefix: format!("{}: eval: ", self.name),
            // 안의 명령은 `eval`이 있는 줄에서 실행된 것으로 본다.
            fixed_line: Some(line),
            line_base: line.saturating_sub(1),
        };
        run_source::execute(&source, &frame, self.state, self.host, self.depth)
    }

    /// `.`과 `source`: 파일을 지금 쉘에서 실행한다.
    fn source(&mut self, command: &str, arguments: &[String], line: usize) -> Exec {
        let Some((file, parameters)) = arguments.split_first() else {
            self.report(line, format_args!("{command}: filename argument required"));
            print_error(
                self.state,
                format_args!("{command}: usage: {command} [-p path] filename [arguments]"),
            );
            return Ok(ExitStatus::SHELL_ERROR);
        };
        let directory = self.state.directory().to_string();
        let files = self.host.files;
        // 디렉터리 부분이 없는 이름은 bash처럼 `PATH`에서 먼저 찾고, 없으면 지금 디렉터리에서 찾는다.
        let mut found = path::resolve(&directory, file);
        if !path::has_directory_part(file) {
            let search = self.state.get("PATH").unwrap_or_default().to_string();
            for entry in vpath::split_list(&search)
                .iter()
                .filter(|entry| !entry.is_empty())
            {
                let candidate = path::resolve(&path::resolve(&directory, entry), file);
                if files.is_file(&candidate) {
                    found = candidate;
                    break;
                }
            }
        }
        if files.is_directory(&found) {
            self.report(line, format_args!("{command}: {file}: is a directory"));
            return Ok(FAILURE);
        }
        // 읽을 권한이 없는 파일은 읽어 들이지 않는다 (`. /etc/shadow`).
        if files.is_file(&found)
            && zacosh_kernel::domain::permission::world()
                .access(
                    &self.state.identity(),
                    &found,
                    zacosh_kernel::domain::permission::Wish::Read,
                )
                .is_err()
        {
            self.report(line, format_args!("{file}: Permission denied"));
            return Ok(FAILURE);
        }
        // `. /dev/stdin`은 쉘이 받은 입력을 읽는다.
        let (world, who) = (
            zacosh_kernel::domain::permission::world(),
            self.state.identity(),
        );
        let read = |path: &str| {
            files.read_judged(path, &|stored, file| {
                let intent = zacosh_kernel::domain::permission::Intent::READ;
                Ok(world.judge(&who, path, stored, file, intent)?)
            })
        };
        let bytes = match conditional::descriptor_named(file, self.state) {
            Some(number) => match self.state.descriptors.get(number) {
                Some(stream) => match stream.opened() {
                    Opened::File(name) => read(&name),
                    _ => read_to_end(&**stream),
                },
                None => Err(std::io::ErrorKind::NotFound.into()),
            },
            None => read(&found),
        };
        let bytes = match bytes {
            Ok(bytes) => bytes,
            Err(error) => {
                let reason = match error.kind() {
                    std::io::ErrorKind::PermissionDenied => "Permission denied",
                    _ => "No such file or directory",
                };
                self.report(line, format_args!("{file}: {reason}"));
                return Ok(FAILURE);
            }
        };
        let source = run_source::decode(&bytes);
        self.state.frames.push(CallFrame {
            function: None,
            source: file.clone(),
            line,
            sourced: true,
        });
        // 인자를 주면 파일이 도는 동안만 위치 매개변수가 된다.
        let saved = (!parameters.is_empty())
            .then(|| mem::replace(&mut self.state.positional, parameters.to_vec()));
        self.state.source_depth += 1;
        let frame = Frame {
            name: file,
            syntax_prefix: format!("{file}: "),
            fixed_line: None,
            line_base: 0,
        };
        let result = run_source::execute(&source, &frame, self.state, self.host, self.depth);
        let result = self.return_trap(result);
        self.state.source_depth -= 1;
        self.state.frames.pop();
        if let Some(saved) = saved {
            self.state.positional = saved;
        }
        match result {
            Err(Interrupt::Return(status)) => Ok(status),
            other => other,
        }
    }

    /// 이름이 가리키는 것을 bash가 찾는 순서로 찾는다.
    fn kind_of(&self, name: &str) -> Option<Kind> {
        if let Some(value) = self.state.aliases.get(name) {
            return Some(Kind::Alias(value.clone()));
        }
        if KEYWORDS.contains(&name) {
            return Some(Kind::Keyword);
        }
        if self.state.functions.contains_key(name) {
            return Some(Kind::Function);
        }
        if builtins::is_builtin(name) {
            return Some(Kind::Builtin);
        }
        // 쉘에 든 도구는 Linux에서처럼 `/usr/bin`의 파일로 보인다. 도구 폴더가 없으면 내장 명령으로 보인다.
        if self.host.tools.has(name) {
            return Some(if vpath::mounts().tools.is_empty() {
                Kind::Builtin
            } else {
                Kind::File(format!("/usr/bin/{name}"))
            });
        }
        self.file_of(name)
    }

    fn file_of(&self, name: &str) -> Option<Kind> {
        builtins::locate(self.state, self.host.files, name).map(Kind::File)
    }

    /// `command -V`와 `type`이 보여 주는 설명.
    fn description(&self, name: &str, kind: &Kind) -> String {
        match kind {
            Kind::Alias(value) => format!("{name} is aliased to `{value}'"),
            Kind::Keyword => format!("{name} is a shell keyword"),
            Kind::Function => match builtins::function_source(self.state, name) {
                Some(source) => format!("{name} is a function\n{source}"),
                None => format!("{name} is a function"),
            },
            Kind::Builtin => format!("{name} is a shell builtin"),
            Kind::File(file) => format!("{name} is {file}"),
        }
    }

    /// `command`: 함수를 건너뛰고 명령을 실행하거나(`command ls`), 명령이 무엇인지 알려 준다(`command -v ls`).
    fn command(&mut self, arguments: &[String], line: usize) -> Exec {
        let (mut brief, mut verbose) = (false, false);
        let mut rest = arguments;
        while let Some(first) = rest.first() {
            if first == "--" {
                rest = &rest[1..];
                break;
            }
            if !first.starts_with('-') || first.len() == 1 {
                break;
            }
            for flag in first[1..].chars() {
                match flag {
                    'v' => brief = true,
                    'V' => verbose = true,
                    'p' => {}
                    _ => {
                        self.report(line, format_args!("command: -{flag}: invalid option"));
                        print_error(
                            self.state,
                            "command: usage: command [-pVv] command [arg ...]",
                        );
                        return Ok(ExitStatus::SHELL_ERROR);
                    }
                }
            }
            rest = &rest[1..];
        }
        if rest.is_empty() {
            return Ok(ExitStatus::SUCCESS);
        }
        if !brief && !verbose {
            let lookup = Lookup {
                functions: false,
                builtins: true,
                external: true,
            };
            return self.dispatch(rest, line, lookup);
        }
        let mut status = FAILURE;
        for name in rest {
            match self.kind_of(name) {
                Some(kind) => {
                    status = ExitStatus::SUCCESS;
                    let text = match &kind {
                        _ if verbose => self.description(name, &kind),
                        Kind::Alias(value) => {
                            format!("alias {name}='{}'", value.replace('\'', "'\\''"))
                        }
                        Kind::File(file) => file.clone(),
                        _ => name.clone(),
                    };
                    print_output(self.state, text);
                }
                None if verbose => self.report(line, format_args!("command: {name}: not found")),
                None => {}
            }
        }
        Ok(status)
    }

    /// `type`: 이름이 명령으로 쓰이면 무엇이 되는지 알려 준다.
    fn type_command(&mut self, arguments: &[String], line: usize) -> Exec {
        let (mut word, mut only_path, mut force_path) = (false, false, false);
        let mut rest = arguments;
        while let Some(first) = rest.first() {
            if first == "--" {
                rest = &rest[1..];
                break;
            }
            if !first.starts_with('-') || first.len() == 1 {
                break;
            }
            for flag in first[1..].chars() {
                match flag {
                    't' => word = true,
                    'p' => only_path = true,
                    'P' => force_path = true,
                    'a' | 'f' => {}
                    _ => {
                        self.report(line, format_args!("type: -{flag}: invalid option"));
                        print_error(self.state, "type: usage: type [-afptP] name [name ...]");
                        return Ok(ExitStatus::SHELL_ERROR);
                    }
                }
            }
            rest = &rest[1..];
        }
        let mut status = ExitStatus::SUCCESS;
        for name in rest {
            let kind = if force_path {
                self.file_of(name)
            } else {
                self.kind_of(name)
            };
            let Some(kind) = kind else {
                if !word && !only_path && !force_path {
                    self.report(line, format_args!("type: {name}: not found"));
                }
                status = FAILURE;
                continue;
            };
            let text = if word {
                match kind {
                    Kind::Alias(_) => "alias",
                    Kind::Keyword => "keyword",
                    Kind::Function => "function",
                    Kind::Builtin => "builtin",
                    Kind::File(_) => "file",
                }
                .to_string()
            } else if only_path || force_path {
                match kind {
                    Kind::File(file) => file,
                    _ => continue,
                }
            } else {
                self.description(name, &kind)
            };
            print_output(self.state, text);
        }
        Ok(status)
    }

    /// `builtin`: 같은 이름의 함수가 있어도 내장 명령을 실행한다.
    fn builtin(&mut self, arguments: &[String], line: usize) -> Exec {
        let Some(name) = arguments.first() else {
            return Ok(ExitStatus::SUCCESS);
        };
        if !self.is_builtin(name) {
            self.report(line, format_args!("builtin: {name}: not a shell builtin"));
            return Ok(FAILURE);
        }
        let lookup = Lookup {
            functions: false,
            builtins: true,
            external: false,
        };
        self.dispatch(arguments, line, lookup)
    }

    /// `exec`: 명령이 없으면 리디렉션을 쉘에 남기고(실행기가 처리한다), 있으면 그 명령으로 쉘을 대신한다.
    ///
    /// Windows에는 프로세스를 바꿔치기하는 방법이 없다. 명령을 실행해 끝나기를 기다린 뒤
    /// 그 종료 상태로 쉘을 끝낸다. 바깥에서 보기에는 같다.
    fn exec(&mut self, arguments: &[String], line: usize) -> Exec {
        let mut rest = arguments;
        while let Some(first) = rest.first() {
            match first.as_str() {
                "--" => {
                    rest = &rest[1..];
                    break;
                }
                "-a" => rest = &rest[rest.len().min(2)..],
                "-c" | "-l" | "-cl" | "-lc" => rest = &rest[1..],
                _ => break,
            }
        }
        let Some(name) = rest.first() else {
            return Ok(ExitStatus::SUCCESS);
        };
        // 도구는 쉘 안에서 돈다. 실행하고 그 종료 상태로 쉘을 끝낸다.
        if self.host.tools.has(name) {
            let status = self.run_tool(rest)?;
            return Err(Interrupt::Exit(status));
        }
        if builtins::locate(self.state, self.host.files, name).is_none() {
            self.report(line, format_args!("exec: {name}: not found"));
            return Err(Interrupt::Exit(NOT_FOUND));
        }
        let status = self.run_external(rest, self.state.environment(), line)?;
        Err(Interrupt::Exit(status))
    }
}
