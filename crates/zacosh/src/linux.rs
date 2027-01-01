//! Linux 실행 파일을 이 프로세스 안에서 실행한다 (`zacosh --linux-exec 파일 [인자…]`).
//!
//! 쉘이 쓰는 꼴은 `zacosh --linux-exec-as 이름 파일 [인자…]`이다. `이름`은 프로그램이 불린 이름(`argv[0]`)이다.
//!
//! 쉘은 Linux 프로그램을 만나면 자기 자신을 이 방식으로 다시 띄운다. Linux 프로세스 하나가 Windows
//! 프로세스 하나다. 설계는 `docs/linux-runtime.md`에 있다.

use zacosh_kernel::domain::vpath;
use zacosh_linux::application::Kernel;
use zacosh_linux::domain::layout::Range;
use zacosh_linux::infrastructure::{self, WindowsHost};

/// `name`은 프로그램이 불린 이름, `arguments`는 실행 파일과 그 프로그램에게 줄 인자들이다.
/// 돌려주는 값은 실패했을 때의 종료 상태다.
///
/// 프로그램이 시작되면 돌아오지 않는다(프로그램이 끝날 때 프로세스가 끝난다).
pub fn execute(name: &str, arguments: &[String]) -> u8 {
    // 손님이 쓸 주소는 다른 것이 차지하기 전에 먼저 잡는다.
    let reserved = infrastructure::reserve();
    let Some(program) = arguments.first() else {
        eprintln!("zacosh: --linux-exec: a program is required");
        return 2;
    };
    let (memory, layout) = match reserved {
        Ok(reserved) => reserved,
        Err(error) => {
            eprintln!(
                "zacosh: {program}: cannot reserve memory for the Linux program: {}",
                zacosh_kernel::domain::io_text::describe(&error)
            );
            return 126;
        }
    };
    crate::install_mounts_again();
    let mounts = vpath::mounts();
    let directory = std::env::current_dir()
        .map(|path| mounts.to_virtual(&path.to_string_lossy()))
        .unwrap_or_else(|_| "/".to_string());
    // 경로는 쉘이 쓰는 가상 경로로 맞춘다. 상대 경로는 현재 디렉터리에서 푼다.
    let path = if vpath::has_drive(program) || program.contains('\\') {
        mounts.to_virtual(program)
    } else if program.starts_with('/') {
        program.clone()
    } else {
        format!("{}/{program}", directory.trim_end_matches('/'))
    };
    let mut environment: Vec<(String, String)> = std::env::vars_os()
        .map(|(name, value)| {
            (
                name.to_string_lossy().into_owned(),
                value.to_string_lossy().into_owned(),
            )
        })
        // Windows가 넣는 `=C:` 같은 숨은 변수는 넘기지 않는다.
        .filter(|(name, _)| !name.is_empty() && !name.starts_with('='))
        .collect();
    // 다른 Linux 프로그램이 `execve`로 이 프로그램을 시작했으면, 그 프로그램이 남긴 것을 이어받는다.
    let state = environment
        .iter()
        .position(|(name, _)| name == zacosh_linux::application::STATE_VARIABLE)
        .map(|at| environment.remove(at).1);
    // 로캘을 정해 두지 않았으면 UTF-8로 한다. 쉘 안의 글은 모두 UTF-8이다.
    if !environment
        .iter()
        .any(|(name, _)| matches!(name.as_str(), "LANG" | "LC_ALL" | "LC_CTYPE"))
    {
        environment.push(("LANG".to_string(), "C.UTF-8".to_string()));
    }
    let mut kernel = Kernel::new(
        Box::new(memory),
        Box::new(WindowsHost::default()),
        layout,
        directory,
        std::process::id(),
    );
    kernel.set_trace(std::env::var_os("ZACOSH_LINUX_TRACE").is_some());
    kernel.set_kicker(std::sync::Arc::new(infrastructure::NativeKicker));
    // 쉘이 전해 준 사용자. 다른 Linux 프로그램이 시작한 것이면 아래에서 그 프로그램의 것으로 바뀐다.
    let user = zacosh_kernel::domain::account::effective(&environment);
    kernel.set_user(user);
    // 명부에 오르기 전에 오는 신호도 가릴 수 있게 한다.
    infrastructure::machine::publish(user);
    kernel.set_mask(zacosh_kernel::domain::permission::mask(&environment));
    // 띄운 쪽이 무시하던 신호 (`trap '' HUP; 프로그램`). 프로그램에는 이 변수를 보이지 않는다.
    kernel.ignore_signals(zacosh_kernel::domain::exit_status::ignored(&environment));
    environment.retain(|(name, _)| name != zacosh_kernel::domain::exit_status::IGNORED_VARIABLE);
    // 쉘이 넘겨준 3번부터의 파일 (`exec 9>잠금; flock -n 9`). 다른 Linux 프로그램이 시작한 것이면 파일 표를 통째로 받는다.
    let lent = environment
        .iter()
        .position(|(name, _)| name == zacosh_linux::domain::lent::VARIABLE)
        .map(|at| environment.remove(at).1);
    if let (None, Some(lent)) = (&state, lent) {
        kernel.take_lent(&lent);
    }
    if let Some(state) = state
        && let Err(errno) = kernel.inherit(&state)
    {
        eprintln!(
            "zacosh: {program}: cannot take over from the previous program (errno {})",
            errno.0
        );
        return 126;
    }
    let mut program_arguments = vec![name.to_string()];
    program_arguments.extend_from_slice(&arguments[1..]);
    let start = match kernel.load(
        &path,
        &program_arguments,
        &environment,
        infrastructure::hardware(),
    ) {
        Ok(start) => start,
        Err(error) => {
            eprintln!("zacosh: {program}: {error}");
            return match error {
                zacosh_linux::application::LoadError::Open(_) => 127,
                _ => 126,
            };
        }
    };
    let process = std::process::id();
    match infrastructure::run(Box::new(kernel.shared()), start.entry, start.stack, process) {
        // 첫 스레드만 끝났다. 남은 스레드가 프로세스를 끝낼 때까지 기다린다.
        Ok(()) => loop {
            std::thread::park();
        },
        Err(error) => {
            eprintln!(
                "zacosh: {program}: {}",
                zacosh_kernel::domain::io_text::describe(&error)
            );
            126
        }
    }
}

/// `fork`로 만들어진 자식 (`zacosh --linux-fork 부모 주소 길이 낮은시작 낮은끝 높은시작 높은끝`).
/// 부모의 주소 공간과 열린 파일을 그대로 옮겨 와서, 부모가 `fork`를 부른 자리부터 이어 간다.
pub fn resume(arguments: &[String]) -> u8 {
    let numbers: Vec<u64> = arguments
        .iter()
        .filter_map(|text| text.parse().ok())
        .collect();
    let &[
        parent,
        address,
        length,
        low_start,
        low_end,
        high_start,
        high_end,
    ] = numbers.as_slice()
    else {
        eprintln!("zacosh: --linux-fork: bad arguments");
        return 2;
    };
    // 부모와 같은 자리를, 다른 것이 차지하기 전에 먼저 잡는다.
    let reserved = infrastructure::reserve_exact(
        Range {
            start: low_start,
            end: low_end,
        },
        Range {
            start: high_start,
            end: high_end,
        },
    );
    let (memory, layout) = match reserved {
        Ok(reserved) => reserved,
        Err(error) => {
            eprintln!(
                "zacosh: fork: cannot reserve memory for the child: {}",
                zacosh_kernel::domain::io_text::describe(&error)
            );
            return 126;
        }
    };
    crate::install_mounts_again();
    let process = std::process::id();
    let revived = Kernel::revive(
        Box::new(memory),
        Box::new(WindowsHost::default()),
        layout,
        process,
        parent as u32,
        address,
        length as usize,
    );
    let (mut kernel, registers) = match revived {
        Ok(revived) => revived,
        Err(errno) => {
            eprintln!("zacosh: fork: cannot copy the parent (errno {})", errno.0);
            return 126;
        }
    };
    kernel.set_trace(std::env::var_os("ZACOSH_LINUX_TRACE").is_some());
    kernel.set_kicker(std::sync::Arc::new(infrastructure::NativeKicker));
    match infrastructure::resume(Box::new(kernel.shared()), registers, process) {
        Ok(()) => loop {
            std::thread::park();
        },
        Err(error) => {
            eprintln!(
                "zacosh: fork: {}",
                zacosh_kernel::domain::io_text::describe(&error)
            );
            126
        }
    }
}
