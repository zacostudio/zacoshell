//! C의 `printf`가 실수를 적는 방식 (`%f`, `%e`, `%g`). `seq -f`가 쓴다.

/// `%[플래그][너비][.정밀도]변환` 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FloatSpec {
    pub left: bool,
    pub plus: bool,
    pub space: bool,
    pub zero: bool,
    pub alternate: bool,
    pub width: usize,
    pub precision: Option<usize>,
    /// `f`, `F`, `e`, `E`, `g`, `G` 가운데 하나.
    pub conversion: char,
}

/// 앞뒤에 글이 붙은 형식 문자열: `앞글%8.3f뒷글`. `%%`는 `%` 글자다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FloatFormat {
    pub before: String,
    pub spec: FloatSpec,
    pub after: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatError {
    NoDirective,
    /// 실수 변환이 아닌 것. 안의 글은 `%d`처럼 그 지시자다.
    Unknown(String),
    TooMany,
}

pub fn parse_format(text: &str) -> Result<FloatFormat, FormatError> {
    let mut before = String::new();
    let mut after = String::new();
    let mut spec: Option<FloatSpec> = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let literal = if spec.is_some() {
            &mut after
        } else {
            &mut before
        };
        if c != '%' {
            literal.push(c);
            continue;
        }
        if chars.peek() == Some(&'%') {
            chars.next();
            literal.push('%');
            continue;
        }
        if spec.is_some() {
            return Err(FormatError::TooMany);
        }
        let mut parsed = FloatSpec {
            left: false,
            plus: false,
            space: false,
            zero: false,
            alternate: false,
            width: 0,
            precision: None,
            conversion: 'g',
        };
        let mut directive = String::from("%");
        while let Some(&flag) = chars.peek() {
            match flag {
                '-' => parsed.left = true,
                '+' => parsed.plus = true,
                ' ' => parsed.space = true,
                '0' => parsed.zero = true,
                '#' => parsed.alternate = true,
                _ => break,
            }
            directive.push(flag);
            chars.next();
        }
        while let Some(digit) = chars.peek().and_then(|c| c.to_digit(10)) {
            parsed.width = parsed
                .width
                .saturating_mul(10)
                .saturating_add(digit as usize);
            directive.push(chars.next().unwrap_or('0'));
        }
        if chars.peek() == Some(&'.') {
            directive.push('.');
            chars.next();
            let mut precision = 0usize;
            while let Some(digit) = chars.peek().and_then(|c| c.to_digit(10)) {
                precision = precision.saturating_mul(10).saturating_add(digit as usize);
                directive.push(chars.next().unwrap_or('0'));
            }
            parsed.precision = Some(precision);
        }
        match chars.next() {
            Some(c @ ('f' | 'F' | 'e' | 'E' | 'g' | 'G')) => parsed.conversion = c,
            Some(other) => {
                directive.push(other);
                return Err(FormatError::Unknown(directive));
            }
            None => return Err(FormatError::Unknown(directive)),
        }
        spec = Some(parsed);
    }
    match spec {
        Some(spec) => Ok(FloatFormat {
            before,
            spec,
            after,
        }),
        None => Err(FormatError::NoDirective),
    }
}

/// `1.5e2`를 C처럼 `1.5e+02`로 적는다.
fn c_exponent(text: &str, upper: bool) -> String {
    let Some((mantissa, exponent)) = text.split_once('e') else {
        return text.to_string();
    };
    let (sign, digits) = match exponent.strip_prefix('-') {
        Some(digits) => ('-', digits),
        None => ('+', exponent),
    };
    let e = if upper { 'E' } else { 'e' };
    format!("{mantissa}{e}{sign}{digits:0>2}")
}

fn strip_zeros(text: &str) -> String {
    let (number, exponent) = match text.find(['e', 'E']) {
        Some(at) => text.split_at(at),
        None => (text, ""),
    };
    if !number.contains('.') {
        return text.to_string();
    }
    let number = number.trim_end_matches('0').trim_end_matches('.');
    format!("{number}{exponent}")
}

/// 배정밀도 수가 가질 수 있는 소수 자릿수보다 넉넉한 값. 이보다 뒤의 자리는 언제나 0이다.
const EXACT_DIGITS: usize = 1100;

/// 소수점 아래 `precision`자리로 적는다.
///
/// 자릿수는 사용자가 준 값이다. 서식 매크로가 받는 한도를 넘지 않게, 뒤쪽의 0은 손으로 붙인다.
fn fixed(value: f64, precision: usize) -> String {
    let exact = precision.min(EXACT_DIGITS);
    let mut text = format!("{value:.exact$}");
    text.push_str(&"0".repeat(precision - exact));
    text
}

/// 지수 꼴(`1.5e3`)로 적는다. 자릿수의 한도는 `fixed`와 같이 다룬다.
fn scientific(value: f64, precision: usize) -> String {
    let exact = precision.min(EXACT_DIGITS);
    let text = format!("{value:.exact$e}");
    if exact == precision {
        return text;
    }
    match text.split_once('e') {
        Some((digits, exponent)) => {
            format!("{digits}{}e{exponent}", "0".repeat(precision - exact))
        }
        None => text,
    }
}

/// 부호와 너비를 뺀, 수의 크기를 적은 글.
fn magnitude(value: f64, spec: &FloatSpec) -> String {
    let upper = spec.conversion.is_ascii_uppercase();
    if !value.is_finite() {
        let text = if value.is_nan() { "nan" } else { "inf" };
        return if upper {
            text.to_uppercase()
        } else {
            text.to_string()
        };
    }
    match spec.conversion.to_ascii_lowercase() {
        'f' => {
            let precision = spec.precision.unwrap_or(6);
            let mut text = fixed(value, precision);
            if spec.alternate && precision == 0 {
                text.push('.');
            }
            text
        }
        'e' => {
            let precision = spec.precision.unwrap_or(6);
            c_exponent(&scientific(value, precision), upper)
        }
        _ => {
            let precision = match spec.precision {
                Some(0) => 1,
                Some(precision) => precision,
                None => 6,
            };
            // 반올림한 뒤의 지수로 어느 꼴을 쓸지 정한다.
            let scientific = scientific(value, precision - 1);
            let exponent: i32 = scientific
                .split_once('e')
                .and_then(|(_, exponent)| exponent.parse().ok())
                .unwrap_or(0);
            let text = if exponent < -4 || exponent >= precision as i32 {
                c_exponent(&scientific, upper)
            } else {
                let decimals = (precision as i32 - 1 - exponent).max(0) as usize;
                fixed(value, decimals)
            };
            if spec.alternate {
                text
            } else {
                strip_zeros(&text)
            }
        }
    }
}

pub fn format_float(value: f64, spec: &FloatSpec) -> String {
    let negative = value.is_sign_negative() && !value.is_nan();
    let body = magnitude(value.abs(), spec);
    let sign = if negative {
        "-"
    } else if spec.plus {
        "+"
    } else if spec.space {
        " "
    } else {
        ""
    };
    let length = sign.len() + body.chars().count();
    let padding = spec.width.saturating_sub(length);
    if spec.left {
        format!("{sign}{body}{}", " ".repeat(padding))
    } else if spec.zero && value.is_finite() {
        format!("{sign}{}{body}", "0".repeat(padding))
    } else {
        format!("{}{sign}{body}", " ".repeat(padding))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn format(format: &str, value: f64) -> String {
        let parsed = parse_format(format).unwrap();
        format!(
            "{}{}{}",
            parsed.before,
            format_float(value, &parsed.spec),
            parsed.after
        )
    }

    #[test]
    fn conversions_match_printf() {
        for (pattern, value, expected) in [
            ("%f", 1.5, "1.500000"),
            ("%.2f", 7.126, "7.13"),
            ("%8.3f|", 2.5, "   2.500|"),
            ("%-8.1f|", 2.5, "2.5     |"),
            ("%08.2f", -2.5, "-0002.50"),
            ("%+.0f", 3.0, "+3"),
            ("%e", 1234.5, "1.234500e+03"),
            ("%.2E", 0.00012, "1.20E-04"),
            ("%g", 100000.0, "100000"),
            ("%g", 1000000.0, "1e+06"),
            ("%g", 0.0001, "0.0001"),
            ("%g", 0.00001, "1e-05"),
            ("%g", 1.5, "1.5"),
            ("%.3g", 7.1264, "7.13"),
            ("%g", 0.0, "0"),
            ("x%gy%%", 2.0, "x2y%"),
        ] {
            assert_eq!(format(pattern, value), expected, "{pattern}");
        }
    }

    #[test]
    fn bad_formats_are_reported() {
        assert_eq!(parse_format("plain"), Err(FormatError::NoDirective));
        assert_eq!(
            parse_format("%d"),
            Err(FormatError::Unknown("%d".to_string()))
        );
        assert_eq!(parse_format("%f %f"), Err(FormatError::TooMany));
    }
}
