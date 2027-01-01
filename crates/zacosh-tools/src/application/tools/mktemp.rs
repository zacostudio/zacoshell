//! `mktemp`: 겹치지 않는 이름의 임시 파일이나 디렉터리를 만든다.

use std::io;
use std::time::UNIX_EPOCH;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::port::Create;

pub(crate) const TOOL: Tool = Tool {
    name: "mktemp",
    run,
    help: "\
Usage: mktemp [OPTION]... [TEMPLATE]
Create a temporary file or directory, safely, and print its name.
TEMPLATE must contain at least 3 consecutive 'X's in last component.
If TEMPLATE is not specified, use tmp.XXXXXXXXXX, and --tmpdir is implied.
Files are created u+rw, and directories u+rwx, minus umask restrictions.

  -d, --directory     create a directory, not a file
  -u, --dry-run       do not create anything; merely print a name (unsafe)
  -q, --quiet         suppress diagnostics about file/dir-creation failure
      --suffix=SUFF   append SUFF to TEMPLATE; SUFF must not contain a slash.
                        This option is implied if TEMPLATE does not end in X
  -p DIR, --tmpdir[=DIR]  interpret TEMPLATE relative to DIR; if DIR is not
                        specified, use $TMPDIR if set, else /tmp.  With
                        this option, TEMPLATE must not be an absolute name;
                        unlike with -t, TEMPLATE may contain slashes, but
                        mktemp creates only the final component
  -t                  interpret TEMPLATE as a single file name component,
                        relative to a directory: $TMPDIR, if set; else the
                        directory specified via -p; else /tmp [deprecated]
      --help        display this help and exit
      --version     output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("d", "directory"),
    Spec::new("u", "dry-run"),
    Spec::new("q", "quiet"),
    Spec::long("suffix").value(),
    Spec::short("p").value(),
    Spec::long("tmpdir").optional(),
    Spec::short("t"),
    Spec::short("V"),
];

const LETTERS: &[u8; 62] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

/// 이름에 쓸 난수. 이름이 겹치면 새로 만들기가 실패하므로, 맞히기 어렵기만 하면 된다.
struct Random(u64);

impl Random {
    fn new(context: &ToolContext<'_>) -> Self {
        let nanos = context
            .clock
            .now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos() as u64);
        // 시각에 프로세스 번호와 스택의 자리(실행마다 다르다)를 섞는다.
        let marker = 0u8;
        let address = std::ptr::from_ref(&marker) as u64;
        let seed = nanos
            ^ u64::from(std::process::id()).rotate_left(32)
            ^ address.rotate_left(17)
            ^ 0x9e37_79b9_7f4a_7c15;
        Self(seed.max(1))
    }

    fn next(&mut self) -> u64 {
        // splitmix64.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    if parsed.operands.len() > 1 {
        return Ok(context.usage_error(format_args!("too many templates")));
    }
    let directory = parsed.has("directory");
    let dry_run = parsed.has("dry-run");
    let quiet = parsed.has("quiet");
    let deprecated = parsed.has("t");
    let mut use_directory = parsed.has("p") || parsed.has("tmpdir");
    // `-p DIR`와 `--tmpdir=DIR` 가운데 뒤에 준 것.
    let given_directory = parsed
        .options
        .iter()
        .rev()
        .find(|(key, value)| matches!(*key, "p" | "tmpdir") && value.is_some())
        .and_then(|(_, value)| value.clone());
    let template = match parsed.operands.first() {
        Some(template) => template.clone(),
        None => {
            use_directory = true;
            "tmp.XXXXXXXXXX".to_string()
        }
    };
    // 접미사: 준 것이 없으면 마지막 `X` 뒤의 글이다.
    let (stem, suffix) = match parsed.value("suffix") {
        Some(suffix) => {
            if !template.ends_with('X') {
                context.error(format_args!(
                    "with --suffix, template '{template}' must end in X"
                ));
                return Ok(FAILURE);
            }
            (template.clone(), suffix.to_string())
        }
        None => match template.rfind('X') {
            Some(last) => (
                template[..=last].to_string(),
                template[last + 1..].to_string(),
            ),
            None => (template.clone(), String::new()),
        },
    };
    if suffix.contains('/') {
        context.error(format_args!(
            "invalid suffix '{suffix}', contains directory separator"
        ));
        return Ok(FAILURE);
    }
    let count = stem.bytes().rev().take_while(|byte| *byte == b'X').count();
    if count < 3 {
        context.error(format_args!("too few X's in template '{template}'"));
        return Ok(FAILURE);
    }
    let environment = context.variable("TMPDIR").filter(|value| !value.is_empty());
    let base = if deprecated {
        if template.contains('/') {
            context.error(format_args!(
                "invalid template, '{template}', contains directory separator"
            ));
            return Ok(FAILURE);
        }
        Some(
            environment
                .map(str::to_string)
                .or(given_directory)
                .unwrap_or_else(|| "/tmp".to_string()),
        )
    } else if use_directory {
        if template.starts_with('/') {
            context.error(format_args!(
                "invalid template, '{template}'; with --tmpdir, it may not be absolute"
            ));
            return Ok(FAILURE);
        }
        Some(
            given_directory
                .or(environment.map(str::to_string))
                .unwrap_or_else(|| "/tmp".to_string()),
        )
    } else {
        None
    };
    let prefix = &stem[..stem.len() - count];
    let shown_template = match &base {
        Some(base) => format!("{}/{template}", base.trim_end_matches('/')),
        None => template.clone(),
    };
    let mut random = Random::new(context);
    let mut last_error = None;
    // 이름이 겹치면 다른 이름으로 다시 해 본다.
    for _ in 0..1000 {
        let mut name = String::with_capacity(template.len());
        name.push_str(prefix);
        for _ in 0..count {
            name.push(char::from(LETTERS[(random.next() % 62) as usize]));
        }
        name.push_str(&suffix);
        let path = match &base {
            Some(base) => format!("{}/{name}", base.trim_end_matches('/')),
            None => name,
        };
        let resolved = context.resolve(&path);
        let result = if dry_run {
            match context.files.link_metadata(&resolved) {
                Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
                Err(_) => Ok(()),
            }
        } else if directory {
            context.files.create_directory_mode(&resolved, 0o700)
        } else {
            // 없을 때만 만든다. 이미 있는 이름(남이 미리 놓아 둔 링크도)에는 쓰지 않는다.
            context
                .files
                .create_mode(&resolved, Create::New, 0o600)
                .map(drop)
        };
        match result {
            Ok(()) => {
                // 임시 파일은 만든 사람만 본다 (`0600`, 디렉터리는 `0700`).
                if !dry_run {
                    let mode = if directory { 0o700 } else { 0o600 };
                    let _ = zacosh_kernel::domain::permission::world().set_mode(
                        &super::unix::identity(context),
                        &resolved,
                        mode,
                    );
                }
                writeln!(context.stdout, "{path}")?;
                return Ok(ExitStatus::SUCCESS);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => last_error = Some(error),
            Err(error) => {
                last_error = Some(error);
                break;
            }
        }
    }
    if !quiet && let Some(error) = last_error {
        let kind = if directory { "directory" } else { "file" };
        context.error(format_args!(
            "failed to create {kind} via template '{shown_template}': {}",
            describe(&error)
        ));
    }
    Ok(FAILURE)
}
