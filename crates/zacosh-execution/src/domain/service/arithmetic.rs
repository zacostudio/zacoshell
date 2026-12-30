//! 산술식 평가. `$(( ))`, `(( ))`, `${x:오프셋:길이}`, 배열 첨자가 쓴다.
//!
//! bash와 같이 64비트 부호 있는 정수로 계산하고 넘치면 감싼다(wrap).
//! 연산자와 우선순위는 C와 같고, 거듭제곱 `**`이 더 있다.

use std::fmt;

/// 산술식이 변수를 읽고 쓰는 통로.
pub trait Variables {
    fn get(&self, name: &str) -> Option<String>;
    fn set(&mut self, name: &str, value: String) -> Result<(), String>;

    /// 연관 배열인가. 그렇다면 `이름[첨자]`의 첨자를 계산하지 않고 글자 그대로 키로 쓴다.
    fn is_associative(&self, _name: &str) -> bool {
        false
    }
}

/// bash와 같은 꼴의 오류: `식: 메시지 (error token is "남은 부분")`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArithmeticError {
    pub expression: String,
    pub message: String,
    /// 오류가 난 자리부터의 식. 없으면 빈 문자열.
    pub token: String,
}

impl fmt::Display for ArithmeticError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // bash처럼 앞의 공백만 뗀다.
        write!(f, "{}: {}", self.expression.trim_start(), self.message)?;
        if !self.token.is_empty() {
            write!(f, " (error token is \"{}\")", self.token)?;
        }
        Ok(())
    }
}

/// 변수 값이 다시 식일 때 따라 들어가는 깊이의 한도.
const MAX_DEPTH: usize = 64;

/// 식을 계산한다. 빈 식의 값은 0이다.
pub fn evaluate(expression: &str, variables: &mut dyn Variables) -> Result<i64, ArithmeticError> {
    evaluate_at_depth(expression, variables, 0)
}

fn evaluate_at_depth(
    expression: &str,
    variables: &mut dyn Variables,
    depth: usize,
) -> Result<i64, ArithmeticError> {
    let fail = |message: &str, token: &str| ArithmeticError {
        expression: expression.to_string(),
        message: message.to_string(),
        token: token.trim_start().to_string(),
    };
    if depth > MAX_DEPTH {
        return Err(fail("expression recursion level exceeded", expression));
    }
    let tokens = tokenize(expression).map_err(|(message, at)| fail(message, &expression[at..]))?;
    let mut parser = Parser {
        source: expression,
        tokens: &tokens,
        at: 0,
    };
    if tokens.is_empty() {
        return Ok(0);
    }
    let tree = parser
        .comma()
        .map_err(|(message, at)| fail(message, &expression[at..]))?;
    if let Some((_, at)) = tokens.get(parser.at) {
        return Err(fail(
            "arithmetic syntax error in expression",
            &expression[*at..],
        ));
    }
    let mut evaluator = Evaluator {
        source: expression,
        variables,
        depth,
    };
    evaluator.value(&tree).map_err(|error| match error {
        EvalError::Message(message, token) => fail(message, &token),
        EvalError::Nested(error) => error,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Number(i64),
    Name(String),
    Op(&'static str),
}

/// 긴 것부터 맞춰 본다.
const OPERATORS: [&str; 43] = [
    "**=", "<<=", ">>=", "**", "<<", ">>", "<=", ">=", "==", "!=", "&&", "||", "++", "--", "+=",
    "-=", "*=", "/=", "%=", "&=", "^=", "|=", "+", "-", "*", "/", "%", "<", ">", "!", "~", "&",
    "^", "|", "?", ":", "=", ",", "(", ")", "[", "]", "$",
];

/// 식을 토큰과 그 시작 바이트 위치로 나눈다. 알 수 없는 글자를 만나면 그 위치를 오류로 돌려준다.
fn tokenize(source: &str) -> Result<Vec<(Token, usize)>, (&'static str, usize)> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let c = bytes[at] as char;
        if c.is_ascii_whitespace() {
            at += 1;
        } else if c.is_ascii_digit() {
            let start = at;
            while at < bytes.len()
                && (bytes[at].is_ascii_alphanumeric() || matches!(bytes[at], b'#' | b'@' | b'_'))
            {
                at += 1;
            }
            let number =
                parse_number(&source[start..at]).ok_or(("value too great for base", start))?;
            tokens.push((Token::Number(number), start));
        } else if c.is_ascii_alphabetic() || c == '_' {
            let start = at;
            while at < bytes.len() && (bytes[at].is_ascii_alphanumeric() || bytes[at] == b'_') {
                at += 1;
            }
            // `이름[첨자]`: 짝이 맞는 `]`까지가 이름의 일부다. 첨자는 값을 읽을 때 계산한다.
            if bytes.get(at) == Some(&b'[') {
                let mut depth = 0usize;
                let mut end = at;
                while end < bytes.len() {
                    match bytes[end] {
                        b'[' => depth += 1,
                        b']' => depth -= 1,
                        _ => {}
                    }
                    end += 1;
                    if depth == 0 {
                        break;
                    }
                }
                if depth == 0 {
                    at = end;
                }
            }
            tokens.push((Token::Name(source[start..at].to_string()), start));
        } else {
            let op = OPERATORS
                .iter()
                .find(|op| source[at..].starts_with(**op))
                .ok_or(("arithmetic syntax error: invalid arithmetic operator", at))?;
            // `$name`은 이미 확장돼 들어오지만, 남아 있는 `$`는 이름 앞에서만 무시한다.
            if *op != "$" {
                tokens.push((Token::Op(op), at));
            }
            at += op.len();
        }
    }
    Ok(tokens)
}

/// 정수 리터럴: 10진, `0x` 16진, `0` 8진, `밑#숫자`(밑은 2부터 64).
fn parse_number(text: &str) -> Option<i64> {
    let digits_in = |digits: &str, base: u32| -> Option<i64> {
        if digits.is_empty() {
            return None;
        }
        let mut value: i64 = 0;
        for c in digits.chars() {
            let digit = match c {
                '0'..='9' => c as u32 - '0' as u32,
                // 36 이하의 밑에서는 대소문자가 같은 숫자다.
                'a'..='z' => c as u32 - 'a' as u32 + 10,
                'A'..='Z' if base <= 36 => c as u32 - 'A' as u32 + 10,
                'A'..='Z' => c as u32 - 'A' as u32 + 36,
                '@' => 62,
                '_' => 63,
                _ => return None,
            };
            if digit >= base {
                return None;
            }
            value = value
                .wrapping_mul(i64::from(base))
                .wrapping_add(i64::from(digit));
        }
        Some(value)
    };
    if let Some((base, digits)) = text.split_once('#') {
        let base: u32 = base.parse().ok().filter(|b| (2..=64).contains(b))?;
        return digits_in(digits, base);
    }
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        return digits_in(hex, 16);
    }
    if text.len() > 1 && text.starts_with('0') {
        return digits_in(&text[1..], 8);
    }
    digits_in(text, 10)
}

#[derive(Debug)]
enum Expr {
    Number(i64),
    Variable(String),
    Unary(&'static str, Box<Expr>),
    /// 마지막 값은 오류 메시지에 보일 토큰의 위치다.
    Binary(&'static str, Box<Expr>, Box<Expr>, usize),
    /// `이름 = 식` 또는 `이름 op= 식`. 연산자는 `=`을 뗀 것이다.
    Assign(String, Option<&'static str>, Box<Expr>, usize),
    /// `++이름`, `--이름`: 바꾼 뒤의 값.
    PreStep(String, i64),
    /// `이름++`, `이름--`: 바꾸기 전의 값.
    PostStep(String, i64),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    Comma(Box<Expr>, Box<Expr>),
}

/// (메시지, 오류가 난 바이트 위치)
type ParseError = (&'static str, usize);

struct Parser<'a> {
    source: &'a str,
    tokens: &'a [(Token, usize)],
    at: usize,
}

/// 왼쪽 결합 이항 연산자를 우선순위가 낮은 것부터 나열한다.
const BINARY_LEVELS: [&[&str]; 8] = [
    &["|"],
    &["^"],
    &["&"],
    &["==", "!="],
    &["<=", ">=", "<", ">"],
    &["<<", ">>"],
    &["+", "-"],
    &["*", "/", "%"],
];

const ASSIGNMENT_OPERATORS: [&str; 11] = [
    "=", "*=", "/=", "%=", "+=", "-=", "<<=", ">>=", "&=", "^=", "|=",
];

impl Parser<'_> {
    fn peek_op(&self) -> Option<&'static str> {
        match self.tokens.get(self.at) {
            Some((Token::Op(op), _)) => Some(op),
            _ => None,
        }
    }

    fn position(&self) -> usize {
        // bash처럼, 식이 끝난 뒤라면 마지막 토큰을 가리킨다.
        self.tokens
            .get(self.at)
            .or(self.tokens.last())
            .map_or(self.source.len(), |(_, at)| *at)
    }

    fn take(&mut self, op: &str) -> bool {
        if self.peek_op() == Some(op) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn comma(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.assignment()?;
        while self.take(",") {
            left = Expr::Comma(Box::new(left), Box::new(self.assignment()?));
        }
        Ok(left)
    }

    fn assignment(&mut self) -> Result<Expr, ParseError> {
        if let Some((Token::Name(name), _)) = self.tokens.get(self.at)
            && let Some((Token::Op(op), _)) = self.tokens.get(self.at + 1)
            && (ASSIGNMENT_OPERATORS.contains(op) || *op == "**=")
        {
            self.at += 2;
            let value = self.assignment()?;
            let operator = OPERATORS
                .iter()
                .find(|candidate| **candidate == &op[..op.len() - 1])
                .copied();
            let at = self.position();
            return Ok(Expr::Assign(name.clone(), operator, Box::new(value), at));
        }
        self.ternary()
    }

    fn ternary(&mut self) -> Result<Expr, ParseError> {
        let condition = self.logical_or()?;
        if !self.take("?") {
            return Ok(condition);
        }
        let then = self.assignment()?;
        if !self.take(":") {
            return Err(("`:' expected for conditional expression", self.position()));
        }
        let otherwise = self.assignment()?;
        Ok(Expr::Ternary(
            Box::new(condition),
            Box::new(then),
            Box::new(otherwise),
        ))
    }

    fn logical_or(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.logical_and()?;
        while self.take("||") {
            left = Expr::Or(Box::new(left), Box::new(self.logical_and()?));
        }
        Ok(left)
    }

    fn logical_and(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.binary(0)?;
        while self.take("&&") {
            left = Expr::And(Box::new(left), Box::new(self.binary(0)?));
        }
        Ok(left)
    }

    fn binary(&mut self, level: usize) -> Result<Expr, ParseError> {
        let Some(operators) = BINARY_LEVELS.get(level) else {
            return self.power();
        };
        let mut left = self.binary(level + 1)?;
        while let Some(op) = self.peek_op().filter(|op| operators.contains(op)) {
            self.at += 1;
            let right = self.binary(level + 1)?;
            left = Expr::Binary(op, Box::new(left), Box::new(right), self.position());
        }
        Ok(left)
    }

    /// `**`은 오른쪽 결합이고 단항 연산자보다 약하다 (`-2 ** 2`는 4).
    fn power(&mut self) -> Result<Expr, ParseError> {
        let base = self.unary()?;
        if self.peek_op() == Some("**") {
            self.at += 1;
            let exponent = self.power()?;
            let at = self.position();
            return Ok(Expr::Binary("**", Box::new(base), Box::new(exponent), at));
        }
        Ok(base)
    }

    fn unary(&mut self) -> Result<Expr, ParseError> {
        match self.peek_op() {
            Some(op @ ("!" | "~" | "-" | "+")) => {
                self.at += 1;
                Ok(Expr::Unary(op, Box::new(self.unary()?)))
            }
            Some(op @ ("++" | "--")) => {
                self.at += 1;
                match self.tokens.get(self.at) {
                    Some((Token::Name(name), _)) => {
                        self.at += 1;
                        Ok(Expr::PreStep(name.clone(), if op == "++" { 1 } else { -1 }))
                    }
                    // `++3`, `--3`은 단항 부호 두 개다.
                    _ => {
                        let sign = &op[..1];
                        let sign = if sign == "+" { "+" } else { "-" };
                        let inner = Expr::Unary(sign, Box::new(self.unary()?));
                        Ok(Expr::Unary(sign, Box::new(inner)))
                    }
                }
            }
            _ => self.primary(),
        }
    }

    fn primary(&mut self) -> Result<Expr, ParseError> {
        let position = self.position();
        match self.tokens.get(self.at) {
            Some((Token::Number(number), _)) => {
                self.at += 1;
                Ok(Expr::Number(*number))
            }
            Some((Token::Name(name), _)) => {
                self.at += 1;
                if self.take("++") {
                    Ok(Expr::PostStep(name.clone(), 1))
                } else if self.take("--") {
                    Ok(Expr::PostStep(name.clone(), -1))
                } else {
                    Ok(Expr::Variable(name.clone()))
                }
            }
            Some((Token::Op("("), _)) => {
                self.at += 1;
                let inner = self.comma()?;
                if !self.take(")") {
                    return Err(("missing `)'", self.position()));
                }
                Ok(inner)
            }
            _ => Err(("arithmetic syntax error: operand expected", position)),
        }
    }
}

enum EvalError {
    /// (메시지, 오류 토큰)
    Message(&'static str, String),
    /// 변수 값을 식으로 계산하다 난 오류.
    Nested(ArithmeticError),
}

struct Evaluator<'a> {
    source: &'a str,
    variables: &'a mut dyn Variables,
    depth: usize,
}

impl Evaluator<'_> {
    /// `이름[첨자]`의 첨자를 계산해 `이름[수]` 꼴로 바꾼다. 연관 배열의 첨자는 그대로 둔다.
    fn resolved(&mut self, name: &str) -> Result<String, EvalError> {
        let Some((base, subscript)) = name.split_once('[') else {
            return Ok(name.to_string());
        };
        let subscript = subscript.strip_suffix(']').unwrap_or(subscript);
        if self.variables.is_associative(base) {
            return Ok(format!("{base}[{}]", subscript.trim()));
        }
        let index = evaluate_at_depth(subscript, self.variables, self.depth + 1)
            .map_err(EvalError::Nested)?;
        Ok(format!("{base}[{index}]"))
    }

    /// 변수의 값. 설정되지 않았거나 비어 있으면 0이고, 숫자가 아니면 식으로 계산한다.
    fn variable(&mut self, name: &str) -> Result<i64, EvalError> {
        let Some(text) = self.variables.get(name) else {
            return Ok(0);
        };
        let trimmed = text.trim();
        if let Ok(number) = trimmed.parse::<i64>() {
            return Ok(number);
        }
        evaluate_at_depth(trimmed, self.variables, self.depth + 1).map_err(EvalError::Nested)
    }

    fn store(&mut self, name: &str, value: i64) -> Result<i64, EvalError> {
        self.variables
            .set(name, value.to_string())
            // bash는 이 오류를 식 없이 `이름: readonly variable`로 알린다.
            .map_err(|_| {
                EvalError::Nested(ArithmeticError {
                    expression: name.to_string(),
                    message: "readonly variable".to_string(),
                    token: String::new(),
                })
            })?;
        Ok(value)
    }

    fn binary(op: &str, left: i64, right: i64, token: &str) -> Result<i64, EvalError> {
        let truth = |condition: bool| i64::from(condition);
        Ok(match op {
            "+" => left.wrapping_add(right),
            "-" => left.wrapping_sub(right),
            "*" => left.wrapping_mul(right),
            "/" | "%" => {
                if right == 0 {
                    return Err(EvalError::Message("division by 0", token.to_string()));
                }
                if op == "/" {
                    left.wrapping_div(right)
                } else {
                    left.wrapping_rem(right)
                }
            }
            "**" => {
                if right < 0 {
                    return Err(EvalError::Message(
                        "exponent less than 0",
                        token.to_string(),
                    ));
                }
                let mut result: i64 = 1;
                let (mut base, mut exponent) = (left, right);
                while exponent > 0 {
                    if exponent & 1 == 1 {
                        result = result.wrapping_mul(base);
                    }
                    base = base.wrapping_mul(base);
                    exponent >>= 1;
                }
                result
            }
            "<<" => left.wrapping_shl(right as u32),
            ">>" => left.wrapping_shr(right as u32),
            "<" => truth(left < right),
            "<=" => truth(left <= right),
            ">" => truth(left > right),
            ">=" => truth(left >= right),
            "==" => truth(left == right),
            "!=" => truth(left != right),
            "&" => left & right,
            "^" => left ^ right,
            "|" => left | right,
            _ => unreachable!("파서가 만든 연산자만 온다: {op}"),
        })
    }

    fn value(&mut self, expr: &Expr) -> Result<i64, EvalError> {
        Ok(match expr {
            Expr::Number(number) => *number,
            Expr::Variable(name) => {
                let name = self.resolved(name)?;
                self.variable(&name)?
            }
            Expr::Unary(op, inner) => {
                let value = self.value(inner)?;
                match *op {
                    "!" => i64::from(value == 0),
                    "~" => !value,
                    "-" => value.wrapping_neg(),
                    _ => value,
                }
            }
            Expr::Binary(op, left, right, at) => {
                let left = self.value(left)?;
                let right_value = self.value(right)?;
                Self::binary(op, left, right_value, &self.source[*at..])?
            }
            Expr::Assign(name, op, value, at) => {
                // 첨자는 한 번만 계산한다 (`a[i++] += 1`).
                let name = self.resolved(name)?;
                let mut new = self.value(value)?;
                if let Some(op) = op {
                    let current = self.variable(&name)?;
                    new = Self::binary(op, current, new, &self.source[*at..])?;
                }
                self.store(&name, new)?
            }
            Expr::PreStep(name, delta) => {
                let name = self.resolved(name)?;
                let new = self.variable(&name)?.wrapping_add(*delta);
                self.store(&name, new)?
            }
            Expr::PostStep(name, delta) => {
                let name = self.resolved(name)?;
                let old = self.variable(&name)?;
                self.store(&name, old.wrapping_add(*delta))?;
                old
            }
            Expr::And(left, right) => i64::from(self.value(left)? != 0 && self.value(right)? != 0),
            Expr::Or(left, right) => i64::from(self.value(left)? != 0 || self.value(right)? != 0),
            Expr::Ternary(condition, then, otherwise) => {
                if self.value(condition)? != 0 {
                    self.value(then)?
                } else {
                    self.value(otherwise)?
                }
            }
            Expr::Comma(left, right) => {
                self.value(left)?;
                self.value(right)?
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Map(BTreeMap<String, String>);

    impl Variables for Map {
        fn get(&self, name: &str) -> Option<String> {
            self.0.get(name).cloned()
        }
        fn set(&mut self, name: &str, value: String) -> Result<(), String> {
            if name == "RO" {
                return Err("readonly".to_string());
            }
            self.0.insert(name.to_string(), value);
            Ok(())
        }
    }

    fn eval(expression: &str) -> i64 {
        evaluate(expression, &mut Map::default()).unwrap()
    }

    fn error(expression: &str) -> String {
        evaluate(expression, &mut Map::default())
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn numbers_and_bases() {
        assert_eq!(eval("42"), 42);
        assert_eq!(eval("0x1F + 010 + 2#101"), 31 + 8 + 5);
        assert_eq!(eval("16#ff"), 255);
        assert_eq!(eval("36#Z"), 35);
        assert_eq!(eval("64#_"), 63);
        assert_eq!(eval(""), 0);
        assert_eq!(eval("   "), 0);
    }

    #[test]
    fn precedence_and_associativity() {
        assert_eq!(eval("1 + 2 * 3"), 7);
        assert_eq!(eval("(1 + 2) * 3"), 9);
        assert_eq!(eval("10 - 4 - 3"), 3);
        assert_eq!(eval("2 ** 3 ** 2"), 512);
        assert_eq!(eval("-2 ** 2"), 4);
        assert_eq!(eval("7 / 2"), 3);
        assert_eq!(eval("-7 / 2"), -3);
        assert_eq!(eval("-7 % 3"), -1);
        assert_eq!(eval("1 << 4 | 3"), 19);
        assert_eq!(eval("6 & 3 ^ 1"), 3);
        assert_eq!(eval("1 + 1 == 2"), 1);
        assert_eq!(eval("3 > 2 > 1"), 0);
        assert_eq!(eval("!0 + !5"), 1);
        assert_eq!(eval("~0"), -1);
        assert_eq!(eval("- -3"), 3);
        assert_eq!(eval("--3"), 3);
    }

    #[test]
    fn logical_operators_short_circuit() {
        let mut map = Map::default();
        assert_eq!(evaluate("0 && (x = 5)", &mut map).unwrap(), 0);
        assert_eq!(evaluate("1 || (x = 5)", &mut map).unwrap(), 1);
        assert_eq!(map.get("x"), None);
        assert_eq!(evaluate("1 && (x = 5)", &mut map).unwrap(), 1);
        assert_eq!(map.get("x").as_deref(), Some("5"));
        assert_eq!(evaluate("0 ? (y = 1) : (z = 2)", &mut map).unwrap(), 2);
        assert_eq!(map.get("y"), None);
        assert_eq!(map.get("z").as_deref(), Some("2"));
        assert_eq!(eval("1 ? 2 : 0 ? 3 : 4"), 2);
        assert_eq!(eval("0 ? 2 : 0 ? 3 : 4"), 4);
    }

    #[test]
    fn variables_assignment_and_steps() {
        let mut map = Map::default();
        map.0.insert("a".to_string(), "5".to_string());
        map.0.insert("expr".to_string(), "a + 1".to_string());
        map.0.insert("empty".to_string(), String::new());
        assert_eq!(evaluate("a * 2 + unset + empty", &mut map).unwrap(), 10);
        assert_eq!(evaluate("expr * 2", &mut map).unwrap(), 12);
        assert_eq!(evaluate("b = a += 3", &mut map).unwrap(), 8);
        assert_eq!(map.get("a").as_deref(), Some("8"));
        assert_eq!(map.get("b").as_deref(), Some("8"));
        assert_eq!(evaluate("a++ + ++a", &mut map).unwrap(), 18);
        assert_eq!(map.get("a").as_deref(), Some("10"));
        assert_eq!(evaluate("a-- - --a", &mut map).unwrap(), 2);
        assert_eq!(evaluate("c **= 2, c <<= 1, c |= 1", &mut map).unwrap(), 1);
        assert_eq!(evaluate("x = 1, y = x + 1, x + y", &mut map).unwrap(), 3);
    }

    #[test]
    fn overflow_wraps_like_bash() {
        assert_eq!(eval("9223372036854775807 + 1"), i64::MIN);
        assert_eq!(eval("2 ** 64"), 0);
    }

    #[test]
    fn errors_look_like_bash() {
        assert_eq!(
            error("1 / 0"),
            "1 / 0: division by 0 (error token is \"0\")"
        );
        assert_eq!(
            error("1 +"),
            "1 +: arithmetic syntax error: operand expected (error token is \"+\")"
        );
        assert_eq!(
            error("1 + * 2"),
            "1 + * 2: arithmetic syntax error: operand expected (error token is \"* 2\")"
        );
        assert_eq!(
            error("1 2"),
            "1 2: arithmetic syntax error in expression (error token is \"2\")"
        );
        assert_eq!(error("(1"), "(1: missing `)' (error token is \"1\")");
        assert_eq!(
            error("1 ? 2"),
            "1 ? 2: `:' expected for conditional expression (error token is \"2\")"
        );
        assert_eq!(
            error("2 ** -1"),
            "2 ** -1: exponent less than 0 (error token is \"1\")"
        );
        assert_eq!(
            error("08"),
            "08: value too great for base (error token is \"08\")"
        );
        assert_eq!(
            error("1 @ 2"),
            "1 @ 2: arithmetic syntax error: invalid arithmetic operator (error token is \"@ 2\")"
        );
        let mut map = Map::default();
        map.0.insert("loop".to_string(), "loop + 1".to_string());
        assert!(
            evaluate("loop", &mut map)
                .unwrap_err()
                .message
                .contains("recursion")
        );
        assert!(evaluate("RO = 1", &mut map).is_err());
    }
}
