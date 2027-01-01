//! `[[ ]]` 식의 평가. 파일 검사와 비교 연산은 `test`와 `[`도 함께 쓴다.
//!
//! Windows에 맞춘 점:
//! - `-r`은 파일이 있으면 참이다. `-w`는 읽기 전용 속성이 꺼져 있으면 참이다.
//! - `-x`는 디렉터리이거나, 확장자가 `PATHEXT`에 있거나 `.sh`이거나, `#!`로 시작하는 파일이면 참이다.
//! - 유닉스 전용 속성 검사(`-b -p -S -g -u -k`)는 늘 거짓이다.
//! - `-ef`는 두 경로를 절대 경로로 바꿔 대소문자 구분 없이 비교한다.

use zacosh_kernel::domain::descriptor::{self, Opened};
use zacosh_kernel::domain::links;
use zacosh_kernel::domain::pattern::Pattern;
use zacosh_kernel::domain::permission::{self, Wish};
use zacosh_kernel::domain::regex::Regex;

use zacosh_syntax::domain::ast::ConditionalExpression;

use crate::application::context::print_error;
use crate::application::expansion::{Expander, ExpansionError};
use crate::domain::model::ShellState;
use crate::domain::port::{FileInfo, FileSystem, Special};
use crate::domain::service::arithmetic;
use crate::domain::service::command_search::DEFAULT_PATHEXT;
use crate::domain::service::path;

pub fn evaluate(
    expander: &mut Expander<'_>,
    expression: &ConditionalExpression,
    trace: Option<&str>,
) -> Result<bool, ExpansionError> {
    evaluate_part(expander, expression, trace, "")
}

/// `trace`가 있으면 `set -x`다: 검사 하나하나를 그 앞머리와 함께 표준 오류에 보여 준다.
/// `negation`은 이 식 앞에 붙은 `! `다.
fn evaluate_part(
    expander: &mut Expander<'_>,
    expression: &ConditionalExpression,
    trace: Option<&str>,
    negation: &str,
) -> Result<bool, ExpansionError> {
    let shown = |text: &str| {
        if text.is_empty() {
            "''".to_string()
        } else {
            text.to_string()
        }
    };
    let show = |state: &ShellState, test: String| {
        if let Some(marker) = trace {
            print_error(state, format_args!("{marker}[[ {negation}{test} ]]"));
        }
    };
    Ok(match expression {
        ConditionalExpression::Word(word) => {
            let value = expander.scalar(word)?;
            show(expander.state, format!("-n {}", shown(&value)));
            !value.is_empty()
        }
        ConditionalExpression::Unary { op, operand } => {
            let operand = expander.scalar(operand)?;
            show(expander.state, format!("{op} {}", shown(&operand)));
            unary(op, &operand, expander.state, expander.host.files)
                .ok_or_else(|| ExpansionError::Message(format!("{op}: unary operator expected")))?
        }
        ConditionalExpression::Binary { left, op, right } => {
            let left = expander.scalar(left)?;
            if trace.is_some() {
                let right = expander.scalar(right)?;
                show(
                    expander.state,
                    format!("{} {op} {}", shown(&left), shown(&right)),
                );
            }
            match op.as_str() {
                // 오른쪽은 패턴이다. 따옴표로 감싼 부분은 글자 그대로 비교한다.
                "==" | "=" | "!=" => {
                    let pattern = Pattern::new(&expander.pattern(right)?);
                    pattern.matches(&expander.state.units(&left)) == (op != "!=")
                }
                "=~" => {
                    // 따옴표 안에서 온 부분은 글자 그대로, 나머지는 정규식이다.
                    let pieces = expander.pattern(right)?;
                    let regex = Regex::new(&pieces).map_err(|error| {
                        let text: String = pieces.iter().map(|piece| piece.text.as_str()).collect();
                        ExpansionError::InvalidRegex(format!(
                            "invalid regular expression `{text}': {error}"
                        ))
                    })?;
                    let regex = if expander.state.options.shopt_enabled("nocasematch") {
                        regex.ignoring_case()
                    } else {
                        regex
                    };
                    // 일치한 전체와 묶음들을 `BASH_REMATCH`에 담는다. 일치하지 않으면 비운다.
                    let captures = regex.captures(&expander.state.units(&left));
                    let literal = captures
                        .iter()
                        .flatten()
                        .map(|group| {
                            let group = group.clone().unwrap_or_default();
                            (None, zacosh_kernel::domain::raw_bytes::joined(group))
                        })
                        .collect();
                    let _ = expander.state.unset("BASH_REMATCH");
                    let _ = expander.state.assign_array("BASH_REMATCH", literal, false);
                    captures.is_some()
                }
                _ => {
                    let right = expander.scalar(right)?;
                    binary(op, &left, &right, expander.state, expander.host.files)?
                }
            }
        }
        ConditionalExpression::Not(inner) => {
            let negation = if negation.is_empty() { "! " } else { "" };
            !evaluate_part(expander, inner, trace, negation)?
        }
        ConditionalExpression::And(left, right) => {
            evaluate_part(expander, left, trace, negation)?
                && evaluate_part(expander, right, trace, negation)?
        }
        ConditionalExpression::Or(left, right) => {
            evaluate_part(expander, left, trace, negation)?
                || evaluate_part(expander, right, trace, negation)?
        }
    })
}

/// 스크립트가 흔히 검사하는 유닉스 장치 경로. Windows에 대응하는 장치가 있다.
fn is_device(operand: &str) -> bool {
    zacosh_kernel::domain::devices::at(operand).is_some() || operand.eq_ignore_ascii_case("NUL")
}

fn info(operand: &str, state: &ShellState, files: &dyn FileSystem) -> Option<FileInfo> {
    if operand.is_empty() {
        return None;
    }
    // `/dev/stdin` 같은 이름은 Linux에서처럼 `/proc/self/fd` 안의 것을 가리킨다.
    let operand = zacosh_kernel::domain::devices::plain(operand);
    let operand = zacosh_kernel::domain::procfs::aliased(&operand);
    let operand = &*operand;
    files
        .info(&path::resolve(state.directory(), operand))
        .filter(|info| info.is_directory || !names_directory(operand))
}

/// 링크가 가리키는 것을 보는 검사인가.
fn is_about_a_file(op: &str) -> bool {
    !matches!(op, "-L" | "-h" | "-z" | "-n" | "-t" | "-v" | "-o" | "-R")
}

/// 링크를 거쳐 `/dev`나 `/proc` 안에 이르는 이름이면 거기서의 이름.
fn beyond(operand: &str, state: &ShellState) -> Option<String> {
    if operand.is_empty() {
        return None;
    }
    let whole = path::resolve(state.directory(), operand);
    let there = links::beyond(&whole, true)?;
    Some(if names_directory(operand) {
        there + "/"
    } else {
        there
    })
}

/// 쉘의 fd를 가리키는 이름(`/dev/stdin`, `/dev/fd/3`)이면 그 번호.
pub(crate) fn descriptor_named(operand: &str, state: &ShellState) -> Option<u32> {
    // 거의 모든 이름은 여기서 돌아간다.
    if !operand.starts_with(['/', '.']) && !state.directory().starts_with("/dev") {
        return None;
    }
    descriptor::number(&path::resolve(state.directory(), operand), true)
}

/// 쉘의 fd를 가리키는 이름이고 그 fd가 파일이나 장치면 그것의 이름.
fn opened_name(operand: &str, state: &ShellState) -> Option<String> {
    let stream = state
        .descriptors
        .get(descriptor_named(operand, state)?)?
        .opened();
    stream.name().map(str::to_string)
}

/// 이름이 없는 fd(파이프, 지운 파일, 열려 있지 않은 번호)를 파일로 본 검사.
fn descriptor_test(op: &str, number: u32, state: &ShellState) -> bool {
    let opened = state.descriptors.get(number).map(|stream| stream.opened());
    match op {
        "-e" | "-a" | "-r" | "-w" | "-O" | "-G" => opened.is_some(),
        "-f" => matches!(opened, Some(Opened::Nameless(_))),
        "-s" => matches!(opened, Some(Opened::Nameless(size)) if size > 0),
        "-p" => matches!(opened, Some(Opened::Pipe(_))),
        _ => false,
    }
}

/// 끝에 `/`나 `/.`을 붙여 적은 이름은 디렉터리여야 하고, 링크면 가리키는 것이다. `.`과 `..`도 늘 디렉터리다.
fn names_directory(operand: &str) -> bool {
    let last = operand.rsplit(['/', '\\']).next();
    matches!(last, Some("" | "." | "..")) && !operand.is_empty()
}

/// 단항 검사. 모르는 연산자면 `None`.
pub fn unary(op: &str, operand: &str, state: &ShellState, files: &dyn FileSystem) -> Option<bool> {
    if let Some(number) = is_about_a_file(op)
        .then(|| descriptor_named(operand, state))
        .flatten()
        && opened_name(operand, state).is_none()
    {
        return Some(descriptor_test(op, number, state));
    }
    let there = is_about_a_file(op)
        .then(|| {
            // 장치로 가는 진짜 링크는 장치인지 물을 때만 찾는다. 파일마다 묻기에는 비싸다.
            if matches!(op, "-c" | "-b") {
                links::adopt(&path::resolve(state.directory(), operand));
            }
            opened_name(operand, state).or_else(|| beyond(operand, state))
        })
        .flatten();
    let operand = there.as_deref().unwrap_or(operand);
    let info = || info(operand, state, files);
    let facts = || {
        info()?;
        permission::world().facts(&path::resolve(state.directory(), operand))
    };
    let may = |wish: Wish| {
        permission::world()
            .access(
                &state.identity(),
                &path::resolve(state.directory(), operand),
                wish,
            )
            .is_ok()
    };
    Some(match op {
        "-z" => operand.is_empty(),
        "-n" => !operand.is_empty(),
        "-e" | "-a" => is_device(operand) || info().is_some(),
        "-f" => info().is_some_and(|info| !info.is_directory && !info.is_special),
        "-d" => info().is_some_and(|info| info.is_directory),
        "-s" => info().is_some_and(|info| info.is_directory || info.size > 0),
        "-L" | "-h" => {
            !operand.is_empty()
                && !names_directory(operand)
                && files.is_link(&path::resolve(state.directory(), operand))
        }
        "-r" => is_device(operand) || (info().is_some() && may(Wish::Read)),
        "-w" => is_device(operand) || (info().is_some() && may(Wish::Write)),
        // 권한이 파일에 적혀 있으면 그 비트로 답한다.
        "-x" if facts().is_some_and(|facts| facts.exact) => may(Wish::Execute),
        "-x" => info().is_some_and(|info| {
            info.is_directory || {
                let file = path::resolve(state.directory(), operand);
                let extension = path::extension(&file);
                let pathext = state.get("PATHEXT").unwrap_or(DEFAULT_PATHEXT);
                extension == ".sh"
                    // 확장자 없이 적은 실행 파일 (`/usr/bin/ls`).
                    || (!files.is_file(&file) && files.is_file(&format!("{file}.exe")))
                    || (!extension.is_empty()
                        && pathext
                            .split(';')
                            .any(|known| known.eq_ignore_ascii_case(&extension)))
                    // 스크립트, Windows 프로그램(확장자 없이 가리킨 도구), Linux 프로그램.
                    || files.read_prefix(&file, 4).is_ok_and(|prefix| {
                        prefix.starts_with(b"#!")
                            || prefix.starts_with(b"MZ")
                            || prefix.starts_with(b"\x7fELF")
                    })
            }
        }),
        "-c" => is_device(operand),
        "-O" => facts().is_some_and(|facts| facts.user == state.user()),
        "-G" => facts().is_some_and(|facts| facts.group == state.identity().group),
        "-u" => facts().is_some_and(|facts| facts.mode & 0o4000 != 0),
        "-g" => facts().is_some_and(|facts| facts.mode & 0o2000 != 0),
        "-k" => facts().is_some_and(|facts| facts.mode & 0o1000 != 0),
        "-p" => files.special(&path::resolve(state.directory(), operand)) == Some(Special::Pipe),
        "-S" => files.special(&path::resolve(state.directory(), operand)) == Some(Special::Socket),
        "-N" | "-b" => false,
        "-t" => operand
            .trim()
            .parse::<u32>()
            .ok()
            .and_then(|fd| state.descriptors.get(fd))
            .is_some_and(|stream| stream.is_terminal()),
        "-v" => match operand.parse::<usize>() {
            Ok(0) => true,
            Ok(number) => number <= state.positional.len(),
            Err(_) => match operand.split_once('[') {
                // `-v 배열[첨자]`: 그 원소가 있는가. `[@]`는 원소가 하나라도 있는가.
                Some((name, rest)) if rest.ends_with(']') => match &rest[..rest.len() - 1] {
                    "@" | "*" => !state.elements(name).is_empty(),
                    key if state.is_associative(name) || key.parse::<i64>().is_ok() => {
                        state.element_at(name, key).is_some()
                    }
                    // 첨자가 산술식이면 계산해야 한다. 식이 변수를 바꿔도 여기서는 버린다.
                    key => state.clone().element(name, key).ok().flatten().is_some(),
                },
                _ => state.get(operand).is_some(),
            },
        },
        "-o" => state.options.enabled(operand),
        "-R" => state
            .variable(operand)
            .is_some_and(|variable| variable.nameref && !variable.unset),
        _ => return None,
    })
}

/// 이항 검사 (`==`, `!=`, `=~` 제외).
pub fn binary(
    op: &str,
    left: &str,
    right: &str,
    state: &mut ShellState,
    files: &dyn FileSystem,
) -> Result<bool, ExpansionError> {
    let number = |text: &str, state: &mut ShellState| {
        arithmetic::evaluate(text, state)
            .map_err(|error| ExpansionError::Message(error.to_string()))
    };
    Ok(match op {
        "<" => left < right,
        ">" => left > right,
        "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge" => {
            let (left, right) = (number(left, state)?, number(right, state)?);
            match op {
                "-eq" => left == right,
                "-ne" => left != right,
                "-lt" => left < right,
                "-le" => left <= right,
                "-gt" => left > right,
                _ => left >= right,
            }
        }
        "-nt" | "-ot" => {
            let modified = |operand: &str| {
                let name = opened_name(operand, state);
                info(name.as_deref().unwrap_or(operand), state, files).map(|info| info.modified)
            };
            let (newer, older) = if op == "-nt" {
                (modified(left), modified(right))
            } else {
                (modified(right), modified(left))
            };
            // 한쪽만 있으면 있는 쪽이 새 것이다.
            match (newer, older) {
                (Some(newer), Some(older)) => newer > older,
                (Some(_), None) => true,
                _ => false,
            }
        }
        "-ef" => {
            let resolve = |operand: &str| path::resolve(state.directory(), operand);
            let (first, second) = (opened_name(left, state), opened_name(right, state));
            let left = first.as_deref().unwrap_or(left);
            let right = second.as_deref().unwrap_or(right);
            info(left, state, files).is_some()
                && info(right, state, files).is_some()
                && (resolve(left) == resolve(right)
                    || files.same_file(&resolve(left), &resolve(right)))
        }
        _ => {
            return Err(ExpansionError::Message(format!(
                "{op}: binary operator expected"
            )));
        }
    })
}
