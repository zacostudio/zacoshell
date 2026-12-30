//! `ProcessLauncher` 포트의 구현: `CreateProcessW`로 자식 프로세스를 실행한다.

use std::time::Duration;

use crate::domain::port::{CpuTimes, CpuUsage};
use std::io;
use std::path::Path;

use std::any::Any;
use std::sync::Arc;

use zacosh_kernel::domain::exit_status;
use zacosh_win32::command_line::build_command_line;
use zacosh_win32::job::JobObject;
use zacosh_win32::process::{Child, SpawnRequest, spawn};

use crate::domain::port::{
    CommandLine, Descriptor, Process, ProcessGroup, ProcessLauncher, ProcessRequest,
};
use crate::infrastructure::win32_stream::Win32Stream;

#[derive(Debug, Clone, Copy, Default)]
pub struct Win32ProcessLauncher;

struct Win32Process(Child);

impl Process for Win32Process {
    fn wait(&mut self) -> io::Result<u32> {
        Ok(self.0.wait()?)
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

    fn as_any(&self) -> &dyn Any {
        self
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
        let group: Arc<dyn ProcessGroup> = Arc::new(Win32ProcessGroup(JobObject::new().ok()?));
        Some(group)
    }

    fn is_running(&self, process_id: u32) -> bool {
        zacosh_win32::process::is_running(process_id)
    }

    fn terminate(&self, process_id: u32, exit_code: u32) -> io::Result<()> {
        Ok(zacosh_win32::process::terminate(process_id, exit_code)?)
    }

    fn signal(&self, process_id: u32, signal: u8) -> bool {
        let letter = exit_status::signal_letter(u32::from(signal), std::process::id());
        zacosh_win32::mailbox::post(&exit_status::signal_box(process_id), &letter).is_ok()
    }

    fn parent_id(&self) -> Option<u32> {
        zacosh_win32::process::parent_id()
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
        // 쉘의 실행 파일(과 그 이름만 다른 링크)만 Linux 프로그램을 실행할 줄 안다.
        let program = std::env::current_exe().ok()?;
        let name = program.file_name()?.to_string_lossy().to_ascii_lowercase();
        matches!(name.as_str(), "zacosh.exe" | "sh.exe" | "bash.exe")
            .then(|| program.to_string_lossy().replace('\\', "/"))
    }

    fn spawn(
        &self,
        request: &ProcessRequest,
        stdio: [Option<&Descriptor>; 3],
    ) -> io::Result<Box<dyn Process>> {
        // 쉘이 주는 경로는 가상 경로다.
        let mounts = zacosh_kernel::domain::vpath::mounts();
        let mut application = mounts.to_windows(&request.program).replace('/', "\\");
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
            CommandLine::Arguments(arguments) => build_command_line(arguments),
            CommandLine::Raw(line) => line.clone(),
        };
        let mut handles = [None, None, None];
        for (slot, stream) in handles.iter_mut().zip(stdio) {
            if let Some(stream) = stream {
                let stream = stream
                    .as_any()
                    .downcast_ref::<Win32Stream>()
                    .ok_or_else(|| io::Error::other("the stream has no Windows handle"))?;
                *slot = Some(stream.handle());
            }
        }
        let [stdin, stdout, stderr] = handles;
        let group = request
            .group
            .as_ref()
            .and_then(|group| group.as_any().downcast_ref::<Win32ProcessGroup>());
        let child = spawn(&SpawnRequest {
            application: Path::new(&application),
            command_line: &command_line,
            environment: &request.environment,
            directory: Path::new(&directory),
            stdin,
            stdout,
            stderr,
            job: group.map(|group| &group.0),
            new_process_group: group.is_some(),
            inherit: &[],
        })?;
        Ok(Box::new(Win32Process(child)))
    }
}
