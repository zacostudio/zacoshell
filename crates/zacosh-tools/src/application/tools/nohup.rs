//! `nohup`: 명령을 SIGHUP을 무시하게 해서 실행한다. 터미널을 닫아도 그 명령은 계속 돈다.

use std::io;

use zacosh_kernel::domain::ExitStatus;

use crate::application::{Tool, ToolContext};
use crate::domain::options::Mode;

pub(crate) const TOOL: Tool = Tool {
    name: "nohup",
    run,
    help: "\
Usage: nohup COMMAND [ARG]...
  or:  nohup OPTION
Run COMMAND, ignoring hangup signals.

      --help     display this help and exit
      --version  output version information and exit

If standard input is a terminal, redirect it from an unreadable file.
If standard output is a terminal, append output to 'nohup.out' if possible,
'$HOME/nohup.out' otherwise.
If standard error is a terminal, redirect it to standard output.
To save output to FILE, use 'nohup COMMAND > FILE'.
",
    usage_status: 125,
};

/// 쉘이 할 일. 신호를 무시하게 하는 것도, 입출력이 터미널인지 보고 돌리는 것도 쉘이 안다.
/// 명령과 인자는 위치 인자 자리에 따옴표로 싸서 붙인다.
const SCRIPT: &str = r#"trap '' HUP
zacosh_nohup_in=
[ -t 0 ] && zacosh_nohup_in='ignoring input'
if [ -t 1 ]; then
  zacosh_nohup_out=nohup.out
  if ! { : >> "$zacosh_nohup_out"; } 2> /dev/null; then
    echo "nohup: failed to open 'nohup.out': Permission denied" >&2
    [ -n "${HOME:-}" ] || exit 125
    zacosh_nohup_out=$HOME/nohup.out
    if ! { : >> "$zacosh_nohup_out"; } 2> /dev/null; then
      echo "nohup: failed to open '$zacosh_nohup_out': Permission denied" >&2
      exit 125
    fi
  fi
  echo "nohup: ${zacosh_nohup_in:+$zacosh_nohup_in and }appending output to '$zacosh_nohup_out'" >&2
  if [ -t 2 ]; then exec >> "$zacosh_nohup_out" 2>&1; else exec >> "$zacosh_nohup_out"; fi
elif [ -t 2 ]; then
  echo "nohup: ${zacosh_nohup_in:+$zacosh_nohup_in and }redirecting stderr to stdout" >&2
  exec 2>&1
elif [ -n "$zacosh_nohup_in" ]; then
  echo "nohup: $zacosh_nohup_in" >&2
fi
[ -n "$zacosh_nohup_in" ] && exec < /dev/null
unset zacosh_nohup_in zacosh_nohup_out
"#;

/// Linux의 `/usr/bin`에 프로그램으로도 있는 쉘의 내장 명령.
const WITHIN: &[&str] = &[
    "echo", "printf", "test", "[", "true", "false", "pwd", "kill",
];

/// 쉘이 글자 그대로 읽게 작은따옴표로 싼다.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(&[], arguments, Mode::STOP_AT_OPERAND)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let Some(command) = parsed.operands.first() else {
        return Ok(context.usage_error(format_args!("missing operand")));
    };
    let words: Vec<String> = parsed.operands.iter().map(|word| quoted(word)).collect();
    // 함수, 별칭, 쉘의 내장 명령이 아니라 프로그램을 실행한다. 없으면 GNU처럼 127이다. Linux에서는 프로그램으로도 있지만
    // 여기서는 쉘에만 있는 것은 쉘의 것을 쓴다.
    let found = if WITHIN.contains(&command.as_str()) {
        ":"
    } else {
        "false"
    };
    let text = format!(
        "{SCRIPT}{found} || [ -n \"$(type -P -- {name} 2> /dev/null)\" ] || {{ echo \"nohup: failed to run command \"{shown}\": No such file or directory\" >&2; exit 127; }}\ncommand -- {words}\n",
        name = words[0],
        shown = quoted(&format!("'{command}'")),
        words = words.join(" "),
    );
    context.stdout.flush()?;
    match context.run_shell(&text, None, false)? {
        Some((status, _)) => Ok(status),
        None => {
            context.error(format_args!(
                "failed to run command '{command}': No such file or directory"
            ));
            Ok(ExitStatus::new(127))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_quoted_for_the_shell() {
        assert_eq!(quoted("a b"), "'a b'");
        assert_eq!(quoted("it's"), "'it'\\''s'");
        assert_eq!(quoted("$(rm -rf x)"), "'$(rm -rf x)'");
    }
}
