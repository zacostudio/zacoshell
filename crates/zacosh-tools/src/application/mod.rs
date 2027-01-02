//! 도구별 명령 처리와 도구 목록.

pub mod context;
mod guard;
mod tools;
mod zone;

use std::io;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

pub use context::{Standard, ToolContext};

pub use crate::domain::port::NoDescriptors;
/// 도구를 부르는 쪽이 채워 주는 포트들.
pub use crate::domain::port::{CommandRequest, Commands, System, Unavailable};

/// 도구 하나. `arguments`는 도구 이름을 뺀 인자다.
///
/// 표준 출력에 쓰다 난 오류는 `?`로 그대로 돌려준다. 그 밖의 오류는 도구가 직접 알리고 종료 상태로 돌려준다.
pub type ToolFn = fn(&mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus>;

pub struct Tool {
    pub name: &'static str,
    pub run: ToolFn,
    /// `--help`가 보여 주는 글.
    pub help: &'static str,
    /// 옵션을 잘못 썼을 때의 종료 상태. 대개 1이고 `ls`, `grep`, `sort` 등은 2다.
    pub usage_status: u8,
}

pub const FAILURE: ExitStatus = ExitStatus::new(1);

/// Linux에서는 프로그램이지만 여기서는 쉘이 스스로 하는 명령들 (`true`, `echo`, `pwd` 등).
pub use tools::sudo::SHELL_PROGRAMS;

/// 들어 있는 도구 전부. 이름순이다.
pub const TOOLS: &[Tool] = &[
    tools::awk::TOOL,
    tools::base64::TOOL,
    tools::basename::TOOL,
    tools::cat::TOOL,
    tools::chown::GROUP_TOOL,
    tools::chmod::TOOL,
    tools::chown::TOOL,
    tools::chsh::TOOL,
    tools::cmp::TOOL,
    tools::comm::TOOL,
    tools::cp::TOOL,
    tools::cut::TOOL,
    tools::date::TOOL,
    tools::df::TOOL,
    tools::diff::TOOL,
    tools::dirname::TOOL,
    tools::dnf::TOOL,
    tools::du::TOOL,
    tools::env::TOOL,
    tools::expand::TOOL,
    tools::expr::TOOL,
    tools::find::TOOL,
    tools::fold::TOOL,
    tools::getent::TOOL,
    tools::groupadd::MEMBERS_TOOL,
    tools::grep::TOOL,
    tools::groupadd::TOOL,
    tools::groupadd::DELETE_TOOL,
    tools::groupadd::MODIFY_TOOL,
    tools::getent::GROUPS_TOOL,
    tools::head::TOOL,
    tools::hostname::TOOL,
    tools::id::TOOL,
    tools::install::TOOL,
    tools::join::TOOL,
    tools::systemctl::JOURNAL_TOOL,
    tools::ln::TOOL,
    tools::ls::TOOL,
    tools::checksum::MD5SUM,
    tools::mkdir::TOOL,
    tools::mkfifo::FIFO,
    tools::mkfifo::NODE,
    tools::mktemp::TOOL,
    tools::mv::TOOL,
    tools::nl::TOOL,
    tools::nohup::TOOL,
    tools::nproc::TOOL,
    tools::od::TOOL,
    tools::passwd::TOOL,
    tools::paste::TOOL,
    tools::ps::TOOL,
    tools::readlink::TOOL,
    tools::realpath::TOOL,
    tools::rev::TOOL,
    tools::rm::TOOL,
    tools::rmdir::TOOL,
    tools::rpm::TOOL,
    tools::sed::TOOL,
    tools::seq::TOOL,
    tools::systemctl::SERVICE_TOOL,
    tools::checksum::SHA1SUM,
    tools::checksum::SHA224SUM,
    tools::checksum::SHA256SUM,
    tools::checksum::SHA384SUM,
    tools::checksum::SHA512SUM,
    tools::shuf::TOOL,
    tools::sleep::TOOL,
    tools::sort::TOOL,
    tools::split::TOOL,
    tools::stat::TOOL,
    tools::su::TOOL,
    tools::sudo::TOOL,
    tools::systemctl::TOOL,
    tools::tac::TOOL,
    tools::tail::TOOL,
    tools::tee::TOOL,
    tools::time::TOOL,
    tools::timeout::TOOL,
    tools::touch::TOOL,
    tools::tr::TOOL,
    tools::truncate::TOOL,
    tools::uname::TOOL,
    tools::uniq::TOOL,
    tools::useradd::TOOL,
    tools::useradd::DELETE_TOOL,
    tools::useradd::MODIFY_TOOL,
    tools::visudo::TOOL,
    tools::wc::TOOL,
    tools::which::TOOL,
    tools::whoami::TOOL,
    tools::xargs::TOOL,
    tools::yes::TOOL,
    tools::dnf::YUM,
];

pub fn find(name: &str) -> Option<&'static Tool> {
    TOOLS
        .binary_search_by(|tool| tool.name.cmp(name))
        .ok()
        .map(|index| &TOOLS[index])
}

/// 도구를 실행한다. 표준 출력은 모아서 쓰고, 끝날 때 남은 것을 내보낸다.
pub fn run(
    tool: &'static Tool,
    arguments: &[String],
    standard: Standard<'_>,
    system: System<'_>,
    directory: &str,
    environment: &[(String, String)],
) -> ExitStatus {
    let interrupted = standard.interrupted;
    let mut stdin = context::Input::new(standard.stdin, interrupted);
    let output_failed = std::cell::Cell::new(false);
    let mut stdout = context::Output::new(
        standard.stdout,
        interrupted,
        standard.stdout_terminal,
        &output_failed,
    );
    let mut stderr = context::Diagnostics::new(standard.stderr, interrupted);
    // `root`가 아니면 남의 파일을 고치지 못하게 막아 둔다.
    let guarded = guard::Guarded::of(system.files, environment, standard.descriptors, interrupted);
    let clock = context::clock(system.clock, &guarded, environment);
    let mut context = ToolContext {
        tool,
        stdin: &mut stdin,
        stdout: &mut stdout,
        stderr: &mut stderr,
        directory,
        environment,
        interrupted,
        stdin_terminal: standard.stdin_terminal,
        stdout_terminal: standard.stdout_terminal,
        stdin_size: standard.stdin_size,
        touch_stdout: standard.touch_stdout,
        descriptors: standard.descriptors,
        files: &guarded,
        all_files: system.files,
        clock: &clock,
        system_clock: system.clock,
        terminal: system.terminal,
        network: system.network,
        machine: system.machine,
        commands: standard.commands,
        output_failed: &output_failed,
        zone_guess: &std::cell::Cell::new(0),
    };
    let result = (tool.run)(&mut context, arguments);
    let result = match (result, stdout.finish()) {
        (Ok(status), Ok(())) => return status,
        (Err(error), _) | (Ok(_), Err(error)) => Err(error),
    };
    settle(tool, result, &mut stderr, output_failed.get()).unwrap_or(FAILURE)
}

/// 도구가 돌려준 결과를 종료 상태로 정리한다. 표준 출력이 끊겼거나 중단됐으면 오류를 그대로 돌려준다.
pub(crate) fn settle(
    tool: &Tool,
    result: io::Result<ExitStatus>,
    stderr: &mut dyn io::Write,
    output_failed: bool,
) -> io::Result<ExitStatus> {
    let error = match result {
        Ok(status) => return Ok(status),
        Err(error) => error,
    };
    // 받는 쪽이 사라졌거나 실행이 중단됐다. 유닉스라면 신호로 끝났을 상황이니 아무 말도 하지 않는다.
    if error.kind() == io::ErrorKind::BrokenPipe {
        return Err(error);
    }
    let what = if output_failed { "write error: " } else { "" };
    let _ = writeln!(stderr, "{}: {what}{}", tool.name, describe(&error));
    if output_failed {
        Err(error)
    } else {
        Ok(FAILURE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_are_sorted_by_name() {
        let names: Vec<&str> = TOOLS.iter().map(|tool| tool.name).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(names, sorted);
        for name in names {
            assert_eq!(find(name).map(|tool| tool.name), Some(name));
        }
        assert!(find("no-such-tool").is_none());
    }
}
