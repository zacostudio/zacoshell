//! `test`와 `[`. 인자 수에 따라 뜻을 정하는 POSIX 규칙을 따르고, bash처럼 `-a`, `-o`, 괄호도 받는다.

use zacosh_kernel::domain::ExitStatus;

use super::{BuiltinContext, BuiltinResult, FAILURE};
use crate::application::conditional;

pub fn test(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    run(context, arguments, "test")
}

pub fn bracket(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    match arguments.split_last() {
        Some((last, rest)) if last == "]" => run(context, rest, "["),
        _ => {
            context.error("[", "missing `]'");
            Ok(ExitStatus::SHELL_ERROR)
        }
    }
}

fn run(context: &mut BuiltinContext<'_>, words: &[String], name: &str) -> BuiltinResult {
    let mut evaluator = Evaluator {
        context,
        words,
        at: 0,
    };
    match evaluator.evaluate(words) {
        Ok(true) => Ok(ExitStatus::SUCCESS),
        Ok(false) => Ok(FAILURE),
        Err(message) => {
            evaluator.context.error(name, message);
            Ok(ExitStatus::SHELL_ERROR)
        }
    }
}

fn is_unary(op: &str) -> bool {
    matches!(
        op,
        "-a" | "-b"
            | "-c"
            | "-d"
            | "-e"
            | "-f"
            | "-g"
            | "-h"
            | "-k"
            | "-n"
            | "-o"
            | "-p"
            | "-r"
            | "-s"
            | "-t"
            | "-u"
            | "-v"
            | "-w"
            | "-x"
            | "-z"
            | "-G"
            | "-L"
            | "-N"
            | "-O"
            | "-R"
            | "-S"
    )
}

fn is_binary(op: &str) -> bool {
    matches!(
        op,
        "=" | "=="
            | "!="
            | "<"
            | ">"
            | "-eq"
            | "-ne"
            | "-lt"
            | "-le"
            | "-gt"
            | "-ge"
            | "-nt"
            | "-ot"
            | "-ef"
    )
}

/// `test`의 수는 십진수뿐이다. 앞뒤 공백은 봐준다.
fn integer(text: &str) -> Result<i64, String> {
    text.trim()
        .parse::<i64>()
        .map_err(|_| format!("{text}: integer expected"))
}

type Outcome = Result<bool, String>;

struct Evaluator<'a, 'b> {
    context: &'a mut BuiltinContext<'b>,
    words: &'a [String],
    at: usize,
}

impl<'a> Evaluator<'a, '_> {
    fn evaluate(&mut self, words: &'a [String]) -> Outcome {
        match words {
            [] => Ok(false),
            [word] => Ok(!word.is_empty()),
            [first, second] => self.pair(first, second),
            [left, op, right] if is_binary(op) => self.binary(left, op, right),
            [left, op, right] if op == "-a" => Ok(!left.is_empty() && !right.is_empty()),
            [left, op, right] if op == "-o" => Ok(!left.is_empty() || !right.is_empty()),
            [bang, rest @ ..] if bang == "!" && rest.len() <= 3 => Ok(!self.evaluate(rest)?),
            [open, word, close] if open == "(" && close == ")" => Ok(!word.is_empty()),
            [_, op, _] => Err(format!("{op}: binary operator expected")),
            [open, first, second, close] if open == "(" && close == ")" => self.pair(first, second),
            _ => {
                self.words = words;
                self.at = 0;
                let result = self.either()?;
                if self.at < self.words.len() {
                    return Err("too many arguments".to_string());
                }
                Ok(result)
            }
        }
    }

    /// 인자가 둘일 때: `! 단어` 또는 `단항연산자 단어`.
    fn pair(&mut self, first: &str, second: &str) -> Outcome {
        if first == "!" {
            Ok(second.is_empty())
        } else if is_unary(first) {
            Ok(self.unary(first, second))
        } else {
            Err(format!("{first}: unary operator expected"))
        }
    }

    fn peek(&self) -> Option<&str> {
        self.words.get(self.at).map(String::as_str)
    }

    fn either(&mut self) -> Outcome {
        let mut result = self.both()?;
        while self.peek() == Some("-o") {
            self.at += 1;
            // 오른쪽도 읽어야 하므로 먼저 계산한다. `test`에는 건너뛰기가 없다.
            let right = self.both()?;
            result = result || right;
        }
        Ok(result)
    }

    fn both(&mut self) -> Outcome {
        let mut result = self.term()?;
        while self.peek() == Some("-a") {
            self.at += 1;
            let right = self.term()?;
            result = result && right;
        }
        Ok(result)
    }

    fn term(&mut self) -> Outcome {
        let words = self.words;
        let Some(first) = words.get(self.at) else {
            return Err("argument expected".to_string());
        };
        if first == "!" {
            self.at += 1;
            return Ok(!self.term()?);
        }
        if first == "(" {
            self.at += 1;
            let result = self.either()?;
            if self.peek() != Some(")") {
                return Err("`)' expected".to_string());
            }
            self.at += 1;
            return Ok(result);
        }
        if let (Some(op), Some(right)) = (words.get(self.at + 1), words.get(self.at + 2))
            && is_binary(op)
        {
            self.at += 3;
            return self.binary(first, op, right);
        }
        if is_unary(first)
            && let Some(operand) = words.get(self.at + 1)
        {
            self.at += 2;
            return Ok(self.unary(first, operand));
        }
        self.at += 1;
        Ok(!first.is_empty())
    }

    fn unary(&mut self, op: &str, operand: &str) -> bool {
        conditional::unary(op, operand, self.context.state, self.context.files).unwrap_or(false)
    }

    fn binary(&mut self, left: &str, op: &str, right: &str) -> Outcome {
        let compare = |check: fn(&i64, &i64) -> bool| -> Outcome {
            Ok(check(&integer(left)?, &integer(right)?))
        };
        match op {
            "=" | "==" => Ok(left == right),
            "!=" => Ok(left != right),
            "<" => Ok(left < right),
            ">" => Ok(left > right),
            "-eq" => compare(i64::eq),
            "-ne" => compare(i64::ne),
            "-lt" => compare(i64::lt),
            "-le" => compare(i64::le),
            "-gt" => compare(i64::gt),
            "-ge" => compare(i64::ge),
            _ => conditional::binary(op, left, right, self.context.state, self.context.files)
                .map_err(|error| error.to_string()),
        }
    }
}
