//! 도구가 바깥과 닿는 통로: 표준 입출력, 현재 디렉터리, 환경 변수.
//!
//! 도구는 쉘 프로세스 안에서도 돌기 때문에 프로세스의 현재 디렉터리나 환경 변수를 직접 읽지 않는다.
//! 서브쉘마다 그 값이 다르다.

use std::cell::Cell;
use std::fmt;
use std::io::{self, Read, Write};
use std::time::SystemTime;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::descriptor::{self, Opened};
use zacosh_kernel::domain::io_text::describe;

use crate::application::Tool;
use crate::application::zone::ZonedClock;
use crate::domain::date_text::{self, Moment, Trace};
use crate::domain::options::{self, Mode, Parsed, Spec};
use crate::domain::path;
use crate::domain::port::Descriptors;
use crate::domain::port::{
    Clock, CommandRequest, Commands, Files, Limit, Machine, Network, Terminal,
};

/// 표준 출력이 가리키는 파일의 시각을 바꾸는 통로: 접근 시각과 수정 시각. `None`인 것은 그대로 둔다.
pub type TouchOutput<'a> = dyn Fn(Option<SystemTime>, Option<SystemTime>) -> io::Result<()> + 'a;

/// 도구를 부르는 쪽이 넘겨주는 표준 입출력.
pub struct Standard<'a> {
    pub stdin: &'a mut dyn Read,
    pub stdout: &'a mut dyn Write,
    pub stderr: &'a mut dyn Write,
    pub stdin_terminal: bool,
    pub stdout_terminal: bool,
    /// 표준 입력이 디스크의 보통 파일이면 그 크기.
    pub stdin_size: &'a dyn Fn() -> Option<u64>,
    /// 표준 출력이 가리키는 파일의 접근 시각과 수정 시각을 바꾼다.
    pub touch_stdout: &'a TouchOutput<'a>,
    /// 열려 있는 fd들.
    pub descriptors: &'a dyn Descriptors,
    /// 그만두라는 요청(Ctrl+C, `kill`)이 왔는가.
    pub interrupted: &'a dyn Fn() -> bool,
    /// 다른 명령을 실행해 주는 통로.
    pub commands: &'a dyn Commands,
}

pub struct ToolContext<'a> {
    pub tool: &'static Tool,
    pub stdin: &'a mut dyn Read,
    pub stdout: &'a mut dyn Write,
    pub stderr: &'a mut dyn Write,
    /// 현재 디렉터리의 절대 경로.
    pub directory: &'a str,
    pub environment: &'a [(String, String)],
    pub interrupted: &'a dyn Fn() -> bool,
    pub stdin_terminal: bool,
    pub stdout_terminal: bool,
    /// 표준 입력이 디스크의 보통 파일이면 그 크기.
    pub stdin_size: &'a dyn Fn() -> Option<u64>,
    /// 표준 출력이 가리키는 파일의 접근 시각과 수정 시각을 바꾼다.
    pub touch_stdout: &'a TouchOutput<'a>,
    pub descriptors: &'a dyn Descriptors,
    /// 파일 시스템. 지금 사용자의 권한으로 본다: `root`가 아니면 남의 것을 고치지 못한다.
    pub files: &'a dyn Files,
    /// 권한을 따지지 않는 파일 시스템. 쉘이 스스로 놓는 파일(기본 설정 등)과 `sudo`가 쓴다.
    pub all_files: &'a (dyn Files + Sync),
    /// 환경의 `TZ`를 따르는 시계.
    pub clock: &'a dyn Clock,
    /// `TZ`를 모르는 이 컴퓨터의 시계.
    pub(crate) system_clock: &'a dyn Clock,
    pub terminal: &'a dyn Terminal,
    pub network: &'a dyn Network,
    pub machine: &'a dyn Machine,
    pub commands: &'a dyn Commands,
    /// 표준 출력에 쓰다 실패한 적이 있는가.
    pub(crate) output_failed: &'a Cell<bool>,
    /// 앞서 읽은 현지 시각의 UTC와의 차이 (`date_text::from_local`의 `guess`). 도구 하나가 도는 동안 이어진다.
    pub(crate) zone_guess: &'a Cell<i64>,
}

/// 옵션을 잘못 썼을 때 도움말의 첫 줄(`Usage: …`)도 보여 주는 도구들.
/// 사용법 오류의 `Try …` 줄 앞에 도구 이름을 붙이는 도구들 (GNU diffutils).
const NAME_BEFORE_TRY: &[&str] = &["cmp", "diff"];

const USAGE_IN_ERRORS: &[&str] = &["grep"];

/// 환경에 적힌 `TZ`를 따르는 시계.
pub(crate) fn clock<'a>(
    system: &'a dyn Clock,
    files: &'a dyn Files,
    environment: &[(String, String)],
) -> ZonedClock<'a> {
    let tz = environment
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("TZ"))
        .map(|(_, value)| value.as_str());
    ZonedClock::new(system, files, tz)
}

impl ToolContext<'_> {
    /// 사용자의 `TZ`와 상관없는 이 컴퓨터의 시계. 시스템이 하는 일(타이머, 기록)은 이것을 따른다.
    pub(crate) fn machine_clock(&self) -> ZonedClock<'_> {
        ZonedClock::new(self.system_clock, self.files, None)
    }

    /// 시계만 바꾼 같은 통로 (`date -u`).
    pub(crate) fn with_clock<'b>(&'b mut self, clock: &'b dyn Clock) -> ToolContext<'b> {
        ToolContext {
            tool: self.tool,
            stdin: &mut *self.stdin,
            stdout: &mut *self.stdout,
            stderr: &mut *self.stderr,
            directory: self.directory,
            environment: self.environment,
            interrupted: self.interrupted,
            stdin_terminal: self.stdin_terminal,
            stdout_terminal: self.stdout_terminal,
            stdin_size: self.stdin_size,
            touch_stdout: self.touch_stdout,
            descriptors: self.descriptors,
            files: self.files,
            all_files: self.all_files,
            clock,
            system_clock: self.system_clock,
            terminal: self.terminal,
            network: self.network,
            machine: self.machine,
            commands: self.commands,
            output_failed: self.output_failed,
            zone_guess: self.zone_guess,
        }
    }

    /// 사람이 적은 날짜를 현지 시간으로 읽는다. 앞에 `TZ="지역"`이 있으면 그곳의 시각으로 읽는다.
    pub(crate) fn read_date(&self, text: &str) -> Option<Moment> {
        let now = crate::application::tools::unix::epoch(self.clock.now());
        self.read_date_from(text, now)
    }

    /// `now`를 지금으로 삼아 읽는다: `1 day`는 `now`의 하루 뒤다.
    pub(crate) fn read_date_from(&self, text: &str, now: Moment) -> Option<Moment> {
        match date_text::leading_zone(text) {
            Some((tz, rest)) => {
                let clock = ZonedClock::new(self.system_clock, self.files, Some(&tz));
                date_text::parse_in(rest, now, self.zone_guess, &date_text::places(&clock))
            }
            None => date_text::parse_in(text, now, self.zone_guess, &date_text::places(self.clock)),
        }
    }

    /// `read_date`와 같고, 읽은 과정을 설명하는 줄들도 준다 (`date --debug`). `zone`은 쓰고 있는 `TZ`다.
    pub(crate) fn explain_date(
        &self,
        text: &str,
        zone: Option<String>,
    ) -> (Option<Moment>, Vec<String>) {
        let now = crate::application::tools::unix::epoch(self.clock.now());
        let (moment, trace) = match date_text::leading_zone(text) {
            Some((tz, rest)) => {
                let clock = ZonedClock::new(self.system_clock, self.files, Some(&tz));
                let mut trace = Trace::on(Some(tz), true);
                let places = date_text::places(&clock);
                let moment =
                    date_text::parse_traced(rest, now, self.zone_guess, &places, &mut trace);
                (moment, trace)
            }
            None => {
                let mut trace = Trace::on(zone, false);
                let places = date_text::places(self.clock);
                let moment =
                    date_text::parse_traced(text, now, self.zone_guess, &places, &mut trace);
                (moment, trace)
            }
        };
        (moment, trace.into_lines())
    }

    /// 도구가 받은 파일 이름을 절대 경로로 바꾼다.
    pub fn resolve(&self, name: &str) -> String {
        path::resolve(self.directory, name)
    }

    /// 이름이 표준 입력을 뜻하는가: `-`, 그리고 파일이 아닌 표준 입력을 가리키는 `/dev/stdin`. 표준 입력이 파일이면
    /// `/dev/stdin`은 Linux에서처럼 그 파일을 처음부터 새로 연다.
    pub fn is_standard_input(&self, name: &str) -> bool {
        name == "-"
            || (descriptor::number(&self.resolve(name), true) == Some(0)
                && !matches!(self.descriptors.opened(0), None | Some(Opened::File(_))))
    }

    /// 표준 출력이 디스크의 파일이면 그 번호. 읽은 것을 읽는 파일에 쓰면 끝나지 않는다.
    pub fn output_number(&self) -> Option<(u64, u64)> {
        match self.descriptors.opened(1)? {
            Opened::File(name) => self.files.file_number(&name),
            _ => None,
        }
    }

    /// 표준 입력이 번호가 `output`인 파일이고 읽을 것이 있는가.
    pub fn input_is(&self, output: Option<(u64, u64)>) -> bool {
        output.is_some()
            && matches!(self.descriptors.opened(0), Some(Opened::File(name))
                if self.files.file_number(&name) == output
                    && self.files.metadata(&name).is_ok_and(|found| found.size > 0))
    }

    /// 그만두라는 요청이 왔으면 오류를 돌려준다. 파일을 많이 다루는 반복문에서 `?`와 함께 쓴다.
    pub fn check(&self) -> io::Result<()> {
        if (self.interrupted)() {
            Err(stopped())
        } else {
            Ok(())
        }
    }

    /// 다른 명령을 실행하고 그 종료 상태를 돌려준다. 그런 명령이 없으면 `None`이다.
    ///
    /// 이름이 도구면 이 프로세스 안에서 바로 실행하고, 아니면 부른 쪽에 맡긴다.
    pub fn run_command(
        &mut self,
        arguments: &[String],
        environment: &[(String, String)],
        directory: &str,
        null_input: bool,
    ) -> io::Result<Option<ExitStatus>> {
        self.run_reporting(arguments, environment, directory, null_input, None)
    }

    /// 다른 명령을 실행하고 종료 상태와 프로세스의 번호를 돌려준다. 새 프로세스를 띄우지 않았으면(도구, 쉘이
    /// 스스로 하는 명령) 이 프로세스의 번호다.
    pub fn run_numbered(
        &mut self,
        arguments: &[String],
        environment: &[(String, String)],
        directory: &str,
    ) -> io::Result<(Option<ExitStatus>, u32)> {
        let process = Cell::new(std::process::id());
        let status =
            self.run_reporting(arguments, environment, directory, false, Some(&process))?;
        Ok((status, process.get()))
    }

    fn run_reporting(
        &mut self,
        arguments: &[String],
        environment: &[(String, String)],
        directory: &str,
        null_input: bool,
        process: Option<&Cell<u32>>,
    ) -> io::Result<Option<ExitStatus>> {
        let Some(name) = arguments.first() else {
            return Ok(None);
        };
        if let Some(tool) = crate::application::find(name) {
            let mut nothing = io::empty();
            let without_input = WithoutInput(self.descriptors);
            let descriptors: &dyn Descriptors = if null_input {
                &without_input
            } else {
                self.descriptors
            };
            // 명령은 받은 환경에 적힌 사용자로 돈다 (`sudo`가 그렇게 `root`로 바꾼다).
            let guarded = crate::application::guard::Guarded::of(
                self.all_files,
                environment,
                descriptors,
                self.interrupted,
            );
            let clock = clock(self.system_clock, &guarded, environment);
            let mut nested = ToolContext {
                tool,
                stdin: if null_input {
                    &mut nothing
                } else {
                    &mut *self.stdin
                },
                stdout: &mut *self.stdout,
                stderr: &mut *self.stderr,
                directory,
                environment,
                interrupted: self.interrupted,
                stdin_terminal: self.stdin_terminal && !null_input,
                stdout_terminal: self.stdout_terminal,
                stdin_size: if null_input {
                    &|| None
                } else {
                    self.stdin_size
                },
                touch_stdout: self.touch_stdout,
                descriptors,
                files: &guarded,
                all_files: self.all_files,
                clock: &clock,
                system_clock: self.system_clock,
                terminal: self.terminal,
                network: self.network,
                machine: self.machine,
                commands: self.commands,
                output_failed: self.output_failed,
                zone_guess: &Cell::new(0),
            };
            let result = (tool.run)(&mut nested, &arguments[1..]);
            if result.is_err() {
                let _ = self.stdout.flush();
            }
            return crate::application::settle(tool, result, self.stderr, self.output_failed.get())
                .map(Some);
        }
        // 지금까지 쓴 것이 명령의 출력보다 먼저 나가게 한다.
        self.stdout.flush()?;
        Ok(self.commands.run(CommandRequest {
            arguments,
            environment,
            directory,
            null_input,
            shell: false,
            input: None,
            capture: None,
            limit: None,
            process,
        }))
    }

    /// 다른 명령을 시간 제한을 두고 실행한다 (`timeout`). 도구도 쉘을 거쳐 실행해서 중간에 끝낼 수 있게 한다.
    pub fn run_limited(
        &mut self,
        arguments: &[String],
        limit: Limit<'_>,
    ) -> io::Result<Option<ExitStatus>> {
        self.stdout.flush()?;
        self.stderr.flush()?;
        Ok(self.commands.run(CommandRequest {
            arguments,
            environment: self.environment,
            directory: self.directory,
            null_input: false,
            shell: false,
            input: None,
            capture: None,
            limit: Some(limit),
            process: None,
        }))
    }

    /// 패키지의 설치 스크립트처럼 남이 쓴 명령을 실행한다: 입력을 주지 않고 시간 제한을 둔다.
    pub fn run_detached(
        &mut self,
        arguments: &[String],
        limit: Limit<'_>,
    ) -> io::Result<Option<ExitStatus>> {
        self.stdout.flush()?;
        self.stderr.flush()?;
        Ok(self.commands.run(CommandRequest {
            arguments,
            environment: self.environment,
            directory: self.directory,
            null_input: true,
            shell: false,
            input: None,
            capture: None,
            limit: Some(limit),
            process: None,
        }))
    }

    /// 쉘 명령줄을 실행한다 (`awk`의 `system()`, `print | "명령"`, `"명령" | getline`).
    ///
    /// `input`이 있으면 그것이 명령의 표준 입력이고, `capture`면 표준 출력을 모아 돌려준다.
    /// 실행할 쉘이 없으면 `None`이다.
    pub fn run_shell(
        &mut self,
        text: &str,
        input: Option<&[u8]>,
        capture: bool,
    ) -> io::Result<Option<(ExitStatus, Vec<u8>)>> {
        // 표준 출력을 먼저 내보낼지는 부르는 쪽이 정한다 (gawk의 버퍼링을 따르려고).
        self.stderr.flush()?;
        let mut output = Vec::new();
        let status = self.commands.run(CommandRequest {
            arguments: &[text.to_string()],
            environment: self.environment,
            directory: self.directory,
            null_input: false,
            shell: true,
            input,
            capture: capture.then_some(&mut output),
            limit: None,
            process: None,
        });
        Ok(status.map(|status| (status, output)))
    }

    /// `도구: 질문 `을 표준 오류에 쓰고 표준 입력에서 한 줄을 읽는다. `y`나 `Y`로 시작하면 참이다.
    pub fn confirm(&mut self, question: fmt::Arguments<'_>) -> io::Result<bool> {
        self.files.let_go();
        let _ = self.stdout.flush();
        let _ = write!(self.stderr, "{}: {question} ", self.tool.name);
        let _ = self.stderr.flush();
        let mut first = None;
        let mut byte = [0u8; 1];
        loop {
            match self.stdin.read(&mut byte) {
                Ok(0) => break,
                Ok(_) if byte[0] == b'\n' => break,
                Ok(_) => {
                    first.get_or_insert(byte[0]);
                }
                Err(error) => return Err(error),
            }
        }
        Ok(matches!(first, Some(b'y' | b'Y')))
    }

    /// 입력을 읽어 출력에 쓰는 일의 결과를 정리한다. 출력 쪽 오류면 그대로 돌려주어 도구를 끝내고,
    /// 입력 쪽 오류면 `도구: 이름: 까닭`으로 알리고 `false`를 돌려준다.
    pub fn settle(&mut self, name: &str, result: io::Result<()>) -> io::Result<bool> {
        match result {
            Ok(()) => Ok(true),
            Err(error) if self.output_failed.get() => Err(error),
            Err(error) => {
                self.error(format_args!("{name}: {}", describe(&error)));
                Ok(false)
            }
        }
    }

    /// 로캘이 한 바이트를 한 글자로 세는가 (`LC_ALL=C`).
    pub fn counts_bytes(&self) -> bool {
        zacosh_kernel::domain::raw_bytes::is_byte_locale(|name| self.variable(name))
    }

    /// 환경 변수의 값. Windows처럼 이름의 대소문자를 가리지 않는다.
    pub fn variable(&self, name: &str) -> Option<&str> {
        self.environment
            .iter()
            .find(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// `도구: 메시지`를 표준 오류에 쓴다. GNU처럼 그때까지의 출력을 먼저 내보내므로, 둘을 한곳으로 보내도
    /// (`2>&1`) 차례가 맞는다. 내보내지 못한 것은 `output_failed`에 남는다.
    pub fn error(&mut self, message: fmt::Arguments<'_>) {
        let _ = self.stdout.flush();
        let _ = writeln!(self.stderr, "{}: {message}", self.tool.name);
    }

    /// 도구 이름 없이 한 줄을 표준 오류에 적는다. 오류와 마찬가지로 앞서 적은 출력을 먼저 내보내서,
    /// 둘을 한곳에 모아도(`2>&1`) 차례가 맞는다.
    pub fn notice(&mut self, message: fmt::Arguments<'_>) {
        let _ = self.stdout.flush();
        let _ = writeln!(self.stderr, "{message}");
    }

    /// 사용법 오류를 알리고 그때의 종료 상태를 돌려준다.
    pub fn usage_error(&mut self, message: fmt::Arguments<'_>) -> ExitStatus {
        self.error(message);
        self.try_help()
    }

    /// 사용법 오류 뒤에 붙는 안내를 적고 그때의 종료 상태를 돌려준다.
    pub fn try_help(&mut self) -> ExitStatus {
        let name = self.tool.name;
        // GNU grep은 사용법 한 줄을 함께 보여 준다.
        if USAGE_IN_ERRORS.contains(&name)
            && let Some(usage) = self.tool.help.lines().next()
        {
            let _ = writeln!(self.stderr, "{usage}");
        }
        // diffutils는 이 줄에도 도구 이름을 붙인다.
        if NAME_BEFORE_TRY.contains(&name) {
            let _ = write!(self.stderr, "{name}: ");
        }
        let _ = writeln!(self.stderr, "Try '{name} --help' for more information.");
        ExitStatus::new(self.tool.usage_status)
    }

    /// 인자를 해석한다. `--help`와 `--version`, 잘못된 옵션은 여기서 처리하고 끝낼 종료 상태를 `Err`로 돌려준다.
    pub fn parse(
        &mut self,
        specs: &[Spec],
        arguments: &[String],
        mode: Mode,
    ) -> io::Result<Result<Parsed, ExitStatus>> {
        // `POSIXLY_CORRECT`가 있으면 GNU 도구처럼 첫 피연산자에서 옵션 해석을 멈춘다.
        let mode = Mode {
            permute: mode.permute && self.variable("POSIXLY_CORRECT").is_none(),
            ..mode
        };
        let parsed = match options::parse(specs, arguments, mode) {
            Ok(parsed) => parsed,
            Err(error) => return Ok(Err(self.usage_error(format_args!("{error}")))),
        };
        for (key, _) in &parsed.options {
            if *key == options::HELP.key() {
                self.stdout.write_all(self.tool.help.as_bytes())?;
                return Ok(Err(ExitStatus::SUCCESS));
            }
            if *key == options::VERSION.key() {
                writeln!(
                    self.stdout,
                    "{} (zacosh) {}",
                    self.tool.name,
                    env!("CARGO_PKG_VERSION")
                )?;
                return Ok(Err(ExitStatus::SUCCESS));
            }
        }
        Ok(Ok(parsed))
    }
}

fn stopped() -> io::Error {
    io::ErrorKind::BrokenPipe.into()
}

/// 표준 입력. 그만두라는 요청이 오면 더 읽지 않는다.
pub(crate) struct Input<'a> {
    inner: &'a mut dyn Read,
    interrupted: &'a dyn Fn() -> bool,
}

impl<'a> Input<'a> {
    pub(crate) fn new(inner: &'a mut dyn Read, interrupted: &'a dyn Fn() -> bool) -> Self {
        Self { inner, interrupted }
    }
}

impl Read for Input<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if (self.interrupted)() {
            return Err(stopped());
        }
        match self.inner.read(buffer) {
            // 쓰는 쪽이 모두 닫힌 파이프는 끝에 이른 것이다.
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(0),
            result => result,
        }
    }
}

/// 이만큼 모이면 표준 출력으로 내보낸다.
const OUTPUT_BUFFER: usize = 64 * 1024;

/// 표준 출력. 모아서 쓴다. 콘솔이면 줄마다 내보낸다.
/// 한 번 실패하면(받는 쪽이 닫혔거나 중단 요청이 왔으면) 그 뒤로는 계속 실패한다.
pub(crate) struct Output<'a> {
    inner: &'a mut dyn Write,
    interrupted: &'a dyn Fn() -> bool,
    buffer: Vec<u8>,
    by_line: bool,
    failed: Option<io::ErrorKind>,
    /// 실패했음을 도구 쪽에서도 볼 수 있게 한다.
    flag: &'a Cell<bool>,
}

impl<'a> Output<'a> {
    pub(crate) fn new(
        inner: &'a mut dyn Write,
        interrupted: &'a dyn Fn() -> bool,
        by_line: bool,
        flag: &'a Cell<bool>,
    ) -> Self {
        Self {
            inner,
            interrupted,
            buffer: Vec::new(),
            by_line,
            failed: None,
            flag,
        }
    }

    /// 남은 것을 내보낸다.
    pub(crate) fn finish(&mut self) -> io::Result<()> {
        self.flush()
    }

    fn send(&mut self) -> io::Result<()> {
        if let Some(kind) = self.failed {
            return Err(kind.into());
        }
        let result = if (self.interrupted)() {
            Err(stopped())
        } else {
            self.inner.write_all(&self.buffer)
        };
        self.buffer.clear();
        result.inspect_err(|error| {
            self.failed = Some(error.kind());
            self.flag.set(true);
        })
    }
}

impl Write for Output<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Some(kind) = self.failed {
            return Err(kind.into());
        }
        self.buffer.extend_from_slice(bytes);
        if self.buffer.len() >= OUTPUT_BUFFER || (self.by_line && bytes.contains(&b'\n')) {
            self.send()?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.buffer.is_empty() || self.failed.is_some() {
            self.send()?;
        }
        // 아래쪽도 비운다. 따로 도는 도구의 표준 출력은 줄 단위로 모으므로, 줄을 끝내지 않은 질문
        // ("Is this ok [y/N]: ")은 여기서 비우지 않으면 답을 친 뒤에야 보인다.
        self.inner.flush()
    }
}

/// 표준 오류. 모으지 않는다. 중단 요청이 온 뒤의 메시지는 버린다.
pub(crate) struct Diagnostics<'a> {
    inner: &'a mut dyn Write,
    interrupted: &'a dyn Fn() -> bool,
}

impl<'a> Diagnostics<'a> {
    pub(crate) fn new(inner: &'a mut dyn Write, interrupted: &'a dyn Fn() -> bool) -> Self {
        Self { inner, interrupted }
    }
}

impl Write for Diagnostics<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if (self.interrupted)() {
            return Ok(bytes.len());
        }
        self.inner.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// 표준 입력만 `/dev/null`로 바꾼 fd들.
struct WithoutInput<'a>(&'a dyn Descriptors);

impl Descriptors for WithoutInput<'_> {
    fn numbers(&self) -> Vec<u32> {
        self.0.numbers()
    }

    fn opened(&self, number: u32) -> Option<Opened> {
        match number {
            0 => Some(Opened::Device("/dev/null")),
            _ => self.0.opened(number),
        }
    }

    fn reader(&self, number: u32) -> io::Result<Box<dyn Read>> {
        self.0.reader(number)
    }

    fn writer(&self, number: u32) -> io::Result<Box<dyn Write>> {
        self.0.writer(number)
    }
}
