//! 실행 컨텍스트의 포트: 스트림, 프로세스 실행, 파일 시스템. 신호와 명령 등록은 이후 단계에서 추가한다.
//!
//! 포트는 의존 방향을 지키기 위한 것이며 다른 운영체제를 위한 추상화가 아니다.
//! 구현은 Win32 어댑터 하나이고, 테스트에서는 메모리 안의 대역을 끼운다.

use std::any::Any;
use std::borrow::Cow;
use std::io::{self, Read, Write};

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::descriptor::Opened;
use zacosh_kernel::domain::permission::{Judge, Stored};
use zacosh_kernel::domain::raw_bytes;

use crate::domain::service::calendar::Zone;

/// 자식에게 넘길 명령줄.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandLine {
    /// 인자 목록(프로그램 이름 포함). 어댑터가 C 런타임 규칙으로 인용해 조립한다.
    Arguments(Vec<String>),
    /// 이미 조립된 명령줄. 인자 분해 규칙이 다른 프로그램(`cmd.exe`)에 쓴다.
    Raw(String),
}

/// 함께 끝낼 수 있는 프로세스 묶음. 백그라운드 작업 하나가 띄운 프로세스와 그 자손들이다.
pub trait ProcessGroup: Send + Sync {
    /// 묶음 안의 프로세스를 모두 끝낸다. 그 프로세스들의 종료 코드는 `exit_code`가 된다.
    fn terminate(&self, exit_code: u32);
    /// 묶음 안에서 돌고 있는 프로세스들의 ID.
    fn members(&self) -> Vec<u32> {
        Vec::new()
    }
    fn as_any(&self) -> &dyn Any;
}

/// 외부 프로그램 하나를 실행해 달라는 요청.
#[derive(Clone)]
pub struct ProcessRequest {
    /// 실행 파일의 절대 경로.
    pub program: String,
    pub command_line: CommandLine,
    /// 자식의 환경 변수 전체.
    pub environment: Vec<(String, String)>,
    /// 자식의 현재 디렉터리.
    pub directory: String,
    /// 있으면 자식을 이 묶음에 넣는다. 백그라운드 작업이 띄우는 프로세스다:
    /// 콘솔의 Ctrl+C가 닿지 않게 한다.
    pub group: Option<Arc<dyn ProcessGroup>>,
    /// 터미널을 통째로 내준다: 글쇠를 쉘이 먼저 받아 전해 주므로, 키보드를 읽는 프로그램도 Ctrl+Z로
    /// 멈출 수 있다. 앞쪽에서 도는, 이 쉘의 것이 아닌 프로그램이고 표준 입출력이 모두 터미널일 때만 켠다.
    pub terminal: bool,
    /// Linux처럼 쉘의 3번부터의 fd도 물려받는 프로그램인가: Linux 프로그램과 이 쉘, 이 쉘의 도구. 다른 Windows
    /// 프로그램은 그런 것을 모르면서 쥐고만 있어, 파이프를 읽는 쪽이 끝을 보지 못하게 된다.
    pub descriptors: bool,
}

/// 열려 있는 파일 하나: 디스크의 파일, 파이프, 콘솔.
///
/// 유닉스의 "열린 파일 기술"에 해당한다. `2>&1`처럼 fd 여러 개가 같은 스트림을 가리킬 수 있고,
/// 가리키는 fd가 모두 사라지면 닫힌다. 서브쉘이 다른 스레드에서 돌기 때문에 `&self`로 읽고 쓴다.
pub trait Stream: Send + Sync {
    /// 읽은 바이트 수를 돌려준다. 0은 끝이다.
    fn read(&self, buffer: &mut [u8]) -> io::Result<usize>;
    fn write(&self, bytes: &[u8]) -> io::Result<usize>;
    /// 콘솔에 이어져 있는가.
    fn is_terminal(&self) -> bool {
        false
    }
    /// 여는 일이 끝날 때까지 기다린다: 이름 붙은 파이프는 상대 쪽도 열어야 열린다. `stopped`가 참이 되어 그만두었으면
    /// `false`다.
    fn meet(&self, _stopped: &dyn Fn() -> bool) -> bool {
        true
    }
    /// 기다리는 읽기를 [`Stream::read_unless`]로 그만두게 할 수 있는가.
    fn heeds_stop(&self) -> bool {
        self.is_terminal()
    }
    /// 무엇이 열려 있는가. 메모리에만 있는 것은 파이프로 보인다.
    fn opened(&self) -> Opened {
        Opened::Pipe(0)
    }
    /// 디스크의 보통 파일이면 그 크기.
    fn file_size(&self) -> Option<u64> {
        None
    }
    /// 디스크의 파일이면 접근 시각과 수정 시각을 바꾼다. 파이프와 콘솔에는 적어 둘 시각이 없다.
    fn set_times(
        &self,
        _accessed: Option<SystemTime>,
        _modified: Option<SystemTime>,
    ) -> io::Result<()> {
        Ok(())
    }
    /// `deadline`까지만 기다려 읽는다. 그때까지 아무것도 오지 않으면 `None`이다 (`read -t`).
    fn read_before(&self, buffer: &mut [u8], _deadline: Instant) -> io::Result<Option<usize>> {
        self.read(buffer).map(Some)
    }
    /// `stopped`가 참이 될 때까지만 기다려 읽는다. 그만두었으면 `None`이다.
    /// 콘솔 앞에서 입력을 기다리는 도구를 Ctrl+C로 멈출 수 있게 한다.
    fn read_unless(
        &self,
        buffer: &mut [u8],
        _stopped: &dyn Fn() -> bool,
    ) -> io::Result<Option<usize>> {
        self.read(buffer).map(Some)
    }
    /// 콘솔에서 글자 키 하나를 `timeout`까지 기다려 읽는다. Enter를 기다리지 않고 메아리도 없다
    /// (`read -n`, `read -t`). 콘솔이 아니면 `None`, 제때 오지 않았으면 `Some(Ok(None))`이다.
    fn read_character(&self, _timeout: Duration) -> Option<io::Result<Option<char>>> {
        None
    }
    /// 콘솔 입력의 메아리와 줄 단위 입력을 켜거나 끈다 (`read -s`).
    /// 바꾸기 전의 모드를 돌려준다. 콘솔이 아니면 `None`이다.
    fn adjust_input(&self, _echo: bool, _line: bool) -> Option<u32> {
        None
    }
    /// `adjust_input`이 돌려준 모드로 되돌린다.
    fn restore_input(&self, _saved: u32) {}
    /// 어댑터가 자기 구현체를 알아보는 데 쓴다 (자식 프로세스에 핸들을 넘길 때).
    fn as_any(&self) -> &dyn Any;
}

/// fd가 가리키는 스트림.
pub type Descriptor = Arc<dyn Stream>;

pub fn write_all(stream: &dyn Stream, mut bytes: &[u8]) -> io::Result<()> {
    while !bytes.is_empty() {
        match stream.write(bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(written) => bytes = &bytes[written..],
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

pub fn read_to_end(stream: &dyn Stream) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => return Ok(bytes),
            Ok(count) => bytes.extend_from_slice(&buffer[..count]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            // 쓰는 쪽이 모두 닫힌 파이프는 끝에 이른 것이다.
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => return Ok(bytes),
            Err(error) => return Err(error),
        }
    }
}

/// 스트림을 `std::io::Write`로 쓰게 해 주는 어댑터. fd가 닫혀 있으면 쓸 때 오류가 난다.
pub struct Writer {
    stream: Option<Descriptor>,
    /// 읽는 쪽이 닫힌 파이프에 썼다.
    broken: bool,
    /// 끊긴 파이프에 쓰면 오류를 돌려준다. 끄면 조용히 버린다.
    strict: bool,
    /// 쉘의 글을 쓴다: 글에 담긴 바이트를 되돌려 내보낸다.
    text: bool,
}

impl Writer {
    pub fn new(stream: Option<Descriptor>) -> Self {
        Self {
            stream,
            broken: false,
            strict: false,
            text: false,
        }
    }

    /// 끊긴 파이프에 쓰면 오류를 돌려주는 `Writer`. 쓰기가 실패해야 끝나는 도구(`yes`)가 쓴다.
    pub fn strict(stream: Option<Descriptor>) -> Self {
        Self {
            strict: true,
            ..Self::new(stream)
        }
    }

    /// 쉘의 글을 쓰는 `Writer`. 내장 명령이 쓴다.
    pub fn of_text(stream: Option<Descriptor>) -> Self {
        Self {
            text: true,
            ..Self::new(stream)
        }
    }

    /// 읽는 쪽이 닫힌 파이프에 쓴 적이 있는가. 유닉스라면 `SIGPIPE`로 프로세스가 끝났을 상황이다.
    pub fn is_broken(&self) -> bool {
        self.broken
    }
}

impl Write for Writer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.text
            && let Ok(text) = std::str::from_utf8(bytes)
            && let Cow::Owned(raw) = raw_bytes::bytes(text)
        {
            self.text = false;
            let written = self.write_all(&raw);
            self.text = true;
            return written.map(|()| bytes.len());
        }
        match &self.stream {
            // 이미 끊긴 파이프에는 더 쓰지 않고 버린다.
            Some(_) if self.broken && self.strict => Err(io::ErrorKind::BrokenPipe.into()),
            Some(_) if self.broken => Ok(bytes.len()),
            Some(stream) => match stream.write(bytes) {
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                    self.broken = true;
                    if self.strict {
                        Err(error)
                    } else {
                        Ok(bytes.len())
                    }
                }
                result => result,
            },
            None => Err(io::Error::other("Bad file descriptor")),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// 스트림을 `std::io::Read`로 읽게 해 주는 어댑터. fd가 닫혀 있으면 읽을 때 오류가 난다.
pub struct Reader<'a> {
    stream: Option<Descriptor>,
    /// 콘솔이나 이름 붙은 파이프에서 읽을 때, 기다리는 것을 그만두게 할 일이 생겼는가.
    stopped: Option<&'a dyn Fn() -> bool>,
}

impl<'a> Reader<'a> {
    pub fn new(stream: Option<Descriptor>) -> Self {
        Self {
            stream,
            stopped: None,
        }
    }

    /// 콘솔이나 이름 붙은 파이프 앞에서 기다리다가도 `stopped`가 참이 되면 읽기를 그만둔다.
    pub fn interruptible(stream: Option<Descriptor>, stopped: &'a dyn Fn() -> bool) -> Self {
        let heeds = stream.as_ref().is_some_and(|stream| stream.heeds_stop());
        Self {
            stream,
            stopped: heeds.then_some(stopped),
        }
    }
}

impl Read for Reader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut read = |stream: &Descriptor| match self.stopped {
            Some(stopped) => match stream.read_unless(buffer, stopped) {
                Ok(Some(count)) => Ok(count),
                // 도구는 입력이 끝난 것으로 보고 마무리한다. 종료 상태는 쉘이 신호에 맞춘다.
                Ok(None) => Ok(0),
                Err(error) => Err(error),
            },
            None => stream.read(buffer),
        };
        match &self.stream {
            Some(stream) => match read(stream) {
                // 쓰는 쪽이 모두 닫힌 파이프는 끝에 이른 것이다.
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(0),
                result => result,
            },
            None => Err(io::Error::other("Bad file descriptor")),
        }
    }
}

/// 쉘에 함께 들어 있는 도구 세트(`ls`, `cat` 등). 도구 컨텍스트가 구현하고 조립 루트가 잇는다.
///
/// 도구는 쉘 프로세스 안에서 함수로 돈다. 쉘은 내장 명령 다음, `PATH`의 프로그램보다 먼저 도구를 찾는다.
pub trait Tools: Sync {
    /// 도구 이름들. 이름순이다.
    fn names(&self) -> Vec<&'static str> {
        Vec::new()
    }

    fn has(&self, _name: &str) -> bool {
        false
    }

    /// 그 이름의 도구를 실행한다. 그런 도구가 없으면 `None`이다.
    fn run(&self, _name: &str, _call: ToolCall<'_>) -> Option<ExitStatus> {
        None
    }
}

/// 도구를 한 번 부르는 데 넘겨주는 것.
pub struct ToolCall<'a> {
    /// 도구 이름을 뺀 인자.
    pub arguments: &'a [String],
    pub environment: &'a [(String, String)],
    /// 현재 디렉터리의 절대 경로.
    pub directory: &'a str,
    pub stdin: &'a mut dyn Read,
    pub stdout: &'a mut dyn Write,
    pub stderr: &'a mut dyn Write,
    pub stdin_terminal: bool,
    pub stdout_terminal: bool,
    /// 표준 입력이 디스크의 보통 파일이면 그 크기 (`wc`가 칸을 맞출 때).
    pub stdin_size: &'a dyn Fn() -> Option<u64>,
    /// 표준 출력이 가리키는 파일의 접근 시각과 수정 시각을 바꾼다 (`touch -`).
    pub touch_stdout: &'a dyn Fn(Option<SystemTime>, Option<SystemTime>) -> io::Result<()>,
    /// 쉘이 열어 둔 fd들. 도구가 `/dev/fd/3` 같은 이름으로 찾는다.
    pub descriptors: &'a [(u32, Descriptor)],
    /// 도구를 그만두게 할 신호가 왔는가.
    pub interrupted: &'a dyn Fn() -> bool,
    /// 도구가 다른 명령을 실행해 달라고 할 때 부른다 (`env`, `xargs`, `find -exec`).
    /// 그런 명령이 없으면 `None`이다.
    pub run: &'a dyn Fn(ToolCommand<'_>) -> Option<ExitStatus>,
}

/// 도구가 쉘에게 실행을 부탁하는 명령. 쉘의 표준 입출력을 물려받는다.
pub struct ToolCommand<'a> {
    /// 명령 이름과 인자.
    pub arguments: &'a [String],
    pub environment: &'a [(String, String)],
    /// 현재 디렉터리의 절대 경로.
    pub directory: &'a str,
    /// 표준 입력으로 아무것도 주지 않는다 (`xargs`가 실행하는 명령).
    pub null_input: bool,
    /// 첫 인자가 쉘 명령줄이다 (`awk`의 `system()`과 파이프). 이 쉘이 직접 읽어 실행한다.
    pub shell: bool,
    /// 명령의 표준 입력으로 줄 바이트.
    pub input: Option<&'a [u8]>,
    /// 있으면 명령의 표준 출력을 여기에 모은다.
    pub capture: Option<&'a mut Vec<u8>>,
    /// 있으면 시간 제한을 둔다 (`timeout`).
    pub limit: Option<ToolLimit<'a>>,
    /// 있으면 띄운 프로세스의 번호를 여기에 적는다 (`find -D exec`).
    pub process: Option<&'a std::cell::Cell<u32>>,
}

/// 도구가 부탁한 명령의 시간 제한.
#[derive(Clone, Copy)]
pub struct ToolLimit<'a> {
    /// 이만큼 지나면 `signal`을 보낸다.
    pub after: std::time::Duration,
    pub signal: u8,
    /// 그러고도 이만큼 더 지나면 강제로 끝낸다.
    pub kill_after: Option<std::time::Duration>,
    /// 시간이 다 되어 신호를 보냈으면 참으로 바꾼다.
    pub expired: &'a std::sync::atomic::AtomicBool,
    /// 강제로 끝내는 신호까지 보냈으면 참으로 바꾼다.
    pub killed: &'a std::sync::atomic::AtomicBool,
}

/// 도구가 없는 쉘의 `Tools`.
pub struct NoTools;

impl Tools for NoTools {}

/// 메모리 안의 스트림. 쓴 것이 쌓이고, 읽으면 처음에 넣어 둔 내용이 차례로 나온다.
/// 단위 테스트에서 쉘의 출력을 받아 보는 데 쓴다.
#[derive(Default)]
pub struct MemoryStream {
    input: Mutex<(Vec<u8>, usize)>,
    output: Mutex<Vec<u8>>,
    terminal: bool,
}

impl MemoryStream {
    pub fn with_input(bytes: &[u8]) -> Self {
        Self {
            input: Mutex::new((bytes.to_vec(), 0)),
            ..Self::default()
        }
    }

    /// 콘솔인 척하는 스트림.
    pub fn terminal() -> Self {
        Self {
            terminal: true,
            ..Self::default()
        }
    }

    /// 지금까지 쓰인 내용.
    pub fn written(&self) -> Vec<u8> {
        self.output.lock().expect("잠금이 오염되지 않는다").clone()
    }
}

impl Stream for MemoryStream {
    fn read(&self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut input = self.input.lock().expect("잠금이 오염되지 않는다");
        let (bytes, position) = &mut *input;
        let count = buffer.len().min(bytes.len() - *position);
        buffer[..count].copy_from_slice(&bytes[*position..*position + count]);
        *position += count;
        Ok(count)
    }

    fn write(&self, bytes: &[u8]) -> io::Result<usize> {
        self.output
            .lock()
            .expect("잠금이 오염되지 않는다")
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn is_terminal(&self) -> bool {
        self.terminal
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// 파일을 여는 방식.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenMode {
    /// `<`
    Read,
    /// `>`: 없으면 만들고 있으면 비운다.
    Truncate,
    /// `>>`: 없으면 만들고 끝에 덧붙인다.
    Append,
    /// `<>`: 읽고 쓴다. 없으면 만든다.
    ReadWrite,
}

pub trait Streams: Sync {
    /// 절대 경로의 파일을 연다. `NUL`, `CONIN$`, `CONOUT$` 같은 장치 이름도 받는다.
    fn open(&self, path: &str, mode: OpenMode) -> io::Result<Descriptor>;
    /// 있는 파일을 연다. 연 것에 적힌 주인과 권한을 `judge`가 된다고 해야 주고, 비우는 것은 그다음이다. 없으면 만들지 않고
    /// [`io::ErrorKind::NotFound`]다.
    fn open_judged(&self, path: &str, mode: OpenMode, judge: Judge<'_>) -> io::Result<Descriptor>;
    /// 파이프를 만든다. (읽는 쪽, 쓰는 쪽)
    fn pipe(&self) -> io::Result<(Descriptor, Descriptor)>;

    /// 쉘이 fd 0, 1, 2를 아주 다른 데로 돌렸다 (`exec > 파일`). 이 프로세스가 처음 받은 표준 핸들도 거기로
    /// 돌리고 전의 것을 놓는다. 전의 것이 파이프면, 놓아야 그것을 읽는 쪽이 끝을 본다. `stream`이 `None`이면
    /// 닫은 것이다.
    fn rebind_standard(&self, _fd: u32, _stream: Option<&Descriptor>) {}
}

/// 어느 시각에 이 컴퓨터의 현지 시각이 UTC와 얼마나 다른지 아는 것.
pub trait Clock: Sync {
    /// 유닉스 시간 `epoch_seconds`에서의 현지 시간대. 알 수 없으면 UTC다.
    fn zone_at(&self, epoch_seconds: i64) -> Zone;
    /// 이 컴퓨터가 있는 곳을 시간대 자료에서 부르는 이름 (`Asia/Seoul`).
    fn region(&self) -> Option<String> {
        None
    }
}

/// 쉘 밖에서 온 신호. Windows에서는 콘솔 제어 이벤트(Ctrl+C 등)를 유닉스 신호 번호로 옮긴 것이다.
pub trait Signals: Sync {
    /// 지금까지 받은 신호의 수. 새로 온 것이 있는지 싸게 알아본다.
    fn total(&self) -> u64 {
        0
    }

    /// 번호가 `number`인 신호를 지금까지 받은 횟수.
    fn count(&self, _number: u8) -> u64 {
        0
    }

    /// 쉘이 스스로 다루는 신호들을 알린다 (번호 자리의 비트): `trap`을 걸어 두었거나 쉘이 무시하는 것.
    /// 그 밖의 신호는 받으면 쉘이 끝나야 하는데, 쉘이 오래 걸리는 일에 붙들려 제때 끝나지 못하면 신호를
    /// 받는 쪽이 대신 끝낸다.
    fn guard(&self, _handled: u64) {}

    /// 쉘이 지금까지 온 신호를 처리하기 시작했다: 그 신호들로 쉘을 대신 끝내지 않아도 된다.
    fn noticed(&self) {}

    /// 다른 프로세스가 `kill`로 보낸 신호의 수. 터미널이 보낸 것(Ctrl+C)은 세지 않는다: 그것은 앞쪽의
    /// 프로그램도 함께 받는다.
    fn posted(&self) -> u64 {
        0
    }

    /// 터미널에 아직 아무도 읽지 않은 멈춤 글쇠(Ctrl+Z)가 있으면 그것을 가져가고 `true`를 돌려준다.
    /// 터미널이 글쇠를 신호로 바꾸는 상태일 때만이다 (글쇠를 날것으로 받는 프로그램이 앞에 있으면 아니다).
    fn suspend_key(&self) -> bool {
        false
    }
}

/// 대화형 쉘이 기억하는 명령 히스토리. 줄 편집기 쪽에 있고, `history` 내장 명령이 이것으로 들여다본다.
/// 대화형이 아닌 쉘에는 히스토리가 없다.
pub trait HistoryLog: Sync {
    /// 오래된 것부터의 줄들.
    fn entries(&self) -> Vec<String> {
        Vec::new()
    }

    fn clear(&self) {}

    /// 0부터 세는 `index`번째 줄을 지운다. 없으면 `false`.
    fn delete(&self, _index: usize) -> bool {
        false
    }

    /// 줄 하나를 끝에 넣는다 (`history -s`).
    fn add(&self, _line: &str) {}

    /// 파일에서 읽은 줄들을 뒤에 붙인다 (`history -r`).
    fn load(&self, _text: &str) {}

    /// 파일에 쓸 글 (`history -w`).
    fn dump(&self) -> String {
        String::new()
    }
}

/// 히스토리가 없는 쉘(스크립트를 실행하는 쉘)의 `HistoryLog`.
pub struct NoHistory;

impl HistoryLog for NoHistory {}

/// 실행 중인 자식 프로세스.
pub trait Process: Send {
    /// 끝날 때까지 기다린 뒤 Windows 종료 코드를 돌려준다.
    fn wait(&mut self) -> io::Result<u32>;
    /// `timeout`까지만 기다린다. 그때까지 끝나지 않았으면 `None`이다.
    fn try_wait(&mut self, _timeout: std::time::Duration) -> io::Result<Option<u32>> {
        self.wait().map(Some)
    }
    fn id(&self) -> u32;
}

/// 프로세스에 신호를 보내도 되는가 ([`ProcessLauncher::reach`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    Allowed,
    /// 다른 사용자의 것이다.
    Denied,
    /// 다른 루트 폴더의 것이다. 이 쉘에는 없는 것이다.
    Absent,
}

/// 그룹에 신호를 보낸 결과 ([`ProcessLauncher::signal_members`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Told {
    /// 하나라도 받았다 (0번이면 받을 수 있다).
    pub reached: bool,
    /// 다른 사용자의 것이라 보내지 못한 것이 있다.
    pub denied: bool,
    /// 물은 프로세스 가운데 Linux 프로그램. 보냈든 아니든 다시 보낼 것이 없다.
    pub seen: Vec<u32>,
}

pub trait ProcessLauncher: Sync {
    /// 프로그램을 실행한다. `stdio`는 자식의 표준 입력, 표준 출력, 표준 오류다.
    /// `None`인 자리는 자식에게 열린 핸들을 주지 않는다. `extra`는 함께 물려줄 fd 3 이상이다
    /// ([`ProcessRequest::descriptors`]). 그 밖의 핸들은 자식에게 넘어가지 않는다.
    fn spawn(
        &self,
        request: &ProcessRequest,
        stdio: [Option<&Descriptor>; 3],
        extra: &[(u32, &Descriptor)],
    ) -> io::Result<Box<dyn Process>>;

    /// 이 쉘의 실행 파일을 새 프로세스로 띄워 서브쉘을 돌리게 한다 (`묶음 &`, `함수 &`). `request`의 명령줄
    /// 뒤에 넘기는 것들의 자리를 덧붙여 띄우고, `state`(쉘의 상태를 싼 것)를 그 프로세스에 건넨다. `extra`는
    /// 쉘이 열어 둔 fd 3 이상이다. 띄워진 쪽은 상태를 [`Self::handed`]로 받는다. 할 수 없는 환경이면 `Unsupported`다.
    ///
    /// 상태를 다 건넨 뒤에 `started`에 그 프로세스의 ID를 알린다. 그 뒤로는 이 쉘이 끝나도 된다.
    fn spawn_shell(
        &self,
        _request: &ProcessRequest,
        _stdio: [Option<&Descriptor>; 3],
        _extra: &[(u32, &Descriptor)],
        _state: &[u8],
        _started: &mut dyn FnMut(u32),
    ) -> io::Result<Box<dyn Process>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    /// [`Self::spawn_shell`]로 띄워진 프로세스가, 명령줄에 덧붙어 온 자리(`places`)에서 넘겨받은 것을 꺼낸다:
    /// 쉘의 상태를 싼 것.
    fn handed(&self, _places: &[String]) -> io::Result<Vec<u8>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    /// Linux 실행 파일을 실행해 주는 프로그램의 경로. 이 쉘의 실행 파일이 그 일을 한다 (`--linux-exec-as`).
    /// 할 수 없는 환경이면 `None`이다.
    fn linux_runner(&self) -> Option<String> {
        None
    }

    /// 쉘 자신과, 끝난 자식들이 지금까지 쓴 CPU 시간 (`time`, `times`).
    fn cpu_times(&self) -> CpuUsage {
        CpuUsage::default()
    }

    /// 백그라운드 작업 하나가 쓸 프로세스 묶음을 만든다.
    fn new_group(&self) -> Option<Arc<dyn ProcessGroup>> {
        None
    }

    /// 이 프로세스가 누구로 도는지 내건다. 다른 프로그램이 신호를 보내도 되는지 이것으로 정한다.
    fn publish(&self, _user: u32) {}

    /// 사용자 `user`가 그 ID의 프로세스에 신호를 보내도 되는가 (`kill`).
    fn reach(&self, _user: u32, _process_id: u32, _signal: u8) -> Reach {
        Reach::Allowed
    }

    /// 그 ID의 프로세스가 지금 돌고 있는가 (`kill -0`).
    fn is_running(&self, _process_id: u32) -> bool {
        false
    }

    /// 그 ID의 프로세스를 끝낸다 (`kill`). 프로세스의 종료 코드는 `exit_code`가 된다.
    fn terminate(&self, _process_id: u32, _exit_code: u32) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    /// 그 ID의 프로세스가 Linux 프로그램이면 신호를 전한다(프로그램의 처리기나 기본 동작이 맡는다).
    /// Linux 프로그램이 아니면 `false`다.
    fn signal(&self, _process_id: u32, _signal: u8) -> bool {
        false
    }

    /// 사용자 `user`가 Linux 프로그램들에게 신호를 보낸다: 프로세스 그룹 `groups`에 든 것과, `processes` 가운데 제 그룹을
    /// 따로 만들어 나가지 않은 것. 하나하나 보낼 수 있는지 본다.
    fn signal_members(&self, _user: u32, _groups: &[u32], _processes: &[u32], _signal: u8) -> Told {
        Told::default()
    }

    /// 쉘을 띄운 프로세스의 ID (`PPID`).
    fn parent_id(&self) -> Option<u32> {
        None
    }

    // ---- 작업 제어 ----

    /// 이 프로세스가 어떻게든 끝나면 이제부터 띄우는 프로그램도 끝나게 한다. 돌려주는 것을 부르면 푼다.
    /// 이 프로세스가 곧 `nohup`일 때 쓴다: 유닉스의 `nohup`은 명령으로 바뀌므로(`exec`) `nohup`을 끝내면
    /// 명령이 끝난다.
    fn leash(&self) -> Option<Box<dyn FnOnce() + Send>> {
        None
    }

    /// 쉘에 든 도구 `name`을 따로 띄울 때 실행할 프로그램. 띄울 수 없으면 `None`이다.
    fn tool_program(&self, _name: &str) -> Option<String> {
        None
    }

    /// 그 프로세스들(과 그것이 띄운 것들)을 멈추라고 한다. Linux 프로그램은 `SIGTSTP`를 받아 스스로 멈추고
    /// (정리할 틈이 있다), 그 밖의 프로그램은 바로 멈춘다. 멈췄는지는 [`ProcessLauncher::stopped`]로 안다.
    fn stop(&self, _processes: &[u32]) {}

    /// 프로세스 하나(와 그것이 띄운 것들)를 `signal`로 멈춘다 (`kill -STOP`, `kill -TSTP`).
    /// 멈추면 안 되는 프로세스(이 쉘을 띄운 터미널 등)이면 멈추지 않고 `false`를 돌려준다.
    fn stop_one(&self, _process_id: u32, _signal: u8) -> bool {
        false
    }

    /// 멈춘 프로세스와 그것이 띄운 것들을 끝낸다 (쉘이 끝날 때 남은 멈춘 작업).
    fn end(&self, _process_id: u32) {}

    /// 그 프로세스가 멈춰 있으면 멈춘 신호의 번호.
    fn stopped(&self, _process_id: u32) -> Option<u8> {
        None
    }

    /// 멈춘 프로세스(와 그것이 띄운 것들)를 다시 돌린다. Linux 프로그램에는 `SIGCONT`도 전한다.
    fn resume(&self, _process_id: u32) {}

    /// 터미널의 앞쪽에 있는 것을 적어 둔다: 그 프로세스가 이끄는 작업, 또는 `None`이면 쉘 자신.
    /// 터미널을 읽는 Linux 프로그램이 작업 제어를 하는 쉘이 있는지 이것으로 안다.
    fn set_foreground(&self, _process_id: Option<u32>) {}

    /// 터미널의 입력·출력 방식 (멈춘 작업의 것을 적어 두었다가 `fg`에서 되돌린다).
    fn terminal_modes(&self) -> Option<(u32, u32)> {
        None
    }

    fn set_terminal_modes(&self, _modes: (u32, u32)) {}

    /// 쉘이 관리자 권한으로 돌고 있는가 (`EUID`가 0이 된다).
    fn is_elevated(&self) -> bool {
        false
    }
}

/// 사용자 모드와 커널 모드에서 쓴 CPU 시간.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuTimes {
    pub user: Duration,
    pub system: Duration,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuUsage {
    pub shell: CpuTimes,
    pub children: CpuTimes,
}

impl CpuUsage {
    /// 쉘과 자식을 합친 시간.
    pub fn total(&self) -> CpuTimes {
        CpuTimes {
            user: self.shell.user + self.children.user,
            system: self.shell.system + self.children.system,
        }
    }
}

/// 디렉터리 안의 항목 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryEntry {
    pub name: String,
    /// 링크면 가리키는 것이 디렉터리인가.
    pub is_directory: bool,
    pub is_link: bool,
}

/// 파일이나 디렉터리의 정보. `[[ -s 파일 ]]` 같은 검사에 쓴다. 링크면 가리키는 것의 정보다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FileInfo {
    pub is_directory: bool,
    /// 이름 붙은 파이프나 소켓이다: 있지만 보통 파일은 아니다.
    pub is_special: bool,
    /// 그 이름에는 없고, `.exe`를 붙인 이름에 있는 프로그램이다.
    pub is_implied: bool,
    pub size: u64,
    /// 읽기 전용 속성이 켜져 있다.
    pub readonly: bool,
    pub modified: Option<SystemTime>,
}

/// 보통 파일도 디렉터리도 아닌 것.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Special {
    /// 이름 붙은 파이프 (`mkfifo`).
    Pipe,
    /// 유닉스 소켓이 있는 자리.
    Socket,
}

pub trait FileSystem: Sync {
    /// 이름 붙은 파이프나 소켓이면 그 종류. 링크는 따라간다.
    fn special(&self, _path: &str) -> Option<Special> {
        None
    }
    fn is_file(&self, path: &str) -> bool;
    fn is_directory(&self, path: &str) -> bool;
    /// 실행해도 진짜 프로그램이 돌지 않는 자리표시인가 (Microsoft Store의 `python3` 등). 명령을 찾을 때 건너뛴다.
    fn is_placeholder(&self, _path: &str) -> bool {
        false
    }
    /// 고친 시각만 묻는다. [`FileSystem::info`]보다 싸야 한다: 명령을 찾을 때 `PATH`의 폴더마다 부른다.
    fn modified(&self, path: &str) -> Option<std::time::SystemTime> {
        self.info(path).and_then(|info| info.modified)
    }
    /// 파일 전체를 읽는다.
    fn read(&self, path: &str) -> io::Result<Vec<u8>>;
    /// [`FileSystem::read`]와 같되, 연 것에 적힌 주인과 권한을 `judge`가 된다고 해야 읽는다.
    fn read_judged(&self, path: &str, judge: Judge<'_>) -> io::Result<Vec<u8>> {
        judge(Stored::default(), None)?;
        self.read(path)
    }
    /// 있는 파일의 내용을 `bytes`로 바꾼다. 연 것에 적힌 주인과 권한을 `judge`가 된다고 해야 한다.
    fn write_judged(&self, _path: &str, _bytes: &[u8], _judge: Judge<'_>) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
    /// 파일의 앞부분을 최대 `limit`바이트 읽는다. `#!` 줄을 볼 때 쓴다.
    fn read_prefix(&self, path: &str, limit: usize) -> io::Result<Vec<u8>>;
    /// 디렉터리의 항목들. `.`과 `..`은 들어 있지 않다. 순서는 정해져 있지 않다.
    fn read_directory(&self, path: &str) -> io::Result<Vec<DirectoryEntry>>;
    /// 파일을 지운다 (프로세스 치환의 임시 파일).
    fn remove(&self, _path: &str) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
    /// 빈 파일을 새로 만든다. 그 이름이 이미 있으면 [`io::ErrorKind::AlreadyExists`]다.
    fn create_new(&self, _path: &str) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
    /// `from`의 이름을 `to`로 바꾼다. `to`가 있으면 그 이름만 넘겨받고, 거기 있던 파일에는 쓰지 않는다.
    fn rename(&self, _from: &str, _to: &str) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
    /// 파일의 이름(하드 링크)의 수. 심볼릭 링크는 세지 않는다. 알 수 없으면 `None`.
    fn names(&self, _path: &str) -> Option<u64> {
        None
    }
    /// 그 이름이 링크인가. 가리키는 것이 없어도 링크다.
    fn is_link(&self, _path: &str) -> bool {
        false
    }
    /// 두 이름이 같은 파일인가 (`-ef`).
    fn same_file(&self, _left: &str, _right: &str) -> bool {
        false
    }
    /// 링크를 모두 푼 경로 (`cd -P`, `pwd -P`). 없으면 `None`.
    fn physical(&self, _path: &str) -> Option<String> {
        None
    }
    /// 파일이나 디렉터리의 정보. 없으면 `None`.
    fn info(&self, path: &str) -> Option<FileInfo> {
        if self.is_directory(path) {
            Some(FileInfo {
                is_directory: true,
                ..FileInfo::default()
            })
        } else if self.is_file(path) {
            Some(FileInfo::default())
        } else {
            None
        }
    }
}
