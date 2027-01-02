//! `md5sum`, `sha1sum`, `sha224sum`, `sha256sum`, `sha384sum`, `sha512sum`: 파일의 해시를 적거나 적어 둔 해시와 견준다.

use std::io::{self, Read};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use super::text;
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::digest::{Algorithm, Digest};
use crate::domain::options::{Mode, Spec};

macro_rules! help {
    ($name:literal, $algorithm:literal, $bits:literal) => {
        concat!(
            "Usage: ",
            $name,
            " [OPTION]... [FILE]...
Print or check ",
            $algorithm,
            " (",
            $bits,
            "-bit) checksums.

With no FILE, or when FILE is -, read standard input.

  -b, --binary          read in binary mode
  -c, --check           read checksums from the FILEs and check them
      --tag             create a BSD-style checksum
  -t, --text            read in text mode (default)
  -z, --zero            end each output line with NUL, not newline,
                          and disable file name escaping

The following five options are useful only when verifying checksums:
      --ignore-missing  don't fail or report status for missing files
      --quiet           don't print OK for each successfully verified file
      --status          don't output anything, status code shows success
      --strict          exit non-zero for improperly formatted checksum lines
  -w, --warn            warn about improperly formatted checksum lines

      --help        display this help and exit
      --version     output version information and exit

The sums are computed as described in the standard for the algorithm.
When checking, the input should be a former output of this program.
The default mode is to print a line with: checksum, a space,
a character indicating input mode ('*' for binary, ' ' for text
or where binary is insignificant), and name for each FILE.
"
        )
    };
}

pub(crate) const MD5SUM: Tool = Tool {
    name: "md5sum",
    run: md5,
    help: help!("md5sum", "MD5", "128"),
    usage_status: 1,
};

pub(crate) const SHA1SUM: Tool = Tool {
    name: "sha1sum",
    run: sha1,
    help: help!("sha1sum", "SHA1", "160"),
    usage_status: 1,
};

pub(crate) const SHA224SUM: Tool = Tool {
    name: "sha224sum",
    run: sha224,
    help: help!("sha224sum", "SHA224", "224"),
    usage_status: 1,
};

pub(crate) const SHA256SUM: Tool = Tool {
    name: "sha256sum",
    run: sha256,
    help: help!("sha256sum", "SHA256", "256"),
    usage_status: 1,
};

pub(crate) const SHA384SUM: Tool = Tool {
    name: "sha384sum",
    run: sha384,
    help: help!("sha384sum", "SHA384", "384"),
    usage_status: 1,
};

pub(crate) const SHA512SUM: Tool = Tool {
    name: "sha512sum",
    run: sha512,
    help: help!("sha512sum", "SHA512", "512"),
    usage_status: 1,
};

fn md5(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    run(context, arguments, Algorithm::Md5)
}

fn sha1(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    run(context, arguments, Algorithm::Sha1)
}

fn sha224(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    run(context, arguments, Algorithm::Sha224)
}

fn sha256(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    run(context, arguments, Algorithm::Sha256)
}

fn sha384(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    run(context, arguments, Algorithm::Sha384)
}

fn sha512(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    run(context, arguments, Algorithm::Sha512)
}

const SPECS: &[Spec] = &[
    Spec::new("b", "binary"),
    Spec::new("c", "check"),
    Spec::long("tag"),
    Spec::new("t", "text"),
    Spec::new("z", "zero"),
    Spec::long("ignore-missing"),
    Spec::long("quiet"),
    Spec::long("status"),
    Spec::long("strict"),
    Spec::new("w", "warn"),
];

/// 입력 하나의 해시. `-`는 표준 입력이다.
fn hash(context: &mut ToolContext<'_>, name: &str, algorithm: Algorithm) -> io::Result<String> {
    let mut file = if context.is_standard_input(name) {
        None
    } else {
        Some(text::open(context, name)?)
    };
    let reader: &mut dyn Read = match &mut file {
        Some(file) => file,
        None => &mut *context.stdin,
    };
    let mut digest = Digest::new(algorithm);
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return Ok(digest.finish()),
            Ok(count) => digest.update(&buffer[..count]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

/// 줄바꿈이나 역슬래시가 든 이름은 풀어 적고 줄 앞에 `\`를 붙인다.
fn escaped(name: &str) -> Option<String> {
    if !name.contains(['\\', '\n', '\r']) {
        return None;
    }
    Some(
        name.replace('\\', "\\\\")
            .replace('\n', "\\n")
            .replace('\r', "\\r"),
    )
}

fn unescaped(name: &str) -> Option<String> {
    let mut out = String::with_capacity(name.len());
    let mut chars = name.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next()? {
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            '\\' => out.push('\\'),
            _ => return None,
        }
    }
    Some(out)
}

/// 오류 메시지에 적는 이름. 제어 문자가 들었으면 쉘이 읽는 꼴로 적는다 (`'a'$'\n''b'`).
fn shown(name: &str) -> String {
    if !name.chars().any(char::is_control) {
        return name.to_string();
    }
    let mut out = String::new();
    let mut plain = String::new();
    for c in name.chars() {
        if c.is_control() {
            if !plain.is_empty() {
                out.push_str(&format!("'{plain}'"));
                plain.clear();
            }
            let escape = match c {
                '\n' => "\\n".to_string(),
                '\r' => "\\r".to_string(),
                '\t' => "\\t".to_string(),
                other => format!("\\{:03o}", other as u32),
            };
            out.push_str(&format!("$'{escape}'"));
        } else {
            plain.push(c);
        }
    }
    if !plain.is_empty() {
        out.push_str(&format!("'{plain}'"));
    }
    out
}

/// 적어 둔 줄 하나에서 해시와 파일 이름을 꺼낸다.
fn split(line: &str, algorithm: Algorithm) -> Option<(String, String)> {
    let (line, escaped) = match line.strip_prefix('\\') {
        Some(rest) => (rest, true),
        None => (line, false),
    };
    let line = line.trim_start_matches([' ', '\t']);
    let length = algorithm.hex_length();
    let is_hex = |text: &str| text.len() == length && text.bytes().all(|b| b.is_ascii_hexdigit());
    // BSD 꼴: `MD5 (이름) = 해시`.
    let (digest, name) = if let Some(rest) = line.strip_prefix(algorithm.name())
        && let Some(rest) = rest.strip_prefix(" (").or(rest.strip_prefix('('))
    {
        let (name, digest) = rest.rsplit_once(") = ")?;
        (digest, name)
    } else {
        let digest = line.get(..length)?;
        let rest = line.get(length..)?;
        let rest = rest.strip_prefix(' ')?;
        // 둘째 글자는 읽는 방식이다. 없으면 이름이 바로 온다.
        let name = rest
            .strip_prefix(' ')
            .or(rest.strip_prefix('*'))
            .unwrap_or(rest);
        (digest, name)
    };
    if !is_hex(digest) || name.is_empty() {
        return None;
    }
    let name = if escaped {
        unescaped(name)?
    } else {
        name.to_string()
    };
    Some((digest.to_ascii_lowercase(), name))
}

struct Check {
    ignore_missing: bool,
    quiet: bool,
    status: bool,
    strict: bool,
    warn: bool,
}

fn plural(count: usize, one: &str, many: &str) -> String {
    if count == 1 {
        format!("{count} {one}")
    } else {
        format!("{count} {many}")
    }
}

/// 해시를 적어 둔 파일 하나를 읽어 견준다. 모두 맞았으면 참이다.
fn check(
    context: &mut ToolContext<'_>,
    list: &str,
    algorithm: Algorithm,
    options: &Check,
) -> io::Result<bool> {
    let bytes = match text::read_all(context, list) {
        Ok(bytes) => bytes,
        Err(error) => {
            context.error(format_args!("{list}: {}", describe(&error)));
            return Ok(false);
        }
    };
    let list_name = if list == "-" { "standard input" } else { list };
    let content = String::from_utf8_lossy(&bytes);
    let (mut improper, mut unreadable, mut mismatched, mut proper, mut matched) = (0, 0, 0, 0, 0);
    for (number, line) in content.lines().enumerate() {
        context.check()?;
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.starts_with('#') {
            continue;
        }
        let Some((expected, name)) = split(line, algorithm) else {
            improper += 1;
            if options.warn {
                context.error(format_args!(
                    "{list_name}: {}: improperly formatted {} checksum line",
                    number + 1,
                    algorithm.name()
                ));
            }
            continue;
        };
        proper += 1;
        let printed = match escaped(&name) {
            Some(escaped) => format!("\\{escaped}"),
            None => name.clone(),
        };
        match hash(context, &name, algorithm) {
            Ok(actual) if actual == expected => {
                matched += 1;
                if !options.quiet && !options.status {
                    writeln!(context.stdout, "{printed}: OK")?;
                }
            }
            Ok(_) => {
                mismatched += 1;
                if !options.status {
                    writeln!(context.stdout, "{printed}: FAILED")?;
                }
            }
            Err(error) if error.to_string() == "Interrupted" => return Err(error),
            Err(error) => {
                if options.ignore_missing && error.kind() == io::ErrorKind::NotFound {
                    continue;
                }
                unreadable += 1;
                context.stdout.flush()?;
                context.error(format_args!("{}: {}", shown(&name), describe(&error)));
                if !options.status {
                    writeln!(context.stdout, "{printed}: FAILED open or read")?;
                }
            }
        }
    }
    context.stdout.flush()?;
    if proper == 0 {
        context.error(format_args!(
            "{list_name}: no properly formatted {} checksum lines found",
            algorithm.name()
        ));
        return Ok(false);
    }
    if !options.status {
        if improper > 0 {
            context.error(format_args!(
                "WARNING: {}",
                plural(
                    improper,
                    "line is improperly formatted",
                    "lines are improperly formatted"
                )
            ));
        }
        if unreadable > 0 {
            context.error(format_args!(
                "WARNING: {}",
                plural(
                    unreadable,
                    "listed file could not be read",
                    "listed files could not be read"
                )
            ));
        }
        if mismatched > 0 {
            context.error(format_args!(
                "WARNING: {}",
                plural(
                    mismatched,
                    "computed checksum did NOT match",
                    "computed checksums did NOT match"
                )
            ));
        }
        if options.ignore_missing && matched == 0 && mismatched == 0 && unreadable == 0 {
            context.error(format_args!("{list_name}: no file was verified"));
        }
    }
    Ok(unreadable == 0
        && mismatched == 0
        && (!options.strict || improper == 0)
        && (!options.ignore_missing || matched > 0))
}

fn run(
    context: &mut ToolContext<'_>,
    arguments: &[String],
    algorithm: Algorithm,
) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let checking = parsed.has("check");
    // 마지막에 준 것이 이긴다.
    let binary = parsed
        .options
        .iter()
        .rev()
        .find(|(key, _)| matches!(*key, "binary" | "text"))
        .is_some_and(|(key, _)| *key == "binary");
    let (tag, zero) = (parsed.has("tag"), parsed.has("zero"));
    if checking {
        if tag {
            return Ok(context.usage_error(format_args!(
                "the --tag option is meaningless when verifying checksums"
            )));
        }
        if parsed.has("binary") || parsed.has("text") {
            return Ok(context.usage_error(format_args!(
                "the --binary and --text options are meaningless when verifying checksums"
            )));
        }
        if zero {
            return Ok(context.usage_error(format_args!(
                "the --zero option is not supported when verifying checksums"
            )));
        }
    } else {
        for option in ["ignore-missing", "status", "warn", "quiet", "strict"] {
            if parsed.has(option) {
                return Ok(context.usage_error(format_args!(
                    "the --{option} option is meaningful only when verifying checksums"
                )));
            }
        }
    }
    let names = text::inputs(&parsed.operands);
    let mut status = ExitStatus::SUCCESS;
    if checking {
        let options = Check {
            ignore_missing: parsed.has("ignore-missing"),
            quiet: parsed.has("quiet"),
            status: parsed.has("status"),
            strict: parsed.has("strict"),
            warn: parsed.has("warn"),
        };
        for name in &names {
            if !check(context, name, algorithm, &options)? {
                status = FAILURE;
            }
        }
        return Ok(status);
    }
    let end = if zero { '\0' } else { '\n' };
    for name in &names {
        context.check()?;
        let digest = match hash(context, name, algorithm) {
            Ok(digest) => digest,
            Err(error) if error.to_string() == "Interrupted" => return Err(error),
            Err(error) => {
                context.stdout.flush()?;
                context.error(format_args!("{}: {}", shown(name), describe(&error)));
                status = FAILURE;
                continue;
            }
        };
        // `-z`는 이름을 풀어 적지 않는다.
        let escaped = if zero { None } else { escaped(name) };
        let prefix = if escaped.is_some() { "\\" } else { "" };
        let printed = escaped.as_deref().unwrap_or(name);
        if tag {
            write!(
                context.stdout,
                "{prefix}{} ({printed}) = {digest}{end}",
                algorithm.name()
            )?;
        } else {
            let mode = if binary { '*' } else { ' ' };
            write!(context.stdout, "{prefix}{digest} {mode}{printed}{end}")?;
        }
    }
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksum_lines_in_both_styles() {
        let md5 = "d41d8cd98f00b204e9800998ecf8427e";
        let pair = |name: &str| Some((md5.to_string(), name.to_string()));
        assert_eq!(split(&format!("{md5}  file"), Algorithm::Md5), pair("file"));
        assert_eq!(split(&format!("{md5} *file"), Algorithm::Md5), pair("file"));
        assert_eq!(split(&format!("{md5} file"), Algorithm::Md5), pair("file"));
        assert_eq!(
            split(&format!("{}  file", md5.to_uppercase()), Algorithm::Md5),
            pair("file")
        );
        assert_eq!(
            split(&format!("MD5 (a (b) c) = {md5}"), Algorithm::Md5),
            pair("a (b) c")
        );
        assert_eq!(
            split(&format!("\\{md5}  a\\nb\\\\c"), Algorithm::Md5),
            pair("a\nb\\c")
        );
        assert_eq!(split(&format!("{md5}  file"), Algorithm::Sha1), None);
        assert_eq!(split("bad line", Algorithm::Md5), None);
        assert_eq!(split(md5, Algorithm::Md5), None);
    }

    #[test]
    fn names_are_escaped_and_shown() {
        assert_eq!(escaped("plain"), None);
        assert_eq!(escaped("a\nb\\c").as_deref(), Some("a\\nb\\\\c"));
        assert_eq!(shown("a\nb"), "'a'$'\\n''b'");
        assert_eq!(shown("we ird"), "we ird");
    }
}
