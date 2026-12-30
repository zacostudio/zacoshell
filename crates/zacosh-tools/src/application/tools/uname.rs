//! `uname`: 시스템의 이름을 보여 준다.
//!
//! Windows 위의 쉘이므로 Git Bash(MSYS)와 같은 꼴(`MINGW64_NT-10.0-빌드`)로 답한다.
//! 설치 스크립트들이 이 값을 보고 Windows용 길을 고른다.

use std::io;

use zacosh_kernel::domain::ExitStatus;

use crate::application::{Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "uname",
    run,
    help: "\
Usage: uname [OPTION]...
Print certain system information.  With no OPTION, same as -s.

  -a, --all                print all information, in the following order,
                             except omit -p and -i if unknown:
  -s, --kernel-name        print the kernel name
  -n, --nodename           print the network node hostname
  -r, --kernel-release     print the kernel release
  -v, --kernel-version     print the kernel version
  -m, --machine            print the machine hardware name
  -p, --processor          print the processor type (non-portable)
  -i, --hardware-platform  print the hardware platform (non-portable)
  -o, --operating-system   print the operating system
      --help     display this help and exit
      --version  output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("a", "all"),
    Spec::new("s", "kernel-name"),
    Spec::new("n", "nodename"),
    Spec::new("r", "kernel-release"),
    Spec::new("v", "kernel-version"),
    Spec::new("m", "machine"),
    Spec::new("p", "processor"),
    Spec::new("i", "hardware-platform"),
    Spec::new("o", "operating-system"),
];

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    if let Some(extra) = parsed.operands.first() {
        return Ok(context.usage_error(format_args!("extra operand '{extra}'")));
    }
    let all = parsed.has("all");
    let (major, minor, build) = context.machine.os_version();
    let version = env!("CARGO_PKG_VERSION");
    // Linux 프로그램(Linux용 bash, make 등)이 부른 것이면 그 프로그램이 `uname` 시스템 콜로 받는 것과 같게
    // 답한다. 그 프로그램은 Linux 위에 있다고 알고 있고, `configure`는 이 답으로 만들 대상을 정한다.
    let from_linux = context.variable("ZACOSH_CALLER") == Some("linux");
    let fields = if from_linux {
        [
            ("kernel-name", "Linux".to_string()),
            ("nodename", context.machine.host_name()),
            ("kernel-release", "6.6.0-zacosh".to_string()),
            ("kernel-version", "#1 SMP zacosh".to_string()),
            ("machine", "x86_64".to_string()),
            ("processor", "x86_64".to_string()),
            ("hardware-platform", "x86_64".to_string()),
            ("operating-system", "GNU/Linux".to_string()),
        ]
    } else {
        [
            ("kernel-name", format!("MINGW64_NT-{major}.{minor}-{build}")),
            ("nodename", context.machine.host_name()),
            ("kernel-release", format!("{version}-zacosh.x86_64")),
            ("kernel-version", format!("zacosh {version}")),
            ("machine", "x86_64".to_string()),
            ("processor", "unknown".to_string()),
            ("hardware-platform", "unknown".to_string()),
            ("operating-system", "Msys".to_string()),
        ]
    };
    let mut shown = Vec::new();
    for (key, value) in fields {
        // `-a`는 알 수 없는 프로세서와 플랫폼을 뺀다.
        let wanted = if all {
            value != "unknown"
        } else {
            parsed.has(key) || parsed.options.is_empty() && key == "kernel-name"
        };
        if wanted {
            shown.push(value);
        }
    }
    context
        .stdout
        .write_all(format!("{}\n", shown.join(" ")).as_bytes())?;
    Ok(ExitStatus::SUCCESS)
}
