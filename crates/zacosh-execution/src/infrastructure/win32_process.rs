//! `ProcessLauncher` 포트의 구현: `CreateProcessW`로 자식 프로세스를 실행한다.

use std::borrow::Cow;
use std::time::Duration;

use crate::domain::port::{CpuTimes, CpuUsage};
use std::io;
use std::path::Path;

use std::any::Any;
use std::sync::Arc;

use zacosh_kernel::domain::exit_status;
use zacosh_kernel::domain::raw_bytes;
use zacosh_win32::command_line::build_command_line;
use zacosh_win32::job::JobObject;
use zacosh_win32::process::{Child, SpawnRequest, spawn};

use crate::domain::port::{
    CommandLine, Descriptor, Process, ProcessGroup, ProcessLauncher, ProcessRequest,
};
use crate::domain::port::{OpenMode, Reach, Streams, Told};
use crate::infrastructure::win32_stream::{Lending, Win32Stream, Win32Streams};
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, OwnedHandle};
use zacosh_kernel::domain::descriptor::{self, Lent};
use zacosh_win32::named::Relay;
use zacosh_win32::shared::{LockOwner, Presence};

#[derive(Debug, Clone, Copy, Default)]
pub struct Win32ProcessLauncher;

/// 자식과, 이름 붙은 파이프를 준 자식이면 그 사이의 옮김들.
struct Win32Process(Child, Vec<Relay>);

impl Win32Process {
    /// 끝난 프로그램이 가상 콘솔에서 돌았으면, 남은 출력을 다 옮기고 터미널을 거둔다.
    fn ended(&mut self) {
        for relay in self.1.drain(..) {
            relay.finish();
        }
        zacosh_win32::pty::finish(self.0.id());
        // 그 프로그램이 링크를 만들거나 지웠을 수 있다.
        zacosh_kernel::domain::links::doubt();
    }
}

impl Process for Win32Process {
    fn wait(&mut self) -> io::Result<u32> {
        let code = self.0.wait();
        self.ended();
        Ok(code?)
    }

    fn try_wait(&mut self, timeout: Duration) -> io::Result<Option<u32>> {
        let code = self.0.wait_for(timeout)?;
        if code.is_some() {
            self.ended();
        }
        Ok(code)
    }

    fn id(&self) -> u32 {
        self.0.id()
    }
}

/// Job Object로 만든 프로세스 묶음.
struct Win32ProcessGroup(JobObject);

impl ProcessGroup for Win32ProcessGroup {
    fn terminate(&self, exit_code: u32) {
        let _ = self.0.terminate(exit_code);
    }

    fn members(&self) -> Vec<u32> {
        self.0.members()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// 갓 띄운 프로세스가 신호 우편함을 열 때까지 잠깐 기다린다. 끝났거나 끝내 열지 않으면 그만둔다.
fn await_mailbox(child: &zacosh_win32::process::Child) {
    let process = child.id();
    // 횟수가 아니라 시각으로 끊는다: `sleep(1ms)`는 타이머 간격에 따라 15ms까지 걸린다.
    let deadline = std::time::Instant::now() + Duration::from_millis(300);
    while std::time::Instant::now() < deadline {
        if zacosh_win32::mailbox::exists(&exit_status::shell_box(process))
            || zacosh_win32::mailbox::exists(&exit_status::signal_box(process))
            || !matches!(child.try_wait(), Ok(None))
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// `application`이 도구 폴더에 있는 도구나 쉘의 이름이면, 그 대신 실행할 이 프로세스의 실행 파일.
fn own_image_for(
    mounts: &zacosh_kernel::domain::vpath::Mounts,
    application: &str,
) -> Option<String> {
    let path = application.replace('\\', "/");
    let (folder, file) = path.rsplit_once('/')?;
    let tools = mounts.tools.replace('\\', "/");
    if tools.is_empty() || !folder.eq_ignore_ascii_case(tools.trim_end_matches('/')) {
        return None;
    }
    let name = file.to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    if !mounts.names_tool(name) {
        return None;
    }
    Some(std::env::current_exe().ok()?.to_string_lossy().into_owned())
}

impl ProcessLauncher for Win32ProcessLauncher {
    fn new_group(&self) -> Option<Arc<dyn ProcessGroup>> {
        let job = JobObject::new().ok()?;
        // SIGHUP을 무시하고 도는 명령은 작업의 묶음 밖에 만든다 (아래 `spawn_with`).
        let _ = job.allow_breakaway();
        let group: Arc<dyn ProcessGroup> = Arc::new(Win32ProcessGroup(job));
        Some(group)
    }

    fn is_running(&self, process_id: u32) -> bool {
        zacosh_win32::process::is_running(process_id)
    }

    fn publish(&self, user: u32) {
        zacosh_win32::system::publish(user);
    }

    fn reach(&self, user: u32, process_id: u32, signal: u8) -> Reach {
        use zacosh_win32::system::Verdict;
        match zacosh_win32::system::may_signal(user, process_id, u32::from(signal)) {
            Verdict::Allowed => Reach::Allowed,
            Verdict::Denied => Reach::Denied,
            Verdict::Absent => Reach::Absent,
        }
    }

    fn terminate(&self, process_id: u32, exit_code: u32) -> io::Result<()> {
        Ok(zacosh_win32::process::terminate(process_id, exit_code)?)
    }

    fn signal(&self, process_id: u32, signal: u8) -> bool {
        let letter = exit_status::signal_letter(u32::from(signal), std::process::id());
        let post =
            |name: String| zacosh_win32::mailbox::post_to(process_id, &name, &letter).is_ok();
        // Linux 프로그램이면 그 우편함으로, 쉘이면 쉘의 우편함으로 간다.
        post(exit_status::signal_box(process_id))
            || (exit_status::shell_takes(u32::from(signal))
                && post(exit_status::shell_box(process_id)))
    }

    fn signal_members(&self, user: u32, groups: &[u32], processes: &[u32], signal: u8) -> Told {
        let told = zacosh_win32::system::signal_members(user, groups, processes, u32::from(signal));
        Told {
            reached: told.reached,
            denied: told.denied,
            seen: told.seen,
        }
    }

    fn parent_id(&self) -> Option<u32> {
        zacosh_win32::process::parent_id()
    }

    fn stop(&self, processes: &[u32]) {
        const SIGTSTP: u8 = 20;
        // 앞에서 도는 것이 작업 제어를 하는 Linux 쉘(zsh 등)이면, 멈출 것은 그 쉘이 앞쪽에 둔 작업이다.
        // 그 쉘을 돌리는 쪽에 맡긴다.
        if let Some(front) = zacosh_win32::jobstate::foreground()
            && front.shell != zacosh_win32::process::own_id()
        {
            let letter = exit_status::group_letter(u32::from(SIGTSTP), front.group);
            if zacosh_win32::mailbox::post_to(
                front.shell,
                &exit_status::signal_box(front.shell),
                &letter,
            )
            .is_ok()
            {
                return;
            }
        }
        for process_id in processes {
            // Linux 프로그램은 신호를 받아 스스로 멈춘다 (화면을 되돌려 놓는 프로그램이 있다).
            if !self.signal(*process_id, SIGTSTP) {
                zacosh_win32::jobstate::stop_tree(*process_id, SIGTSTP);
            }
        }
    }

    fn leash(&self) -> Option<Box<dyn FnOnce() + Send>> {
        let job = JobObject::new().ok()?;
        job.set_kill_on_close(true).ok()?;
        job.join_self().ok()?;
        Some(Box::new(move || {
            let _ = job.set_kill_on_close(false);
        }))
    }

    fn tool_program(&self, name: &str) -> Option<String> {
        let mounts = zacosh_kernel::domain::vpath::mounts();
        let tools = mounts.tools.replace('\\', "/");
        let tools = tools.trim_end_matches('/');
        (!tools.is_empty() && mounts.names_tool(name)).then(|| format!("{tools}/{name}.exe"))
    }

    fn stop_one(&self, process_id: u32, signal: u8) -> bool {
        // 이 쉘을 띄운 것들(터미널 등)을 멈추면 쉘도 쓸 수 없게 된다.
        if zacosh_win32::process::is_ancestor(process_id) {
            return false;
        }
        if !self.signal(process_id, signal) {
            zacosh_win32::jobstate::stop_tree(process_id, signal);
        }
        true
    }

    fn end(&self, process_id: u32) {
        zacosh_win32::jobstate::end_tree(process_id);
    }

    fn stopped(&self, process_id: u32) -> Option<u8> {
        zacosh_win32::jobstate::watched(process_id)
    }

    fn resume(&self, process_id: u32) {
        const SIGCONT: u8 = 18;
        zacosh_win32::jobstate::continue_tree(process_id);
        let _ = self.signal(process_id, SIGCONT);
        // 화면 전체를 쓰던 프로그램은 화면을 다시 그려야 한다.
        zacosh_win32::pty::redraw(process_id);
    }

    fn set_foreground(&self, process_id: Option<u32>) {
        // 처음 한 번, 예전 쉘과 프로세스가 남긴 기록을 치운다.
        static SWEPT: std::sync::Once = std::sync::Once::new();
        SWEPT.call_once(zacosh_win32::jobstate::sweep);
        let own = zacosh_win32::process::own_id();
        zacosh_win32::jobstate::set_foreground(zacosh_win32::jobstate::Foreground {
            group: process_id.unwrap_or(own),
            shell: own,
        });
        // 가상 콘솔에서 도는 프로그램이면 글쇠를 그쪽으로 돌린다. 앞쪽이 쉘로 돌아오면 거둔다.
        match process_id {
            Some(process_id) => drop(zacosh_win32::pty::attach(process_id)),
            None => zacosh_win32::pty::release(),
        }
    }

    fn terminal_modes(&self) -> Option<(u32, u32)> {
        zacosh_win32::console::raw_modes()
    }

    fn set_terminal_modes(&self, modes: (u32, u32)) {
        zacosh_win32::console::set_raw_modes(modes);
    }

    fn is_elevated(&self) -> bool {
        zacosh_win32::process::is_elevated()
    }

    fn cpu_times(&self) -> CpuUsage {
        let convert = |times: zacosh_win32::process::CpuTimes| CpuTimes {
            user: Duration::from_nanos(times.user.saturating_mul(100)),
            system: Duration::from_nanos(times.kernel.saturating_mul(100)),
        };
        CpuUsage {
            shell: convert(zacosh_win32::process::own_cpu_times()),
            children: convert(zacosh_win32::process::children_cpu_times()),
        }
    }

    fn linux_runner(&self) -> Option<String> {
        // 쉘의 실행 파일(과 그 이름만 다른 링크)만 Linux 프로그램을 실행할 줄 안다. 도구 폴더의 것들(`xargs.exe`)도
        // 그 링크다.
        let program = std::env::current_exe().ok()?;
        let name = program.file_name()?.to_string_lossy().to_ascii_lowercase();
        let tools = &zacosh_kernel::domain::vpath::mounts().tools;
        let in_tools = || {
            !tools.is_empty()
                && program.parent().is_some_and(|folder| {
                    folder
                        .to_string_lossy()
                        .replace('\\', "/")
                        .eq_ignore_ascii_case(tools.trim_end_matches('/'))
                })
        };
        (matches!(name.as_str(), "zacosh.exe" | "sh.exe" | "bash.exe") || in_tools())
            .then(|| program.to_string_lossy().replace('\\', "/"))
    }

    fn spawn(
        &self,
        request: &ProcessRequest,
        stdio: [Option<&Descriptor>; 3],
        extra: &[(u32, &Descriptor)],
    ) -> io::Result<Box<dyn Process>> {
        spawn_with(request, stdio, extra, None)
    }

    fn spawn_shell(
        &self,
        request: &ProcessRequest,
        stdio: [Option<&Descriptor>; 3],
        extra: &[(u32, &Descriptor)],
        state: &[u8],
        started: &mut dyn FnMut(u32),
    ) -> io::Result<Box<dyn Process>> {
        use std::io::Write;
        // 상태는 파이프로 건넨다. 읽는 쪽 끝을 새 프로세스가 물려받고, 그 값을 명령줄로 알린다. 파이프의
        // 버퍼를 상태보다 크게 잡아, 새 프로세스가 읽어 가기를 기다리지 않고 다 써 둔다. 이 쉘이 바로 끝나도
        // (`{ … } & exit`) 써 둔 것은 남는다.
        let (source, writer) = zacosh_win32::io::pipe_holding(state.len() + 1)?;
        let mut writer = std::fs::File::from(writer);
        let reader = zacosh_win32::process::inheritable(source.as_handle())?;
        // 물려줄 사본만 남긴다. 이쪽에 읽는 끝이 남아 있으면, 새 프로세스가 죽어도 쓰기가 실패하지 않는다.
        drop(source);
        let process = spawn_with(request, stdio, extra, Some(&reader))?;
        // 이쪽의 사본은 닫는다. 읽는 쪽이 사라지면(새 프로세스가 죽으면) 아래의 쓰기가 실패로 끝난다.
        drop(reader);
        // 새 프로세스가 읽지 못하고 끝났으면 쓰기가 실패한다. 그 프로세스의 종료 상태가 말해 준다.
        let _ = writer.write_all(state);
        drop(writer);
        started(process.id());
        Ok(process)
    }

    fn handed(&self, places: &[String]) -> io::Result<Vec<u8>> {
        use std::io::Read;
        let [place] = places else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let handle = place
            .parse::<u64>()
            .ok()
            .and_then(zacosh_win32::process::adopt_handle)
            .ok_or(io::ErrorKind::InvalidInput)?;
        let mut state = Vec::new();
        std::fs::File::from(handle).read_to_end(&mut state)?;
        Ok(state)
    }
}

fn value(handle: &OwnedHandle) -> u64 {
    handle.as_raw_handle() as usize as u64
}

/// 띄운 쪽이 물려준 fd 3 이상을 받는다. 프로세스가 시작할 때, 다른 것을 띄우거나 환경을 읽기 전에 한 번 부른다.
///
/// 그 뒤로 이 프로세스의 환경에는 그것을 적은 변수가 없다.
pub fn accept_descriptors() -> Vec<(u32, Descriptor)> {
    let Some(text) = std::env::var_os(descriptor::VARIABLE) else {
        return Vec::new();
    };
    zacosh_win32::process::set_environment(descriptor::VARIABLE, None);
    let Some(lent) = descriptor::parse(&text.to_string_lossy()) else {
        return Vec::new();
    };
    let marks = lent.iter().map(|one| one.keeper.1);
    let values: Vec<u64> = lent
        .iter()
        .map(|one| one.handle)
        .chain(marks.filter(|mark| *mark != 0))
        .collect();
    let Some(mut handles) = zacosh_win32::process::adopt_inherited(&values) else {
        return Vec::new();
    };
    let mut marks = handles.split_off(lent.len()).into_iter();
    let streams = lent.iter().zip(handles).filter_map(|(one, handle)| {
        let owner = (one.keeper.1 != 0)
            .then(|| marks.next())
            .flatten()
            .and_then(|mark| LockOwner::with(one.keeper.0, Presence::adopt(mark)).ok());
        let stream = if zacosh_win32::console::is_console(handle.as_handle()) {
            // 콘솔은 스스로 연다.
            let (name, mode) = if one.read && !one.write {
                ("CONIN$", OpenMode::Read)
            } else {
                ("CONOUT$", OpenMode::Append)
            };
            Win32Streams.open(name, mode).ok()?
        } else {
            Win32Stream::handed(handle.into(), owner)
        };
        Some((one.number, stream))
    });
    streams.collect()
}

fn win32(stream: &Descriptor) -> io::Result<&Win32Stream> {
    stream
        .as_any()
        .downcast_ref::<Win32Stream>()
        .ok_or_else(|| io::Error::other("the stream has no Windows handle"))
}

/// 자식에게 물려줄 fd 3 이상: 그것을 적은 글, 물려줄 사본들, 이름 붙은 파이프의 옮김들.
///
/// 사본은 자식을 만든 뒤에, 만들지 못했어도, 닫아야 한다.
fn lend(extra: &[(u32, &Descriptor)]) -> io::Result<(String, Vec<OwnedHandle>, Vec<Relay>)> {
    let (mut lent, mut copies, mut relays) = (Vec::new(), Vec::new(), Vec::new());
    for (number, stream) in extra {
        let stream = win32(stream)?;
        let (read, write) = stream.access();
        // 읽고 쓰는 이름 붙은 파이프는 Windows의 파이프 하나로 줄 수 없다.
        if !(read || write) || (stream.is_named() && read && write) {
            continue;
        }
        let lending = stream.lend(read)?;
        let copy = zacosh_win32::process::inheritable(lending.handle())?;
        relays.extend(lending.relay());
        let mut one = Lent {
            number: *number,
            handle: value(&copy),
            read,
            write,
            keeper: (0, 0),
        };
        copies.push(copy);
        if let Some(owner) = stream.lock_owner() {
            let mark = zacosh_win32::process::inheritable(owner.handle())?;
            one.keeper = (owner.number(), value(&mark));
            copies.push(mark);
        }
        lent.push(one);
    }
    Ok((descriptor::compose(&lent), copies, relays))
}

/// 프로그램을 띄운다. `extra`는 함께 물려줄 fd 3 이상, `place`는 물려주면서 그 값을 명령줄 뒤에 덧붙일 핸들이다.
fn spawn_with(
    request: &ProcessRequest,
    stdio: [Option<&Descriptor>; 3],
    extra: &[(u32, &Descriptor)],
    place: Option<&OwnedHandle>,
) -> io::Result<Box<dyn Process>> {
    let plain;
    let request = match &request.command_line {
        // Windows의 명령줄은 UTF-8이 아닌 바이트를 담지 못한다.
        CommandLine::Arguments(arguments)
            if arguments
                .iter()
                .any(|argument| matches!(raw_bytes::shown(argument), Cow::Owned(_))) =>
        {
            plain = ProcessRequest {
                command_line: CommandLine::Arguments(
                    arguments
                        .iter()
                        .map(|argument| raw_bytes::shown(argument).into_owned())
                        .collect(),
                ),
                ..request.clone()
            };
            &plain
        }
        _ => request,
    };
    {
        // 쉘이 주는 경로는 가상 경로다.
        let mounts = zacosh_kernel::domain::vpath::mounts();
        let mut application = mounts.to_windows(&request.program).replace('/', "\\");
        // 무시하는 신호를 물려받는 쉘·도구·Linux 프로그램은 뜨자마자 신호 우편함을 연다. 그 전에 온 신호는
        // 프로세스를 끝내는 것으로 옮겨지므로, 우편함이 열릴 때까지 띄운 쪽이 기다려 준다 (아래).
        // `nohup`은 물려받은 것이 없어도 스스로 SIGHUP을 무시한다.
        let nohup = application
            .rsplit('\\')
            .next()
            .is_some_and(|file| file.eq_ignore_ascii_case("nohup.exe"));
        let heeds = (exit_status::ignored(&request.environment) != 0 || nohup)
            && (own_image_for(mounts, &application).is_some()
                || std::env::current_exe().is_ok_and(|own| {
                    own.to_string_lossy()
                        .replace('/', "\\")
                        .eq_ignore_ascii_case(&application)
                }));
        // 관리자 권한으로 도는 쉘은 도구와 쉘(`ls`, `sh`)을 도구 폴더의 파일이 아니라 자기 실행 파일로
        // 실행한다 (불린 이름은 그대로 넘긴다). 도구 폴더는 사용자가 고칠 수 있는 곳이라, 거기 놓인 파일을
        // 관리자 권한으로 실행하면 안 된다. 원래는 같은 파일의 다른 이름들이다.
        if zacosh_win32::process::is_elevated()
            && let Some(own) = own_image_for(mounts, &application)
        {
            application = own;
        }
        let directory = mounts.to_windows(&request.directory).replace('/', "\\");
        let command_line = match &request.command_line {
            CommandLine::Arguments(arguments) => match place {
                None => build_command_line(arguments),
                Some(place) => build_command_line(
                    &[arguments.as_slice(), &[value(place).to_string()]].concat(),
                ),
            },
            CommandLine::Raw(line) => line.clone(),
        };
        let (text, copies, mut relays) = if extra.is_empty() {
            Default::default()
        } else {
            lend(extra)?
        };
        let inherit: Vec<BorrowedHandle<'_>> = place
            .into_iter()
            .chain(&copies)
            .map(AsHandle::as_handle)
            .collect();
        let marked;
        let environment = if text.is_empty() {
            &request.environment
        } else {
            let variable = (descriptor::VARIABLE.to_string(), text);
            marked = [request.environment.as_slice(), &[variable]].concat();
            &marked
        };
        let mut lendings = [None, None, None];
        for (fd, (slot, stream)) in lendings.iter_mut().zip(stdio).enumerate() {
            if let Some(stream) = stream {
                *slot = Some(win32(stream)?.lend(fd == 0)?);
            }
        }
        let [stdin, stdout, stderr] = [0, 1, 2].map(|fd| {
            lendings
                .get(fd)
                .and_then(Option::as_ref)
                .map(Lending::handle)
        });
        let terminal = request.terminal && zacosh_win32::pty::wraps(Path::new(&application));
        let group = request
            .group
            .as_ref()
            .and_then(|group| group.as_any().downcast_ref::<Win32ProcessGroup>());
        let spawn = |request: &SpawnRequest<'_>| {
            if terminal {
                const SIGTSTP: u8 = 20;
                // 멈춤 글쇠는 쉘이 받는다. 받으면 프로그램과 그것이 띄운 것들을 멈춘다.
                let stop = |process_id| zacosh_win32::jobstate::stop_tree(process_id, SIGTSTP);
                zacosh_win32::pty::spawn(request, Box::new(stop))
            } else {
                spawn(request)
            }
        };
        let child = spawn(&SpawnRequest {
            application: Path::new(&application),
            command_line: &command_line,
            environment,
            directory: Path::new(&directory),
            stdin,
            stdout,
            stderr,
            job: group.map(|group| &group.0),
            new_process_group: group.is_some(),
            inherit: &inherit,
            windowless: false,
            // SIGHUP을 무시하고 도는 명령(`nohup 명령`, `trap '' HUP` 아래의 명령)은 작업의 묶음 밖에 둔다.
            // 작업을 이끄는 서브쉘이 SIGHUP으로 끝나 묶음의 나머지를 끝낼 때에도 이 명령은 남는다. 묶음에
            // 넣으라고 한 것(작업의 프로세스 자신)은 그대로 묶음에 든다.
            breakaway: exit_status::ignored(&request.environment) & (1 << 1) != 0,
        })?;
        if heeds {
            await_mailbox(&child);
        }
        // 물려준 사본과 옮김의 자식 쪽 끝은 여기서 닫힌다.
        relays.extend(lendings.into_iter().flatten().filter_map(Lending::relay));
        Ok(Box::new(Win32Process(child, relays)))
    }
}
