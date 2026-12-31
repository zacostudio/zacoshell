//! `expr`: 식을 계산해 결과를 적는다.

use std::io;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::raw_bytes;
use zacosh_kernel::domain::regex::{Regex, Syntax};

use crate::application::{Tool, ToolContext};

pub(crate) const TOOL: Tool = Tool {
    name: "expr",
    run,
    help: "\
Usage: expr EXPRESSION
  or:  expr OPTION

      --help     display this help and exit
      --version  output version information and exit

Print the value of EXPRESSION to standard output.  A blank line below
separates increasing precedence groups.  EXPRESSION may be:

  ARG1 | ARG2       ARG1 if it is neither null nor 0, otherwise ARG2

  ARG1 & ARG2       ARG1 if neither argument is null or 0, otherwise 0

  ARG1 < ARG2       ARG1 is less than ARG2
  ARG1 <= ARG2      ARG1 is less than or equal to ARG2
  ARG1 = ARG2       ARG1 is equal to ARG2
  ARG1 != ARG2      ARG1 is unequal to ARG2
  ARG1 >= ARG2      ARG1 is greater than or equal to ARG2
  ARG1 > ARG2       ARG1 is greater than ARG2

  ARG1 + ARG2       arithmetic sum of ARG1 and ARG2
  ARG1 - ARG2       arithmetic difference of ARG1 and ARG2

  ARG1 * ARG2       arithmetic product of ARG1 and ARG2
  ARG1 / ARG2       arithmetic quotient of ARG1 divided by ARG2
  ARG1 % ARG2       arithmetic remainder of ARG1 divided by ARG2

  STRING : REGEXP   anchored pattern match of REGEXP in STRING

  match STRING REGEXP        same as STRING : REGEXP
  substr STRING POS LENGTH   substring of STRING, POS counted from 1
  index STRING CHARS         index in STRING where any CHARS is found, or 0
  length STRING              length of STRING
  + TOKEN                    interpret TOKEN as a string, even if it is a
                               keyword like 'match' or an operator like '/'

  ( EXPRESSION )             value of EXPRESSION

Beware that many operators need to be escaped or quoted for shells.
Comparisons are arithmetic if both ARGs are numbers, else lexicographical.
Pattern matches return the string matched between \\( and \\) or null; if
\\( and \\) are not used, they return the number of characters matched or 0.

Exit status is 0 if EXPRESSION is neither null nor 0, 1 if EXPRESSION is null
or 0, 2 if EXPRESSION is syntactically invalid, and 3 if an error occurred.
",
    usage_status: 2,
};

/// 계산이 실패한 까닭. 종료 상태는 2(식이 틀림)나 3(계산 중 오류)이다.
struct Failure {
    message: String,
    status: u8,
}

fn syntax(message: String) -> Failure {
    Failure { message, status: 2 }
}

/// 128비트에 담기지 않는 결과.
fn too_large() -> Failure {
    Failure {
        message: "Numerical result out of range".to_string(),
        status: 3,
    }
}

struct Parser<'a> {
    words: &'a [String],
    at: usize,
}

/// 정수로 읽을 수 있으면 정수다 (앞의 `-` 하나와 숫자들).
fn integer(text: &str) -> Option<i128> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn truthy(value: &str) -> bool {
    !(value.is_empty() || integer(value) == Some(0))
}

impl Parser<'_> {
    fn peek(&self) -> Option<&str> {
        self.words.get(self.at).map(String::as_str)
    }

    fn next_is(&mut self, operators: &[&str]) -> Option<String> {
        let word = self.peek()?.to_string();
        if operators.contains(&word.as_str()) {
            self.at += 1;
            return Some(word);
        }
        None
    }

    /// 연산자 뒤에 올 것이 없으면 알린다.
    fn need(&self) -> Result<(), Failure> {
        if self.at >= self.words.len() {
            return Err(syntax(format!(
                "syntax error: missing argument after '{}'",
                self.words[self.at - 1]
            )));
        }
        Ok(())
    }

    fn or(&mut self) -> Result<String, Failure> {
        let mut left = self.and()?;
        while self.next_is(&["|"]).is_some() {
            self.need()?;
            let right = self.and()?;
            if !truthy(&left) {
                left = if truthy(&right) {
                    right
                } else {
                    "0".to_string()
                };
            }
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<String, Failure> {
        let mut left = self.compare()?;
        while self.next_is(&["&"]).is_some() {
            self.need()?;
            let right = self.compare()?;
            if !(truthy(&left) && truthy(&right)) {
                left = "0".to_string();
            }
        }
        Ok(left)
    }

    fn compare(&mut self) -> Result<String, Failure> {
        let mut left = self.sum()?;
        while let Some(operator) = self.next_is(&["<", "<=", "=", "==", "!=", ">=", ">"]) {
            self.need()?;
            let right = self.sum()?;
            // 둘 다 정수면 수로, 아니면 글자로 견준다.
            let order = match (integer(&left), integer(&right)) {
                (Some(left), Some(right)) => left.cmp(&right),
                _ => left.as_bytes().cmp(right.as_bytes()),
            };
            let holds = match operator.as_str() {
                "<" => order.is_lt(),
                "<=" => order.is_le(),
                "=" | "==" => order.is_eq(),
                "!=" => order.is_ne(),
                ">=" => order.is_ge(),
                _ => order.is_gt(),
            };
            left = u8::from(holds).to_string();
        }
        Ok(left)
    }

    fn numbers(left: &str, right: &str) -> Result<(i128, i128), Failure> {
        match (integer(left), integer(right)) {
            (Some(left), Some(right)) => Ok((left, right)),
            _ => Err(syntax("non-integer argument".to_string())),
        }
    }

    fn sum(&mut self) -> Result<String, Failure> {
        let mut left = self.product()?;
        while let Some(operator) = self.next_is(&["+", "-"]) {
            self.need()?;
            let right = self.product()?;
            let (a, b) = Self::numbers(&left, &right)?;
            let result = if operator == "+" {
                a.checked_add(b)
            } else {
                a.checked_sub(b)
            };
            left = result.ok_or_else(too_large)?.to_string();
        }
        Ok(left)
    }

    fn product(&mut self) -> Result<String, Failure> {
        let mut left = self.matching()?;
        while let Some(operator) = self.next_is(&["*", "/", "%"]) {
            self.need()?;
            let right = self.matching()?;
            let (a, b) = Self::numbers(&left, &right)?;
            if operator != "*" && b == 0 {
                return Err(syntax("division by zero".to_string()));
            }
            let result = match operator.as_str() {
                "*" => a.checked_mul(b),
                "/" => a.checked_div(b),
                _ => a.checked_rem(b),
            };
            left = result.ok_or_else(too_large)?.to_string();
        }
        Ok(left)
    }

    fn matching(&mut self) -> Result<String, Failure> {
        let mut left = self.primary()?;
        while self.next_is(&[":"]).is_some() {
            self.need()?;
            let right = self.primary()?;
            left = matched(&left, &right)?;
        }
        Ok(left)
    }

    fn primary(&mut self) -> Result<String, Failure> {
        let Some(word) = self.peek().map(str::to_string) else {
            return Err(syntax("syntax error: unexpected end of input".to_string()));
        };
        self.at += 1;
        match word.as_str() {
            "(" => {
                if self.at >= self.words.len() {
                    return Err(syntax(
                        "syntax error: missing argument after '('".to_string(),
                    ));
                }
                let value = self.or()?;
                match self.peek() {
                    Some(")") => {
                        self.at += 1;
                        Ok(value)
                    }
                    Some(other) => Err(syntax(format!(
                        "syntax error: expecting ')' instead of '{other}'"
                    ))),
                    None => Err(syntax(format!(
                        "syntax error: expecting ')' after '{}'",
                        self.words[self.at - 1]
                    ))),
                }
            }
            ")" => Err(syntax("syntax error: unexpected ')'".to_string())),
            // `+` 뒤의 낱말은 연산자처럼 생겨도 글자로 읽는다.
            "+" => {
                self.need()?;
                self.at += 1;
                Ok(self.words[self.at - 1].clone())
            }
            "match" => {
                self.need()?;
                let text = self.primary()?;
                self.need()?;
                let pattern = self.primary()?;
                matched(&text, &pattern)
            }
            "length" => {
                self.need()?;
                let text = self.primary()?;
                Ok(text.chars().count().to_string())
            }
            "index" => {
                self.need()?;
                let text = self.primary()?;
                self.need()?;
                let wanted = self.primary()?;
                let found = text.chars().position(|c| wanted.contains(c));
                Ok(found.map_or(0, |at| at + 1).to_string())
            }
            "substr" => {
                self.need()?;
                let text = self.primary()?;
                self.need()?;
                let start = self.primary()?;
                self.need()?;
                let length = self.primary()?;
                Ok(match (integer(&start), integer(&length)) {
                    (Some(start), Some(length)) if start > 0 && length > 0 => text
                        .chars()
                        .skip(start as usize - 1)
                        .take(length.min(i128::from(u32::MAX)) as usize)
                        .collect(),
                    _ => String::new(),
                })
            }
            _ => Ok(word),
        }
    }
}

/// `글 : 정규식`: 글의 처음부터 맞춰 본다. `\(…\)`가 있으면 그 부분을, 없으면 맞은 글자 수를 준다.
fn matched(text: &str, pattern: &str) -> Result<String, Failure> {
    let regex = Regex::compile(pattern, Syntax::Basic).map_err(|error| Failure {
        message: error.to_string(),
        status: 2,
    })?;
    let grouped = pattern.contains("\\(");
    let spans = regex.captures_at(text.as_bytes(), 0).filter(|spans| {
        spans
            .first()
            .copied()
            .flatten()
            .is_some_and(|(start, _)| start == 0)
    });
    Ok(match spans {
        Some(spans) if grouped => match spans.get(1).copied().flatten() {
            Some((start, end)) => {
                String::from_utf8_lossy(&text.as_bytes()[start..end]).into_owned()
            }
            None => String::new(),
        },
        Some(spans) => {
            let (_, end) = spans[0].unwrap_or((0, 0));
            String::from_utf8_lossy(&text.as_bytes()[..end])
                .chars()
                .count()
                .to_string()
        }
        None if grouped => String::new(),
        None => "0".to_string(),
    })
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    // 옵션은 `--help`와 `--version`뿐이고, 그것도 혼자 왔을 때만이다. 나머지는 모두 식이다.
    if let [only] = arguments
        && (only == "--help" || only == "--version")
    {
        if only == "--help" {
            context.stdout.write_all(TOOL.help.as_bytes())?;
        } else {
            let line = format!("expr (zacosh) {}\n", env!("CARGO_PKG_VERSION"));
            context.stdout.write_all(line.as_bytes())?;
        }
        return Ok(ExitStatus::SUCCESS);
    }
    let words = match arguments.first().map(String::as_str) {
        Some("--") => &arguments[1..],
        _ => arguments,
    };
    if words.is_empty() {
        return Ok(context.usage_error(format_args!("missing operand")));
    }
    // 바이트를 세는 로캘에서는 바이트로 나눠 놓고 셈한 다음 다시 붙인다.
    let units: Vec<String>;
    let words = if context.counts_bytes() {
        units = words
            .iter()
            .map(|word| raw_bytes::split(word).into_owned())
            .collect();
        &units
    } else {
        words
    };
    let mut parser = Parser { words, at: 0 };
    let result = parser.or().and_then(|value| match parser.peek() {
        Some(extra) => Err(syntax(format!(
            "syntax error: unexpected argument '{extra}'"
        ))),
        None => Ok(value),
    });
    match result {
        Ok(value) => {
            context
                .stdout
                .write_all(&raw_bytes::bytes(&format!("{value}\n")))?;
            // 결과가 비었거나 0이면 1로 끝난다.
            Ok(ExitStatus::new(u8::from(!truthy(&value))))
        }
        Err(failure) => {
            context.error(format_args!("{}", raw_bytes::joined(failure.message)));
            Ok(ExitStatus::new(failure.status))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(words: &[&str]) -> Result<String, String> {
        let words: Vec<String> = words.iter().map(|word| word.to_string()).collect();
        let mut parser = Parser {
            words: &words,
            at: 0,
        };
        let value = parser.or().map_err(|failure| failure.message)?;
        match parser.peek() {
            Some(extra) => Err(format!("unexpected {extra}")),
            None => Ok(value),
        }
    }

    #[test]
    fn arithmetic_follows_precedence() {
        assert_eq!(value(&["1", "+", "2", "*", "3"]).unwrap(), "7");
        assert_eq!(value(&["(", "1", "+", "2", ")", "*", "3"]).unwrap(), "9");
        assert_eq!(value(&["7", "/", "2", "%", "3"]).unwrap(), "0");
        assert_eq!(value(&["-5", "+", "2"]).unwrap(), "-3");
        assert_eq!(
            value(&["9223372036854775807", "+", "1"]).unwrap(),
            "9223372036854775808"
        );
        assert_eq!(value(&["a", "+", "1"]).unwrap_err(), "non-integer argument");
        assert_eq!(value(&["1", "/", "0"]).unwrap_err(), "division by zero");
        let huge = "99999999999999999999999999999999999999";
        assert_eq!(
            value(&[huge, "*", huge]).unwrap_err(),
            "Numerical result out of range"
        );
        assert_eq!(
            value(&[huge, "+", huge]).unwrap_err(),
            "Numerical result out of range"
        );
        let big = "9999999999999999999999999999";
        assert_eq!(
            value(&[big, "+", big]).unwrap(),
            "19999999999999999999999999998"
        );
    }

    #[test]
    fn strings_compare_match_and_slice() {
        assert_eq!(value(&["abc", ":", "a\\(.\\)c"]).unwrap(), "b");
        assert_eq!(value(&["abc", ":", "ab"]).unwrap(), "2");
        assert_eq!(value(&["abc", ":", "b"]).unwrap(), "0");
        assert_eq!(value(&["abc", ":", "\\(x\\)"]).unwrap(), "");
        assert_eq!(value(&["length", "hello"]).unwrap(), "5");
        assert_eq!(value(&["substr", "hello", "2", "3"]).unwrap(), "ell");
        assert_eq!(value(&["index", "hello", "l"]).unwrap(), "3");
        assert_eq!(value(&["5", "=", "05"]).unwrap(), "1");
        assert_eq!(value(&["5", "=", "5.0"]).unwrap(), "0");
        assert_eq!(value(&["a", "<", "b"]).unwrap(), "1");
        assert_eq!(value(&["0", "|", "b"]).unwrap(), "b");
        assert_eq!(value(&["3", ">", "2", "&", "5"]).unwrap(), "1");
        assert_eq!(value(&["+", "length"]).unwrap(), "length");
    }
}
