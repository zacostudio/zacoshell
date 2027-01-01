//! 쉘 상태 애그리거트: 변수, 위치 매개변수, 함수, 옵션, 마지막 종료 상태, 현재 디렉터리.
//!
//! 현재 디렉터리를 프로세스 전역 값이 아니라 여기에 둔다.
//! 서브쉘과 파이프라인 단계가 같은 프로세스의 스레드로 실행되기 때문이다.

use std::any::Any;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::account;
use zacosh_kernel::domain::pack::{Packer, Unpacker};
use zacosh_kernel::domain::raw_bytes;
use zacosh_kernel::domain::vpath;
use zacosh_kernel::domain::zonefile::ZoneFile;

use crate::domain::model::jobs::{JobControl, JobTable};
use crate::domain::model::traps::{SIGNAL_LIMIT, SignalBox, Traps};
use crate::domain::model::{ArrayValue, FdTable, ShellOptions};
use crate::domain::port::Signals;
use crate::domain::service::{arithmetic, path};

/// `declare -l`과 `declare -u`: 값을 넣을 때 바꾸는 대소문자.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LetterCase {
    Lower,
    Upper,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Variable {
    pub value: String,
    /// 자식 프로세스의 환경으로 내보낸다.
    pub exported: bool,
    pub readonly: bool,
    /// `declare -i`: 값을 넣을 때 산술식으로 계산한다.
    pub integer: bool,
    /// `declare -l`, `declare -u`.
    pub case: Option<LetterCase>,
    /// 선언만 되고 값은 없다 (`local x`, `export x`). 확장에서는 없는 변수와 같다.
    pub unset: bool,
    /// 배열이면 원소들이 여기에 있고 `value`는 쓰지 않는다.
    pub array: Option<ArrayValue>,
    /// `declare -n`: 이름 참조. `value`가 가리키는 변수의 이름이다.
    pub nameref: bool,
}

/// 변수에 값을 넣지 못했다. 읽기 전용이거나, 정수 변수에 넣을 식이 잘못되었다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssignError {
    pub message: String,
    /// 읽기 전용이라서 실패했다.
    pub readonly: bool,
}

impl AssignError {
    fn readonly(name: &str) -> Self {
        Self {
            message: format!("{name}: readonly variable"),
            readonly: true,
        }
    }
}

impl fmt::Display for AssignError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

/// `RANDOM`의 씨앗. 쉘 상태를 복제하면 값도 따라간다.
#[derive(Debug)]
struct Seed(AtomicU32);

impl Clone for Seed {
    fn clone(&self) -> Self {
        Self(AtomicU32::new(self.0.load(Ordering::Relaxed)))
    }
}

impl std::error::Error for AssignError {}

/// 함수의 본문. 구문 컨텍스트의 값이어서 도메인은 내용을 모르고 맡아만 둔다.
/// 실행기가 넣고 꺼내면서 원래 형으로 되돌린다.
pub type FunctionBody = Arc<dyn Any + Send + Sync>;

/// 호출 스택의 한 칸.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallFrame {
    /// 함수의 이름. 스크립트나 `.`으로 읽은 파일이면 `None`이다.
    pub function: Option<String>,
    /// 함수가 정의된 파일, 또는 그 스크립트 파일.
    pub source: String,
    /// 이 칸을 부른 자리의 줄 번호.
    pub line: usize,
    /// `.`으로 읽은 파일이다. 함수도 아니고 이것도 아니면 쉘이 실행한 스크립트 자신이다.
    pub sourced: bool,
}

/// 읽어 둔 시간대: 그때의 `TZ`와, 거기서 찾은 것.
pub type CachedZone = (Option<String>, Arc<Option<ZoneFile>>);

/// 인자로 쓴 프로세스 치환(`명령 <(…)`, `명령 >(…)`)이 만든 임시 파일.
#[derive(Debug, Clone)]
pub struct ProcessFile {
    pub path: String,
    /// `>(명령)`의 명령. 파일을 받은 명령이 끝나면 이 명령이 파일을 표준 입력으로 읽는다.
    /// 구문 컨텍스트의 값이어서 함수 본문처럼 맡아만 둔다.
    pub consumer: Option<FunctionBody>,
}

#[derive(Debug, Clone)]
pub struct ShellState {
    pub(super) variables: BTreeMap<String, Variable>,
    /// 쉘 변수 이름이 될 수 없는 환경 변수(`ProgramFiles(x86)` 등). 자식에게 그대로 넘긴다.
    passthrough: Vec<(String, String)>,
    /// `$0`
    pub shell_name: String,
    /// `$1`부터.
    pub positional: Vec<String>,
    /// `$?`
    pub last_status: ExitStatus,
    /// `$$`
    pub process_id: u32,
    /// 이 쉘이 도는 프로세스의 진짜 ID. 백그라운드 서브쉘을 따로 띄운 프로세스에서는 `process_id`(`$$`,
    /// 띄운 쉘의 것)와 다르다.
    pub real_process_id: u32,
    /// 이 프로세스의 맨 바깥 쉘이 도는 서브쉘 깊이. 보통 0이고, 백그라운드 서브쉘을 따로 띄운 프로세스에서는
    /// 그 서브쉘의 깊이다. 프로세스에 온 신호는 이 깊이의 쉘이 맡는다.
    pub root_depth: usize,
    /// 이 프로세스가 곧 이 쉘이다. 쉘 안에서 돌리는 스크립트(`./스크립트`)는 아니다: 그 바깥에 다른 쉘이 있다.
    pub owns_process: bool,
    /// `EXIT` 트랩을 실행하고 있다. 그 마지막 명령이 제게 보낸 신호는 bash처럼 종료 상태를 바꾸지 않는다.
    pub leaving: bool,
    /// 열려 있는 fd들.
    pub descriptors: FdTable,
    /// 정의된 함수들.
    pub functions: BTreeMap<String, FunctionBody>,
    /// 지금 실행 중인 함수 호출의 깊이. 0이면 함수 밖이다.
    pub function_depth: usize,
    /// 지금 함수(또는 최상위) 안에서 돌고 있는 루프의 겹친 수. `break`와 `continue`가 본다.
    pub loop_depth: usize,
    /// 호출 스택: 실행 중인 스크립트, `.`으로 읽은 파일, 함수. 맨 끝이 지금 자리다
    /// (`FUNCNAME`, `BASH_SOURCE`, `BASH_LINENO`, `caller`).
    pub frames: Vec<CallFrame>,
    /// 함수가 정의된 파일. 함수 이름으로 찾는다.
    pub function_sources: BTreeMap<String, String>,
    /// `.`으로 읽어 실행 중인 파일의 겹친 수. 0이 아니면 `return`을 쓸 수 있다.
    pub source_depth: usize,
    /// 프로세스 치환이 만든 임시 파일 가운데 아직 정리하지 않은 것.
    pub process_files: Vec<ProcessFile>,
    /// `set -o`와 `shopt`의 옵션.
    pub options: ShellOptions,
    /// 0이 아니면 `set -e`가 실패를 못 본 척한다 (`if`의 조건, `&&`의 왼쪽, `!` 뒤).
    pub errexit_ignored: usize,
    /// 지금 실행 중인 명령의 줄 번호 (`LINENO`).
    pub line: usize,
    /// 직전 명령의 마지막 인자 (`$_`).
    pub last_argument: String,
    /// `alias`로 정의한 별명.
    pub aliases: BTreeMap<String, String>,
    /// `pushd`로 쌓은 디렉터리. 맨 끝이 가장 최근 것이다.
    pub directory_stack: Vec<String>,
    /// 백그라운드 작업들. 서브쉘도 같은 표를 본다.
    pub jobs: Arc<Mutex<JobTable>>,
    /// `$!`: 마지막으로 시작한 백그라운드 작업의 번호.
    pub last_background: Option<u32>,
    /// 이 쉘 상태가 백그라운드 작업 안에서 돌고 있으면 그 작업의 손잡이.
    pub job: Option<Arc<JobControl>>,
    /// 찾아 둔 명령의 자리: 이름마다 (찾을 때의 `PATH`·`PATHEXT`·디렉터리, 파일). 서브쉘도 함께 쓴다.
    pub command_cache: Arc<Mutex<std::collections::HashMap<String, (String, String)>>>,
    /// 마지막으로 읽은 시간대. 찾은 것이 없으면 Windows의 시간대를 쓴다. 서브쉘도 함께 쓴다.
    pub zone_cache: Arc<Mutex<Option<CachedZone>>>,
    /// 지금 줄을 Ctrl+C가 끊었다. 줄의 남은 명령을 버릴 때 `$?`를 130으로 남긴다.
    pub line_interrupted: bool,
    /// 쉘이 스스로 다루는 신호들을 신호를 받는 쪽에 알려 두었다. `trap`이 달라지면 다시 알린다.
    pub guarded: bool,
    /// 터미널의 앞쪽에서 도는 명령의 기록. 대화형 쉘에만 있다: 있으면 Ctrl+Z로 명령을 멈출 수 있다.
    pub foreground: Option<Arc<crate::domain::model::Foreground>>,
    /// 이 쉘 상태가 파이프라인의 단계(스레드)인가.
    pub stage: bool,
    /// 멈춘 작업이 있다고 `exit`가 이미 한 번 알렸다. 다음 `exit`는 그대로 끝낸다.
    pub exit_warned: bool,
    /// 대화형 쉘인가. 오류가 쉘을 끝내지 않고, Ctrl+C가 지금 명령만 그만두게 한다.
    pub interactive: bool,
    /// 지금 풀고 있는 별명들. 같은 별명을 다시 풀지 않게 한다.
    pub expanding_aliases: Vec<String>,
    /// `trap`으로 걸어 둔 명령들.
    pub traps: Traps,
    /// 쉘이 자기 자신에게 보낸 신호들 (`kill -USR1 $$`). 서브쉘과 함께 쓴다.
    pub signals: Arc<SignalBox>,
    /// 이 쉘이 이미 처리한 신호의 횟수: 자신에게 보낸 것과 밖에서 온 것.
    signals_seen: [(u64, u64); SIGNAL_LIMIT],
    /// 마지막으로 본 신호의 총수. 새로 온 것이 없으면 하나씩 세어 보지 않는다.
    signals_total: u64,
    /// 트랩의 명령을 실행하는 중이면 0보다 크다.
    pub in_trap: u32,
    /// 이 쉘이 시작한 작업에 붙는 표. 백그라운드 작업 안의 쉘은 저마다 다른 값을 갖는다.
    pub job_owner: u32,
    /// 쉘을 띄운 프로세스의 ID (`PPID`).
    pub parent_process_id: u32,
    /// 관리자 권한으로 돌고 있는가 (`UID`와 `EUID`가 0이 된다).
    pub uid: u32,
    /// `umask`의 값: 새 파일의 권한에서 뺄 비트들.
    pub umask: u32,
    /// `-c`로 실행 중이다 (`$-`의 `c`).
    pub command_string: bool,
    /// `( )`와 명령 치환이 겹친 깊이 (`BASH_SUBSHELL`).
    pub subshell_depth: usize,
    /// `( )` 안이다. bash는 여기서 난 치명적인 확장 오류의 종료 상태를 1로 한다.
    pub parenthesized: bool,
    /// 명령 치환이 겹친 깊이. `set -x`가 `+`를 그만큼 더 찍는다.
    pub substitution_depth: usize,
    /// 마지막 파이프라인의 단계별 종료 상태 (`PIPESTATUS`).
    pub pipe_status: Vec<ExitStatus>,
    /// `getopts`가 읽던 자리: `OPTIND`와, 그 인자 안에서 다음에 읽을 글자의 위치.
    pub getopts_position: (usize, usize),
    /// 함수 호출마다 한 층씩 쌓이는 지역 변수 기록: 이름과, 가려진 바깥 변수.
    scopes: Vec<Vec<(String, Option<Variable>)>>,
    started: Instant,
    seed: Seed,
    /// 절대 경로이며 구분자는 `/`다 (`C:/Users/me`).
    directory: String,
}

fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `이름[첨자]`를 이름과 첨자로 나눈다.
fn subscripted(target: &str) -> Option<(&str, &str)> {
    let (base, rest) = target.split_once('[')?;
    Some((base, rest.strip_suffix(']')?))
}

/// `이름[첨자]`의 이름 부분.
fn base_name(target: &str) -> &str {
    target.split_once('[').map_or(target, |(base, _)| base)
}

impl ShellState {
    /// 지금 실행 중인 파일의 이름. 파일이 아니면(`-c`, 표준 입력) 쉘의 이름이다.
    pub fn current_source(&self) -> &str {
        self.frames
            .last()
            .map_or(self.shell_name.as_str(), |frame| frame.source.as_str())
    }

    /// `FUNCNAME`: 호출 스택의 이름들, 지금 함수부터. 함수 안이 아니면 비어 있다.
    /// 스크립트 자신은 `main`, `.`으로 읽은 파일은 `source`다.
    pub fn frame_names(&self) -> Vec<String> {
        if self.frames.iter().all(|frame| frame.function.is_none()) {
            return Vec::new();
        }
        self.frames
            .iter()
            .rev()
            .map(|frame| match &frame.function {
                Some(name) => name.clone(),
                None if frame.sourced => "source".to_string(),
                None => "main".to_string(),
            })
            .collect()
    }

    /// 프로세스가 물려받은 환경과 현재 디렉터리로 쉘 상태를 만든다.
    ///
    /// Windows에 맞춘 처리:
    /// - 환경 변수 `Path`는 대소문자와 관계없이 쉘 변수 `PATH`로 들여온다.
    ///   Windows는 보통 `Path`로 적는데 스크립트는 `$PATH`를 쓰기 때문이다.
    /// - `HOME`이 없으면 `USERPROFILE`에서 만든다. 있으면 `\`를 `/`로 바꾼다.
    ///   `~/x`가 `C:\Users\me/x`처럼 섞인 경로가 되고, 따옴표 밖의 `\`가 이스케이프로 읽히는 것을 막는다.
    pub fn new(environment: Vec<(String, String)>, directory: &str, process_id: u32) -> Self {
        let mut state = Self {
            variables: BTreeMap::new(),
            passthrough: Vec::new(),
            shell_name: "zacosh".to_string(),
            positional: Vec::new(),
            last_status: ExitStatus::SUCCESS,
            process_id,
            real_process_id: process_id,
            root_depth: 0,
            owns_process: false,
            leaving: false,
            descriptors: FdTable::default(),
            functions: BTreeMap::new(),
            function_depth: 0,
            loop_depth: 0,
            frames: Vec::new(),
            function_sources: BTreeMap::new(),
            source_depth: 0,
            process_files: Vec::new(),
            options: ShellOptions::default(),
            errexit_ignored: 0,
            line: 1,
            last_argument: String::new(),
            aliases: BTreeMap::new(),
            directory_stack: Vec::new(),
            jobs: Arc::default(),
            last_background: None,
            job: None,
            command_cache: Arc::default(),
            zone_cache: Arc::default(),
            line_interrupted: false,
            guarded: false,
            foreground: None,
            stage: false,
            exit_warned: false,
            interactive: false,
            expanding_aliases: Vec::new(),
            traps: Traps::default(),
            signals: Arc::default(),
            signals_seen: [(0, 0); SIGNAL_LIMIT],
            signals_total: 0,
            in_trap: 0,
            job_owner: 0,
            parent_process_id: 0,
            uid: account::USER,
            umask: 0o022,
            command_string: false,
            getopts_position: (1, 0),
            pipe_status: Vec::new(),
            substitution_depth: 0,
            subshell_depth: 0,
            parenthesized: false,
            scopes: Vec::new(),
            started: Instant::now(),
            seed: Seed(AtomicU32::new(process_id.wrapping_mul(2_654_435_761) | 1)),
            directory: path::resolve("/", directory),
        };
        for (name, value) in environment {
            // `cmd`의 프롬프트 설정(`PROMPT=$P$G`)은 물려받지 않는다: `zsh`가 같은 이름의 변수를 자기
            // 프롬프트로 쓴다. `cmd`는 이 변수가 없어도 같은 프롬프트를 쓴다.
            if name.eq_ignore_ascii_case("PROMPT") && value.eq_ignore_ascii_case("$P$G") {
                continue;
            }
            let name = if name.eq_ignore_ascii_case("PATH") {
                "PATH".to_string()
            } else {
                name
            };
            // `PATH`는 쉘 안에서 Linux 꼴이다: 가상 경로를 `:`로 잇는다.
            let value = if name == "PATH" {
                vpath::mounts().list_to_virtual(&value)
            } else {
                value
            };
            if is_identifier(&name) {
                state.variables.insert(
                    name,
                    Variable {
                        value,
                        exported: true,
                        ..Variable::default()
                    },
                );
            } else {
                state.passthrough.push((name, value));
            }
        }
        // 홈: 루트 폴더가 있으면 그 안의 `/home/<이름>`이다. 물려받은 `HOME`이 없거나 Windows의 사용자 폴더를
        // 가리킬 때 그렇게 정한다 (다른 곳을 가리키면 일부러 정한 것이므로 그대로 둔다).
        let mounts = vpath::mounts();
        let profile = state
            .get("USERPROFILE")
            .map(|profile| path::resolve(&state.directory, profile));
        let own = mounts
            .own_home_path()
            .filter(|_| mounts.home.is_empty() && !mounts.root.is_empty());
        let inherited = state
            .get("HOME")
            .filter(|home| !home.is_empty())
            .map(|home| path::resolve(&state.directory, home));
        let at_profile = match (&inherited, &profile) {
            (Some(home), Some(profile)) => home.eq_ignore_ascii_case(profile),
            _ => false,
        };
        if (inherited.is_none() || at_profile)
            && let Some(home) = own.or(profile)
        {
            state.insert_exported("HOME", home);
        }
        // Windows 꼴로 물려받은 경로는 가상 경로로 바꾼다.
        for name in ["HOME", "OLDPWD"] {
            if let Some(value) = state
                .get(name)
                .filter(|value| vpath::has_drive(value) || value.contains('\\'))
            {
                let value = path::resolve("/", value);
                state.insert_exported(name, value);
            }
        }
        let directory = state.directory.clone();
        state.insert_exported("PWD", directory);
        // 쉘이 겹친 깊이.
        let level = state
            .get("SHLVL")
            .and_then(|level| level.parse::<i64>().ok())
            .unwrap_or(0)
            .saturating_add(1);
        state.insert_exported("SHLVL", level.to_string());
        // 터미널의 종류. Windows는 알려 주지 않는다. Windows의 콘솔과 터미널은 xterm의 제어 순서와
        // 256색, 24비트 색을 알아듣는다. 정해 두지 않으면 프로그램들이 색을 쓰지 않거나 시작하지 못한다.
        for (name, value) in [("TERM", "xterm-256color"), ("COLORTERM", "truecolor")] {
            if state.get(name).is_none_or(str::is_empty) {
                state.insert_exported(name, value.to_string());
            }
        }
        // 스크립트가 쉘과 운영 체제를 알아보는 변수들. 값을 정한 이유는 계획 문서에 있다.
        let host = state.get("COMPUTERNAME").unwrap_or("localhost").to_string();
        for (name, value) in [
            ("IFS", " \t\n"),
            ("OPTIND", "1"),
            ("PS4", "+ "),
            ("OSTYPE", "msys"),
            ("HOSTTYPE", "x86_64"),
            ("MACHTYPE", "x86_64-pc-msys"),
            ("BASH_VERSION", "5.3.0(1)-release"),
            ("HOSTNAME", host.as_str()),
        ] {
            if name == "HOSTNAME" && state.get(name).is_some() {
                continue;
            }
            let exported = state.variable(name).is_some_and(|v| v.exported);
            state.variables.insert(
                name.to_string(),
                Variable {
                    value: value.to_string(),
                    exported,
                    ..Variable::default()
                },
            );
        }
        state
    }

    fn insert_exported(&mut self, name: &str, value: String) {
        self.variables.insert(
            name.to_string(),
            Variable {
                value,
                exported: true,
                ..Variable::default()
            },
        );
    }

    /// 이름 참조가 가리키는 변수의 이름. 참조가 아니면 `None`이다.
    /// 참조가 참조를 가리키면 끝까지 따라간다. 돌고 도는 참조는 참조가 아닌 것으로 본다.
    pub fn referent(&self, name: &str) -> Option<String> {
        let mut target = name;
        for _ in 0..8 {
            match self.variables.get(base_name(target)) {
                Some(variable) if variable.nameref && !variable.value.is_empty() => {
                    target = &variable.value;
                }
                _ => return (target != name).then(|| target.to_string()),
            }
        }
        None
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        // 이름 참조는 가리키는 변수를 읽는다. 원소(`a[1]`)를 가리키는 참조는 `value`가 읽는다.
        let target = self.referent(name);
        let name = target.as_deref().unwrap_or(name);
        let variable = self.variables.get(name).filter(|v| !v.unset)?;
        // 배열을 첨자 없이 읽으면 0번 원소다.
        match &variable.array {
            Some(ArrayValue::Indexed(map)) => map.get(&0).map(String::as_str),
            Some(ArrayValue::Associative(map)) => map.get("0").map(String::as_str),
            None => Some(variable.value.as_str()),
        }
    }

    /// 쉘이 시작한 시각.
    pub fn start_time(&self) -> SystemTime {
        SystemTime::now()
            .checked_sub(self.started.elapsed())
            .unwrap_or(SystemTime::UNIX_EPOCH)
    }

    /// 읽을 때마다 값이 정해지는 변수 (`LINENO`, `RANDOM`, `SECONDS` 등).
    pub fn dynamic(&self, name: &str) -> Option<String> {
        let since_epoch = || {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
        };
        Some(match name {
            "LINENO" => self.line.to_string(),
            "RANDOM" => {
                // bash와 같이 0부터 32767까지의 수.
                let mut seed = self.seed.0.load(Ordering::Relaxed);
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                self.seed.0.store(seed, Ordering::Relaxed);
                ((seed >> 8) & 0x7fff).to_string()
            }
            "SECONDS" => self.started.elapsed().as_secs().to_string(),
            "EPOCHSECONDS" => since_epoch().as_secs().to_string(),
            "EPOCHREALTIME" => {
                let now = since_epoch();
                format!("{}.{:06}", now.as_secs(), now.subsec_micros())
            }
            "BASHPID" => self.real_process_id.to_string(),
            "PPID" => self.parent_process_id.to_string(),
            // Windows에는 사용자 번호가 없다. 관리자 권한이면 root(0), 아니면 보통 사용자(1000)로 보인다.
            "UID" | "EUID" => self.uid.to_string(),
            "BASH_SUBSHELL" => self.subshell_depth.to_string(),
            "FUNCNAME" => self.frame_names().into_iter().next()?,
            // bash 5.1의 32비트 난수.
            "SRANDOM" => {
                let mut seed = self.seed.0.load(Ordering::Relaxed);
                let mut bits = 0u32;
                for _ in 0..2 {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    bits = (bits << 16) | ((seed >> 8) & 0xffff);
                }
                self.seed.0.store(seed, Ordering::Relaxed);
                bits.to_string()
            }
            _ => return None,
        })
    }

    /// 이 쉘이 아직 처리하지 않은 신호들의 번호. 부르면 처리한 것으로 적는다.
    /// 쉘이 스스로 다루는 신호들 (번호 자리의 비트): `trap`을 건 것과, 대화형 쉘이 bash처럼 끝나지 않는
    /// SIGINT, SIGQUIT, SIGTERM.
    pub fn handled_signals(&self) -> u64 {
        let own = if self.interactive && self.subshell_depth == 0 {
            1 << 2 | 1 << 3 | 1 << 15
        } else {
            0
        };
        self.traps.handled() | own
    }

    pub fn take_signals(&mut self, outside: &dyn Signals) -> Vec<u8> {
        let total = self.signals.total().wrapping_add(outside.total());
        if total == self.signals_total {
            return Vec::new();
        }
        self.signals_total = total;
        let mut pending = Vec::new();
        for number in 1..SIGNAL_LIMIT as u8 {
            let now = (self.signals.count(number), outside.count(number));
            let seen = &mut self.signals_seen[usize::from(number)];
            if now != *seen {
                *seen = now;
                pending.push(number);
            }
        }
        pending
    }

    /// 아직 처리하지 않은 신호가 모두 이 쉘이 제게 보낸 것인가 (`kill $$`, `kill 0`).
    pub fn signaled_itself(&self, outside: &dyn Signals) -> bool {
        (1..SIGNAL_LIMIT as u8)
            .all(|number| outside.count(number) == self.signals_seen[usize::from(number)].1)
    }

    /// 아직 처리하지 않은 신호가 있으면 그 번호. 처리한 것으로 적지 않는다.
    pub fn pending_signal(&self, outside: &dyn Signals) -> Option<u8> {
        if self.signals.total().wrapping_add(outside.total()) == self.signals_total {
            return None;
        }
        (1..SIGNAL_LIMIT as u8).find(|number| {
            (self.signals.count(*number), outside.count(*number))
                != self.signals_seen[usize::from(*number)]
        })
    }

    /// 같은 프로세스 안에서 도는 다른 스크립트의 쉘 상태에서, 밖에서 온 신호를 어디까지 보았는지를 물려받는다.
    /// 그 쉘이 시작하기 전에 온 신호를 다시 처리하지 않게 한다.
    pub fn inherit_signals_seen(&mut self, parent: &ShellState, outside: &dyn Signals) {
        for (seen, parent_seen) in self.signals_seen.iter_mut().zip(&parent.signals_seen) {
            seen.1 = parent_seen.1;
        }
        self.signals_total = self.signals.total().wrapping_add(outside.total());
        // 부모가 아직 처리하지 않은 것은 이 쉘에게도 새 신호다.
        if parent.pending_signal(outside).is_some() {
            self.signals_total = self.signals_total.wrapping_sub(1);
        }
    }

    /// 변수의 값. 읽을 때마다 정해지는 변수도 포함한다.
    pub fn value(&self, name: &str) -> Option<String> {
        if let Some(target) = self.referent(name) {
            return match subscripted(&target) {
                Some((base, key)) => self.element_at(base, key),
                None => self.value(&target),
            };
        }
        self.dynamic(name)
            .or_else(|| self.get(name).map(str::to_string))
    }

    /// 한 글자 플래그로 `set` 옵션을 켜거나 끈다 (`-e`의 `e`). 모르는 플래그면 거짓을 돌려준다.
    pub fn set_option_flag(&mut self, flag: char, on: bool) -> bool {
        match ShellOptions::name_of_flag(flag) {
            Some(name) => self.options.set(name, on),
            None => false,
        }
    }

    /// `$-`의 값.
    pub fn flags(&self) -> String {
        let mut flags = self.options.flags();
        if self.interactive {
            flags.push('i');
        }
        if self.command_string {
            flags.push('c');
        }
        flags
    }

    pub fn variable(&self, name: &str) -> Option<&Variable> {
        self.variables.get(name)
    }

    /// 로캘이 한 바이트를 한 글자로 세면 바이트로 나눈 글, 아니면 그대로 (`${#x}`, `${x:0:1}`, 패턴의 `?`).
    pub fn units<'t>(&self, text: &'t str) -> Cow<'t, str> {
        if text.is_ascii() || !self.counts_bytes() {
            text.into()
        } else {
            raw_bytes::split(text)
        }
    }

    /// 로캘이 한 바이트를 한 글자로 세는가 (`LC_ALL=C`).
    pub fn counts_bytes(&self) -> bool {
        raw_bytes::is_byte_locale(|name| self.get(name))
    }

    /// 변수에 값을 넣는다. 이미 있는 변수의 속성은 유지한다.
    pub fn set(&mut self, name: &str, value: String) -> Result<(), AssignError> {
        self.assign(name, value, false)
    }

    /// 변수에 값을 넣거나(`x=값`) 덧붙인다(`x+=값`). 변수의 속성에 따라 값을 바꿔 넣는다.
    pub fn assign(&mut self, name: &str, value: String, append: bool) -> Result<(), AssignError> {
        if let Some(target) = self.referent(name) {
            return match subscripted(&target) {
                Some((base, key)) => self.assign_element(base, key, value, append),
                None => self.assign(&target, value, append),
            };
        }
        // 배열에 첨자 없이 넣으면 0번 원소에 들어간다.
        if self.is_array(name) {
            return self.assign_element_at(name, "0", value, append);
        }
        self.check_writable(name)?;
        let current = self.get(name).map(str::to_string);
        let value = raw_bytes::joined(self.transformed(name, value, current, append)?);
        let export = self.options.enabled("allexport");
        let variable = self.variables.entry(name.to_string()).or_default();
        variable.value = value;
        variable.unset = false;
        variable.exported |= export;
        Ok(())
    }

    pub(super) fn check_writable(&self, name: &str) -> Result<(), AssignError> {
        match self.variables.get(name) {
            Some(variable) if variable.readonly => Err(AssignError::readonly(name)),
            _ => Ok(()),
        }
    }

    /// 변수의 속성(정수, 대소문자)에 따라 넣을 값을 만든다. `current`는 덧붙일 때의 지금 값이다.
    pub(super) fn transformed(
        &mut self,
        name: &str,
        value: String,
        current: Option<String>,
        append: bool,
    ) -> Result<String, AssignError> {
        let (integer, case) = match self.variables.get(name) {
            Some(variable) => (variable.integer, variable.case),
            None => (false, None),
        };
        let mut value = if integer {
            let fail = |error: arithmetic::ArithmeticError| AssignError {
                message: error.to_string(),
                readonly: false,
            };
            let mut number = arithmetic::evaluate(&value, self).map_err(fail)?;
            if append {
                let before =
                    arithmetic::evaluate(&current.unwrap_or_default(), self).map_err(fail)?;
                number = before.wrapping_add(number);
            }
            number.to_string()
        } else if append {
            format!("{}{value}", current.unwrap_or_default())
        } else {
            value
        };
        match case {
            Some(LetterCase::Lower) => value = value.to_lowercase(),
            Some(LetterCase::Upper) => value = value.to_uppercase(),
            None => {}
        }
        Ok(value)
    }

    /// 변수를 없앤다. 지금 함수의 지역 변수는 함수가 끝날 때까지 "값 없는 지역 변수"로 남는다.
    pub fn unset(&mut self, name: &str) -> Result<(), AssignError> {
        if let Some(target) = self.referent(name) {
            return match subscripted(&target) {
                Some((base, key)) => self.unset_element(base, key),
                None => self.unset_itself(&target),
            };
        }
        self.unset_itself(name)
    }

    /// 이름 참조를 따라가지 않고 그 변수 자신을 없앤다 (`unset -n`).
    pub fn unset_itself(&mut self, name: &str) -> Result<(), AssignError> {
        match self.variables.get(name) {
            None => return Ok(()),
            Some(variable) if variable.readonly => {
                return Err(AssignError {
                    message: format!("{name}: cannot unset: readonly variable"),
                    readonly: true,
                });
            }
            Some(_) => {}
        }
        if self.is_local(name) {
            self.variables.insert(
                name.to_string(),
                Variable {
                    unset: true,
                    ..Variable::default()
                },
            );
        } else {
            self.variables.remove(name);
        }
        Ok(())
    }

    /// 변수를 고칠 수 있게 내준다. 없으면 값 없는 변수로 만든다 (`export x`, `declare -i x`).
    pub fn declare(&mut self, name: &str) -> &mut Variable {
        self.variables
            .entry(name.to_string())
            .or_insert_with(|| Variable {
                unset: true,
                ..Variable::default()
            })
    }

    /// 모든 변수. 이름순이다.
    pub fn variables(&self) -> impl Iterator<Item = (&String, &Variable)> {
        self.variables.iter()
    }

    // ---- 지역 변수 ----

    /// 함수 호출이 시작된다. 이제부터 `local`로 만든 변수는 이 층에 적힌다.
    pub fn push_scope(&mut self) {
        self.scopes.push(Vec::new());
    }

    /// 함수 호출이 끝났다. 그 층의 지역 변수를 없애고 가려졌던 변수를 되돌린다.
    pub fn pop_scope(&mut self) {
        for (name, previous) in self.scopes.pop().unwrap_or_default().into_iter().rev() {
            self.restore(&name, previous);
        }
    }

    /// 지금 함수의 지역 변수인가.
    pub fn is_local(&self, name: &str) -> bool {
        self.scopes
            .last()
            .is_some_and(|scope| scope.iter().any(|(local, _)| local == name))
    }

    /// 지금 함수의 지역 변수로 만든다. 새 지역 변수는 값이 없고, 바깥 변수의 내보내기 속성만 물려받는다.
    /// 함수 밖에서 부르면 아무 일도 하지 않는다.
    pub fn make_local(&mut self, name: &str) -> Result<(), AssignError> {
        if self.scopes.is_empty() || self.is_local(name) {
            return Ok(());
        }
        let previous = self.variables.get(name).cloned();
        if previous.as_ref().is_some_and(|variable| variable.readonly) {
            return Err(AssignError::readonly(name));
        }
        let exported = previous.as_ref().is_some_and(|variable| variable.exported);
        if let Some(scope) = self.scopes.last_mut() {
            scope.push((name.to_string(), previous));
        }
        self.variables.insert(
            name.to_string(),
            Variable {
                exported,
                unset: true,
                ..Variable::default()
            },
        );
        Ok(())
    }

    /// 변수를 통째로 되돌리거나 없앤다. 명령 앞 임시 할당을 원래대로 돌릴 때 쓴다.
    pub fn restore(&mut self, name: &str, previous: Option<Variable>) {
        match previous {
            Some(variable) => {
                self.variables.insert(name.to_string(), variable);
            }
            None => {
                self.variables.remove(name);
            }
        }
    }

    pub fn export(&mut self, name: &str) {
        if let Some(variable) = self.variables.get_mut(name) {
            variable.exported = true;
        }
    }

    /// 지금 누구로 도는가: 사용자 번호. `root`는 0, 쉘을 쓰는 사람은 1000이다.
    pub fn user(&self) -> u32 {
        self.uid
    }

    /// 지금 사용자와 그 사람이 든 그룹들.
    pub fn identity(&self) -> account::Identity {
        account::Identity::of(self.uid)
    }

    /// 환경에 적힌 사용자와 `umask`를 받아들인다 (`sudo`와 부모 쉘이 그렇게 전한다).
    pub fn adopt(&mut self, environment: &[(String, String)]) {
        self.uid = account::effective(environment);
        self.umask = zacosh_kernel::domain::permission::mask(environment);
        self.adopt_ignored(environment);
    }

    /// 띄운 쪽이 무시하던 신호는 이 쉘도 무시한다 (`nohup 스크립트`).
    pub fn adopt_ignored(&mut self, environment: &[(String, String)]) {
        let mask = zacosh_kernel::domain::exit_status::ignored(environment);
        for signal in (1..64u16).filter(|signal| mask & 1 << signal != 0) {
            self.traps.set(signal, String::new());
        }
    }

    /// 자식 프로세스에 넘길 환경. Windows 환경 변수 이름은 대소문자를 구분하지 않으므로
    /// 대소문자만 다른 이름이 여럿이면 쉘 변수 쪽(나중 것)을 남긴다.
    pub fn environment(&self) -> Vec<(String, String)> {
        let mut by_upper: BTreeMap<String, (String, String)> = BTreeMap::new();
        let exported = self
            .variables
            .iter()
            // 배열은 환경 변수로 나타낼 수 없다. bash도 내보내지 않는다.
            .filter(|(_, variable)| {
                variable.exported && !variable.unset && variable.array.is_none()
            })
            .map(|(name, variable)| {
                // Windows의 환경 변수는 바이트를 담지 못한다.
                (name.clone(), raw_bytes::shown(&variable.value).into_owned())
            });
        for (name, value) in self.passthrough.iter().cloned().chain(exported) {
            by_upper.insert(name.to_uppercase(), (name, value));
        }
        // 누구로 도는가는 쉘이 아는 대로 적는다. 변수로 바꿔 둔 값은 따르지 않는다.
        by_upper.remove(account::VARIABLE);
        by_upper.remove(zacosh_kernel::domain::permission::MASK_VARIABLE);
        by_upper.remove(zacosh_kernel::domain::exit_status::IGNORED_VARIABLE);
        // 물려주는 fd를 적는 변수는 띄울 때 그 프로그램에만 준다.
        by_upper.remove(zacosh_kernel::domain::descriptor::VARIABLE);
        let mut environment: Vec<(String, String)> = by_upper.into_values().collect();
        zacosh_kernel::domain::exit_status::mark_ignored(&mut environment, self.traps.ignored());
        account::mark(&mut environment, self.user());
        zacosh_kernel::domain::permission::mark_mask(&mut environment, self.umask);
        environment
    }

    /// `prefix`로 시작하는 변수 이름들. 이름순이다.
    pub fn names_with_prefix(&self, prefix: &str) -> Vec<String> {
        self.variables
            .iter()
            .filter(|(name, variable)| name.starts_with(prefix) && !variable.unset)
            .map(|(name, _)| name.clone())
            .collect()
    }

    pub fn directory(&self) -> &str {
        &self.directory
    }

    /// 현재 디렉터리를 바꾸고 `PWD`와 `OLDPWD`를 갱신한다. `directory`는 이미 해석된 절대 경로다.
    pub fn change_directory(&mut self, directory: String) {
        let previous = std::mem::replace(&mut self.directory, directory.clone());
        // 읽기 전용으로 만들어 둔 경우에는 bash처럼 값만 그대로 둔다.
        let _ = self.set("OLDPWD", previous);
        let _ = self.set("PWD", directory);
        self.export("OLDPWD");
        self.export("PWD");
    }
}

impl arithmetic::Variables for ShellState {
    fn get(&self, name: &str) -> Option<String> {
        match name.split_once('[') {
            Some((name, key)) => self.element_at(name, key.strip_suffix(']').unwrap_or(key)),
            None => self.value(name),
        }
    }

    fn set(&mut self, name: &str, value: String) -> Result<(), String> {
        match name.split_once('[') {
            Some((name, key)) => {
                let key = key.strip_suffix(']').unwrap_or(key);
                self.assign_element_at(name, key, value, false)
            }
            None => ShellState::set(self, name, value),
        }
        .map_err(|error| error.to_string())
    }

    fn is_associative(&self, name: &str) -> bool {
        ShellState::is_associative(self, name)
    }
}

/// 변수 이름으로 쓸 수 있는 문자열인가.
pub fn is_variable_name(name: &str) -> bool {
    is_identifier(name)
}

fn pack_variable(packer: &mut Packer, variable: &Variable) {
    let Variable {
        value,
        exported,
        readonly,
        integer,
        case,
        unset,
        array,
        nameref,
    } = variable;
    packer.text(value);
    packer.flag(*exported);
    packer.flag(*readonly);
    packer.flag(*integer);
    packer.byte(match case {
        None => 0,
        Some(LetterCase::Lower) => 1,
        Some(LetterCase::Upper) => 2,
    });
    packer.flag(*unset);
    match array {
        None => packer.byte(0),
        Some(ArrayValue::Indexed(items)) => {
            packer.byte(1);
            packer.size(items.len());
            for (index, item) in items {
                packer.signed(*index);
                packer.text(item);
            }
        }
        Some(ArrayValue::Associative(items)) => {
            packer.byte(2);
            packer.size(items.len());
            for (key, item) in items {
                packer.text(key);
                packer.text(item);
            }
        }
    }
    packer.flag(*nameref);
}

fn unpack_variable(unpacker: &mut Unpacker<'_>) -> Option<Variable> {
    Some(Variable {
        value: unpacker.text()?,
        exported: unpacker.flag()?,
        readonly: unpacker.flag()?,
        integer: unpacker.flag()?,
        case: match unpacker.byte()? {
            0 => None,
            1 => Some(LetterCase::Lower),
            2 => Some(LetterCase::Upper),
            _ => return None,
        },
        unset: unpacker.flag()?,
        array: match unpacker.byte()? {
            0 => None,
            1 => Some(ArrayValue::Indexed(
                unpacker
                    .list(|unpacker| Some((unpacker.signed()?, unpacker.text()?)))?
                    .into_iter()
                    .collect(),
            )),
            2 => Some(ArrayValue::Associative(
                unpacker
                    .list(|unpacker| Some((unpacker.text()?, unpacker.text()?)))?
                    .into_iter()
                    .collect(),
            )),
            _ => return None,
        },
        nameref: unpacker.flag()?,
    })
}

fn pack_texts(packer: &mut Packer, texts: &[String]) {
    packer.list(texts, |packer, text| packer.text(text));
}

fn pack_pairs<'a>(
    packer: &mut Packer,
    pairs: impl ExactSizeIterator<Item = (&'a String, &'a String)>,
) {
    packer.size(pairs.len());
    for (name, value) in pairs {
        packer.text(name);
        packer.text(value);
    }
}

fn unpack_pairs(unpacker: &mut Unpacker<'_>) -> Option<Vec<(String, String)>> {
    unpacker.list(|unpacker| Some((unpacker.text()?, unpacker.text()?)))
}

/// 함수 본문을 싸는 함수. 구문 컨텍스트의 값이어서 도메인은 싸는 법을 모른다. 쌀 수 없는 꼴이면 `false`다.
pub type PackBody<'a> = &'a dyn Fn(&mut Packer, &FunctionBody) -> bool;
/// 함수 본문을 푸는 함수.
pub type UnpackBody<'a> = &'a dyn Fn(&mut Unpacker<'_>) -> Option<FunctionBody>;

impl ShellState {
    /// 백그라운드 서브쉘을 새 프로세스로 띄울 때 넘길 상태를 싼다. 쌀 수 없는 것이 있으면 `false`다.
    ///
    /// 열린 fd는 싸지 않는다: 핸들로 따로 넘긴다. 작업 표, 찾아 둔 명령의 자리, 받은 신호의 수처럼 그 프로세스가
    /// 새로 갖는 것도 싸지 않는다.
    pub fn pack(&self, packer: &mut Packer, body: PackBody<'_>) -> bool {
        // 필드를 빠짐없이 적는다: 새 필드를 더하면 여기서 컴파일이 멈춰, 넘길지 말지를 정하게 된다.
        let Self {
            variables,
            passthrough,
            shell_name,
            positional,
            last_status,
            process_id,
            real_process_id: _,
            root_depth: _,
            owns_process: _,
            leaving: _,
            descriptors: _,
            functions,
            function_depth,
            loop_depth,
            frames,
            function_sources,
            source_depth,
            process_files: _,
            options,
            errexit_ignored,
            line,
            last_argument,
            aliases,
            directory_stack,
            jobs: _,
            last_background,
            job: _,
            command_cache: _,
            zone_cache: _,
            line_interrupted: _,
            guarded: _,
            foreground: _,
            stage,
            exit_warned: _,
            interactive,
            expanding_aliases,
            traps,
            signals: _,
            signals_seen: _,
            signals_total: _,
            in_trap,
            job_owner: _,
            parent_process_id,
            // 누구로 도는가와 권한 마스크는 싸지 않는다: 새 프로세스가 다른 쉘처럼 환경에서 알아낸다. 잠긴 루트
            // 폴더에서는 관리자 권한으로 도는 프로세스만 `root`라는 판단을 넘겨받은 값이 건너뛰면 안 된다.
            uid: _,
            umask: _,
            command_string,
            subshell_depth,
            parenthesized,
            substitution_depth,
            pipe_status,
            getopts_position,
            scopes,
            started,
            seed,
            directory,
        } = self;
        packer.size(variables.len());
        for (name, variable) in variables {
            packer.text(name);
            pack_variable(packer, variable);
        }
        pack_pairs(
            packer,
            passthrough.iter().map(|(name, value)| (name, value)),
        );
        packer.text(shell_name);
        pack_texts(packer, positional);
        packer.byte(last_status.code());
        packer.number(u64::from(*process_id));
        packer.size(functions.len());
        for (name, function) in functions {
            packer.text(name);
            if !body(packer, function) {
                return false;
            }
        }
        packer.size(*function_depth);
        packer.size(*loop_depth);
        packer.list(frames, |packer, frame| {
            let CallFrame {
                function,
                source,
                line,
                sourced,
            } = frame;
            packer.maybe(function.as_ref(), |packer, name| packer.text(name));
            packer.text(source);
            packer.size(*line);
            packer.flag(*sourced);
        });
        pack_pairs(packer, function_sources.iter());
        packer.size(*source_depth);
        options.pack(packer);
        packer.size(*errexit_ignored);
        packer.size(*line);
        packer.text(last_argument);
        pack_pairs(packer, aliases.iter());
        pack_texts(packer, directory_stack);
        packer.maybe(last_background.as_ref(), |packer, id| {
            packer.number(u64::from(*id));
        });
        packer.flag(*stage);
        packer.flag(*interactive);
        pack_texts(packer, expanding_aliases);
        traps.pack(packer);
        packer.number(u64::from(*in_trap));
        packer.number(u64::from(*parent_process_id));
        packer.flag(*command_string);
        packer.size(*subshell_depth);
        packer.flag(*parenthesized);
        packer.size(*substitution_depth);
        packer.list(pipe_status, |packer, status| packer.byte(status.code()));
        packer.size(getopts_position.0);
        packer.size(getopts_position.1);
        packer.list(scopes, |packer, scope| {
            packer.list(scope, |packer, (name, saved)| {
                packer.text(name);
                packer.maybe(saved.as_ref(), pack_variable);
            });
        });
        // `SECONDS`가 이어지게, 쉘이 뜬 뒤로 흐른 시간을 넘긴다.
        packer.number(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
        packer.number(u64::from(seed.0.load(Ordering::Relaxed)));
        packer.text(directory);
        true
    }

    /// [`Self::pack`]이 싼 것을 풀어, 갓 만든 쉘 상태(`self`)에 얹는다. `self`의 fd 표와 진짜 프로세스 ID는
    /// 그대로 둔다. 망가진 바이트면 `None`이다.
    pub fn unpack(mut self, unpacker: &mut Unpacker<'_>, body: UnpackBody<'_>) -> Option<Self> {
        let number = |unpacker: &mut Unpacker<'_>| u32::try_from(unpacker.number()?).ok();
        let texts = |unpacker: &mut Unpacker<'_>| unpacker.list(|unpacker| unpacker.text());
        self.variables = unpacker
            .list(|unpacker| Some((unpacker.text()?, unpack_variable(unpacker)?)))?
            .into_iter()
            .collect();
        self.passthrough = unpack_pairs(unpacker)?;
        self.shell_name = unpacker.text()?;
        self.positional = texts(unpacker)?;
        self.last_status = ExitStatus::new(unpacker.byte()?);
        self.process_id = number(unpacker)?;
        self.functions = unpacker
            .list(|unpacker| Some((unpacker.text()?, body(unpacker)?)))?
            .into_iter()
            .collect();
        self.function_depth = unpacker.size()?;
        self.loop_depth = unpacker.size()?;
        self.frames = unpacker.list(|unpacker| {
            Some(CallFrame {
                function: unpacker.maybe(|unpacker| unpacker.text())?,
                source: unpacker.text()?,
                line: unpacker.size()?,
                sourced: unpacker.flag()?,
            })
        })?;
        self.function_sources = unpack_pairs(unpacker)?.into_iter().collect();
        self.source_depth = unpacker.size()?;
        self.options = ShellOptions::unpack(unpacker)?;
        self.errexit_ignored = unpacker.size()?;
        self.line = unpacker.size()?;
        self.last_argument = unpacker.text()?;
        self.aliases = unpack_pairs(unpacker)?.into_iter().collect();
        self.directory_stack = texts(unpacker)?;
        self.last_background = unpacker.maybe(number)?;
        self.stage = unpacker.flag()?;
        self.interactive = unpacker.flag()?;
        self.expanding_aliases = texts(unpacker)?;
        self.traps = Traps::unpack(unpacker)?;
        self.in_trap = number(unpacker)?;
        self.parent_process_id = number(unpacker)?;
        self.command_string = unpacker.flag()?;
        self.subshell_depth = unpacker.size()?;
        // 이 프로세스에서는 이 서브쉘이 맨 바깥이다.
        self.root_depth = self.subshell_depth;
        self.parenthesized = unpacker.flag()?;
        self.substitution_depth = unpacker.size()?;
        self.pipe_status = unpacker.list(|unpacker| unpacker.byte().map(ExitStatus::new))?;
        self.getopts_position = (unpacker.size()?, unpacker.size()?);
        self.scopes = unpacker.list(|unpacker| {
            unpacker.list(|unpacker| Some((unpacker.text()?, unpacker.maybe(unpack_variable)?)))
        })?;
        let elapsed = std::time::Duration::from_millis(unpacker.number()?);
        self.started = Instant::now().checked_sub(elapsed).unwrap_or(self.started);
        self.seed = Seed(AtomicU32::new(number(unpacker)?));
        self.directory = unpacker.text()?;
        Some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn windows_environment_is_imported_for_scripts() {
        let state = ShellState::new(
            env(&[
                ("Path", r"C:\bin;C:\tools"),
                ("USERPROFILE", r"C:\Users\me"),
                ("ProgramFiles(x86)", r"C:\Program Files (x86)"),
            ]),
            r"C:\work\dir",
            42,
        );
        assert_eq!(state.get("PATH"), Some("/c/bin:/c/tools"));
        assert_eq!(state.get("Path"), None);
        assert_eq!(state.get("HOME"), Some("/c/Users/me"));
        assert_eq!(state.get("PWD"), Some("/c/work/dir"));
        assert_eq!(state.directory(), "/c/work/dir");

        let environment = state.environment();
        let value = |name: &str| {
            environment
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(value("PATH"), Some("/c/bin:/c/tools"));
        assert_eq!(value("ProgramFiles(x86)"), Some(r"C:\Program Files (x86)"));
        assert_eq!(value("HOME"), Some("/c/Users/me"));
    }

    #[test]
    fn only_exported_variables_reach_the_environment() {
        let mut state = ShellState::new(env(&[("A", "1")]), "C:/", 1);
        state.set("B", "2".to_string()).unwrap();
        state.set("A", "changed".to_string()).unwrap();
        let environment = state.environment();
        assert!(environment.contains(&("A".to_string(), "changed".to_string())));
        assert!(!environment.iter().any(|(name, _)| name == "B"));
        state.export("B");
        assert!(
            state
                .environment()
                .contains(&("B".to_string(), "2".to_string()))
        );
    }

    #[test]
    fn names_differing_only_in_case_collapse_in_the_environment() {
        let mut state = ShellState::new(env(&[("ComSpec", "old")]), "C:/", 1);
        state.set("COMSPEC", "new".to_string()).unwrap();
        state.export("COMSPEC");
        let matching: Vec<_> = state
            .environment()
            .into_iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("comspec"))
            .collect();
        assert_eq!(matching.len(), 1);
    }

    #[test]
    fn changing_directory_updates_pwd_and_oldpwd() {
        let mut state = ShellState::new(Vec::new(), "C:/a", 1);
        state.change_directory("/c/b".to_string());
        assert_eq!(state.directory(), "/c/b");
        assert_eq!(state.get("PWD"), Some("/c/b"));
        assert_eq!(state.get("OLDPWD"), Some("/c/a"));
    }

    #[test]
    fn temporary_assignments_can_be_restored() {
        let mut state = ShellState::new(env(&[("A", "1")]), "C:/", 1);
        let before_a = state.variable("A").cloned();
        let before_b = state.variable("B").cloned();
        state.set("A", "x".to_string()).unwrap();
        state.set("B", "y".to_string()).unwrap();
        state.restore("A", before_a);
        state.restore("B", before_b);
        assert_eq!(state.get("A"), Some("1"));
        assert_eq!(state.get("B"), None);
    }
}

#[cfg(test)]
mod scope_tests {
    use super::*;

    #[test]
    fn attributes_change_what_is_stored() {
        let mut state = ShellState::new(Vec::new(), "C:/", 1);
        state.declare("n").integer = true;
        assert_eq!(state.get("n"), None);
        state.set("n", "2*4".to_string()).unwrap();
        assert_eq!(state.get("n"), Some("8"));
        state.assign("n", "3".to_string(), true).unwrap();
        assert_eq!(state.get("n"), Some("11"));
        assert!(state.set("n", "1+".to_string()).is_err());
        state.declare("up").case = Some(LetterCase::Upper);
        state.set("up", "abc".to_string()).unwrap();
        state.assign("up", "d".to_string(), true).unwrap();
        assert_eq!(state.get("up"), Some("ABCD"));
        state.declare("r").readonly = true;
        assert!(state.set("r", "x".to_string()).unwrap_err().readonly);
        assert!(state.unset("r").is_err());
    }

    #[test]
    fn local_variables_hide_and_then_reveal_outer_ones() {
        let mut state = ShellState::new(Vec::new(), "C:/", 1);
        state.set("x", "outer".to_string()).unwrap();
        state.push_scope();
        state.make_local("x").unwrap();
        assert_eq!(state.get("x"), None);
        state.set("x", "inner".to_string()).unwrap();
        state.make_local("y").unwrap();
        state.set("y", "temp".to_string()).unwrap();
        state.unset("x").unwrap();
        assert!(state.is_local("x"));
        state.pop_scope();
        assert_eq!(state.get("x"), Some("outer"));
        assert_eq!(state.get("y"), None);
        assert!(state.variable("y").is_none());
    }

    #[test]
    fn allexport_marks_new_values_for_export() {
        let mut state = ShellState::new(Vec::new(), "C:/", 1);
        state.options.set("allexport", true);
        state.set("a", "1".to_string()).unwrap();
        assert!(state.variable("a").unwrap().exported);
    }

    #[test]
    fn dynamic_variables() {
        let mut state = ShellState::new(Vec::new(), "C:/", 1);
        state.line = 7;
        assert_eq!(state.value("LINENO").as_deref(), Some("7"));
        let random: u32 = state.value("RANDOM").unwrap().parse().unwrap();
        assert!(random < 32768);
        assert_ne!(state.value("RANDOM"), state.value("RANDOM"));
        assert_eq!(state.value("FUNCNAME"), None);
        assert_eq!(state.flags(), "hB");
    }
}
