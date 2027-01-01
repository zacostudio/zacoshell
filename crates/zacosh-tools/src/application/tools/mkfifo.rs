//! `mkfifo`와 `mknod`: 이름 붙은 파이프를 만든다. 다른 장치는 만들 수 없다.

use std::io;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Parsed, Spec};
use crate::domain::port::Kind;

pub(crate) const FIFO: Tool = Tool {
    name: "mkfifo",
    run: make_fifos,
    help: "\
Usage: mkfifo [OPTION]... NAME...
Create named pipes (FIFOs) with the given NAMEs.

Mandatory arguments to long options are mandatory for short options too.
  -m, --mode=MODE    set file permission bits to MODE, not a=rw - umask
  -Z                   set the SELinux security context to default type
      --context[=CTX]  like -Z, or if CTX is specified then set the SELinux
                         or SMACK security context to CTX
      --help     display this help and exit
      --version  output version information and exit
",
    usage_status: 1,
};

pub(crate) const NODE: Tool = Tool {
    name: "mknod",
    run: make_node,
    help: "\
Usage: mknod [OPTION]... NAME TYPE [MAJOR MINOR]
Create the special file NAME of the given TYPE.

Mandatory arguments to long options are mandatory for short options too.
  -m, --mode=MODE    set file permission bits to MODE, not a=rw - umask
  -Z                   set the SELinux security context to default type
      --context[=CTX]  like -Z, or if CTX is specified then set the SELinux
                         or SMACK security context to CTX
      --help     display this help and exit
      --version  output version information and exit

Both MAJOR and MINOR must be specified when TYPE is b, c, or u, and they
must be omitted when TYPE is p.  If MAJOR or MINOR begins with 0x or 0X,
it is interpreted as hexadecimal; otherwise, if it begins with 0, as octal;
otherwise, as decimal.  TYPE may be:

  b      create a block (buffered) special file
  c, u   create a character (unbuffered) special file
  p      create a FIFO

NOTE: your shell may have its own version of mknod, which usually supersedes
the version described here.  Please refer to your shell's documentation
for details about the options it supports.
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("m", "mode").value(),
    Spec::new("Z", "context").optional(),
];

/// `-m`의 권한. 없으면 `None`이고, 틀렸으면 알리고 `Err`다.
fn wanted(context: &mut ToolContext<'_>, parsed: &Parsed) -> Result<Option<u32>, ExitStatus> {
    let Some(text) = parsed.value("mode") else {
        return Ok(None);
    };
    let Some(wanted) = super::chmod::wanted(text) else {
        context.error(format_args!("invalid mode"));
        return Err(FAILURE);
    };
    let mode = super::chmod::apply(&wanted, 0o666, false, super::unix::mask(context));
    if mode & !0o777 != 0 {
        context.error(format_args!("mode must specify only file permission bits"));
        return Err(FAILURE);
    }
    Ok(Some(mode))
}

fn make(context: &ToolContext<'_>, name: &str, mode: Option<u32>) -> io::Result<()> {
    let path = context.resolve(name);
    context
        .files
        .create_node(&path, Kind::Pipe, mode.unwrap_or(0o666))?;
    if let Some(mode) = mode {
        let _ = zacosh_kernel::domain::permission::world().set_mode(
            &super::unix::identity(context),
            &path,
            mode,
        );
    }
    Ok(())
}

fn make_fifos(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    if parsed.operands.is_empty() {
        return Ok(context.usage_error(format_args!("missing operand")));
    }
    let mode = match wanted(context, &parsed) {
        Ok(mode) => mode,
        Err(status) => return Ok(status),
    };
    let mut status = ExitStatus::SUCCESS;
    for name in &parsed.operands {
        if let Err(error) = make(context, name, mode) {
            context.error(format_args!(
                "cannot create fifo '{name}': {}",
                describe(&error)
            ));
            status = FAILURE;
        }
    }
    Ok(status)
}

/// 장치 번호를 읽는다: `0x`면 16진수, `0`이면 8진수, 아니면 10진수.
fn number(text: &str) -> Option<u64> {
    let (digits, radix) = match text.strip_prefix("0x").or(text.strip_prefix("0X")) {
        Some(digits) => (digits, 16),
        None if text.len() > 1 && text.starts_with('0') => (&text[1..], 8),
        None => (text, 10),
    };
    u64::from_str_radix(digits, radix).ok()
}

fn make_node(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let mode = match wanted(context, &parsed) {
        Ok(mode) => mode,
        Err(status) => return Ok(status),
    };
    let operands = &parsed.operands;
    let fifo = operands.get(1).is_some_and(|kind| kind.starts_with('p'));
    let expected = if fifo { 2 } else { 4 };
    if operands.len() < expected {
        let Some(last) = operands.last() else {
            return Ok(context.usage_error(format_args!("missing operand")));
        };
        let more = if operands.len() == 2 {
            "\nSpecial files require major and minor device numbers."
        } else {
            ""
        };
        return Ok(context.usage_error(format_args!("missing operand after '{last}'{more}")));
    }
    if let Some(extra) = operands.get(expected) {
        let more = if fifo && operands.len() == 4 {
            "\nFifos do not have major and minor device numbers."
        } else {
            ""
        };
        return Ok(context.usage_error(format_args!("extra operand '{extra}'{more}")));
    }
    let name = &operands[0];
    let made = if fifo {
        make(context, name, mode)
    } else {
        if !operands[1].starts_with(['b', 'c', 'u']) {
            return Ok(context.usage_error(format_args!("invalid device type '{}'", operands[1])));
        }
        for (what, text) in [("major", &operands[2]), ("minor", &operands[3])] {
            if number(text).is_none() {
                context.error(format_args!("invalid {what} device number '{text}'"));
                return Ok(FAILURE);
            }
        }
        // Linux에서도 `root`만 만든다. Windows에는 그런 파일이 없다.
        Err(zacosh_kernel::domain::permission::Refusal::NotPermitted.into())
    };
    if let Err(error) = made {
        context.error(format_args!("{name}: {}", describe(&error)));
        return Ok(FAILURE);
    }
    Ok(ExitStatus::SUCCESS)
}
