//! 스크립트 기반 테스트 러너.
//!
//! `.spec` 파일 하나에 여러 사례를 적는다. 형식:
//!
//! ```text
//! # 파일 설명 (첫 사례 앞에서는 빈 줄과 # 줄만 허용)
//! === 사례 이름
//! --- script
//! echo hello
//! --- stdout
//! hello
//! --- stderr
//! --- exit
//! 0
//! ```
//!
//! - `script`는 필수다. `stdout`과 `stderr`를 생략하면 빈 출력을, `exit`를 생략하면 0을 기대한다.
//! - 구역 본문의 각 줄은 줄 끝 `\n`과 함께 그대로 비교한다. 파일의 CRLF는 LF로 읽는다.
//! - 다음 `===` 줄이나 파일 끝 바로 앞의 빈 줄은 사례 구분용이므로 본문에서 뺀다.
//!   빈 줄로 끝나는 출력을 기대하려면 그 구역 뒤에 다른 구역(`--- exit` 등)을 둔다.
//! - `=== ` 또는 `--- `로 시작하는 줄은 본문에 쓸 수 없다.

use std::fmt;

/// 사례 하나: 스크립트와 기대 결과.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecCase {
    pub name: String,
    /// `===` 줄의 1부터 세는 줄 번호.
    pub line: usize,
    pub script: String,
    pub stdout: String,
    pub stderr: String,
    pub exit: u8,
}

/// 스크립트를 실제로 실행한 결과.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub stdout: String,
    pub stderr: String,
    pub exit: u8,
}

/// `.spec` 파일 형식 오류.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ParseError {}

const SECTIONS: [&str; 4] = ["script", "stdout", "stderr", "exit"];

struct CaseBuilder {
    name: String,
    line: usize,
    /// `SECTIONS`와 같은 순서. 구역이 나오면 `Some`이 된다.
    bodies: [Option<Vec<String>>; 4],
    current: Option<usize>,
}

impl CaseBuilder {
    fn finish(mut self) -> Result<SpecCase, ParseError> {
        // 사례 끝의 빈 줄은 구분용이다.
        if let Some(body) = self.current.and_then(|i| self.bodies[i].as_mut()) {
            while body.last().is_some_and(|l| l.is_empty()) {
                body.pop();
            }
        }
        let error = |message: String| ParseError {
            line: self.line,
            message,
        };
        let text = |body: &Option<Vec<String>>| -> String {
            body.iter().flatten().map(|l| format!("{l}\n")).collect()
        };
        if self.bodies[0].is_none() {
            return Err(error(format!(
                "case `{}` has no `--- script` section",
                self.name
            )));
        }
        let exit = match &self.bodies[3] {
            None => 0,
            Some(lines) => {
                let values: Vec<&str> = lines
                    .iter()
                    .map(|l| l.trim())
                    .filter(|l| !l.is_empty())
                    .collect();
                match values.as_slice() {
                    [value] => value.parse::<u8>().map_err(|_| {
                        error(format!(
                            "exit status `{value}` is not a number from 0 to 255"
                        ))
                    })?,
                    _ => return Err(error("`--- exit` needs exactly one number".to_string())),
                }
            }
        };
        Ok(SpecCase {
            script: text(&self.bodies[0]),
            stdout: text(&self.bodies[1]),
            stderr: text(&self.bodies[2]),
            exit,
            name: self.name,
            line: self.line,
        })
    }
}

/// `.spec` 파일 내용을 사례 목록으로 읽는다.
pub fn parse(text: &str) -> Result<Vec<SpecCase>, ParseError> {
    let mut cases = Vec::new();
    let mut builder: Option<CaseBuilder> = None;

    for (index, line) in text.lines().enumerate() {
        let number = index + 1;
        let error = |message: String| ParseError {
            line: number,
            message,
        };

        if let Some(name) = line.strip_prefix("=== ") {
            if let Some(done) = builder.take() {
                cases.push(done.finish()?);
            }
            let name = name.trim();
            if name.is_empty() {
                return Err(error("case name is empty".to_string()));
            }
            builder = Some(CaseBuilder {
                name: name.to_string(),
                line: number,
                bodies: [None, None, None, None],
                current: None,
            });
            continue;
        }

        let Some(case) = builder.as_mut() else {
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            return Err(error(
                "expected `=== <case name>` before any content".to_string(),
            ));
        };

        if let Some(section) = line.strip_prefix("--- ") {
            let section = section.trim();
            let Some(slot) = SECTIONS.iter().position(|s| *s == section) else {
                return Err(error(format!("unknown section `{section}`")));
            };
            if case.bodies[slot].is_some() {
                return Err(error(format!("section `{section}` appears twice")));
            }
            case.bodies[slot] = Some(Vec::new());
            case.current = Some(slot);
            continue;
        }

        match case.current {
            Some(slot) => case.bodies[slot]
                .as_mut()
                .expect("current 구역은 항상 Some이다")
                .push(line.to_string()),
            None if line.trim().is_empty() => {}
            None => return Err(error("expected a `--- <section>` line".to_string())),
        }
    }

    if let Some(done) = builder.take() {
        cases.push(done.finish()?);
    }
    Ok(cases)
}

/// 실행 결과를 기대 결과와 비교한다. 다르면 어디가 다른지 설명을 돌려준다.
pub fn check(case: &SpecCase, outcome: &Outcome) -> Result<(), String> {
    let mut differences = Vec::new();
    if case.exit != outcome.exit {
        differences.push(format!(
            "  exit: expected {}, got {}",
            case.exit, outcome.exit
        ));
    }
    if case.stdout != outcome.stdout {
        differences.push(format!(
            "  stdout: expected {:?}, got {:?}",
            case.stdout, outcome.stdout
        ));
    }
    if case.stderr != outcome.stderr {
        differences.push(format!(
            "  stderr: expected {:?}, got {:?}",
            case.stderr, outcome.stderr
        ));
    }
    if differences.is_empty() {
        Ok(())
    } else {
        Err(differences.join("\n"))
    }
}

/// 사례들을 `execute`로 실행하고 실패한 사례의 설명을 모은다.
pub fn run_cases(cases: &[SpecCase], mut execute: impl FnMut(&SpecCase) -> Outcome) -> Vec<String> {
    cases
        .iter()
        .filter_map(|case| {
            check(case, &execute(case))
                .err()
                .map(|why| format!("line {}: {}\n{why}", case.line, case.name))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
# 설명
\r
=== 첫 사례
--- script
echo a

echo b
--- stdout
a
b
--- exit
3

=== 둘째 사례
--- script
true
--- stderr
oops

";

    fn outcome(stdout: &str, stderr: &str, exit: u8) -> Outcome {
        Outcome {
            stdout: stdout.into(),
            stderr: stderr.into(),
            exit,
        }
    }

    #[test]
    fn parses_cases_with_defaults() {
        let cases = parse(SAMPLE).unwrap();
        assert_eq!(
            cases,
            [
                SpecCase {
                    name: "첫 사례".into(),
                    line: 3,
                    script: "echo a\n\necho b\n".into(),
                    stdout: "a\nb\n".into(),
                    stderr: "".into(),
                    exit: 3,
                },
                SpecCase {
                    name: "둘째 사례".into(),
                    line: 14,
                    script: "true\n".into(),
                    stdout: "".into(),
                    stderr: "oops\n".into(),
                    exit: 0,
                },
            ]
        );
    }

    #[test]
    fn crlf_files_read_the_same_as_lf_files() {
        let crlf = SAMPLE.replace('\n', "\r\n");
        assert_eq!(parse(&crlf).unwrap(), parse(SAMPLE).unwrap());
    }

    #[test]
    fn a_blank_line_inside_a_section_is_kept_when_another_section_follows() {
        let cases = parse("=== c\n--- script\nx\n--- stdout\na\n\n--- exit\n0\n").unwrap();
        assert_eq!(cases[0].stdout, "a\n\n");
    }

    #[test]
    fn format_errors_carry_the_line_number() {
        let line_of = |text: &str| parse(text).unwrap_err().line;
        assert_eq!(line_of("stray text\n"), 1);
        assert_eq!(line_of("=== c\n--- bogus\n"), 2);
        assert_eq!(line_of("=== c\n--- script\n--- script\n"), 3);
        assert_eq!(line_of("=== c\nstray\n"), 2);
        assert_eq!(line_of("=== c\n--- stdout\nx\n"), 1); // script 없음
        assert_eq!(line_of("=== c\n--- script\n--- exit\n256\n"), 1);
        assert_eq!(line_of("=== c\n--- script\n--- exit\n"), 1);
    }

    #[test]
    fn check_passes_only_when_everything_matches() {
        let case = &parse(SAMPLE).unwrap()[0];
        assert_eq!(check(case, &outcome("a\nb\n", "", 3)), Ok(()));

        let wrong_exit = check(case, &outcome("a\nb\n", "", 0)).unwrap_err();
        assert!(
            wrong_exit.contains("exit: expected 3, got 0"),
            "{wrong_exit}"
        );

        let wrong_stdout = check(case, &outcome("a\n", "", 3)).unwrap_err();
        assert!(wrong_stdout.contains("stdout:"), "{wrong_stdout}");

        let wrong_stderr = check(case, &outcome("a\nb\n", "warn\n", 3)).unwrap_err();
        assert!(wrong_stderr.contains("stderr:"), "{wrong_stderr}");
    }

    #[test]
    fn run_cases_reports_only_the_failing_cases() {
        let cases = parse(SAMPLE).unwrap();
        // 첫 사례의 기대 결과만 돌려주는 가짜 실행기: 둘째 사례는 실패해야 한다.
        let failures = run_cases(&cases, |_| outcome("a\nb\n", "", 3));
        assert_eq!(failures.len(), 1);
        assert!(
            failures[0].starts_with("line 14: 둘째 사례"),
            "{}",
            failures[0]
        );
    }
}
