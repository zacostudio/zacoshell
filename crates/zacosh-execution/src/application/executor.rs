//! 실행기: AST를 따라가며 명령을 실행한다.
//!
//! 지금 범위: 명령 목록, `&&`와 `||`, `!`, 파이프라인, 리디렉션, 단순 명령(할당, 내장 명령,
//! 외부 프로그램, 스크립트 파일), 복합 명령, 함수, 명령 치환.
//! `select`와 `time`은 S6에서, 백그라운드 실행은 S7에서 추가한다.
//!
//! Windows에는 `fork`가 없다. 서브쉘이 필요한 자리(파이프라인의 각 단계, `( )`, 명령 치환)는
//! 쉘 상태를 복제해 같은 프로세스 안에서 실행하고, 동시에 돌아야 하면 스레드를 쓴다.
//! 복제본이 바꾼 변수나 디렉터리는 원래 쉘에 영향을 주지 않는다.

mod special;

use std::borrow::Cow;
use std::io;
use std::mem;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::account;
use zacosh_kernel::domain::descriptor::{self, Opened};
use zacosh_kernel::domain::devices;
use zacosh_kernel::domain::exit_status;
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::links;
use zacosh_kernel::domain::pack::{Packer, Unpacker};
use zacosh_kernel::domain::pattern::Pattern;
use zacosh_kernel::domain::permission::{self, Intent, Wish};
use zacosh_kernel::domain::raw_bytes;
use zacosh_kernel::domain::vpath;
use zacosh_syntax::application::parse_text;
use zacosh_syntax::domain::ast::{
    AndOr, AndOrOp, Assignment, AssignmentValue, CaseTerminator, Command, CommandWord,
    CompoundCommand, FunctionDefinition, ListItem, Pipeline, Program, Redirect, RedirectOp,
    SimpleCommand, TimeFormat, Word, WordPart,
};
use zacosh_syntax::domain::codec;
use zacosh_syntax::domain::printer;

use crate::application::builtins::{self, ARRAY_MARKER, BuiltinContext};
use crate::application::conditional;
use crate::application::context::{Host, Interrupt, print_error};
use crate::application::expansion::{Expander, ExpansionError};
use crate::application::run_source;
use crate::application::run_source::Frame;
use crate::domain::model::traps::{self, ignored_by_default};
use crate::domain::model::{
    ArrayLiteral, AssignError, CallFrame, FunctionBody, ProcessFile, ShellState, Variable,
};
use crate::domain::model::{Foreground, Job, JobControl, JobTable};
use crate::domain::port::OpenMode as JobOpenMode;
use crate::domain::port::{
    CommandLine, Descriptor, OpenMode, Process, ProcessRequest, Reader, Signals, Special, ToolCall,
    ToolCommand, ToolLimit, Writer, read_to_end, write_all,
};
use crate::domain::service::command_search::{
    DEFAULT_PATHEXT, Launch, batch_command_line, classify, find_command,
};
use crate::domain::service::{path, quoting};

const FAILURE: ExitStatus = ExitStatus::new(1);
const CANNOT_EXECUTE: ExitStatus = ExitStatus::new(126);
const NOT_FOUND: ExitStatus = ExitStatus::new(127);
/// 읽는 쪽이 닫힌 파이프에 쓴 쉘의 종료 상태. 유닉스의 `SIGPIPE`(128 + 13)에 맞춘다.
const BROKEN_PIPE: ExitStatus = ExitStatus::new(141);
/// 멈춘 명령의 종료 상태: 128 + SIGTSTP.
const STOPPED: ExitStatus = ExitStatus::new(148);

/// 스크립트가 스크립트를 부르는 깊이의 한도. 자기 자신을 부르는 스크립트를 오류로 끝낸다.
const MAX_SCRIPT_DEPTH: usize = 64;

/// 함수가 함수를 부르는 깊이의 한도. 끝없이 자기를 부르는 함수가 스택을 넘치게 하기 전에 오류로 끝낸다.
const MAX_FUNCTION_DEPTH: usize = 1000;

/// 서브쉘을 돌리는 스레드의 스택 크기. 실행기는 재귀로 동작하므로 주 스레드와 같게 잡는다.
/// 예약만 크게 하는 것이어서 실제 메모리는 쓰는 만큼만 든다.
const SUBSHELL_STACK_SIZE: usize = 64 * 1024 * 1024;

type Exec = Result<ExitStatus, Interrupt>;

/// 리디렉션을 적용하다 생긴 실패.
enum RedirectFailure {
    /// 파일을 열지 못한 경우 등. 메시지를 알리고 명령을 실행하지 않는다.
    Message(String),
    Expansion(ExpansionError),
    /// 여는 동안 온 신호가 명령이나 쉘을 끝냈다.
    Interrupt(Interrupt),
}

impl From<ExpansionError> for RedirectFailure {
    fn from(error: ExpansionError) -> Self {
        Self::Expansion(error)
    }
}

pub struct Executor<'e> {
    pub state: &'e mut ShellState,
    pub host: Host,
    /// 오류 메시지 맨 앞에 붙는 이름. `zacosh` 또는 실행 중인 스크립트의 경로다.
    pub name: &'e str,
    /// 스크립트가 스크립트를 부른 깊이.
    pub depth: usize,
    /// 지금 실행 중인 명령의 줄 번호.
    line: usize,
    /// 지금 명령을 확장하면서 실행한 마지막 명령 치환의 종료 상태.
    substituted: Option<ExitStatus>,
    /// 있으면 모든 명령이 이 줄에서 실행된 것으로 본다 (`eval` 안의 명령).
    pub(crate) fixed_line: Option<usize>,
    /// 지금 명령의 인자로 온 배열 할당들 (`declare a=(1 2)`). 내장 명령이 꺼내 쓴다.
    argument_arrays: Vec<ArrayLiteral>,
    /// 백그라운드로 시작한 단순 명령이 외부 프로세스를 띄우면 그 ID를 여기로 알린다 (`$!`).
    /// 띄우지 않게 되면 버린다. 그러면 기다리던 쪽이 가짜 번호를 쓴다.
    job_report: Option<Sender<u32>>,
    /// 마지막으로 띄운 프로그램의 프로세스 번호.
    launched: Option<u32>,
    /// 도구가 부탁한 명령이 있는지 보느라 방금 찾은 것 ([`run_for_tool`]). 바로 실행할 때 다시 찾지 않는다.
    searched: Option<(String, Search)>,
    /// 이 프로세스가 `nohup 명령` 하나만 하려고 뜬 서브쉘이다 (`nohup 명령 &`을 넘겨받았거나
    /// `( nohup 명령 ) &`). bash에서는 그 서브쉘이 곧 `nohup`이 된다.
    sole_nohup: bool,
    /// 다음에 도는 명령이 파이프라인 단계(나 서브쉘)의 전부다. bash에서는 그 단계의 프로세스가 곧 그 명령이다.
    whole: bool,
    /// 지금 도는 명령이 단계의 전부다: 서브쉘이나 프로그램에 넘긴 뒤에는 스트림을 쥐고 있을 까닭이 없다.
    hands_over: bool,
    /// 도는 중인 명령들의 리디렉션이 건드린 fd와 그 전의 값 (`None`은 닫혀 있었다). 명령이 끝나면
    /// [`Self::undo`]가 제 것을 꺼내 되돌린다.
    undos: Vec<Vec<(u32, Option<Descriptor>)>>,
}

/// 작업 스레드가 어떻게 끝나든(패닉 포함) 작업이 끝났음을 알린다. 그러지 않으면 `wait`가 깨어나지 못한다.
struct JobFinisher(Job);

impl Drop for JobFinisher {
    fn drop(&mut self) {
        if self.0.status().is_none() {
            self.0.finish(FAILURE);
        }
    }
}

/// 자식의 Windows 종료 코드를 쉘의 종료 상태로 바꾼다.
/// 이 프로그램에게는 글쇠를 예전처럼 직접 받게 둘 것인가 (`ZACOSH_NO_PTY`).
fn keeps_the_keys(request: &ProcessRequest) -> bool {
    request
        .environment
        .iter()
        .find(|(name, _)| name == "ZACOSH_NO_PTY")
        .is_some_and(|(_, listed)| {
            zacosh_kernel::domain::terminal::keeps_keys(listed, &request.program)
        })
}

fn exit_status_of(code: u32) -> ExitStatus {
    if let Some(signal) = exit_status::signal_of(code) {
        // 신호로 죽었다: Ctrl+C로 끝난 Windows 프로그램(SIGINT로 친다)이거나, 신호로 죽은 Linux 프로그램이다.
        ExitStatus::new(128 + signal as u8)
    } else {
        // Windows 종료 코드는 32비트다. bash처럼 아래 8비트만 쓴다.
        ExitStatus::new((code & 0xff) as u8)
    }
}

/// 계산을 마친 할당.
enum Assigned {
    Scalar(String),
    /// 첨자(확장한 글자)와 값.
    Element(String, String),
    Array(ArrayLiteral),
}

impl Assigned {
    /// `set -x`가 보여 주는 꼴.
    fn shown(&self, name: &str, operator: &str) -> String {
        match self {
            Self::Scalar(value) => format!("{name}{operator}{}", quoting::if_needed(value)),
            Self::Element(key, value) => {
                format!("{name}[{key}]{operator}{}", quoting::if_needed(value))
            }
            Self::Array(literal) => {
                let items: Vec<String> = literal
                    .iter()
                    .map(|(key, value)| match key {
                        Some(key) => format!("[{key}]={}", quoting::argument(value)),
                        None => quoting::argument(value),
                    })
                    .collect();
                format!("{name}{operator}({})", items.join(" "))
            }
        }
    }
}

/// 명령의 리디렉션을 되돌릴 자리: 그 리디렉션을 하기 전에 [`Executor::undos`]에 쌓여 있던 개수.
struct Undo(usize);

/// 새 프로세스의 서브쉘이 할 일.
enum Work {
    /// 백그라운드로 돌린 목록 (`{ a; b; } &`, `a | b &`).
    List(AndOr),
    /// 이미 확장한 단순 명령: 함수나 내장 명령 (`함수 &`).
    Call {
        arguments: Vec<String>,
        lookup: Lookup,
        arrays: Vec<ArrayLiteral>,
    },
}

/// 새 프로세스의 서브쉘로 띄워졌음을 알리는 명령줄 옵션. 쉘이 자기 자신을 띄울 때만 쓴다.
pub const SUBSHELL_OPTION: &str = "--subshell";
/// 넘기는 꾸러미의 판. 같은 실행 파일끼리만 주고받지만, 설치본을 바꾸는 사이에 옛 쉘이 새 실행 파일을 띄울 수
/// 있다. 판이 다르면 받는 쪽이 그만둔다.
const PARCEL_VERSION: u8 = 1;

/// 새 프로세스로 띄워진 서브쉘이 넘겨받은 것을 풀어 실행한다 ([`Executor::run_in_new_shell`]의 받는 쪽).
/// `base`는 이 프로세스의 환경으로 갓 만든 쉘 상태다.
pub fn resume(
    places: &[String],
    stdio: [Descriptor; 3],
    extra: Vec<(u32, Descriptor)>,
    base: ShellState,
    host: Host,
) -> ExitStatus {
    let failed = |stderr: &Descriptor, why: &str| {
        let _ = crate::domain::port::write_all(
            stderr.as_ref(),
            format!("zacosh: cannot start the subshell: {why}\n").as_bytes(),
        );
        ExitStatus::SHELL_ERROR
    };
    let bytes = match host.launcher.handed(places) {
        Ok(handed) => handed,
        Err(error) => return failed(&stdio[2], &describe(&error)),
    };
    let mut unpacker = Unpacker::new(&bytes);
    let unpacked = (|| {
        if unpacker.byte()? != PARCEL_VERSION {
            return None;
        }
        let work = match unpacker.byte()? {
            0 => Work::List(codec::unpack_and_or(&mut unpacker)?),
            1 => Work::Call {
                arguments: unpacker.list(|unpacker| unpacker.text())?,
                lookup: Lookup {
                    functions: unpacker.flag()?,
                    builtins: unpacker.flag()?,
                    external: unpacker.flag()?,
                },
                arrays: unpacker.list(|unpacker| {
                    unpacker.list(|unpacker| {
                        Some((
                            unpacker.maybe(|unpacker| unpacker.text())?,
                            unpacker.text()?,
                        ))
                    })
                })?,
            },
            _ => return None,
        };
        let name = unpacker.text()?;
        let depth = unpacker.size()?;
        let line = unpacker.size()?;
        let fixed_line = unpacker.maybe(|unpacker| unpacker.size())?;
        let body = |unpacker: &mut Unpacker<'_>| {
            let body: FunctionBody = Arc::new(codec::unpack_function(unpacker)?);
            Some(body)
        };
        let state = base.unpack(&mut unpacker, &body)?;
        unpacker
            .is_empty()
            .then_some((work, name, depth, line, fixed_line, state))
    })();
    let Some((work, name, depth, line, fixed_line, mut state)) = unpacked else {
        return failed(&stdio[2], "the state handed over cannot be read");
    };
    for (fd, stream) in (0..).zip(stdio) {
        state.descriptors.set(fd, stream);
    }
    for (fd, stream) in extra {
        state.descriptors.set(fd, stream);
    }
    let mut executor = Executor::new(&mut state, host, &name, depth);
    executor.line = line;
    executor.fixed_line = fixed_line;
    let mut wrapped = false;
    let result = match work {
        Work::List(node) => {
            // `( … ) &`에서는 그 괄호가 곧 이 서브쉘이다 (`run_background`의 규칙과 같다). 그 안의 `trap`이
            // 이 프로세스가 받는 신호를 맡는다.
            if node.rest.is_empty()
                && matches!(
                    node.first.commands.as_slice(),
                    [Command::Compound(CompoundCommand::Subshell(_), _, _)]
                )
            {
                executor.state.root_depth += 1;
                wrapped = true;
                executor.sole_nohup = holds_only_nohup(&node.first.commands[0]);
            }
            executor.run_and_or(&node)
        }
        Work::Call {
            arguments,
            lookup,
            arrays,
        } if !arguments.is_empty() => {
            let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
            executor.sole_nohup = match words.as_slice() {
                ["nohup", ..] => {
                    !(lookup.functions && executor.state.functions.contains_key("nohup"))
                }
                ["command", "nohup", ..] => true,
                _ => false,
            };
            executor.argument_arrays = arrays;
            executor.dispatch(&arguments, line, lookup)
        }
        Work::Call { .. } => Ok(ExitStatus::SUCCESS),
    };
    // 마지막 명령이 도는 동안 온 신호에 `trap`이 있으면 끝나기 전에 실행한다. 괄호가 곧 이 서브쉘이었으면
    // 신호는 그 안에서 이미 다루었다.
    let result = match executor.check_signals() {
        Err(interrupt) if !wrapped => Err(interrupt),
        _ => result,
    };
    let status = executor.conclude(result);
    super::finish_background(&mut state);
    status
}

/// `( nohup 명령 )`인가: 괄호 안에 단순 명령 하나뿐이고 그 이름이 `nohup`이다 (`command nohup`도).
fn holds_only_nohup(command: &Command) -> bool {
    let Command::Compound(CompoundCommand::Subshell(items), redirects, _) = command else {
        return false;
    };
    let [item] = items.as_slice() else {
        return false;
    };
    let pipeline = &item.and_or.first;
    if !redirects.is_empty()
        || item.background
        || !item.and_or.rest.is_empty()
        || pipeline.negated
        || pipeline.timed.is_some()
    {
        return false;
    }
    let [Command::Simple(simple)] = pipeline.commands.as_slice() else {
        return false;
    };
    fn literal(word: &CommandWord) -> Option<&str> {
        match word {
            CommandWord::Word(word) => match word.parts.as_slice() {
                [WordPart::Literal(text)] => Some(text.as_str()),
                _ => None,
            },
            CommandWord::Assignment(_) => None,
        }
    }
    let mut names = simple.words.iter().map(literal);
    match names.next().flatten() {
        Some("nohup") => true,
        Some("command") => names.next().flatten() == Some("nohup"),
        _ => false,
    }
}

/// 명령 이름을 어디에서 찾을지.
#[derive(Clone, Copy)]
struct Lookup {
    functions: bool,
    builtins: bool,
    external: bool,
}

impl Lookup {
    const ALL: Self = Self {
        functions: true,
        builtins: true,
        external: true,
    };
}

/// 명령 치환: 프로그램을 서브쉘에서 실행하고 표준 출력을 모아 돌려준다.
///
/// bash처럼 끝의 줄바꿈을 모두 뗀다. 그리고 Windows 프로그램이 내는 CRLF를 LF로 바꾼다.
/// 그러지 않으면 `x=$(where.exe git)` 같은 값의 끝에 `\r`이 남아 비교와 경로 사용이 모두 어긋난다.
pub(crate) fn capture_output(
    state: &ShellState,
    host: Host,
    name: &str,
    depth: usize,
    program: &Program,
) -> Result<(String, ExitStatus), String> {
    let (reader, writer) = host
        .streams
        .pipe()
        .map_err(|error| format!("cannot create a pipe: {}", describe(&error)))?;
    let mut child = state.clone();
    child.descriptors.set(1, writer);
    child.substitution_depth += 1;
    child.foreground = None;
    child.subshell_depth += 1;
    child.traps.enter_subshell();
    child.parenthesized = false;
    // bash처럼 명령 치환 안에서는 `set -e`가 꺼진다 (`shopt -s inherit_errexit`이면 그대로 둔다).
    if !child.options.shopt_enabled("inherit_errexit") {
        child.options.set("errexit", false);
    }
    let (bytes, status) = thread::scope(|scope| {
        // 서브쉘이 끝나면 `child`가 사라지면서 파이프의 쓰는 쪽이 닫히고, 읽는 쪽이 끝을 본다.
        let worker = thread::Builder::new()
            .stack_size(SUBSHELL_STACK_SIZE)
            .spawn_scoped(scope, move || {
                let mut executor = Executor::new(&mut child, host, name, depth);
                let result = match only_reads_a_file(program) {
                    Some(command) => executor.give_file(command),
                    None => executor.run_program(program),
                };
                executor.conclude(result)
            });
        let bytes = read_to_end(&*reader);
        let status = worker
            .ok()
            .and_then(|worker| worker.join().ok())
            .unwrap_or(FAILURE);
        (bytes, status)
    });
    let mut bytes =
        bytes.map_err(|error| format!("cannot read the command output: {}", describe(&error)))?;
    // 쉘의 값은 0인 바이트를 담지 못한다. bash처럼 알리고 버린다.
    if bytes.contains(&0) {
        bytes.retain(|byte| *byte != 0);
        let place = if state.interactive {
            state.shell_name.clone()
        } else {
            format!("{name}: line {}", state.line)
        };
        print_error(
            state,
            format_args!("{place}: warning: command substitution: ignored null byte in input"),
        );
    }
    let text = raw_bytes::text(&bytes).replace("\r\n", "\n");
    Ok((text.trim_end_matches('\n').to_string(), status))
}

/// `$(< 파일)`: 명령 없이 표준 입력만 돌린 것이면 그 명령. bash는 이때 파일의 내용을 준다.
fn only_reads_a_file(program: &Program) -> Option<&SimpleCommand> {
    if !is_one_command(&program.items) || program.items[0].and_or.first.negated {
        return None;
    }
    let Command::Simple(command) = &program.items[0].and_or.first.commands[0] else {
        return None;
    };
    let reads = matches!(
        command.redirects.as_slice(),
        [Redirect::File {
            fd: None | Some(0),
            op: RedirectOp::Input,
            ..
        }]
    );
    (reads && command.words.is_empty() && command.assignments.is_empty()).then_some(command)
}

/// 프로그램을 서브쉘에서 끝까지 실행한다. `prepare`가 서브쉘의 상태를 손본다 (입출력을 바꾸는 등).
fn run_isolated(
    state: &ShellState,
    host: Host,
    name: &str,
    depth: usize,
    program: &Program,
    prepare: impl FnOnce(&mut ShellState),
) -> ExitStatus {
    let mut child = state.clone();
    child.subshell_depth += 1;
    child.traps.enter_subshell();
    child.parenthesized = false;
    child.process_files.clear();
    prepare(&mut child);
    thread::scope(|scope| {
        thread::Builder::new()
            .stack_size(SUBSHELL_STACK_SIZE)
            .spawn_scoped(scope, move || {
                let mut executor = Executor::new(&mut child, host, name, depth);
                let result = executor.run_program(program);
                executor.conclude(result)
            })
            .ok()
            .and_then(|worker| worker.join().ok())
            .unwrap_or(FAILURE)
    })
}

/// 인자로 쓴 프로세스 치환 `명령 <(…)`, `명령 >(…)`: 임시 파일의 경로를 준다.
///
/// `fork`도 `/dev/fd`도 없는 Windows에서 다른 프로그램에 넘길 수 있는 것은 파일 이름뿐이다.
/// 이름 있는 파이프는 받은 프로그램이 파일 정보를 먼저 묻거나 두 번 열면 깨지므로 보통 파일을 쓴다.
/// - `<(명령)`: 명령을 먼저 끝까지 실행해 출력을 파일에 담는다.
/// - `>(명령)`: 빈 파일을 주고, 받은 명령이 끝난 뒤 그 파일을 표준 입력으로 명령을 실행한다.
///
/// 파일은 받은 명령이 끝나면 `Executor::release_files`가 지운다.
/// 리디렉션에 쓴 것(`< <(…)`, `> >(…)`)은 여기로 오지 않고 파이프로 바로 잇는다.
pub(crate) fn process_substitution(
    state: &mut ShellState,
    host: Host,
    name: &str,
    depth: usize,
    output: bool,
    program: &Program,
) -> Result<String, String> {
    let directory = ["TMPDIR", "TEMP", "TMP"]
        .iter()
        .find_map(|variable| state.get(variable).filter(|value| !value.is_empty()))
        .map_or_else(
            || state.directory().to_string(),
            |directory| path::resolve(state.directory(), directory),
        );
    let (path, file) = loop {
        let path = temporary_name(
            &format!("{}/zacosh", directory.trim_end_matches('/')),
            state,
        );
        match private_file(state, host.files, &path)
            .and_then(|target| host.streams.open(&target, JobOpenMode::Truncate))
        {
            Ok(file) => break (path, file),
            // 이미 있는 이름이다.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(format!(
                    "cannot make a temporary file for process substitution: {path}: {}",
                    describe(&error)
                ));
            }
        }
    };
    if output {
        drop(file);
        let consumer: FunctionBody = Arc::new(program.clone());
        state.process_files.push(ProcessFile {
            path: path.clone(),
            consumer: Some(consumer),
        });
    } else {
        state.process_files.push(ProcessFile {
            path: path.clone(),
            consumer: None,
        });
        run_isolated(state, host, name, depth, program, |child| {
            child.descriptors.set(1, file);
        });
    }
    // 가상 경로를 준다. Windows 프로그램에 인자로 넘어갈 때 `\\`로 쓴 Windows 경로로 바뀐다.
    Ok(path)
}

/// 이 쉘의 사용자만 읽고 쓰는 빈 파일을 `path`에 새로 만들고, 정말 만든 곳을 준다. 내용을 쓰기 전에 주인을 적는다.
pub(crate) fn private_file(
    state: &ShellState,
    files: &dyn crate::domain::port::FileSystem,
    path: &str,
) -> io::Result<String> {
    let (world, who) = (permission::world(), state.identity());
    let target = world.creatable(&who, path)?;
    match world.create(&who, &target, 0o600) {
        // 확장 속성이 없는 파일 시스템: 적을 주인이 없다.
        Err(error) if error.kind() == io::ErrorKind::Unsupported => {
            files.create_new(&target)?;
            world.created(&who, &target, 0o600, false);
        }
        result => result?,
    }
    Ok(target)
}

/// 없던 이름을 만들려는데 그사이에 누가 만들었을 때, 처음부터 다시 보는 횟수.
const ROUNDS: usize = 8;

/// 미리 알 수 없는 임시 파일의 이름. 없는 이름을 기다리던 프로그램은 파일이 생기는 사이에 권한을 보지 않고 열 수 있고,
/// 남이 그 이름에 링크를 놓아둘 수도 있다.
pub(crate) fn temporary_name(head: &str, state: &ShellState) -> String {
    use std::hash::{BuildHasher, Hasher};
    // 열쇠는 운영 체제의 난수다.
    let secret = std::hash::RandomState::new().build_hasher().finish();
    format!("{head}-{}-{secret:016x}.tmp", state.real_process_id)
}

/// 프로그램을 찾은 결과와, 찾은 길.
struct Search {
    found: Option<String>,
    search_path: String,
    pathext: String,
    directory: String,
}

/// 쉘 밖에서 실행 파일로 불린 도구(`make`가 띄운 `xargs`)가 부탁한 명령을 실행한다. 쉘 안의 도구와 같은 규칙으로
/// 찾고 실행한다. 그런 명령이 없으면 `None`이다.
///
/// `state`는 [`standalone`]이 만든 것이다. 도구가 명령을 여러 번 띄워도 한 번 찾은 자리를 기억하도록 이어 쓴다.
pub fn run_for_standalone(
    state: &ShellState,
    host: Host,
    command: ToolCommand<'_>,
) -> Option<ExitStatus> {
    let status = run_for_tool(state, host, &state.shell_name, 0, command);
    super::settle_follow_ups();
    status
}

/// 쉘 밖의 도구 `name`이 명령을 실행할 때 쓸 쉘 상태. `descriptors`는 이 프로세스의 표준 입출력과 물려받은 파일이다.
pub fn standalone(name: &str, descriptors: &[(u32, Descriptor)]) -> ShellState {
    let mut state = ShellState::new(Vec::new(), "/", std::process::id());
    state.shell_name = name.to_string();
    for (number, stream) in descriptors {
        state.descriptors.set(*number, stream.clone());
    }
    state
}

/// 도구가 부탁한 명령을 실행한다 (`env 명령`, `xargs 명령`). 그런 명령이 없으면 `None`이다.
///
/// 유닉스라면 도구가 새 프로세스를 띄웠을 것이다. 여기서는 도구가 준 환경과 디렉터리로 새 쉘 상태를 만들어
/// 그 안에서 명령을 찾아 실행한다. 함수와 별명은 보이지 않고, 내장 명령과 `PATH`의 프로그램이 보인다.
fn run_for_tool(
    state: &ShellState,
    host: Host,
    name: &str,
    depth: usize,
    command: ToolCommand<'_>,
) -> Option<ExitStatus> {
    if command.shell {
        return Some(run_text_for_tool(state, host, name, depth, command));
    }
    let program = command.arguments.first()?;
    let mut child = ShellState::new(
        command.environment.to_vec(),
        command.directory,
        state.process_id,
    );
    child.shell_name = state.shell_name.clone();
    child.descriptors = state.descriptors.clone();
    child.command_cache = Arc::clone(&state.command_cache);
    child.parent_process_id = state.process_id;
    // `sudo`가 부탁한 명령은 환경에 적힌 사용자로 돈다.
    child.adopt(command.environment);
    child.job = state.job.clone();
    child.inherit_signals_seen(state, host.signals);
    if command.null_input {
        let empty = host.streams.open("NUL", OpenMode::Read).ok()?;
        child.descriptors.set(0, empty);
    }
    if child.get("PATH").is_none() {
        // `env -i sh`처럼 PATH 없이 부른 경우: Linux의 `execvp`처럼 기본 경로에서 찾는다.
        // 환경에는 넣지 않는다. 찾는 데만 쓴다.
        let _ = child.set("PATH", DEFAULT_SEARCH_PATH.to_string());
    }
    let mut executor = Executor::new(&mut child, host, name, depth + 1);
    if !executor.is_builtin(program) {
        let environment = executor.state.environment();
        let search = executor.search(program, &environment);
        search.found.as_ref()?;
        executor.searched = Some((program.clone(), search));
    }
    let lookup = Lookup {
        functions: false,
        builtins: true,
        external: true,
    };
    let process = command.process;
    let run = |executor: &mut Executor<'_>| {
        let status = match executor.dispatch(command.arguments, 0, lookup) {
            Ok(status) | Err(Interrupt::Exit(status) | Interrupt::Return(status)) => status,
            Err(_) => ExitStatus::new(1),
        };
        if let (Some(process), Some(id)) = (process, executor.launched) {
            process.set(id);
        }
        status
    };
    let Some(limit) = command.limit else {
        return Some(run(&mut executor));
    };
    // 시간 제한: 명령을 따로 끝낼 수 있는 작업으로 묶고, 시계가 다 되면 그 작업을 끝낸다.
    let outer = state.job.clone();
    let control = Arc::new(JobControl::new(host.launcher.new_group()));
    executor.state.job = Some(Arc::clone(&control));
    let finished = (Mutex::new(false), Condvar::new());
    Some(thread::scope(|scope| {
        scope.spawn(|| watch_limit(limit, &control, outer.as_deref(), host.signals, &finished));
        let status = run(&mut executor);
        *finished
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = true;
        finished.1.notify_all();
        status
    }))
}

/// 시간 제한을 지킨다: 때가 되면 작업에 신호를 보내고, 그래도 안 끝나면 강제로 끝낸다.
/// 바깥에서 그만두라는 요청(Ctrl+C, 바깥 작업의 `kill`)이 와도 작업을 끝낸다.
/// 트랩 안에서 트랩이 이만큼 겹치면 끝나지 않는 것으로 본다.
const MAX_TRAP_DEPTH: u32 = 500;

/// PATH가 없을 때 명령을 찾는 곳.
const DEFAULT_SEARCH_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

fn watch_limit(
    limit: ToolLimit<'_>,
    control: &JobControl,
    outer: Option<&JobControl>,
    signals: &dyn Signals,
    finished: &(Mutex<bool>, Condvar),
) {
    let started = Instant::now();
    // 0은 제한이 없다는 뜻이다.
    let mut deadline = (!limit.after.is_zero()).then_some(limit.after);
    let mut signal = limit.signal;
    let mut second = limit.kill_after;
    let mut stopped = false;
    const WATCHED: [u8; 4] = [1, 2, 3, 15];
    let seen = WATCHED.map(|number| signals.count(number));
    let mut done = finished
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    while !*done {
        let (guard, _) = finished
            .1
            .wait_timeout(done, Duration::from_millis(10))
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        done = guard;
        if *done {
            return;
        }
        if !stopped {
            let asked = match outer {
                Some(outer) => outer.killed(),
                // 바깥 작업이 없으면 새로 온 신호(Ctrl+C 등)를 본다.
                None => WATCHED
                    .into_iter()
                    .zip(seen)
                    .find(|(number, seen)| signals.count(*number) != *seen)
                    .map(|(number, _)| number),
            };
            if let Some(asked) = asked {
                stopped = true;
                control.kill(asked);
            }
        }
        if deadline.is_some_and(|deadline| started.elapsed() >= deadline) {
            limit.expired.store(true, Ordering::SeqCst);
            if signal == 9 {
                limit.killed.store(true, Ordering::SeqCst);
            }
            control.kill(signal);
            deadline = second.take().map(|more| started.elapsed() + more);
            signal = 9;
        }
    }
}

/// 도구가 부탁한 쉘 명령줄을 실행한다 (`awk`의 `system()`과 파이프).
///
/// 유닉스라면 `sh -c`를 띄웠을 것이다. 여기서는 도구가 준 환경과 디렉터리로 만든 새 쉘 상태에서 읽어 실행한다.
fn run_text_for_tool(
    state: &ShellState,
    host: Host,
    name: &str,
    depth: usize,
    command: ToolCommand<'_>,
) -> ExitStatus {
    let Some(source) = command.arguments.first() else {
        return FAILURE;
    };
    let mut child = ShellState::new(
        command.environment.to_vec(),
        command.directory,
        state.process_id,
    );
    child.shell_name = state.shell_name.clone();
    child.descriptors = state.descriptors.clone();
    child.parent_process_id = state.process_id;
    child.adopt(command.environment);
    child.job = state.job.clone();
    child.inherit_signals_seen(state, host.signals);
    child.subshell_depth = state.subshell_depth + 1;
    let (input, capture) = (command.input, command.capture);
    let input = match input.map(|bytes| host.streams.pipe().map(|pipe| (pipe, bytes))) {
        Some(Ok(((reader, writer), bytes))) => {
            child.descriptors.set(0, reader);
            Some((writer, bytes))
        }
        Some(Err(_)) => return FAILURE,
        None => None,
    };
    let capture = match capture.map(|output| host.streams.pipe().map(|pipe| (pipe, output))) {
        Some(Ok(((reader, writer), output))) => {
            child.descriptors.set(1, writer);
            Some((reader, output))
        }
        Some(Err(_)) => return FAILURE,
        None => None,
    };
    thread::scope(|scope| {
        if let Some((writer, bytes)) = input {
            scope.spawn(move || {
                // 명령이 다 읽지 않고 끝나도 괜찮다.
                let _ = write_all(&*writer, bytes);
            });
        }
        // 명령이 끝나면 `child`가 사라지면서 파이프의 쓰는 쪽이 닫히고, 읽는 쪽이 끝을 본다.
        let worker = thread::Builder::new()
            .stack_size(SUBSHELL_STACK_SIZE)
            .spawn_scoped(scope, move || {
                let frame = Frame {
                    name,
                    syntax_prefix: format!("{name}: -c: "),
                    fixed_line: None,
                    line_base: 0,
                };
                let result = run_source::execute(source, &frame, &mut child, host, depth + 1);
                let mut executor = Executor::new(&mut child, host, name, depth + 1);
                executor.conclude(result)
            });
        if let Some((reader, output)) = capture
            && let Ok(bytes) = read_to_end(&*reader)
        {
            *output = bytes;
        }
        worker
            .ok()
            .and_then(|worker| worker.join().ok())
            .unwrap_or(FAILURE)
    })
}

/// 쉘 안에서 도는 도구를 그만두게 할 신호. 외부 프로그램이었다면 그 신호로 죽었을 것이다.
/// 백그라운드 작업 안에서는 `kill`만 보고, 그 밖에서는 무시하지 않는 신호(Ctrl+C 등)를 본다.
fn stop_signal(state: &ShellState, signals: &dyn Signals) -> Option<u8> {
    if let Some(job) = &state.job {
        return job.killed();
    }
    let signal = state.pending_signal(signals)?;
    let ignored = match state.traps.active(u16::from(signal), false) {
        Some(trap) => trap.command.is_empty(),
        None => ignored_by_default(signal),
    };
    (!ignored).then_some(signal)
}

impl<'e> Executor<'e> {
    pub fn new(state: &'e mut ShellState, host: Host, name: &'e str, depth: usize) -> Self {
        Self {
            state,
            host,
            name,
            depth,
            line: 1,
            substituted: None,
            fixed_line: None,
            argument_arrays: Vec::new(),
            job_report: None,
            launched: None,
            searched: None,
            sole_nohup: false,
            whole: false,
            hands_over: false,
            undos: Vec::new(),
        }
    }

    /// 지금부터 실행하는 명령의 줄 번호를 적어 둔다 (오류 메시지와 `LINENO`).
    fn at_line(&mut self, line: usize) -> usize {
        let line = self.fixed_line.unwrap_or(line);
        self.line = line;
        self.state.line = line;
        line
    }

    /// `set -x`: 실행할 명령을 표준 오류에 보여 준다.
    fn trace(&mut self, text: impl std::fmt::Display) {
        let marker = self.trace_marker();
        print_error(self.state, format_args!("{marker}{text}"));
    }

    /// `set -x`가 줄 앞에 붙이는 말: 확장한 `PS4`.
    /// 명령 치환 안에서는 첫 글자를 깊이만큼 더 찍는다 (`++ echo`).
    fn trace_marker(&mut self) -> String {
        let raw = self.state.get("PS4").unwrap_or("+ ").to_string();
        let mut marker = raw.clone();
        if raw.contains(['$', '`', '\\']) {
            // 확장하는 동안의 명령은 보여 주지 않는다.
            self.state.options.set("xtrace", false);
            if let Some(expanded) = self.expand_text(&raw) {
                marker = expanded;
            }
            self.state.options.set("xtrace", true);
        }
        let first: String = marker.chars().take(1).collect();
        format!("{}{marker}", first.repeat(self.state.substitution_depth))
    }

    /// `set -e`가 실패를 못 본 척하는 자리에서 목록을 실행한다 (`if`와 `while`의 조건).
    fn run_condition(&mut self, items: &[ListItem]) -> Exec {
        self.state.errexit_ignored += 1;
        let result = self.run_list(items);
        self.state.errexit_ignored -= 1;
        result
    }

    /// 프로그램을 실행한다. 마지막 명령의 종료 상태를 돌려주고 `$?`에도 남긴다.
    pub fn run_program(&mut self, program: &Program) -> Exec {
        // 앞의 줄에서 쓰이지 않고 남은 표시가 이 줄의 종료 상태를 바꾸지 않게 한다.
        self.state.line_interrupted = false;
        let mut status = ExitStatus::SUCCESS;
        let mut skipping = false;
        for item in &program.items {
            if !skipping {
                match self.run_list(std::slice::from_ref(item)) {
                    Ok(result) => status = result,
                    Err(Interrupt::AbortLine) => {
                        // Ctrl+C가 끊은 줄은 bash처럼 130을 남긴다. 확장 오류로 버린 줄은 1이다.
                        status = if mem::take(&mut self.state.line_interrupted) {
                            ExitStatus::new(130)
                        } else {
                            FAILURE
                        };
                        self.state.last_status = status;
                        skipping = true;
                    }
                    Err(interrupt) => return Err(interrupt),
                }
            }
            if item.ends_line {
                skipping = false;
            }
        }
        Ok(status)
    }

    /// 서브쉘의 결과를 종료 상태로 바꾼다. `exit`, `return`, `break`는 서브쉘만 끝낸다.
    pub(crate) fn finish(result: Exec) -> ExitStatus {
        match result {
            Ok(status) | Err(Interrupt::Exit(status) | Interrupt::Return(status)) => status,
            Err(Interrupt::AbortLine) => FAILURE,
            Err(Interrupt::Break(_) | Interrupt::Continue(_)) => ExitStatus::SUCCESS,
        }
    }

    fn prefix(&self, line: usize) -> String {
        // 대화형 쉘에서 직접 친 명령의 오류에는 bash처럼 줄 번호를 붙이지 않는다.
        // 읽어 들인 파일(`.`) 안에서 난 오류도 그렇다.
        if self.state.interactive {
            return format!("{}: ", self.state.shell_name);
        }
        format!("{}: line {line}: ", self.name)
    }

    fn report(&mut self, line: usize, message: impl std::fmt::Display) {
        print_error(self.state, format_args!("{}{message}", self.prefix(line)));
    }

    /// 확장기를 만들어 일을 시키고, 그 사이에 실행된 명령 치환의 종료 상태를 적어 둔다.
    fn expand<T>(
        &mut self,
        work: impl FnOnce(&mut Expander<'_>) -> Result<T, ExpansionError>,
    ) -> Result<T, ExpansionError> {
        let mut expander = Expander {
            state: self.state,
            host: self.host,
            name: self.name,
            depth: self.depth,
            substituted: None,
        };
        let result = work(&mut expander);
        if let Some(status) = expander.substituted {
            self.substituted = Some(status);
        }
        result
    }

    /// 확장 오류를 알린다. bash처럼 `${x:?}`는 대화형이 아닌 쉘을 끝내고,
    /// 그 밖의 오류는 그 줄의 남은 명령을 버린다.
    fn expansion_failed(&mut self, line: usize, error: ExpansionError) -> Exec {
        self.report(line, &error);
        match error {
            // bash 5.3은 `${x:?}`와 `set -u`의 오류에서 127로 끝난다. `( )` 안에서는 1이다.
            // 대화형 쉘은 끝나지 않고 그 명령만 버린다.
            ExpansionError::Fatal(_) if self.is_interactive_top() => {
                self.state.last_status = FAILURE;
                Err(Interrupt::AbortLine)
            }
            ExpansionError::Fatal(_) => Err(Interrupt::Exit(if self.state.parenthesized {
                FAILURE
            } else {
                ExitStatus::new(127)
            })),
            ExpansionError::BadSubstitution(_) | ExpansionError::Message(_) => {
                Err(Interrupt::AbortLine)
            }
            ExpansionError::Unsupported(_) | ExpansionError::InvalidRegex(_) => Ok(FAILURE),
        }
    }

    fn run_list(&mut self, items: &[ListItem]) -> Exec {
        let mut status = ExitStatus::SUCCESS;
        for item in items {
            // `set -n`: 읽기만 하고 실행하지 않는다.
            if self.state.options.enabled("noexec") {
                return Ok(status);
            }
            // 이 쉘이 속한 백그라운드 작업을 끝내라는 요청이 왔다.
            self.job_signal()?;
            self.check_signals()?;
            status = if item.background {
                self.run_background(&item.and_or)?
            } else {
                self.run_and_or(&item.and_or)?
            };
            self.state.last_status = status;
        }
        // 마지막 명령이 도는 동안 온 신호도 여기서 처리한다. 다음 명령이 없으면 `trap`이 돌 기회가 없다
        // (서브쉘의 `trap`은 서브쉘이 끝나면 사라진다).
        self.job_signal()?;
        // `trap 'kill 0' EXIT`: 이 신호는 다음 명령이 있을 때만 본다. 끝까지 남은 것은 `conclude`가 다룬다.
        if !(self.state.leaving && self.state.signaled_itself(self.host.signals)) {
            self.check_signals()?;
        }
        Ok(status)
    }

    /// 이 쉘이 속한 백그라운드 작업에 `kill`이 왔으면 처리한다. 그 신호에 `trap`을 걸어 두었으면 죽지 않고
    /// 그것을 실행하고(`SIGKILL`은 못 건다), 아니면 그 신호로 끝낸다.
    fn job_signal(&mut self) -> Result<(), Interrupt> {
        let Some(job) = self.state.job.clone() else {
            return Ok(());
        };
        let Some(signal) = job.killed() else {
            return Ok(());
        };
        let trap = self
            .state
            .traps
            .active(u16::from(signal), false)
            .map(|trap| trap.command.clone())
            .filter(|_| signal != 9);
        let Some(command) = trap else {
            return Err(Interrupt::Exit(ExitStatus::new(128 + signal)));
        };
        job.acknowledge();
        if !command.is_empty() {
            self.run_trap(&command)?;
        }
        Ok(())
    }

    /// 새로 온 신호를 처리한다: 트랩이 있으면 실행하고, 없으면 유닉스의 기본 동작처럼 쉘을 끝낸다.
    /// 백그라운드 작업 안의 쉘은 작업 제어가 없는 bash처럼 신호를 보지 않는다.
    fn check_signals(&mut self) -> Result<(), Interrupt> {
        if self.state.job.is_some() {
            return Ok(());
        }
        if !self.state.guarded && self.state.subshell_depth == self.state.root_depth {
            // 다른 프로세스가 보낸 신호 가운데 쉘이 스스로 다루는 것들을 알려 둔다. 대화형 쉘은 bash처럼
            // SIGINT, SIGQUIT, SIGTERM에 끝나지 않는다.
            self.state.guarded = true;
            self.host.signals.guard(self.state.handled_signals());
        }
        let signals = self.state.take_signals(self.host.signals);
        if !signals.is_empty() {
            self.host.signals.noticed();
        }
        for signal in signals {
            let trap = self
                .state
                .traps
                .active(u16::from(signal), false)
                .map(|trap| trap.command.clone());
            match trap {
                Some(command) if command.is_empty() => {}
                // `trap 'kill 0' TERM`: 제 트랩이 끝없이 저를 부른다. bash는 스택이 넘쳐 죽는다.
                Some(_) if self.state.in_trap > MAX_TRAP_DEPTH => {
                    return Err(Interrupt::Exit(ExitStatus::new(128 + signal)));
                }
                Some(command) => {
                    self.run_trap(&command)?;
                }
                None if ignored_by_default(signal) => {}
                // 대화형 쉘은 bash처럼 Ctrl+C에 지금 명령만 그만두고, SIGTERM과 SIGQUIT은 무시한다.
                None if self.is_interactive_top() => match signal {
                    2 => {
                        self.state.last_status = ExitStatus::new(130);
                        self.state.line_interrupted = true;
                        return Err(Interrupt::AbortLine);
                    }
                    3 | 15 => {}
                    _ => return Err(Interrupt::Exit(ExitStatus::new(128 + signal))),
                },
                None => return Err(Interrupt::Exit(ExitStatus::new(128 + signal))),
            }
        }
        Ok(())
    }

    /// 명령 줄 하나를 다 실행한 뒤, 그 사이에 온 신호를 프롬프트로 돌아가기 전에 처리한다.
    /// 트랩이 쉘을 끝내면 그 종료 상태를 돌려준다.
    pub(crate) fn settle_signals(&mut self) -> Option<ExitStatus> {
        match self.check_signals() {
            Err(Interrupt::Exit(status)) => Some(status),
            _ => None,
        }
    }

    /// 대화형 쉘의 맨 바깥(서브쉘이나 백그라운드 작업이 아닌 곳)인가.
    fn is_interactive_top(&self) -> bool {
        self.state.interactive && self.state.subshell_depth == 0
    }

    /// 글을 here-document의 본문처럼 확장한다 (`PS1`, `PS4`): 매개변수 확장, 명령 치환, 산술 확장.
    /// `$?`는 건드리지 않는다. 확장할 수 없는 글이면 `None`.
    pub(crate) fn expand_text(&mut self, raw: &str) -> Option<String> {
        let word = parse_text(raw)?;
        let status = self.state.last_status;
        let substituted = self.substituted;
        let expanded = self.expand(|expander| expander.here_document(&word));
        self.state.last_status = status;
        self.substituted = substituted;
        let expanded = expanded.ok()?;
        Some(expanded.strip_suffix('\n').unwrap_or(&expanded).to_string())
    }

    /// 프롬프트 글(`PS1`)을 푼다.
    pub(crate) fn prompt_text(
        &mut self,
        raw: &str,
        history_number: usize,
        command_number: usize,
    ) -> String {
        let substituted = self.substituted;
        let text = self
            .expand(|expander| Ok(expander.prompt(raw, history_number, command_number)))
            .unwrap_or_else(|_| raw.to_string());
        self.substituted = substituted;
        text
    }

    /// 명령 이름이 별명이면 풀어서 실행한다. 별명이 아니면 `None`.
    ///
    /// bash는 읽을 때 별명을 풀지만 여기서는 실행할 때 푼다: 별명의 값 뒤에 나머지 인자를 다시 적어 붙이고
    /// 그 글을 읽어 실행한다. 그래서 별명을 정의한 그 줄에서도 바로 쓸 수 있다.
    fn run_alias(&mut self, command: &SimpleCommand) -> Option<Exec> {
        if self.state.aliases.is_empty() || !self.state.options.shopt_enabled("expand_aliases") {
            return None;
        }
        // 따옴표나 백슬래시가 없는 글자 그대로의 이름만 별명으로 본다 (`\ls`는 별명을 피한다).
        let literal = |word: &CommandWord| match word {
            CommandWord::Word(word) => match word.parts.as_slice() {
                [WordPart::Literal(name)] => Some(name.clone()),
                _ => None,
            },
            CommandWord::Assignment(_) => None,
        };
        let mut text = String::new();
        let mut names = Vec::new();
        let mut used = 0;
        // 값이 공백으로 끝나는 별명은 다음 단어도 별명으로 풀어 본다.
        while let Some(name) = command.words.get(used).and_then(literal) {
            if self.state.expanding_aliases.contains(&name) || names.contains(&name) {
                break;
            }
            let Some(value) = self.state.aliases.get(&name) else {
                break;
            };
            text.push_str(value);
            text.push(' ');
            let chained = value.ends_with([' ', '\t']);
            names.push(name);
            used += 1;
            if !chained {
                break;
            }
        }
        if used == 0 {
            return None;
        }
        let prefix = SimpleCommand {
            line: command.line,
            assignments: command.assignments.clone(),
            words: Vec::new(),
            redirects: Vec::new(),
        };
        let rest = SimpleCommand {
            line: command.line,
            assignments: Vec::new(),
            words: command.words[used..].to_vec(),
            redirects: command.redirects.clone(),
        };
        let source = format!(
            "{} {text}{}",
            printer::simple_command(&prefix),
            printer::simple_command(&rest)
        );
        let line = self.fixed_line.unwrap_or(command.line);
        let frame = Frame {
            name: self.name,
            syntax_prefix: format!("{}: ", self.name),
            fixed_line: Some(line),
            line_base: line.saturating_sub(1),
        };
        let depth = self.state.expanding_aliases.len();
        self.state.expanding_aliases.extend(names);
        let result = run_source::execute(&source, &frame, self.state, self.host, self.depth);
        self.state.expanding_aliases.truncate(depth);
        Some(result)
    }

    /// 트랩의 명령을 지금 쉘에서 실행한다. `$?`는 트랩이 끝난 뒤 원래 값으로 돌아온다.
    fn run_trap(&mut self, command: &str) -> Exec {
        let saved = self.state.last_status;
        let frame = Frame {
            name: self.name,
            syntax_prefix: format!("{}: ", self.name),
            fixed_line: Some(self.line),
            line_base: self.line.saturating_sub(1),
        };
        self.state.in_trap += 1;
        let result = run_source::execute(command, &frame, self.state, self.host, self.depth);
        self.state.in_trap -= 1;
        self.state.last_status = saved;
        result
    }

    /// `ERR`, `DEBUG`, `RETURN` 트랩의 명령. 서브쉘은 `set -E`(`ERR`)나 `set -T`(`DEBUG`, `RETURN`)일 때만
    /// 물려받은 것을 실행한다. 함수가 물려받지 않는 것은 `call_function`이 치워 둔다.
    fn trap_command(&self, key: u16) -> Option<String> {
        if self.state.traps.is_empty() || self.state.in_trap > 0 {
            return None;
        }
        let kept = self.state.options.enabled(if key == traps::ERR {
            "errtrace"
        } else {
            "functrace"
        });
        Some(self.state.traps.active(key, kept)?.command.clone())
    }

    /// 쉘이나 서브쉘을 끝맺는다: 결과를 종료 상태로 바꾸고 `EXIT` 트랩을 실행한다.
    /// 트랩 안의 `exit N`은 종료 상태를 바꾼다.
    pub(crate) fn conclude(&mut self, result: Exec) -> ExitStatus {
        let mut status = Self::finish(result);
        if let Some(trap) = self.state.traps.take_exit()
            && !trap.command.is_empty()
        {
            self.state.last_status = status;
            let outer = std::mem::replace(&mut self.state.leaving, true);
            let mut result = self.run_trap(&trap.command);
            // 트랩의 마지막 명령이 제게 보낸 신호: 그 신호의 트랩은 돌고, 기본 동작(끝내기)은 이미 끝나는 중이라 할 일이 없다.
            // 걸었던 트랩을 푼 신호는 예외다 (`trap 'trap - TERM; kill 0' INT TERM EXIT`).
            if let Ok(last) = result {
                self.state.last_status = last;
                for signal in self.state.take_signals(self.host.signals) {
                    let key = u16::from(signal);
                    let trap = self.state.traps.active(key, false);
                    match trap.map(|trap| trap.command.clone()) {
                        Some(command) if command.is_empty() => continue,
                        Some(command) => result = self.run_trap(&command),
                        None if self.state.traps.is_released(key)
                            && !ignored_by_default(signal) =>
                        {
                            result = Err(Interrupt::Exit(ExitStatus::new(128 + signal)));
                        }
                        None => continue,
                    }
                    if result.is_err() {
                        break;
                    }
                }
            }
            self.state.leaving = outer;
            if let Err(Interrupt::Exit(code)) = result {
                status = code;
            }
        }
        status
    }

    fn job_table(&self) -> MutexGuard<'_, JobTable> {
        self.state
            .jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// `명령 &`: 쉘 상태를 복제한 서브쉘을 스레드에서 돌리고 기다리지 않는다.
    fn run_background(&mut self, node: &AndOr) -> Exec {
        let control = Arc::new(JobControl::new(self.host.launcher.new_group()));
        control.ignore(self.state.traps.ignored());
        control.lead(self.state.foreground.is_some() || self.state.options.enabled("monitor"));
        let (owner, job) = {
            let mut table = self.job_table();
            let owner = table.new_owner();
            let job = table.add(
                printer::and_or(node),
                Arc::clone(&control),
                self.state.job_owner,
            );
            (owner, job)
        };
        // `! 명령 &`: bash는 파이프라인 하나를 백그라운드로 돌릴 때 `!`를 그 작업의 종료 상태에 반영하지
        // 않는다 (`! true & wait $!`는 0). `! a && b &`처럼 목록 안의 것은 그대로다.
        let mut node = node.clone();
        if node.rest.is_empty() {
            node.first.negated = false;
        }
        let mut state = self.state.clone();
        state.subshell_depth += 1;
        // `( … ) &`에서는 그 괄호가 곧 작업이다 (bash는 서브쉘을 하나만 만든다).
        let wrapped = node.rest.is_empty()
            && matches!(
                node.first.commands.as_slice(),
                [Command::Compound(CompoundCommand::Subshell(_), _, _)]
            );
        control.settle(state.subshell_depth + usize::from(wrapped));
        state.traps.enter_subshell();
        state.job = Some(Arc::clone(&control));
        state.foreground = None;
        state.job_owner = owner;
        // 작업 제어가 없는 bash처럼 백그라운드 명령의 표준 입력은 `/dev/null`이다.
        if let Ok(null) = self.host.streams.open("NUL", JobOpenMode::Read) {
            state.descriptors.set(0, null);
        }
        // 외부 프로그램 하나를 띄우는 명령이면 `$!`가 그 프로세스의 ID가 되게 한다.
        let simple = node.rest.is_empty()
            && !node.first.negated
            && node.first.timed.is_none()
            && matches!(node.first.commands.as_slice(), [Command::Simple(_)]);
        // 그 밖의 것(`{ a; b; } &`, `a | b &`, `a && b &`)은 새 프로세스의 서브쉘이 실행하고, `$!`는 그
        // 프로세스의 ID다. 쉘 안의 스레드로 돌리면 쉘이 끝날 때 그것이 끝나기를 기다려야 한다.
        let (sender, receiver) = mpsc::channel();
        let report = Some(sender);
        let host = self.host;
        let name = self.name.to_string();
        let (depth, line, fixed_line) = (self.depth, self.line, self.fixed_line);
        let finisher = JobFinisher(job.clone());
        let spawned = thread::Builder::new()
            .stack_size(SUBSHELL_STACK_SIZE)
            .spawn(move || {
                let finisher = finisher;
                let mut executor = Executor::new(&mut state, host, &name, depth);
                executor.line = line;
                executor.fixed_line = fixed_line;
                executor.job_report = report;
                // 이름 붙은 파이프에 이은 명령은 여는 것부터 새 프로세스가 한다. 상대 쪽이 늦게 열어도 이 쉘은 `$!`를
                // 알고, 기다리지 않고 끝날 수 있다 (`echo x > 파이프 & exit`).
                let handed = if executor.starts_at_a_fifo(&node) {
                    executor.run_in_new_shell(&Work::List(node.clone()))
                } else if simple {
                    None
                } else {
                    executor.hand_over_list(&node)
                };
                let result = match handed {
                    Some(result) => result,
                    None => {
                        // 새 프로세스를 띄우지 못했다. 이 스레드에서 돌린다. 단순 명령이 아니면 `$!`는 가짜 번호다.
                        if !simple {
                            executor.job_report = None;
                        }
                        executor.run_and_or(&node)
                    }
                };
                // 마지막 명령이 도는 동안 온 `kill`에 `trap`이 있으면 끝나기 전에 실행한다.
                let result = match executor.job_signal() {
                    Ok(()) => result,
                    Err(interrupt) => Err(interrupt),
                };
                let status = executor.conclude(result);
                finisher.0.finish(match control.killed() {
                    Some(signal) => ExitStatus::new(128 + signal),
                    None => status,
                });
            });
        if let Err(error) = spawned {
            self.report(
                self.line,
                format_args!("cannot start a background job: {}", describe(&error)),
            );
            return Ok(FAILURE);
        }
        let pid = match receiver.recv() {
            Ok(pid) => {
                self.job_table().set_pid(job.number, pid);
                pid
            }
            Err(_) => job.pid,
        };
        self.state.last_background = Some(pid);
        // 대화형 쉘은 시작한 작업의 번호를 알린다.
        if self.is_interactive_top() {
            print_error(self.state, format_args!("[{}] {pid}", job.number));
        }
        Ok(ExitStatus::SUCCESS)
    }

    /// 명령 하나이고, 그 리디렉션이 이름 붙은 파이프를 여는가. 미리 확장해도 달라지는 것이 없는 이름만 본다.
    fn starts_at_a_fifo(&mut self, node: &AndOr) -> bool {
        fn harmless(parts: &[WordPart]) -> bool {
            parts.iter().all(|part| match part {
                WordPart::Literal(_) | WordPart::QuotedLiteral(_) => true,
                WordPart::DoubleQuoted(parts) => harmless(parts),
                WordPart::Parameter(one) => {
                    one.index.is_none() && !one.indirect && one.op.is_none()
                }
                _ => false,
            })
        }
        let redirects = match node.first.commands.as_slice() {
            [Command::Simple(simple)] => &simple.redirects,
            [Command::Compound(_, redirects, _)] => redirects,
            _ => return false,
        };
        node.rest.is_empty()
            && redirects.iter().any(|redirect| {
                let Redirect::File { target, .. } = redirect else {
                    return false;
                };
                harmless(&target.parts)
                    && self
                        .expand(|expander| expander.fields([target]))
                        .is_ok_and(|words| matches!(words.as_slice(), [name] if self.is_fifo(name)))
            })
    }

    fn is_fifo(&self, name: &str) -> bool {
        let path = path::resolve(self.state.directory(), name);
        self.host.files.special(&path) == Some(Special::Pipe)
    }

    /// 백그라운드로 돌린 목록을 새 프로세스의 서브쉘에 넘긴다. 넘기지 못했으면 `None`이다.
    ///
    /// 묶음 하나에 리디렉션이 붙은 꼴(`{ … } > 기록 2>&1 &`)이면 리디렉션은 여기서 먼저 한다. 새 프로세스가
    /// 처음부터 그 파일을 표준 입출력으로 받아야, 이 쉘의 표준 출력(파이프일 수 있다)을 쥐지 않는다. 그래야 이
    /// 쉘의 출력을 읽는 쪽이 백그라운드 작업이 끝나기를 기다리지 않는다 (bash와 같다).
    fn hand_over_list(&mut self, node: &AndOr) -> Option<Exec> {
        if node.rest.is_empty()
            && !node.first.negated
            && node.first.timed.is_none()
            && let [Command::Compound(compound, redirects, line)] = node.first.commands.as_slice()
            && !redirects.is_empty()
        {
            let line = self.at_line(*line);
            let saved = match self.redirect(redirects, line) {
                Ok(Some(saved)) => saved,
                // 리디렉션이 실패했다. 알림은 이미 나갔다.
                Ok(None) => return Some(Ok(FAILURE)),
                Err(interrupt) => return Some(Err(interrupt)),
            };
            let bare = AndOr {
                first: Pipeline {
                    negated: false,
                    timed: None,
                    commands: vec![Command::Compound(compound.clone(), Vec::new(), line)],
                },
                rest: Vec::new(),
            };
            let result = self.run_in_new_shell(&Work::List(bare));
            // 넘기지 못했으면 부른 쪽이 원래 명령을 이 스레드에서 돌린다. 리디렉션은 그때 다시 한다.
            self.undo(saved);
            return result;
        }
        self.run_in_new_shell(&Work::List(node.clone()))
    }

    /// 이 서브쉘이 할 일을 새 프로세스에 넘겨 돌리고 끝나기를 기다린다. 띄우지 못했으면 `None`이다: 부른 쪽이
    /// 쉘 안에서 돌린다 (그때까지 아무 일도 하지 않았다).
    ///
    /// Windows에는 `fork`가 없다. 쉘의 상태(변수, 함수, 옵션, 트랩 등)를 싸서 넘기면 새 프로세스가 그것을 풀어
    /// 같은 자리에서 이어 간다. 열린 fd는 핸들로 물려준다.
    fn run_in_new_shell(&mut self, work: &Work) -> Option<Exec> {
        let program = self.host.launcher.linux_runner()?;
        let mut packer = Packer::new();
        packer.byte(PARCEL_VERSION);
        match work {
            Work::List(node) => {
                packer.byte(0);
                codec::pack_and_or(&mut packer, node);
            }
            Work::Call {
                arguments,
                lookup,
                arrays,
            } => {
                packer.byte(1);
                packer.list(arguments, |packer, argument| packer.text(argument));
                let Lookup {
                    functions,
                    builtins,
                    external,
                } = lookup;
                packer.flag(*functions);
                packer.flag(*builtins);
                packer.flag(*external);
                packer.list(arrays, |packer, literal| {
                    packer.list(literal, |packer, (key, value)| {
                        packer.maybe(key.as_ref(), |packer, key| packer.text(key));
                        packer.text(value);
                    });
                });
            }
        }
        packer.text(self.name);
        packer.size(self.depth);
        packer.size(self.line);
        packer.maybe(self.fixed_line.as_ref(), |packer, line| packer.size(*line));
        let body = |packer: &mut Packer, body: &FunctionBody| match body
            .downcast_ref::<FunctionDefinition>()
        {
            Some(definition) => {
                codec::pack_function(packer, definition);
                true
            }
            None => false,
        };
        if !self.state.pack(&mut packer, &body) {
            return None;
        }
        let state = packer.finish();
        let request = ProcessRequest {
            program,
            // 첫 인자는 늘 `zacosh`다. `$0`(스크립트 이름일 수 있다)을 쓰면 안 된다: 실행 파일은 첫 인자의
            // 이름으로 제가 도구인지 설치 파일인지를 가린다 (`bash ./test`, `zacosh setup.sh`). `$0`은
            // 건네는 상태에 들어 있다.
            command_line: CommandLine::Arguments(vec![
                "zacosh".to_string(),
                SUBSHELL_OPTION.to_string(),
            ]),
            environment: self.state.environment(),
            directory: self.state.directory().to_string(),
            // 작업 안에서 띄운 것은 그 작업의 프로세스 묶음에 든다.
            group: self.state.job.as_ref().and_then(|job| job.group().cloned()),
            terminal: false,
            descriptors: true,
        };
        let stdio = [0, 1, 2].map(|fd| self.state.descriptors.get(fd));
        let extra = self.state.descriptors.extra();
        // 백그라운드 작업의 명령이면 `$!`가 이 프로세스의 번호가 된다.
        let mut report = self.job_report.take();
        let mut started = |process_id| {
            if let Some(report) = report.take() {
                let _ = report.send(process_id);
            }
        };
        let spawned = self
            .host
            .launcher
            .spawn_shell(&request, stdio, &extra, &state, &mut started);
        let mut process = match spawned {
            Ok(process) => process,
            Err(_) => {
                // 띄우지 못했다. `$!`를 알릴 길을 돌려놓는다: 부른 쪽이 쉘 안에서 돌린다.
                self.job_report = report;
                return None;
            }
        };
        self.release_streams();
        Some(match process.wait() {
            Ok(code) => Ok(exit_status_of(code)),
            Err(error) => {
                self.report(
                    self.line,
                    format_args!("cannot wait for the subshell: {}", describe(&error)),
                );
                Ok(CANNOT_EXECUTE)
            }
        })
    }

    fn run_and_or(&mut self, node: &AndOr) -> Exec {
        let mut status = self.run_checked(&node.first, node.rest.is_empty())?;
        self.state.last_status = status;
        for (index, (op, pipeline)) in node.rest.iter().enumerate() {
            // `kill $$ && echo 끝`: 이 쉘을 끝내는 신호면 뒤의 것을 실행하지 않는다.
            self.check_signals()?;
            let run = match op {
                AndOrOp::And => status.is_success(),
                AndOrOp::Or => !status.is_success(),
            };
            if run {
                status = self.run_checked(pipeline, index + 1 == node.rest.len())?;
                self.state.last_status = status;
            }
        }
        Ok(status)
    }

    /// 파이프라인을 실행하고 `set -e`를 적용한다.
    ///
    /// bash의 규칙: `&&`와 `||`의 마지막이 아닌 자리와 `!` 뒤에서는 실패를 못 본 척하고,
    /// 그 안에서 실행되는 것들(함수 본문 등)도 모두 그렇다. 실패를 보는 것은 단순 명령,
    /// `( )`, `(( ))`, `[[ ]]`, 여러 단계의 파이프라인이다. `{ }`, `if`, 루프, `case`는
    /// 안에서 이미 판단했으므로 다시 보지 않는다.
    fn run_checked(&mut self, pipeline: &Pipeline, last: bool) -> Exec {
        let ignored = !last || pipeline.negated;
        if ignored {
            self.state.errexit_ignored += 1;
        }
        let result = self.run_pipeline(pipeline);
        if ignored {
            self.state.errexit_ignored -= 1;
        }
        let status = result?;
        let checked = match pipeline.commands.as_slice() {
            [Command::Simple(_)] => true,
            [Command::Compound(compound, _, _)] => matches!(
                compound,
                CompoundCommand::Subshell(_)
                    | CompoundCommand::Arithmetic(_)
                    | CompoundCommand::Conditional(_)
            ),
            [Command::FunctionDefinition(_)] => false,
            _ => true,
        };
        if checked && !ignored && !status.is_success() && self.state.errexit_ignored == 0 {
            if let Some(command) = self.trap_command(traps::ERR) {
                // 트랩이 보는 `$?`는 실패한 명령의 종료 상태다.
                self.state.last_status = status;
                self.run_trap(&command)?;
            }
            if self.state.options.enabled("errexit") {
                return Err(Interrupt::Exit(status));
            }
        }
        Ok(status)
    }

    fn run_pipeline(&mut self, node: &Pipeline) -> Exec {
        let Some(format) = node.timed else {
            return self.run_untimed(node);
        };
        let started = Instant::now();
        let before = self.host.launcher.cpu_times().total();
        let result = self.run_untimed(node);
        let real = started.elapsed();
        let after = self.host.launcher.cpu_times().total();
        let user = after.user.saturating_sub(before.user);
        let system = after.system.saturating_sub(before.system);
        // `TIMEFORMAT`이 있으면 그 꼴로, 없으면 bash의 기본 꼴로 쓴다. 빈 값이면 쓰지 않는다.
        let template = match (format, self.state.get("TIMEFORMAT")) {
            (TimeFormat::Posix, _) => "real %2R\nuser %2U\nsys %2S".to_string(),
            (TimeFormat::Default, Some(custom)) => custom.to_string(),
            (TimeFormat::Default, None) => "\nreal\t%3lR\nuser\t%3lU\nsys\t%3lS".to_string(),
        };
        if !template.is_empty() {
            let text = time_report(&template, real, user, system);
            print_error(self.state, format_args!("{text}"));
        }
        result
    }

    fn run_untimed(&mut self, node: &Pipeline) -> Exec {
        let status = match node.commands.as_slice() {
            [command] => {
                let status = self.run_command(command)?;
                self.state.pipe_status = vec![status];
                status
            }
            commands => {
                // 멈추면 작업 표에 파이프라인 전체가 보이게 한다.
                let front = self.front().filter(|_| !self.state.stage);
                if let Some(front) = &front {
                    front.set_label(Some(printer::and_or(&AndOr {
                        first: Pipeline {
                            negated: false,
                            timed: None,
                            commands: commands.to_vec(),
                        },
                        rest: Vec::new(),
                    })));
                }
                let status = self.run_pipe(commands);
                if let Some(front) = &front {
                    front.set_label(None);
                }
                status
            }
        };
        Ok(if node.negated {
            ExitStatus::new(u8::from(status.is_success()))
        } else {
            status
        })
    }

    /// `a | b | c`: 단계마다 쉘 상태를 복제한 서브쉘을 스레드로 돌리고 파이프로 잇는다.
    /// 종료 상태는 마지막 단계의 것이다.
    fn run_pipe(&mut self, commands: &[Command]) -> ExitStatus {
        let mut stages = Vec::with_capacity(commands.len());
        let mut input: Option<Descriptor> = None;
        for index in 0..commands.len() {
            let mut state = self.state.clone();
            state.parenthesized = false;
            state.traps.enter_subshell();
            state.stage = true;
            if let Some(input) = input.take() {
                state.descriptors.set(0, input);
            }
            if index + 1 < commands.len() {
                match self.host.streams.pipe() {
                    Ok((reader, writer)) => {
                        state.descriptors.set(1, writer);
                        input = Some(reader);
                    }
                    Err(error) => {
                        let line = self.line;
                        self.report(
                            line,
                            format_args!("cannot create a pipe: {}", describe(&error)),
                        );
                        return FAILURE;
                    }
                }
            }
            stages.push(state);
        }
        // 각 단계의 상태는 스레드로 옮겨 간다. 단계가 끝나 상태가 사라지면 그 단계가 쥔 파이프 끝이
        // 닫혀서, 앞 단계는 쓰기 오류를 받고 뒤 단계는 입력의 끝을 본다.
        let (host, name, depth, line) = (self.host, self.name, self.depth, self.line);
        let statuses: Vec<ExitStatus> = thread::scope(|scope| {
            let workers: Vec<_> = stages
                .into_iter()
                .zip(commands)
                .map(|(mut state, command)| {
                    // 단계가 프로세스를 기다리는 동안에만 Ctrl+Z로 멈출 수 있다.
                    let front = state.foreground.clone();
                    if let Some(front) = &front {
                        front.stage_started();
                    }
                    let finished = front.clone();
                    let worker = thread::Builder::new()
                        .stack_size(SUBSHELL_STACK_SIZE)
                        .spawn_scoped(scope, move || {
                            let mut executor = Executor::new(&mut state, host, name, depth);
                            executor.line = line;
                            executor.whole = true;
                            let result = executor.run_command(command);
                            let status = executor.conclude(result);
                            // 단계가 쥔 파이프 끝을 먼저 닫는다. 그래야 남은 단계가 끝을 본다.
                            drop(state);
                            if let Some(front) = &finished {
                                front.stage_finished();
                            }
                            status
                        });
                    if let (Err(_), Some(front)) = (&worker, &front) {
                        front.stage_finished();
                    }
                    worker
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| {
                    worker
                        .ok()
                        .and_then(|worker| worker.join().ok())
                        .unwrap_or(FAILURE)
                })
                .collect()
        });
        // `set -o pipefail`: 실패한 단계가 있으면 그중 마지막 것의 종료 상태다.
        let failed = statuses.iter().rev().find(|status| !status.is_success());
        let status = match failed {
            Some(failed) if self.state.options.enabled("pipefail") => *failed,
            _ => statuses.last().copied().unwrap_or(ExitStatus::SUCCESS),
        };
        self.state.pipe_status = statuses;
        status
    }

    fn run_command(&mut self, command: &Command) -> Exec {
        let mark = self.state.process_files.len();
        let result = self.dispatch_command(command);
        self.release_files(mark);
        result
    }

    /// 명령이 끝났다. 그 명령의 프로세스 치환이 만든 임시 파일을 정리한다:
    /// `>(명령)`이면 받은 명령이 파일에 쓴 것을 명령에 먹이고, 파일을 지운다.
    fn release_files(&mut self, mark: usize) {
        if self.state.process_files.len() <= mark {
            return;
        }
        for file in self.state.process_files.split_off(mark) {
            if let Some(program) = file
                .consumer
                .and_then(|consumer| consumer.downcast::<Program>().ok())
                && let Ok(input) = self.host.streams.open(&file.path, JobOpenMode::Read)
            {
                run_isolated(
                    self.state,
                    self.host,
                    self.name,
                    self.depth,
                    &program,
                    |child| child.descriptors.set(0, input),
                );
            }
            let _ = self.host.files.remove(&file.path);
        }
    }

    /// 리디렉션에 쓴 프로세스 치환 `< <(명령)`, `> >(명령)`: 명령을 서브쉘에서 돌리고, 그 출력(또는 입력)에
    /// 이어진 파이프의 이쪽 끝을 준다. 명령은 쉘과 나란히 돈다. `$!`로 기다릴 수 있다.
    fn stream_substitution(
        &mut self,
        output: bool,
        program: &Program,
    ) -> Result<Descriptor, RedirectFailure> {
        let (reader, writer) = self.host.streams.pipe().map_err(|error| {
            RedirectFailure::Message(format!(
                "cannot make pipe for process substitution: {}",
                describe(&error)
            ))
        })?;
        // `>(명령)`은 명령이 읽고 쉘이 쓴다. `<(명령)`은 그 반대다.
        let (ours, theirs, fd) = if output {
            (writer, reader, 0)
        } else {
            (reader, writer, 1)
        };
        let mut child = self.state.clone();
        child.subshell_depth += 1;
        child.foreground = None;
        child.traps.enter_subshell();
        child.parenthesized = false;
        child.process_files.clear();
        child.descriptors.set(fd, theirs);
        let job = {
            let control = Arc::new(JobControl::new(self.host.launcher.new_group()));
            let owner = self.state.job_owner;
            self.job_table()
                .add_hidden("process substitution".to_string(), control, owner)
        };
        let pid = job.pid;
        let finisher = JobFinisher(job);
        let host = self.host;
        let name = self.name.to_string();
        let depth = self.depth;
        let program = program.clone();
        let spawned = thread::Builder::new()
            .stack_size(SUBSHELL_STACK_SIZE)
            .spawn(move || {
                let finisher = finisher;
                let status = {
                    let mut executor = Executor::new(&mut child, host, &name, depth);
                    let result = executor.run_program(&program);
                    executor.conclude(result)
                };
                // 파이프를 닫은 다음에 끝났다고 알린다.
                drop(child);
                finisher.0.finish(status);
            });
        if let Err(error) = spawned {
            return Err(RedirectFailure::Message(format!(
                "cannot start a process substitution: {}",
                describe(&error)
            )));
        }
        self.state.last_background = Some(pid);
        Ok(ours)
    }

    fn dispatch_command(&mut self, command: &Command) -> Exec {
        // 안쪽 명령은 단계의 전부가 아니다.
        self.hands_over = std::mem::take(&mut self.whole);
        match command {
            Command::Simple(simple) => self.run_simple(simple),
            Command::Compound(compound, redirects, line) => {
                let line = self.at_line(*line);
                let Some(saved) = self.redirect(redirects, line)? else {
                    return Ok(FAILURE);
                };
                let result = self.run_compound(compound);
                self.undo(saved);
                result
            }
            Command::FunctionDefinition(definition) => {
                let body: FunctionBody = Arc::new(definition.clone());
                let source = self.state.current_source().to_string();
                self.state
                    .function_sources
                    .insert(definition.name.clone(), source);
                self.state.functions.insert(definition.name.clone(), body);
                Ok(ExitStatus::SUCCESS)
            }
        }
    }

    fn run_compound(&mut self, compound: &CompoundCommand) -> Exec {
        match compound {
            CompoundCommand::BraceGroup(items) => self.run_list(items),
            CompoundCommand::Subshell(items) => {
                let mut state = self.state.clone();
                state.subshell_depth += 1;
                state.traps.enter_subshell();
                state.parenthesized = true;
                let mut executor = Executor::new(&mut state, self.host, self.name, self.depth);
                executor.line = self.line;
                executor.fixed_line = self.fixed_line;
                executor.sole_nohup = std::mem::take(&mut self.sole_nohup);
                // `( 명령 )`처럼 명령이 하나면 그 서브쉘이 곧 그 명령이다.
                executor.whole = is_one_command(items);
                self.hand_over();
                let result = executor.run_list(items);
                Ok(executor.conclude(result))
            }
            CompoundCommand::If {
                branches,
                else_body,
            } => {
                for branch in branches {
                    if self.run_condition(&branch.condition)?.is_success() {
                        return self.run_list(&branch.body);
                    }
                }
                match else_body {
                    Some(body) => self.run_list(body),
                    None => Ok(ExitStatus::SUCCESS),
                }
            }
            CompoundCommand::While { condition, body } => self.run_while(condition, body, false),
            CompoundCommand::Until { condition, body } => self.run_while(condition, body, true),
            CompoundCommand::For {
                variable,
                words,
                body,
            } => {
                let line = self.line;
                let values = match words {
                    Some(words) => match self.expand(|expander| expander.fields(words)) {
                        Ok(values) => values,
                        Err(error) => return self.expansion_failed(line, error),
                    },
                    None => self.state.positional.clone(),
                };
                let shown = match words {
                    Some(_) => {
                        let words: Vec<String> = values
                            .iter()
                            .map(|value| quoting::argument(value))
                            .collect();
                        format!("for {variable} in {}", words.join(" "))
                    }
                    None => format!("for {variable} in \"$@\""),
                };
                self.in_loop(|executor| {
                    let mut status = ExitStatus::SUCCESS;
                    for value in values {
                        if executor.state.options.enabled("xtrace") {
                            executor.trace(&shown);
                        }
                        if let Err(error) = executor.state.set(variable, value) {
                            executor.report(line, error);
                            return Ok(FAILURE);
                        }
                        if !executor.run_body(body, &mut status)? {
                            break;
                        }
                    }
                    Ok(status)
                })
            }
            CompoundCommand::ArithmeticFor {
                init,
                condition,
                update,
                body,
            } => {
                if !is_blank(init)
                    && let Err(status) = self.arithmetic_command(init, true)?
                {
                    return Ok(status);
                }
                self.in_loop(|executor| {
                    let mut status = ExitStatus::SUCCESS;
                    loop {
                        // 조건이 비어 있으면 참이다.
                        if !is_blank(condition) {
                            match executor.arithmetic_command(condition, true)? {
                                Ok(0) => break,
                                Ok(_) => {}
                                Err(status) => return Ok(status),
                            }
                        }
                        if !executor.run_body(body, &mut status)? {
                            break;
                        }
                        if !is_blank(update)
                            && let Err(status) = executor.arithmetic_command(update, true)?
                        {
                            return Ok(status);
                        }
                    }
                    Ok(status)
                })
            }
            CompoundCommand::Select {
                variable,
                words,
                body,
            } => {
                let line = self.line;
                let items = match words {
                    Some(words) => match self.expand(|expander| expander.fields(words)) {
                        Ok(values) => values,
                        Err(error) => return self.expansion_failed(line, error),
                    },
                    None => self.state.positional.clone(),
                };
                if items.is_empty() {
                    return Ok(ExitStatus::SUCCESS);
                }
                self.in_loop(|executor| {
                    let mut status = ExitStatus::SUCCESS;
                    let mut show_menu = true;
                    loop {
                        if show_menu {
                            let columns = executor
                                .state
                                .get("COLUMNS")
                                .and_then(|value| value.parse().ok())
                                .filter(|columns| *columns > 0)
                                .unwrap_or(80);
                            let menu = select_menu(&items, columns);
                            executor.write_error(&menu);
                        }
                        let prompt = executor.state.get("PS3").unwrap_or("#? ").to_string();
                        executor.write_error(&prompt);
                        let Some(reply) = executor.read_line() else {
                            // 입력이 끝났다. bash처럼 표준 출력에 줄을 바꾸고 실패로 끝낸다.
                            if let Some(stream) = executor.state.descriptors.get(1) {
                                let _ = write_all(&**stream, b"\n");
                            }
                            return Ok(FAILURE);
                        };
                        // 빈 줄이면 메뉴를 다시 보여 준다.
                        show_menu = reply.is_empty();
                        if show_menu {
                            continue;
                        }
                        let choice = reply
                            .trim()
                            .parse::<usize>()
                            .ok()
                            .and_then(|number| number.checked_sub(1))
                            .and_then(|index| items.get(index))
                            .cloned()
                            .unwrap_or_default();
                        if let Err(error) = executor
                            .state
                            .set("REPLY", reply)
                            .and_then(|()| executor.state.set(variable, choice))
                        {
                            executor.report(line, error);
                            return Ok(FAILURE);
                        }
                        if !executor.run_body(body, &mut status)? {
                            return Ok(status);
                        }
                    }
                })
            }
            CompoundCommand::Case { subject, arms } => {
                let line = self.line;
                let subject = match self.expand(|expander| expander.scalar(subject)) {
                    Ok(subject) => subject,
                    Err(error) => return self.expansion_failed(line, error),
                };
                if self.state.options.enabled("xtrace") {
                    self.trace(format_args!(
                        "case {} in",
                        quoting::argument(&self.state.units(&subject))
                    ));
                }
                let mut status = ExitStatus::SUCCESS;
                // `;&` 뒤의 가지는 패턴을 보지 않고 실행한다.
                let mut fall_through = false;
                for arm in arms {
                    let mut matched = fall_through;
                    for pattern in &arm.patterns {
                        if matched {
                            break;
                        }
                        match self.expand(|expander| expander.pattern(pattern)) {
                            Ok(pieces) => {
                                matched = Pattern::new(&pieces).matches(&self.state.units(&subject))
                            }
                            Err(error) => return self.expansion_failed(line, error),
                        }
                    }
                    if !matched {
                        continue;
                    }
                    status = self.run_list(&arm.body)?;
                    match arm.terminator {
                        CaseTerminator::Break => break,
                        CaseTerminator::FallThrough => fall_through = true,
                        CaseTerminator::TestNext => fall_through = false,
                    }
                }
                Ok(status)
            }
            CompoundCommand::Arithmetic(expression) => {
                Ok(match self.arithmetic_command(expression, false)? {
                    Ok(0) => FAILURE,
                    Ok(_) => ExitStatus::SUCCESS,
                    Err(status) => status,
                })
            }
            CompoundCommand::Conditional(expression) => {
                let line = self.line;
                let marker = self
                    .state
                    .options
                    .enabled("xtrace")
                    .then(|| self.trace_marker());
                match self.expand(|expander| {
                    conditional::evaluate(expander, expression, marker.as_deref())
                }) {
                    Ok(true) => Ok(ExitStatus::SUCCESS),
                    Ok(false) => Ok(FAILURE),
                    Err(ExpansionError::Message(message)) => {
                        self.report(line, format_args!("[[: {message}"));
                        Ok(FAILURE)
                    }
                    Err(
                        error @ (ExpansionError::Unsupported(_) | ExpansionError::InvalidRegex(_)),
                    ) => {
                        self.report(line, format_args!("[[: {error}"));
                        Ok(ExitStatus::SHELL_ERROR)
                    }
                    Err(error) => self.expansion_failed(line, error),
                }
            }
        }
    }

    // ---- 루프와 함수 ----

    /// 루프 하나를 돈다. 그동안 `break`와 `continue`가 루프 안임을 알 수 있게 깊이를 올려 둔다.
    fn in_loop(&mut self, run: impl FnOnce(&mut Self) -> Exec) -> Exec {
        self.state.loop_depth += 1;
        let result = run(self);
        self.state.loop_depth -= 1;
        result
    }

    /// 루프의 본문을 한 번 실행하고, 루프를 계속 돌지 알려 준다.
    /// 여러 겹을 나가는 `break N`과 `continue N`은 한 겹 줄여 바깥 루프로 넘긴다.
    fn run_body(&mut self, body: &[ListItem], status: &mut ExitStatus) -> Result<bool, Interrupt> {
        match self.run_list(body) {
            Ok(result) => {
                *status = result;
                Ok(true)
            }
            Err(Interrupt::Break(levels)) => {
                *status = self.state.last_status;
                if levels > 1 {
                    Err(Interrupt::Break(levels - 1))
                } else {
                    Ok(false)
                }
            }
            Err(Interrupt::Continue(levels)) => {
                *status = self.state.last_status;
                if levels > 1 {
                    Err(Interrupt::Continue(levels - 1))
                } else {
                    Ok(true)
                }
            }
            Err(other) => Err(other),
        }
    }

    /// `while`과 `until`. 종료 상태는 마지막으로 실행한 본문의 것이고, 한 번도 돌지 않았으면 0이다.
    /// 표준 오류에 글자를 그대로 쓴다 (`select`의 메뉴와 프롬프트).
    fn write_error(&self, text: &str) {
        if let Some(stream) = self.state.descriptors.get(2) {
            let _ = write_all(&**stream, &raw_bytes::bytes(text));
        }
    }

    /// 표준 입력에서 한 줄을 읽는다. 줄바꿈(과 그 앞의 CR)은 뗀다. 더 읽을 것이 없으면 `None`이다.
    /// 뒤에 올 명령이 나머지 입력을 읽을 수 있게 한 바이트씩 읽는다.
    fn read_line(&self) -> Option<String> {
        let stream = self.state.descriptors.get(0)?;
        let mut bytes = Vec::new();
        let mut buffer = [0u8; 1];
        loop {
            match stream.read(&mut buffer) {
                Ok(1) if buffer[0] == b'\n' => break,
                Ok(1) => bytes.push(buffer[0]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                _ if bytes.is_empty() => return None,
                _ => break,
            }
        }
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
        Some(raw_bytes::text(&bytes))
    }

    fn run_while(&mut self, condition: &[ListItem], body: &[ListItem], until: bool) -> Exec {
        self.in_loop(|executor| {
            let mut status = ExitStatus::SUCCESS;
            loop {
                // 조건 안의 `break`와 `continue`도 이 루프에 대한 것이다.
                let mut tested = ExitStatus::SUCCESS;
                executor.state.errexit_ignored += 1;
                let proceed = executor.run_body(condition, &mut tested);
                executor.state.errexit_ignored -= 1;
                if !proceed? {
                    break;
                }
                if tested.is_success() == until {
                    break;
                }
                if !executor.run_body(body, &mut status)? {
                    break;
                }
            }
            Ok(status)
        })
    }

    /// `(( 식 ))`을 계산한다. 식의 오류는 bash처럼 알리고 종료 상태 1을 돌려준다.
    fn arithmetic_command(
        &mut self,
        expression: &Word,
        in_for: bool,
    ) -> Result<Result<i64, ExitStatus>, Interrupt> {
        let line = self.line;
        if self.state.options.enabled("xtrace") {
            // bash처럼 식을 적힌 그대로 보여 준다. `for (( ))`의 식은 앞뒤 공백을 뗀다.
            let text = printer::arithmetic(expression);
            let text = if in_for { text.trim() } else { &text };
            self.trace(format_args!("(( {text} ))"));
        }
        match self.expand(|expander| expander.arithmetic(expression)) {
            Ok(value) => Ok(Ok(value)),
            // 읽기 전용 변수에 넣으려 한 오류는 bash처럼 `((:`를 붙이지 않고 알린다.
            Err(ExpansionError::Message(message)) => {
                if message.ends_with(": readonly variable") {
                    self.report(line, message);
                } else {
                    self.report(line, format_args!("((: {message}"));
                }
                Ok(Err(FAILURE))
            }
            Err(error) => self.expansion_failed(line, error).map(Err),
        }
    }

    /// 함수를 부른다. 위치 매개변수는 인자로 바뀌었다가 끝나면 돌아온다.
    fn call_function(&mut self, body: &FunctionBody, arguments: &[String], line: usize) -> Exec {
        let Some(definition) = body.downcast_ref::<FunctionDefinition>() else {
            self.report(line, format_args!("{}: not a function", arguments[0]));
            return Ok(FAILURE);
        };
        if self.state.function_depth >= MAX_FUNCTION_DEPTH {
            self.report(
                line,
                format_args!(
                    "{}: maximum function nesting level exceeded ({MAX_FUNCTION_DEPTH})",
                    arguments[0]
                ),
            );
            return Ok(FAILURE);
        }
        let positional = mem::replace(&mut self.state.positional, arguments[1..].to_vec());
        // 함수 밖의 루프는 함수 안의 `break`가 건드리지 못한다.
        let loop_depth = mem::replace(&mut self.state.loop_depth, 0);
        self.state.function_depth += 1;
        let source = self
            .state
            .function_sources
            .get(&arguments[0])
            .cloned()
            .unwrap_or_else(|| self.state.current_source().to_string());
        self.state.frames.push(CallFrame {
            function: Some(arguments[0].clone()),
            source,
            line: self.line,
            sourced: false,
        });
        self.state.push_scope();
        let hidden_traps = self.state.traps.enter_function(
            self.state.options.enabled("errtrace"),
            self.state.options.enabled("functrace"),
        );
        let result = match self.redirect(&definition.redirects, line) {
            Ok(Some(saved)) => {
                // `set -T`이면 bash처럼 함수 본문에 들어가기 전에도 `DEBUG` 트랩을 실행한다.
                let entered = match self.trap_command(traps::DEBUG) {
                    Some(command) if self.state.options.enabled("functrace") => {
                        self.run_trap(&command).map(|_| ())
                    }
                    _ => Ok(()),
                };
                let result = entered.and_then(|()| self.run_compound(&definition.body));
                self.undo(saved);
                result
            }
            Ok(None) => Ok(FAILURE),
            Err(interrupt) => Err(interrupt),
        };
        let result = self.return_trap(result);
        self.state.traps.leave_function(hidden_traps);
        self.state.pop_scope();
        self.state.frames.pop();
        self.state.function_depth -= 1;
        self.state.loop_depth = loop_depth;
        self.state.positional = positional;
        match result {
            Err(Interrupt::Return(status)) => Ok(status),
            other => other,
        }
    }

    /// 함수나 `source`한 파일이 끝난 자리에서 `RETURN` 트랩을 실행한다.
    pub(crate) fn return_trap(&mut self, result: Exec) -> Exec {
        if matches!(result, Ok(_) | Err(Interrupt::Return(_)))
            && let Some(command) = self.trap_command(traps::RETURN)
        {
            // 트랩이 보는 `$?`는 함수의 종료 상태다.
            if let Ok(status) | Err(Interrupt::Return(status)) = result {
                self.state.last_status = status;
            }
            self.run_trap(&command)?;
        }
        result
    }

    // ---- 리디렉션 ----

    /// 리디렉션들을 fd 표에 적용하고, 명령이 끝난 뒤 되돌릴 때 쓸 것을 돌려준다 ([`Self::undo`]).
    /// 실패하면 오류를 알리고 표를 되돌린 뒤 `None`을 돌려준다. 이때 명령은 실행하지 않는다.
    fn redirect(&mut self, redirects: &[Redirect], line: usize) -> Result<Option<Undo>, Interrupt> {
        let mark = Undo(self.undos.len());
        // 리디렉션이 없으면 되돌릴 것도 없다. 표를 복사하지 않는다.
        if redirects.is_empty() {
            return Ok(Some(mark));
        }
        let saved = self.state.descriptors.clone();
        for redirect in redirects {
            if let Err(failure) = self.apply_redirect(redirect) {
                // bash처럼 앞선 리디렉션이 적용된 채로 오류를 알린다.
                // `2>&- >&2`처럼 표준 오류를 이미 닫았다면 메시지는 나가지 않는다.
                let result = match failure {
                    RedirectFailure::Message(message) => {
                        self.report(line, message);
                        Ok(None)
                    }
                    RedirectFailure::Expansion(error) => {
                        self.expansion_failed(line, error).map(|_| None)
                    }
                    RedirectFailure::Interrupt(interrupt) => Err(interrupt),
                };
                self.state.descriptors = saved;
                return result;
            }
        }
        // 리디렉션이 건드린 fd와 그 전의 값만 적어 둔다.
        let now = &self.state.descriptors;
        let mut touched: Vec<(u32, Option<Descriptor>)> = saved
            .iter()
            .filter(|(fd, before)| !now.get(*fd).is_some_and(|now| Arc::ptr_eq(now, before)))
            .map(|(fd, before)| (fd, Some(before.clone())))
            .collect();
        touched.extend(
            now.iter()
                .filter(|(fd, _)| saved.get(*fd).is_none())
                .map(|(fd, _)| (fd, None)),
        );
        self.undos.push(touched);
        Ok(Some(mark))
    }

    /// 이 스레드는 띄운 프로세스가 끝나기를 기다리는 일만 남았다 (백그라운드 작업의 스레드). 쥐고 있던
    /// 스트림을 모두 놓는다.
    ///
    /// 놓지 않으면 `pid=$(서버 > 기록 2>&1 & echo $!)`의 명령 치환이 서버가 끝날 때까지 끝나지 않는다:
    /// 이 스레드가 치환의 파이프를 쥐고 있어서다. 프로세스는 제 몫의 핸들을 이미 물려받았다.
    fn release_streams(&mut self) {
        // `명령 >(받는 명령) &`: 받는 명령은 명령이 끝난 뒤에 이 스레드가 돌리고, 그때 스트림이 있어야 한다.
        if !self.state.process_files.is_empty() {
            return;
        }
        self.undos.clear();
        self.state.descriptors = Default::default();
    }

    /// 단계의 전부인 명령에 스트림을 넘겼다: 이 스레드가 쥔 것을 놓는다. 터미널은 기다리는 이가 없고, 멈춘 작업을
    /// 알리는 데 쓰므로 그대로 둔다.
    fn hand_over(&mut self) {
        if !self.hands_over || !self.state.process_files.is_empty() {
            return;
        }
        self.undos.clear();
        let held: Vec<u32> = self
            .state
            .descriptors
            .iter()
            .filter(|(_, stream)| !stream.is_terminal())
            .map(|(fd, _)| fd)
            .collect();
        for fd in held {
            self.state.descriptors.close(fd);
        }
    }

    /// `$(< 파일)`의 파일을 표준 출력으로 옮긴다.
    fn give_file(&mut self, command: &SimpleCommand) -> Exec {
        let line = self.at_line(command.line);
        if self.redirect(&command.redirects, line)?.is_none() {
            return Ok(FAILURE);
        }
        let ends = [0, 1].map(|fd| self.state.descriptors.get(fd).cloned());
        let [Some(input), Some(output)] = ends else {
            return Ok(FAILURE);
        };
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let (state, signals) = (&*self.state, self.host.signals);
            match input.read_unless(&mut buffer, &|| stop_signal(state, signals).is_some()) {
                Ok(None) => return Ok(FAILURE),
                Ok(Some(0)) => return Ok(ExitStatus::SUCCESS),
                Ok(Some(count)) => {
                    if write_all(&*output, &buffer[..count]).is_err() {
                        return Ok(FAILURE);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                    return Ok(ExitStatus::SUCCESS);
                }
                Err(error) => {
                    self.report(line, format_args!("read error: {}", describe(&error)));
                    return Ok(FAILURE);
                }
            }
        }
    }

    /// 명령 앞의 할당이 실패한 것을 알린다. bash처럼 그 명령의 리디렉션을 하기 전의 표준 오류로 알린다
    /// (`읽기전용=x 2>/dev/null`에서도 보인다). `redirected`는 그 명령에 리디렉션이 있는가다.
    fn report_outside(&mut self, line: usize, message: impl std::fmt::Display, redirected: bool) {
        let before = redirected
            .then(|| self.undos.last())
            .flatten()
            .and_then(|touched| touched.iter().find(|(fd, _)| *fd == 2))
            .map(|(_, before)| before.clone());
        let Some(before) = before else {
            return self.report(line, message);
        };
        let now = self.state.descriptors.get(2).cloned();
        match before {
            Some(stream) => self.state.descriptors.set(2, stream),
            None => self.state.descriptors.close(2),
        }
        self.report(line, message);
        match now {
            Some(stream) => self.state.descriptors.set(2, stream),
            None => self.state.descriptors.close(2),
        }
    }

    /// 명령이 끝났다: 그 명령의 리디렉션이 건드린 fd를 전의 값으로 되돌린다.
    ///
    /// 그 밖의 fd는 그대로 둔다. 명령 안에서 `exec`로 연 것은 bash처럼 명령이 끝난 뒤에도 남는다
    /// (`{ exec 3> 파일; }`, `if …; then exec > 기록; fi`, 함수 안의 `exec`).
    fn undo(&mut self, undo: Undo) {
        while self.undos.len() > undo.0 {
            for (fd, before) in self.undos.pop().unwrap_or_default() {
                match before {
                    Some(stream) => self.state.descriptors.set(fd, stream),
                    None => self.state.descriptors.close(fd),
                }
            }
        }
    }

    /// 명령의 리디렉션을 되돌리지 않고 남긴다 (명령 없는 `exec`). 건드린 fd들을 돌려준다.
    fn keep(&mut self, undo: Undo) -> Vec<u32> {
        let mut touched = Vec::new();
        while self.undos.len() > undo.0 {
            touched.extend(
                self.undos
                    .pop()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(fd, _)| fd),
            );
        }
        touched
    }

    fn apply_redirect(&mut self, redirect: &Redirect) -> Result<(), RedirectFailure> {
        let bad_descriptor =
            |target: &str| RedirectFailure::Message(format!("{target}: Bad file descriptor"));
        match redirect {
            Redirect::File { fd, op, target } => {
                // `< <(명령)`, `> >(명령)`: 파일 이름을 거치지 않고 파이프로 바로 잇는다.
                if let [WordPart::ProcessSubstitution { output, program }] = target.parts.as_slice()
                {
                    let reads = matches!(op, RedirectOp::Input);
                    let both = matches!(op, RedirectOp::OutputBoth | RedirectOp::AppendBoth);
                    let writes = both
                        || matches!(
                            op,
                            RedirectOp::Output | RedirectOp::Clobber | RedirectOp::Append
                        );
                    if (reads && !*output) || (writes && *output) {
                        let stream = self.stream_substitution(*output, program)?;
                        if both {
                            self.state.descriptors.set(1, stream.clone());
                            self.state.descriptors.set(2, stream);
                        } else {
                            self.state
                                .descriptors
                                .set(fd.unwrap_or(u32::from(writes)), stream);
                        }
                        return Ok(());
                    }
                }
                let raw = target;
                let words = self.expand(|expander| expander.fields([target]))?;
                let [target] = words.as_slice() else {
                    // bash처럼 확장하기 전의 글로 알린다 (`$nofd: ambiguous redirect`).
                    return Err(RedirectFailure::Message(format!(
                        "{}: ambiguous redirect",
                        printer::word(raw)
                    )));
                };
                let default_fd = match op {
                    RedirectOp::Input | RedirectOp::ReadWrite | RedirectOp::DupInput => 0,
                    _ => 1,
                };
                let number = fd.unwrap_or(default_fd);
                let is_number = !target.is_empty() && target.bytes().all(|b| b.is_ascii_digit());
                let both = |executor: &mut Self, mode| -> Result<(), RedirectFailure> {
                    let stream = executor.open(target, mode)?;
                    executor.state.descriptors.set(1, stream.clone());
                    executor.state.descriptors.set(2, stream);
                    Ok(())
                };
                match op {
                    RedirectOp::DupInput | RedirectOp::DupOutput if target == "-" => {
                        self.state.descriptors.close(number);
                    }
                    RedirectOp::DupInput | RedirectOp::DupOutput if is_number => {
                        let source = target
                            .parse::<u32>()
                            .ok()
                            .and_then(|source| self.state.descriptors.get(source).cloned())
                            .ok_or_else(|| bad_descriptor(&printer::word(raw)))?;
                        self.state.descriptors.set(number, source);
                    }
                    // `>&파일`은 `&>파일`과 같다.
                    RedirectOp::DupOutput if fd.is_none() => both(self, OpenMode::Truncate)?,
                    RedirectOp::DupInput | RedirectOp::DupOutput => {
                        return Err(RedirectFailure::Message(format!(
                            "{target}: ambiguous redirect"
                        )));
                    }
                    RedirectOp::OutputBoth => both(self, OpenMode::Truncate)?,
                    RedirectOp::AppendBoth => both(self, OpenMode::Append)?,
                    RedirectOp::Input
                    | RedirectOp::Output
                    | RedirectOp::Clobber
                    | RedirectOp::Append
                    | RedirectOp::ReadWrite => {
                        let mode = match op {
                            RedirectOp::Input => OpenMode::Read,
                            RedirectOp::Append => OpenMode::Append,
                            RedirectOp::ReadWrite => OpenMode::ReadWrite,
                            _ => OpenMode::Truncate,
                        };
                        // `set -C`: `>`는 이미 있는 파일을 덮어쓰지 않는다. `>|`는 덮어쓴다.
                        let keeps = matches!(op, RedirectOp::Output)
                            && self.state.options.enabled("noclobber");
                        if keeps
                            && self
                                .host
                                .files
                                .is_file(&path::resolve(self.state.directory(), target))
                            && !self.is_fifo(target)
                        {
                            return Err(RedirectFailure::Message(format!(
                                "{target}: cannot overwrite existing file"
                            )));
                        }
                        // 덮어쓰지 않을 것이면, 그사이에 생긴 파일을 다시 보고 열지 않는다.
                        let rounds = if keeps { 0 } else { ROUNDS };
                        let stream = self.open_within(target, mode, rounds)?;
                        self.state.descriptors.set(number, stream);
                    }
                }
            }
            Redirect::Named { name, redirect } => {
                // `{이름}>&-`: 변수에 든 번호의 fd를 닫는다.
                if let Redirect::File {
                    op: RedirectOp::DupInput | RedirectOp::DupOutput,
                    target,
                    ..
                } = &**redirect
                    && matches!(target.parts.as_slice(), [WordPart::Literal(text)] if text == "-")
                {
                    let number = self
                        .state
                        .get(name)
                        .and_then(|value| value.trim().parse::<u32>().ok())
                        .ok_or_else(|| bad_descriptor(name))?;
                    self.state.descriptors.close(number);
                    return Ok(());
                }
                // bash처럼 10번부터 비어 있는 번호를 고른다.
                let number = (10..)
                    .find(|number| self.state.descriptors.get(*number).is_none())
                    .unwrap_or(10);
                let numbered = match (**redirect).clone() {
                    Redirect::File { op, target, .. } => Redirect::File {
                        fd: Some(number),
                        op,
                        target,
                    },
                    Redirect::HereDoc { body, .. } => Redirect::HereDoc {
                        fd: Some(number),
                        body,
                    },
                    Redirect::HereString { word, .. } => Redirect::HereString {
                        fd: Some(number),
                        word,
                    },
                    named @ Redirect::Named { .. } => named,
                };
                self.apply_redirect(&numbered)?;
                if self.state.set(name, number.to_string()).is_err() {
                    self.report(self.line, format_args!("{name}: readonly variable"));
                    return Err(RedirectFailure::Message(format!(
                        "{name}: cannot assign fd to variable"
                    )));
                }
            }
            Redirect::HereDoc { fd, body } => {
                let text = self.expand(|expander| expander.here_document(body.word()))?;
                let stream = self.reader_from(raw_bytes::bytes(&text).into_owned())?;
                self.state.descriptors.set(fd.unwrap_or(0), stream);
            }
            Redirect::HereString { fd, word } => {
                let mut text = self.expand(|expander| expander.scalar(word))?;
                text.push('\n');
                let stream = self.reader_from(raw_bytes::bytes(&text).into_owned())?;
                self.state.descriptors.set(fd.unwrap_or(0), stream);
            }
        }
        Ok(())
    }

    /// 리디렉션의 대상을 연다.
    ///
    /// 스크립트가 흔히 쓰는 유닉스 장치 경로를 Windows의 것으로 바꾼다:
    /// `/dev/null`은 `NUL`, `/dev/tty`는 콘솔, `/dev/stdin` `/dev/stdout` `/dev/stderr` `/dev/fd/N`은
    /// 쉘의 해당 fd다.
    fn open(&mut self, target: &str, mode: OpenMode) -> Result<Descriptor, RedirectFailure> {
        self.open_within(target, mode, ROUNDS)
    }

    fn open_within(
        &mut self,
        target: &str,
        mode: OpenMode,
        rounds: usize,
    ) -> Result<Descriptor, RedirectFailure> {
        let plain = if self.state.directory().starts_with("/dev") {
            path::resolve(self.state.directory(), target)
        } else {
            target.to_string()
        };
        // `/dev`나 `/proc`으로 가는 링크를 거친 이름은 거기서의 이름으로 연다.
        let whole = path::resolve(self.state.directory(), target);
        let met = links::meetings();
        let there = links::beyond(&whole, true).filter(|_| !target.is_empty());
        let mut plain = there.unwrap_or(plain);
        // `/dev/stdin`과 `/dev/fd/N`은 Linux에서처럼 `/proc/self/fd/N`의 다른 이름이다.
        if let Some(number) = descriptor::number(&devices::plain(&plain), true) {
            let Some(stream) = self.state.descriptors.get(number) else {
                return Err(RedirectFailure::Message(format!(
                    "{target}: No such file or directory"
                )));
            };
            // 파일은 그 이름으로 새로 연다: 처음부터 읽고, `>`면 비운다. 파이프와 터미널은 열린 것을 함께 쓴다.
            match stream.opened() {
                Opened::File(name) => plain = name,
                _ => return Ok(stream.clone()),
            }
        }
        let device = devices::plain(&plain);
        let failure = |reason: String| RedirectFailure::Message(format!("{target}: {reason}"));
        if target.is_empty() {
            return Err(failure("No such file or directory".to_string()));
        }
        if devices::is_closed(&device) {
            return Err(failure("Permission denied".to_string()));
        }
        let device = if device == "/dev/null" || target.eq_ignore_ascii_case("NUL") {
            Some("NUL")
        } else if matches!(&*device, "/dev/tty" | devices::OWN_TERMINAL) {
            Some(if mode == OpenMode::Read {
                "CONIN$"
            } else {
                "CONOUT$"
            })
        } else if devices::is_endless(&device) {
            // 끝없이 나오는 장치. 쓰는 쪽으로 열면 버린다. `/dev/full`만은 쓸 수 없다고 한다.
            Some(if mode == OpenMode::Read || device == devices::FULL {
                &*device
            } else {
                "NUL"
            })
        } else {
            None
        };
        let mut path = match device {
            Some(device) => device.to_string(),
            None => path::resolve(self.state.directory(), &plain),
        };
        // Linux의 권한 그대로다 (`echo x > /etc/hosts`는 `sudo` 없이 안 된다).
        let mut made = false;
        let mut fresh = None;
        if device.is_none() {
            let (world, who) = (permission::world(), self.state.identity());
            // `x.exe`가 있어도 `x`에 쓰면 새 파일이 생긴다.
            let info = self.host.files.info(&path);
            let exists = info.is_some_and(|info| !info.is_implied || mode == OpenMode::Read);
            if links::meetings() != met {
                // 보고 나서야 장부에 없는 진짜 링크인 줄 알았다. 장치로 갈 수도 있으므로 처음부터 다시 푼다.
                return self.open(target, mode);
            }
            // 없는 것은 열어 보지 않는다: 그사이에 누가 만든 파일이면 권한을 보지 않은 것이다.
            if info.is_none()
                && mode == OpenMode::Read
                && world.access(&who, &path, Wish::Read).is_ok()
            {
                return Err(failure("No such file or directory".to_string()));
            }
            let mut lands = None;
            let allowed = match mode {
                OpenMode::Read => world.access(&who, &path, Wish::Read),
                OpenMode::ReadWrite if exists => world
                    .access(&who, &path, Wish::Read)
                    .and_then(|()| world.access(&who, &path, Wish::Write)),
                _ if exists => world.access(&who, &path, Wish::Write),
                // 끊어진 링크면 새 파일은 그것이 가리키는 곳에 생긴다. 물어본 바로 그곳을 연다.
                _ => world
                    .creatable(&who, &path)
                    .map(|target| lands = Some(target)),
            };
            // 쓰려고 여는 것은 모두 `O_CREAT`다: 남이 `/tmp` 같은 곳에 미리 놓은 파일에는 쓰지 않는다.
            let allowed = allowed.and_then(|()| {
                if exists && mode != OpenMode::Read {
                    world.reuse(&who, &path)
                } else {
                    Ok(())
                }
            });
            if let Err(refusal) = allowed {
                return Err(failure(if self.host.files.is_directory(&path) {
                    "Is a directory".to_string()
                } else if refusal == permission::Refusal::NotDirectory {
                    "Not a directory".to_string()
                } else {
                    "Permission denied".to_string()
                }));
            }
            made = !exists && mode != OpenMode::Read;
            if mode != OpenMode::Read {
                path = lands
                    .or_else(|| links::followed(&path).ok().map(Cow::into_owned))
                    .unwrap_or(path);
            }
        }
        if made {
            // 주인과 권한이 적힌 빈 파일로 먼저 만든다. 적히지 않은 채로 있는 사이에 남이 열지 못한다.
            let wanted = permission::creation_mode(&path, 0o666, self.state.umask, false);
            match permission::world().create(&self.state.identity(), &path, wanted) {
                Ok(()) => {
                    made = false;
                    fresh = Some(wanted);
                }
                // 그사이에 누가 만들었다. 이제 있는 파일이므로 처음부터 다시 본다.
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists && rounds > 0 => {
                    return self.open_within(target, mode, rounds - 1);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    return Err(failure(describe(&error)));
                }
                // 확장 속성이 없는 파일 시스템이면 만든 다음에 적는다.
                Err(error) if error.kind() == io::ErrorKind::Unsupported => {}
                Err(error) => return Err(failure(describe(&error))),
            }
        }
        let opened = if device.is_some() || made {
            self.host.streams.open(&path, mode)
        } else {
            let (world, who) = (permission::world(), self.state.identity());
            let intent = Intent {
                read: matches!(mode, OpenMode::Read | OpenMode::ReadWrite),
                write: mode != OpenMode::Read,
                create: mode != OpenMode::Read,
                execute: false,
            };
            self.host.streams.open_judged(&path, mode, &|stored, file| {
                // 방금 만든 것은 권한이 어떻든 쓴다 (`umask 777`). 그 이름이 아직 그 파일의 것인지만 본다.
                if let Some(wanted) = fresh {
                    let (group, mode) = world.inherited(&who, &path, wanted, false);
                    return if stored.user == Some(who.user)
                        && stored.group == Some(group)
                        && stored.mode == Some(mode)
                    {
                        Ok(())
                    } else {
                        Err(io::ErrorKind::NotFound.into())
                    };
                }
                Ok(world.judge(&who, &path, stored, file, intent)?)
            })
        };
        // 쓰려던 파일이 그사이에 사라졌으면 새로 만들어야 한다. 이름으로는 되는데 연 것을 보고 우리가 거절했으면(Windows가 준
        // 번호가 없다) 그사이에 이름이 바뀐 것이다. 처음부터 다시 본다.
        let again = |error: &io::Error| match error.kind() {
            io::ErrorKind::NotFound => mode != OpenMode::Read,
            io::ErrorKind::PermissionDenied => error.raw_os_error().is_none(),
            _ => false,
        };
        if device.is_none() && rounds > 0 && opened.as_ref().is_err_and(again) {
            permission::forget();
            return self.open_within(target, mode, rounds - 1);
        }
        let opened = opened.map_err(|error| {
            if device.is_none() && self.host.files.is_directory(&path) {
                failure("Is a directory".to_string())
            } else {
                failure(describe(&error))
            }
        })?;
        // 이름 붙은 파이프는 상대 쪽도 열 때까지 기다린다.
        if self.job_report.is_some() && !opened.meet(&|| true) {
            // `$!`를 기다리는 쪽을 놓아 준다. 명령은 그대로 새 프로세스에서 돌아야 하므로 자리는 남긴다.
            self.job_report = Some(mpsc::channel().0);
        }
        loop {
            let (state, signals) = (&*self.state, self.host.signals);
            if opened.meet(&|| stop_signal(state, signals).is_some()) {
                break;
            }
            // `trap`이 있으면 실행하고 이어서 기다린다. 없으면 여기서 끝난다.
            self.job_signal()
                .and_then(|()| self.check_signals())
                .map_err(RedirectFailure::Interrupt)?;
        }
        if made {
            // 새로 만든 파일에 주인과 권한을 적는다.
            let wanted = permission::creation_mode(&path, 0o666, self.state.umask, false);
            permission::world().created(&self.state.identity(), &path, wanted, false);
        }
        Ok(opened)
    }

    /// 주어진 내용을 읽을 수 있는 스트림을 만든다 (here-document와 here-string).
    ///
    /// 파이프에 쓰는 일은 다른 스레드가 한다. 파이프의 버퍼보다 긴 본문을 여기서 직접 쓰면
    /// 읽을 명령이 아직 시작하지 않았으므로 쉘이 멈춘다.
    fn reader_from(&mut self, bytes: Vec<u8>) -> Result<Descriptor, RedirectFailure> {
        let (reader, writer) = self.host.streams.pipe().map_err(|error| {
            RedirectFailure::Message(format!("cannot create a pipe: {}", describe(&error)))
        })?;
        thread::spawn(move || {
            // 읽는 쪽이 다 읽지 않고 닫으면 쓰기가 실패한다. 그것은 오류가 아니다.
            let _ = write_all(&*writer, &bytes);
        });
        Ok(reader)
    }

    // ---- 단순 명령 ----

    fn run_simple(&mut self, command: &SimpleCommand) -> Exec {
        // 앞선 명령이 권한을 바꿨을 수 있다. 기억해 둔 디렉터리 권한은 명령마다 새로 읽는다.
        permission::forget();
        if let Some(result) = self.run_alias(command) {
            return result;
        }
        let line = self.at_line(command.line);
        if let Some(command) = self.trap_command(traps::DEBUG) {
            self.run_trap(&command)?;
        }
        self.substituted = None;
        let mut arguments = Vec::new();
        let mut arrays = Vec::new();
        for word in &command.words {
            let expanded = match word {
                CommandWord::Word(word) => self.expand(|expander| expander.fields([word])),
                // `export x=$y`의 `x=$y`: 할당처럼 확장해서(나누지 않는다) 인자 하나로 넘긴다.
                // 배열 할당은 원소들을 따로 넘기고 인자에는 그 번호만 적는다.
                CommandWord::Assignment(assignment) => {
                    self.evaluate_assignment(assignment).map(|assigned| {
                        let operator = if assignment.append { "+=" } else { "=" };
                        let name = &assignment.name;
                        vec![match assigned {
                            Assigned::Scalar(value) => format!("{name}{operator}{value}"),
                            Assigned::Element(key, value) => {
                                format!("{name}[{key}]{operator}{value}")
                            }
                            Assigned::Array(literal) => {
                                arrays.push(literal);
                                format!("{name}{operator}{ARRAY_MARKER}{}", arrays.len() - 1)
                            }
                        }]
                    })
                }
            };
            match expanded {
                Ok(fields) => arguments.extend(fields),
                Err(error) => return self.expansion_failed(line, error),
            }
        }
        let Some(saved) = self.redirect(&command.redirects, line)? else {
            return Ok(FAILURE);
        };
        self.argument_arrays = arrays;
        let result = self.run_expanded(command, &arguments, line);
        // 명령 없는 `exec`의 리디렉션은 쉘에 남는다. 그 밖에는 명령이 어떻게 끝나든 fd 표를 되돌린다.
        let keep = result.is_ok()
            && arguments.len() == 1
            && arguments[0] == "exec"
            && !self.state.functions.contains_key("exec");
        if !keep {
            self.undo(saved);
            return result;
        }
        let touched = self.keep(saved);
        // 파이프라인의 단계는 이 프로세스의 스레드일 뿐이라, 프로세스의 표준 핸들을 건드리지 않는다.
        let outermost = self.state.subshell_depth == self.state.root_depth
            && (self.state.root_depth > 0 || (self.state.owns_process && !self.state.stage));
        if outermost {
            // 이 프로세스의 쉘이 표준 입출력을 아주 돌렸다 (`exec > 기록`, `{ exec > 기록; … } &`).
            // 처음 받은 표준 핸들을 놓는다: 그것이 파이프면, 읽는 쪽이 이 서브쉘이 끝나기를 기다리지 않게 된다.
            for fd in touched.into_iter().filter(|fd| *fd < 3) {
                self.host
                    .streams
                    .rebind_standard(fd, self.state.descriptors.get(fd));
            }
        }
        result
    }

    fn run_expanded(&mut self, command: &SimpleCommand, arguments: &[String], line: usize) -> Exec {
        // 할당은 왼쪽부터 차례로 적용한다 (`A=1 B=$A`에서 B는 1이다).
        // 명령이 있으면 그 명령이 도는 동안만 유효하므로, 원래 값을 적어 두었다가 되돌린다.
        let temporary = !arguments.is_empty();
        let tracing = self.state.options.enabled("xtrace");
        let mut saved: Vec<(String, Option<Variable>)> = Vec::new();
        let restore = |executor: &mut Self, saved: Vec<(String, Option<Variable>)>| {
            for (name, previous) in saved.into_iter().rev() {
                executor.state.restore(&name, previous);
            }
        };
        for assignment in &command.assignments {
            // 되돌릴 일이 있을 때만 원래 값을 적어 둔다. 큰 배열을 할당마다 복사하면 느리다.
            let previous = if temporary {
                self.state.variable(&assignment.name).cloned()
            } else {
                None
            };
            let assigned = match self.evaluate_assignment(assignment) {
                Ok(assigned) => assigned,
                Err(error) => {
                    if temporary {
                        restore(self, saved);
                    }
                    return self.expansion_failed(line, error);
                }
            };
            if tracing {
                let operator = if assignment.append { "+=" } else { "=" };
                self.trace(assigned.shown(&assignment.name, operator));
            }
            match self.assign(&assignment.name, assigned, assignment.append) {
                Ok(()) => {
                    if temporary {
                        saved.push((assignment.name.clone(), previous));
                        self.state.export(&assignment.name);
                    }
                }
                // 읽기 전용 변수: 명령이 있으면 그 할당만 건너뛰고, 없으면 그 줄을 버린다. bash와 같다.
                Err(error) if error.readonly => {
                    self.report_outside(line, error, !command.redirects.is_empty());
                    if !temporary {
                        return Err(Interrupt::AbortLine);
                    }
                }
                // 정수 변수에 잘못된 식을 넣으면 bash는 쉘을 끝낸다.
                Err(error) => {
                    self.report(line, error);
                    if temporary {
                        restore(self, saved);
                    }
                    if self.is_interactive_top() {
                        self.state.last_status = FAILURE;
                        return Err(Interrupt::AbortLine);
                    }
                    return Err(Interrupt::Exit(FAILURE));
                }
            }
        }
        // 명령 없이 할당만 있으면 종료 상태는 마지막 명령 치환의 것이다 (`x=$(false)`는 1).
        if arguments.is_empty() {
            return Ok(self.substituted.unwrap_or(ExitStatus::SUCCESS));
        }
        if tracing {
            let shown: Vec<String> = arguments
                .iter()
                .map(|a| quoting::argument(&self.state.units(a)))
                .collect();
            self.trace(shown.join(" "));
        }
        if let Some(last) = arguments.last() {
            self.state.last_argument = last.clone();
        }
        let result = self.dispatch(arguments, line, Lookup::ALL);
        restore(self, saved);
        result
    }

    /// 명령 이름이 가리키는 것을 찾아 실행한다: 함수, 내장 명령, 외부 프로그램 순이다.
    fn dispatch(&mut self, arguments: &[String], line: usize, lookup: Lookup) -> Exec {
        let name = &arguments[0];
        // 외부 프로그램을 바로 띄우는 경우가 아니면 `$!`를 기다리는 쪽을 놓아 준다.
        // 쉘에 든 도구인데 그 도구의 실행 파일이 없을 때(도구 폴더 없이 `zacosh.exe`만 있다)도 그렇다.
        if (lookup.functions && self.state.functions.contains_key(name))
            || (lookup.builtins && builtins::is_builtin(name))
            || (lookup.builtins
                && self.job_report.is_some()
                && self.host.tools.has(name)
                && self.host.launcher.tool_program(name).is_none())
        {
            // 백그라운드로 돌린 함수나 내장 명령(`함수 &`)은 새 프로세스의 서브쉘이 실행한다. 쉘 안의 스레드로
            // 돌리면 쉘이 끝날 때 그것이 끝나기를 기다려야 한다. 확장은 이미 했으므로 인자를 그대로 넘긴다.
            if self.job_report.is_some() {
                let work = Work::Call {
                    arguments: arguments.to_vec(),
                    lookup,
                    arrays: std::mem::take(&mut self.argument_arrays),
                };
                match self.run_in_new_shell(&work) {
                    Some(result) => return result,
                    None => {
                        if let Work::Call { arrays, .. } = work {
                            self.argument_arrays = arrays;
                        }
                    }
                }
            }
            self.job_report = None;
        }
        if lookup.functions
            && let Some(body) = self.state.functions.get(name).cloned()
        {
            return self.call_function(&body, arguments, line);
        }
        if lookup.builtins {
            if let Some(result) = self.run_special(arguments, line) {
                return result;
            }
            if let Some(builtin) = builtins::find(name) {
                let prefix = self.prefix(line);
                let mut stdout = Writer::of_text(self.state.descriptors.get(1).cloned());
                let mut stderr = Writer::of_text(self.state.descriptors.get(2).cloned());
                let result = builtin(
                    &mut BuiltinContext {
                        state: self.state,
                        files: self.host.files,
                        clock: self.host.clock,
                        launcher: self.host.launcher,
                        signals: self.host.signals,
                        history: self.host.history,
                        tools: self.host.tools,
                        stdout: &mut stdout,
                        stderr: &mut stderr,
                        prefix: &prefix,
                        arrays: &self.argument_arrays,
                    },
                    &arguments[1..],
                );
                // 출력을 받을 쪽이 사라졌다. 유닉스에서 `SIGPIPE`를 받은 것처럼 이 쉘(서브쉘)을 끝낸다.
                // 그래야 `while true; do echo y; done | head -1` 같은 명령이 끝난다.
                return if stdout.is_broken() || stderr.is_broken() {
                    Err(Interrupt::Exit(BROKEN_PIPE))
                } else {
                    result
                };
            }
            if self.host.tools.has(name) {
                // 프롬프트에서 직접 친 도구는 프로세스로 띄운다. 그래야 Ctrl+Z로 멈출 수 있다.
                // 백그라운드로 돌리는 도구(`sleep 100 &`)도 그렇게 한다. 쉘 안의 스레드로 돌리면 쉘이
                // 끝날 때 그 도구가 끝나기를 기다려야 한다. bash는 기다리지 않고 끝나고, 도구는 마저 돈다.
                if (self.typed_at_prompt(arguments) || self.job_report.is_some())
                    && let Some(program) = self.host.launcher.tool_program(name)
                {
                    return self.run_tool_process(program, arguments, line);
                }
                // 쉘 안에서 돈다: `$!`를 기다리는 쪽을 놓아 준다.
                self.job_report = None;
                if name == "nohup" && std::mem::take(&mut self.sole_nohup) {
                    // 이 프로세스가 곧 `nohup`이다: SIGHUP을 무시하고, 이것이 끝나면 명령도 끝난다.
                    let ignore = ["trap", "", "HUP"].map(str::to_string);
                    let _ = self.dispatch(&ignore, line, Lookup::ALL);
                    let release = self.host.launcher.leash();
                    let status = self.run_tool(arguments);
                    if let Some(release) = release {
                        release();
                    }
                    return status;
                }
                return self.run_tool(arguments);
            }
        }
        if lookup.external {
            self.run_external(arguments, self.state.environment(), line)
        } else {
            self.report(line, format_args!("{name}: command not found"));
            Ok(NOT_FOUND)
        }
    }

    /// 내장 명령이거나 쉘에 든 도구인가. 둘 다 쉘 안에서 돌고 `PATH`의 프로그램보다 먼저 찾는다.
    pub(crate) fn is_builtin(&self, name: &str) -> bool {
        builtins::is_builtin(name) || self.host.tools.has(name)
    }

    /// 이 명령을 멈출 수 있으면(대화형 쉘의 앞쪽에서 돈다) 앞쪽의 기록.
    fn front(&self) -> Option<Arc<Foreground>> {
        if self.state.job.is_some() || self.state.substitution_depth > 0 {
            return None;
        }
        self.state.foreground.clone()
    }

    /// 프롬프트에 직접 친 도구인가. 함수와 읽어 들인 파일 안의 명령은 아니다: 거기서는 도구를 수없이
    /// 부를 수 있어서 쉘 안에서 돌리는 쪽이 훨씬 빠르다. 루프 안에서는 오래 기다리는 도구만 그렇게 본다.
    fn typed_at_prompt(&self, arguments: &[String]) -> bool {
        if self.front().is_none() || self.state.function_depth > 0 || self.state.source_depth > 0 {
            return false;
        }
        if self.state.loop_depth == 0 {
            return true;
        }
        // 루프 안: 정말로 기다리게 되는 호출만. 파일을 읽고 바로 끝나는 `cat 파일`까지 프로세스로 띄우면
        // 루프가 수십 배 느려진다.
        let operands = || {
            arguments[1..]
                .iter()
                .filter(|a| !a.starts_with('-') || *a == "-")
        };
        match arguments[0].as_str() {
            "sleep" | "watch" | "timeout" => true,
            "cat" | "less" | "more" => operands().all(|operand| operand == "-"),
            "tail" => arguments[1..]
                .iter()
                .any(|a| a == "--follow" || a.starts_with("--follow=") || a == "-F" || a == "-f"),
            _ => false,
        }
    }

    /// 쉘에 든 도구를 따로 띄운 프로세스에서 돌린다.
    fn run_tool_process(&mut self, program: String, arguments: &[String], line: usize) -> Exec {
        // 작업 안에서 띄운 것은 그 작업의 프로세스 묶음에 든다. `kill %1`이 함께 끝낸다.
        let group = self.state.job.as_ref().and_then(|job| job.group().cloned());
        let request = ProcessRequest {
            program,
            command_line: CommandLine::Arguments(arguments.to_vec()),
            environment: self.state.environment(),
            directory: self.state.directory().to_string(),
            group,
            terminal: false,
            descriptors: true,
        };
        // 백그라운드 작업의 명령이면 `$!`가 이 프로세스의 번호가 된다.
        let report = self.job_report.take();
        self.launch(request, &arguments.join(" "), report, &arguments[0], line)
    }

    /// 프로그램을 띄우고 끝나기를 기다린다. 대화형 쉘의 앞쪽이면 Ctrl+Z로 멈출 수 있다.
    fn launch(
        &mut self,
        mut request: ProcessRequest,
        command: &str,
        report: Option<mpsc::Sender<u32>>,
        name: &str,
        line: usize,
    ) -> Exec {
        let front = self.front();
        let launcher = self.host.launcher;
        let modes = front.as_ref().and_then(|_| launcher.terminal_modes());
        let stdio = [0, 1, 2].map(|fd| self.state.descriptors.get(fd));
        // 터미널을 통째로 내주는 것은 앞쪽에서, 표준 입출력이 모두 터미널일 때만이다.
        request.terminal = request.terminal
            && front.is_some()
            && stdio
                .iter()
                .all(|stream| stream.is_some_and(|stream| stream.is_terminal()))
            && !keeps_the_keys(&request);
        let extra = if request.descriptors {
            self.state.descriptors.extra()
        } else {
            Vec::new()
        };
        let mut process = match launcher.spawn(&request, stdio, &extra) {
            Ok(process) => process,
            Err(error) => {
                self.report(line, format_args!("{name}: {}", describe(&error)));
                return Ok(CANNOT_EXECUTE);
            }
        };
        self.launched = Some(process.id());
        if let Some(report) = report {
            let _ = report.send(process.id());
            if front.is_none() {
                self.release_streams();
            }
        }
        // 프로그램은 제 몫을 이미 물려받았다. 놓아야 프로그램이 출력을 닫았을 때 다음 단계가 끝을 본다.
        self.hand_over();
        let outcome = match front {
            None => process.wait().map(Some),
            Some(front) => self.wait_in_front(process, &front, command, modes),
        };
        match outcome {
            Ok(Some(code)) => {
                if exit_status::signal_of(code) == Some(2) && self.state.job.is_none() {
                    self.interrupted_child();
                }
                Ok(exit_status_of(code))
            }
            // 멈췄다. bash처럼 루프는 그만두고, 종료 상태는 128 + SIGTSTP이다.
            Ok(None) => {
                self.state.last_status = STOPPED;
                match self.state.loop_depth {
                    0 => Ok(STOPPED),
                    depth => Err(Interrupt::Break(depth)),
                }
            }
            Err(error) => {
                self.report(line, format_args!("{name}: {}", describe(&error)));
                Ok(CANNOT_EXECUTE)
            }
        }
    }

    /// 앞쪽에서 도는 프로세스를 기다린다. 끝나면 종료 코드를 돌려주고, 멈추면 작업 표에 올리고
    /// `None`을 돌려준다. 멈춘 프로세스는 따로 둔 스레드가 끝까지 기다린다.
    fn wait_in_front(
        &mut self,
        mut process: Box<dyn Process>,
        front: &Arc<Foreground>,
        command: &str,
        modes: Option<(u32, u32)>,
    ) -> std::io::Result<Option<u32>> {
        const POLL: Duration = Duration::from_millis(25);
        let launcher = self.host.launcher;
        let (pid, stage) = (process.id(), self.state.stage);
        front.enter(pid, stage);
        launcher.set_foreground(Some(pid));
        let posted = self.host.signals.posted();
        let outcome = loop {
            // 다른 프로세스가 이 쉘에 보낸 신호(`kill 쉘`)에 `trap`이 없으면 쉘은 그 신호로 죽는다. 앞쪽의
            // 프로그램이 끝나기를 기다리지 않는다 (bash처럼 그 프로그램은 남는다). `trap`이 있으면 프로그램이
            // 끝난 뒤에 실행한다.
            if self.host.signals.posted() != posted
                && self.state.job.is_none()
                && !self.is_interactive_top()
                && let Some(signal) = self.state.pending_signal(self.host.signals)
                && self.state.traps.active(u16::from(signal), false).is_none()
                && !ignored_by_default(signal)
            {
                let status = ExitStatus::new(128 + signal);
                front.leave(pid, stage, Some(status));
                break Ok(Some(exit_status::signaled(u32::from(signal))));
            }
            match process.try_wait(POLL) {
                Ok(Some(code)) => {
                    front.leave(pid, stage, Some(exit_status_of(code)));
                    break Ok(Some(code));
                }
                Ok(None) => {}
                Err(error) => {
                    front.leave(pid, stage, None);
                    break Err(error);
                }
            }
            if launcher.stopped(pid).is_none() {
                if let Some(processes) = front.stoppable()
                    && self.host.signals.suspend_key()
                {
                    launcher.stop(&processes);
                }
                continue;
            }
            let (table, owner) = (Arc::clone(&self.state.jobs), self.state.job_owner);
            let (job, created) = front.job_for(pid, command, |label| {
                let control = Arc::new(JobControl::new(None));
                control.lead(true);
                table
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .add_process(label, control, owner, pid)
            });
            job.set_stopped(true);
            if created {
                // 멈춘 프로그램이 바꿔 둔 터미널 방식은 적어 두고(`fg`가 되돌린다) 쉘의 것으로 돌아간다.
                job.set_terminal_modes(launcher.terminal_modes());
                if let Some(modes) = modes {
                    launcher.set_terminal_modes(modes);
                }
                print_error(
                    self.state,
                    format_args!("\n[{}]+  {:<24}{}", job.number, "Stopped", job.command),
                );
            }
            let holder = thread::Builder::new().spawn(move || {
                let status = process.wait().map_or(FAILURE, exit_status_of);
                job.process_done(pid, status);
                // 멈춘 채로 끝난 프로세스의 표시를 치운다.
                let _ = launcher.stopped(pid);
            });
            front.leave(pid, stage, None);
            break match holder {
                Ok(_) => Ok(None),
                Err(error) => Err(error),
            };
        };
        launcher.set_foreground(None);
        outcome
    }

    /// 쉘에 든 도구를 실행한다. `arguments`의 처음은 도구 이름이다.
    pub(crate) fn run_tool(&mut self, arguments: &[String]) -> Exec {
        if self.hands_over {
            // 단계의 전부라 되돌릴 리디렉션이 없다. 적어 둔 것이 파이프를 쥐고 있다 (`도구 > 파일 | …`).
            self.undos.clear();
        }
        let arguments: Vec<String> = arguments
            .iter()
            .map(|argument| raw_bytes::shown(argument).into_owned())
            .collect();
        let environment = self.state.environment();
        let descriptor = |fd: u32| self.state.descriptors.get(fd).cloned();
        let (input, output) = (descriptor(0), descriptor(1));
        let stdin_terminal = input.as_ref().is_some_and(|stream| stream.is_terminal());
        let stdout_terminal = output.as_ref().is_some_and(|stream| stream.is_terminal());
        let (state, signals) = (&*self.state, self.host.signals);
        let interrupted = || stop_signal(state, signals).is_some();
        let stdin_size = || input.as_ref()?.file_size();
        let touch_stdout = |accessed, modified| match &output {
            Some(stream) => stream.set_times(accessed, modified),
            None => Err(io::Error::other("Bad file descriptor")),
        };
        let mut stdin = Reader::interruptible(input.clone(), &interrupted);
        let mut stdout = Writer::strict(output.clone());
        let mut stderr = Writer::new(descriptor(2));
        let descriptors: Vec<(u32, Descriptor)> = state
            .descriptors
            .iter()
            .map(|(fd, stream)| (fd, stream.clone()))
            .collect();
        let (host, name, depth) = (self.host, self.name, self.depth);
        let status = self.host.tools.run(
            &arguments[0],
            ToolCall {
                arguments: &arguments[1..],
                environment: &environment,
                directory: state.directory(),
                stdin: &mut stdin,
                stdout: &mut stdout,
                stderr: &mut stderr,
                stdin_terminal,
                stdout_terminal,
                stdin_size: &stdin_size,
                touch_stdout: &touch_stdout,
                descriptors: &descriptors,
                interrupted: &interrupted,
                run: &|command| run_for_tool(state, host, name, depth, command),
            },
        );
        // 외부 프로그램이었다면 신호로 죽었을 상황이다. 쉘은 그 종료 상태를 받고 계속 간다.
        if let Some(signal) = stop_signal(state, signals) {
            return Ok(ExitStatus::new(128 + signal));
        }
        if stdout.is_broken() || stderr.is_broken() {
            return Ok(BROKEN_PIPE);
        }
        Ok(status.unwrap_or(NOT_FOUND))
    }

    /// 할당 하나가 변수에 넣을 값을 계산한다. 변수에 넣는 일은 `assign`이 한다.
    fn evaluate_assignment(&mut self, assignment: &Assignment) -> Result<Assigned, ExpansionError> {
        match (&assignment.index, &assignment.value) {
            (None, AssignmentValue::Scalar(word)) => self
                .expand(|expander| expander.assignment_value(word))
                .map(Assigned::Scalar),
            (Some(index), AssignmentValue::Scalar(word)) => {
                let key = self.expand(|expander| expander.here_document(index))?;
                let value = self.expand(|expander| expander.assignment_value(word))?;
                Ok(Assigned::Element(key, value))
            }
            (_, AssignmentValue::Array(elements)) => {
                let mut literal = ArrayLiteral::new();
                for element in elements {
                    match &element.key {
                        // `[키]=값`의 값은 할당처럼 하나로 확장한다.
                        Some(key) => {
                            let key = self.expand(|expander| expander.here_document(key))?;
                            let value =
                                self.expand(|expander| expander.assignment_value(&element.value))?;
                            literal.push((Some(key), value));
                        }
                        // 키 없는 값은 명령의 인자처럼 나누고 경로명으로 확장한다.
                        None => {
                            let values =
                                self.expand(|expander| expander.fields([&element.value]))?;
                            literal.extend(values.into_iter().map(|value| (None, value)));
                        }
                    }
                }
                Ok(Assigned::Array(literal))
            }
        }
    }

    fn assign(&mut self, name: &str, assigned: Assigned, append: bool) -> Result<(), AssignError> {
        match assigned {
            Assigned::Scalar(value) => self.state.assign(name, value, append),
            Assigned::Element(key, value) => self.state.assign_element(name, &key, value, append),
            Assigned::Array(literal) => self.state.assign_array(name, literal, append),
        }
    }

    /// 프로그램 `name`을 `environment`의 `PATH`에서 찾는다. 찾은 자리는 기억해 둔다.
    fn search(&self, name: &str, environment: &[(String, String)]) -> Search {
        let lookup = |wanted: &str| {
            environment
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(wanted))
                .map(|(_, value)| value.clone())
        };
        // 찾는 길은 쉘 변수 PATH다. 내보내지 않았어도 쓴다 (bash와 같다).
        let search_path = lookup("PATH")
            .or_else(|| self.state.get("PATH").map(str::to_string))
            .unwrap_or_default();
        let pathext = lookup("PATHEXT").unwrap_or_else(|| DEFAULT_PATHEXT.to_string());
        let directory = self.state.directory().to_string();
        let found = self.remembered(name, &search_path, &pathext, &directory);
        Search {
            found,
            search_path,
            pathext,
            directory,
        }
    }

    /// [`find_command`]와 같되, 전에 찾은 것이면 다시 찾지 않는다.
    fn remembered(
        &self,
        name: &str,
        search_path: &str,
        pathext: &str,
        directory: &str,
    ) -> Option<String> {
        let files = self.host.files;
        // 찾은 자리를 기억해 둔다 (bash의 `hash`). `PATH`나 디렉터리가 바뀌면 다시 찾고, 기억한 파일이
        // 사라졌어도 다시 찾는다. `hash -r`이 비운다.
        let cached = !path::has_directory_part(name);
        let key = format!("{search_path}\0{pathext}\0{directory}");
        let entry = cached
            .then(|| {
                let table = self
                    .state
                    .command_cache
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                table.get(name).cloned()
            })
            .flatten();
        // 없다고 기억한 이름은 `PATH`의 폴더들이 그때 그대로일 때만 믿는다. 폴더에 파일이 생기거나 없어지면
        // 폴더의 고친 시각이 바뀐다. 폴더마다 한 번만 묻는 것이라 이름과 확장자를 하나씩 찾는 것보다 싸다.
        let missing = |stamps: &str| format!("{key}\0{stamps}");
        let mut stamps = None;
        let known_missing = entry.as_ref().is_some_and(|(at, file)| {
            file.is_empty()
                && *at == missing(stamps.insert(folder_stamps(search_path, directory, files)))
        });
        let remembered = entry
            .filter(|(at, file)| *at == key && !file.is_empty())
            .map(|(_, file)| file)
            .filter(|file| files.is_file(file));
        remembered.or_else(|| {
            if known_missing {
                return None;
            }
            let found = find_command(name, search_path, pathext, directory, files);
            if cached {
                let remember = match &found {
                    Some(found) => (key.clone(), found.clone()),
                    None => {
                        let stamps = stamps
                            .take()
                            .unwrap_or_else(|| folder_stamps(search_path, directory, files));
                        (missing(&stamps), String::new())
                    }
                };
                let mut table = self
                    .state
                    .command_cache
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if table.len() >= 512 {
                    table.clear();
                }
                table.insert(name.to_string(), remember);
            }
            found
        })
    }

    fn run_external(
        &mut self,
        arguments: &[String],
        environment: Vec<(String, String)>,
        line: usize,
    ) -> Exec {
        let name = &arguments[0];
        let report = self.job_report.take();
        let group = self.state.job.as_ref().and_then(|job| job.group().cloned());
        let lookup = |wanted: &str| {
            environment
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(wanted))
                .map(|(_, value)| value.clone())
        };
        let Search {
            found,
            search_path,
            pathext,
            directory,
        } = match self.searched.take() {
            Some((searched, search)) if searched == *name => search,
            _ => self.search(name, &environment),
        };
        let files = self.host.files;
        let Some(file) = found else {
            if path::has_directory_part(name) {
                if files.is_directory(&path::resolve(&directory, name)) {
                    self.report(line, format_args!("{name}: Is a directory"));
                    return Ok(CANNOT_EXECUTE);
                }
                self.report(line, format_args!("{name}: No such file or directory"));
            } else {
                self.report(line, format_args!("{name}: command not found"));
            }
            return Ok(NOT_FOUND);
        };

        // 권한이 파일에 적혀 있으면 실행 비트가 있어야 한다. 적히지 않은 파일(Windows 프로그램이 만든 것)은
        // Windows처럼 이름과 내용만 본다.
        let (world, who) = (
            permission::world(),
            account::Identity::of(account::effective(&environment)),
        );
        if world.reach(&who, &file).is_err()
            || world.facts(&file).is_some_and(|facts| {
                facts.exact && !permission::permits(&who, &facts, Wish::Execute)
            })
        {
            self.report(line, format_args!("{name}: Permission denied"));
            return Ok(CANNOT_EXECUTE);
        }

        let prefix = files.read_prefix(&file, 512).unwrap_or_default();
        // Windows 프로그램은 가상 경로를 모른다. 인자와 환경 변수에 든 가상 경로를 Windows 경로로 바꿔 넘긴다.
        // 이 쉘의 도구와 쉘 자신에게는 그대로 넘긴다.
        let mounts = vpath::mounts();
        let convert =
            lookup("MSYS_NO_PATHCONV").is_none() && lookup("ZACOSH_NO_PATHCONV").is_none();
        let foreign = |arguments: &[String]| {
            if convert {
                mounts.arguments_to_windows(arguments)
            } else {
                arguments.to_vec()
            }
        };
        let request = |program: String, command_line: CommandLine, own: bool| ProcessRequest {
            program,
            command_line,
            environment: if own {
                environment.clone()
            } else {
                mounts.environment_to_windows(&environment, convert)
            },
            directory: directory.clone(),
            group: group.clone(),
            terminal: !own,
            descriptors: own,
        };
        let request = match classify(&file, &prefix, &pathext) {
            Launch::Native if path::is_own_program(&file) => {
                request(file, CommandLine::Arguments(arguments.to_vec()), true)
            }
            Launch::Native => {
                let mut full = foreign(arguments);
                // 경로로 부른 Windows 프로그램에는 제 이름도 Windows 꼴로 준다. `cmd.exe`는 명령줄의 제 이름에
                // `/`가 있으면 그것을 옵션으로 읽는다.
                if path::has_directory_part(name) {
                    full[0] = mounts.to_windows(&file).replace('/', "\\");
                }
                request(file, CommandLine::Arguments(full), false)
            }
            Launch::Batch => {
                let script = mounts.to_windows(&file);
                let command_line = match batch_command_line(&script, &foreign(arguments)[1..]) {
                    Ok(command_line) => command_line,
                    Err(message) => {
                        self.report(line, format_args!("{name}: {message}"));
                        return Ok(CANNOT_EXECUTE);
                    }
                };
                let interpreter = lookup("COMSPEC").unwrap_or_else(|| {
                    let root = lookup("SYSTEMROOT").unwrap_or_else(|| "C:/Windows".to_string());
                    format!("{root}/System32/cmd.exe")
                });
                request(
                    path::resolve(&directory, &interpreter),
                    CommandLine::Raw(command_line),
                    false,
                )
            }
            Launch::ShellScript => {
                drop(report);
                // 스크립트의 `$0`은 명령에 적은 그대로다. `PATH`에서 찾았으면 찾은 경로다.
                let shown = script_name(name, &file);
                return self.run_shell_script(&file, shown, &arguments[1..], environment, line);
            }
            Launch::Interpreter {
                name: interpreter,
                arguments: interpreter_arguments,
            } => {
                // 해석기는 Windows 프로그램이거나 설치한 Linux 프로그램이다.
                let found = find_command(&interpreter, &search_path, &pathext, &directory, files)
                    .and_then(|found| {
                        let first = files.read_prefix(&found, 4).unwrap_or_default();
                        let linux = first.starts_with(b"\x7fELF");
                        let native = first.starts_with(b"MZ")
                            || matches!(path::extension(&found).as_str(), ".exe" | ".com");
                        (linux || native).then_some((found, linux))
                    });
                let runner = self.host.launcher.linux_runner();
                let Some((program, linux)) = found.filter(|(_, linux)| !linux || runner.is_some())
                else {
                    self.report(
                        line,
                        format_args!(
                            "{name}: {interpreter}: bad interpreter: No such file or directory"
                        ),
                    );
                    return Ok(CANNOT_EXECUTE);
                };
                if let (true, Some(runner)) = (linux, runner) {
                    // Linux 해석기는 가상 경로를 그대로 쓴다.
                    let mut full = vec![
                        interpreter.clone(),
                        "--linux-exec-as".to_string(),
                        interpreter,
                        program,
                    ];
                    full.extend(interpreter_arguments);
                    full.push(script_name(name, &file).to_string());
                    full.extend_from_slice(&arguments[1..]);
                    request(runner, CommandLine::Arguments(full), true)
                } else {
                    let mut full = vec![interpreter];
                    full.extend(interpreter_arguments);
                    full.push(mounts.to_windows(&file).replace('/', "\\"));
                    full.extend_from_slice(&foreign(arguments)[1..]);
                    let own = path::is_own_program(&program);
                    request(program, CommandLine::Arguments(full), own)
                }
            }
            Launch::Linux => {
                let Some(runner) = self.host.launcher.linux_runner() else {
                    self.report(
                        line,
                        format_args!("{name}: cannot execute binary file: Exec format error"),
                    );
                    return Ok(CANNOT_EXECUTE);
                };
                // Linux 프로그램은 가상 경로를 그대로 쓴다. 인자와 환경 변수를 바꾸지 않는다.
                let mut full = vec![
                    arguments[0].clone(),
                    "--linux-exec-as".to_string(),
                    arguments[0].clone(),
                    file,
                ];
                full.extend_from_slice(&arguments[1..]);
                request(runner, CommandLine::Arguments(full), true)
            }
            Launch::Unsupported => {
                self.report(
                    line,
                    format_args!("{name}: cannot execute: unsupported file type"),
                );
                return Ok(CANNOT_EXECUTE);
            }
        };

        let command = arguments.join(" ");
        self.launch(request, &command, report, &arguments[0], line)
    }

    /// 자식이 Ctrl+C로 끝났다. 같은 콘솔에 있는 쉘도 Ctrl+C를 받았을 것이다.
    /// 콘솔이 알려 주기를 잠깐 기다리고, 오지 않으면 bash처럼 쉘도 SIGINT를 받은 것으로 친다.
    fn interrupted_child(&mut self) {
        const INTERRUPT: u8 = 2;
        for _ in 0..20 {
            if self.state.pending_signal(self.host.signals) == Some(INTERRUPT) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        self.state.signals.raise(INTERRUPT);
    }

    /// 쉘 스크립트 파일을 명령으로 실행한다.
    ///
    /// 새 프로세스를 띄우지 않고, 내보낸 변수와 fd만 물려받은 새 쉘 상태를 만들어
    /// 같은 프로세스 안에서 해석한다. 스크립트가 바꾼 변수나 디렉터리는 부른 쪽에 영향을 주지 않는다.
    fn run_shell_script(
        &mut self,
        file: &str,
        shown: &str,
        arguments: &[String],
        environment: Vec<(String, String)>,
        line: usize,
    ) -> Exec {
        if self.depth >= MAX_SCRIPT_DEPTH {
            self.report(line, format_args!("{file}: scripts are nested too deeply"));
            return Ok(CANNOT_EXECUTE);
        }
        let (user, mask) = (
            account::effective(&environment),
            permission::mask(&environment),
        );
        let mut child = ShellState::new(environment, self.state.directory(), self.state.process_id);
        child.shell_name = shown.to_string();
        child.positional = arguments.to_vec();
        child.descriptors = self.state.descriptors.clone();
        child.parent_process_id = self.state.process_id;
        child.uid = user;
        child.umask = mask;
        child.job = self.state.job.clone();
        child.inherit_signals_seen(self.state, self.host.signals);
        self.hand_over();
        let status = run_source::run_file(file, &mut child, self.host, self.depth + 1);
        Ok(match status {
            Ok(status) => status,
            Err(error) => {
                self.state.descriptors = child.descriptors.clone();
                self.report(line, format_args!("{file}: {}", describe(&error)));
                CANNOT_EXECUTE
            }
        })
    }
}

/// 명령 하나뿐인가 (`( 명령 )`).
fn is_one_command(items: &[ListItem]) -> bool {
    matches!(items, [item] if !item.background
        && item.and_or.rest.is_empty()
        && item.and_or.first.commands.len() == 1
        && item.and_or.first.timed.is_none())
}

/// 비어 있거나 공백뿐인 식인가 (`for ((;;))`의 빈 자리).
fn is_blank(word: &Word) -> bool {
    word.parts
        .iter()
        .all(|part| matches!(part, WordPart::Literal(text) if text.trim().is_empty()))
}

/// `select`의 메뉴. bash처럼 세로로 채우는 여러 단으로 짠다.
fn select_menu(items: &[String], columns: usize) -> String {
    let digits = |number: usize| number.to_string().len();
    let width = |text: &str| text.chars().count();
    let count = items.len();
    let index_width = digits(count);
    let widest = items.iter().map(|item| width(item)).max().unwrap_or(0);
    // 번호, `) `, 항목, 그리고 단 사이의 두 칸.
    let cell = widest + index_width + 4;
    let mut rows = count.div_ceil((columns / cell).max(1)).max(1);
    // 한 줄에 다 들어가면 오히려 한 줄에 하나씩 쓴다.
    if rows == 1 {
        rows = count.div_ceil(rows).max(1);
    }
    let first_width = digits(rows);
    let mut menu = String::new();
    for row in 0..rows {
        let mut index = row;
        let mut position = 0;
        while index < count {
            let number_width = if position == 0 {
                first_width
            } else {
                index_width
            };
            let item = &items[index];
            menu.push_str(&format!("{:>number_width$}) {item}", index + 1));
            let end = position + number_width + 2 + width(item);
            index += rows;
            if index >= count {
                break;
            }
            // 다음 단까지 탭과 공백으로 채운다.
            let target = position + cell;
            let mut at = end;
            while (at | 7) < target {
                menu.push('\t');
                at = (at | 7) + 1;
            }
            menu.extend(std::iter::repeat_n(' ', target.saturating_sub(at)));
            position = target;
        }
        menu.push('\n');
    }
    menu
}

/// `time`의 보고. `%R`, `%U`, `%S`는 실제·사용자·시스템 시간, `%P`는 CPU 사용률이다.
/// `%` 뒤의 숫자는 소수 자릿수(0~3), `l`은 `0m0.000s` 꼴을 뜻한다.
fn time_report(format: &str, real: Duration, user: Duration, system: Duration) -> String {
    let mut text = String::new();
    let mut chars = format.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            text.push(c);
            continue;
        }
        let mut precision = 3usize;
        if let Some(digit) = chars.peek().and_then(|c| c.to_digit(10)) {
            precision = (digit as usize).min(3);
            chars.next();
        }
        let long = chars.next_if_eq(&'l').is_some();
        let duration = match chars.next() {
            Some('R') => real,
            Some('U') => user,
            Some('S') => system,
            Some('P') => {
                let percent = if real.is_zero() {
                    0.0
                } else {
                    (user + system).as_secs_f64() * 100.0 / real.as_secs_f64()
                };
                text.push_str(&format!("{percent:.2}"));
                continue;
            }
            Some('%') => {
                text.push('%');
                continue;
            }
            Some(other) => {
                text.push('%');
                text.push(other);
                continue;
            }
            None => {
                text.push('%');
                continue;
            }
        };
        // 반올림하지 않고 자른다 (bash와 같다).
        let seconds = duration.as_secs();
        let millis = duration.subsec_millis();
        let fraction = match precision {
            0 => String::new(),
            1 => format!(".{}", millis / 100),
            2 => format!(".{:02}", millis / 10),
            _ => format!(".{millis:03}"),
        };
        if long {
            text.push_str(&format!("{}m{}{fraction}s", seconds / 60, seconds % 60));
        } else {
            text.push_str(&format!("{seconds}{fraction}"));
        }
    }
    text
}

/// `PATH`에 든 폴더들의 고친 시각을 이어 붙인 것. 폴더 안에 파일이 생기거나 없어졌는지를 싸게 알아본다.
fn folder_stamps(
    search_path: &str,
    directory: &str,
    files: &dyn crate::domain::port::FileSystem,
) -> String {
    use std::fmt::Write as _;
    let mut stamps = String::new();
    for entry in zacosh_kernel::domain::vpath::split_list(search_path) {
        let entry = entry.trim().trim_matches('"');
        if entry.is_empty() {
            continue;
        }
        let modified = files
            .modified(&path::resolve(directory, entry))
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_nanos());
        let _ = write!(stamps, "{modified:x},");
    }
    stamps
}
/// 스크립트에 알려 줄 제 이름.
fn script_name<'a>(name: &'a str, file: &'a str) -> &'a str {
    if path::has_directory_part(name) {
        name
    } else {
        file
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::port::{DirectoryEntry, FileSystem};
    use std::sync::Mutex;

    /// 확장 속성이 없는 파일 시스템. 만든 이름을 적어 둔다.
    struct Plain(Mutex<Vec<String>>);

    impl FileSystem for Plain {
        fn is_file(&self, path: &str) -> bool {
            self.0.lock().unwrap().iter().any(|made| made == path)
        }
        fn is_directory(&self, _: &str) -> bool {
            false
        }
        fn read(&self, _: &str) -> io::Result<Vec<u8>> {
            Err(io::ErrorKind::NotFound.into())
        }
        fn read_prefix(&self, _: &str, _: usize) -> io::Result<Vec<u8>> {
            Err(io::ErrorKind::NotFound.into())
        }
        fn read_directory(&self, _: &str) -> io::Result<Vec<DirectoryEntry>> {
            Ok(Vec::new())
        }
        fn create_new(&self, path: &str) -> io::Result<()> {
            if self.is_file(path) {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            self.0.lock().unwrap().push(path.to_string());
            Ok(())
        }
    }

    #[test]
    fn a_private_file_is_made_where_no_owner_can_be_kept() {
        let state = ShellState::new(Vec::new(), "/tmp", 1);
        let files = Plain(Mutex::default());
        let name = temporary_name("/tmp/zacosh", &state);
        assert_ne!(name, temporary_name("/tmp/zacosh", &state));
        assert_eq!(private_file(&state, &files, &name).unwrap(), name);
        assert_eq!(*files.0.lock().unwrap(), std::slice::from_ref(&name));
        let again = private_file(&state, &files, &name).unwrap_err();
        assert_eq!(again.kind(), io::ErrorKind::AlreadyExists);
    }
}
