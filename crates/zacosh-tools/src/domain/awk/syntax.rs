//! `awk` 프로그램의 모양 (구문 나무).

use std::rc::Rc;

use zacosh_kernel::domain::regex::Regex;

/// 변수가 사는 곳.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VarRef {
    Global(usize),
    /// 함수의 매개변수나 지역 변수.
    Local(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Binary {
    Add,
    Subtract,
    Multiply,
    Divide,
    Modulo,
    Power,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compare {
    Less,
    LessEqual,
    Equal,
    NotEqual,
    Greater,
    GreaterEqual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    Length,
    Substr,
    Index,
    Split,
    Sub,
    Gsub,
    Gensub,
    Match,
    Sprintf,
    Sin,
    Cos,
    Atan2,
    Exp,
    Log,
    Sqrt,
    Int,
    Rand,
    Srand,
    Tolower,
    Toupper,
    System,
    Close,
    Fflush,
    Systime,
    Strftime,
    Mktime,
    Strtonum,
    And,
    Or,
    Xor,
    Lshift,
    Rshift,
    Compl,
    Asort,
    Asorti,
}

impl Builtin {
    /// 받는 인자 수의 범위.
    pub fn arity(self) -> (usize, usize) {
        match self {
            Self::Length => (0, 1),
            Self::Substr => (2, 3),
            Self::Index => (2, 2),
            Self::Split => (2, 4),
            Self::Sub => (2, 3),
            Self::Gsub => (2, 3),
            Self::Gensub => (3, 4),
            Self::Match => (2, 3),
            Self::Sprintf => (1, usize::MAX),
            Self::Sin => (1, 1),
            Self::Cos => (1, 1),
            Self::Atan2 => (2, 2),
            Self::Exp => (1, 1),
            Self::Log => (1, 1),
            Self::Sqrt => (1, 1),
            Self::Int => (1, 1),
            Self::Rand => (0, 0),
            Self::Srand => (0, 1),
            Self::Tolower => (1, 1),
            Self::Toupper => (1, 1),
            Self::System => (1, 1),
            Self::Close => (1, 2),
            Self::Fflush => (0, 1),
            Self::Systime => (0, 0),
            Self::Strftime => (0, 3),
            Self::Mktime => (1, 2),
            Self::Strtonum => (1, 1),
            Self::And => (2, usize::MAX),
            Self::Or => (2, usize::MAX),
            Self::Xor => (2, usize::MAX),
            Self::Lshift => (2, 2),
            Self::Rshift => (2, 2),
            Self::Compl => (1, 1),
            Self::Asort => (1, 2),
            Self::Asorti => (1, 2),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Length => "length",
            Self::Substr => "substr",
            Self::Index => "index",
            Self::Split => "split",
            Self::Sub => "sub",
            Self::Gsub => "gsub",
            Self::Gensub => "gensub",
            Self::Match => "match",
            Self::Sprintf => "sprintf",
            Self::Sin => "sin",
            Self::Cos => "cos",
            Self::Atan2 => "atan2",
            Self::Exp => "exp",
            Self::Log => "log",
            Self::Sqrt => "sqrt",
            Self::Int => "int",
            Self::Rand => "rand",
            Self::Srand => "srand",
            Self::Tolower => "tolower",
            Self::Toupper => "toupper",
            Self::System => "system",
            Self::Close => "close",
            Self::Fflush => "fflush",
            Self::Systime => "systime",
            Self::Strftime => "strftime",
            Self::Mktime => "mktime",
            Self::Strtonum => "strtonum",
            Self::And => "and",
            Self::Or => "or",
            Self::Xor => "xor",
            Self::Lshift => "lshift",
            Self::Rshift => "rshift",
            Self::Compl => "compl",
            Self::Asort => "asort",
            Self::Asorti => "asorti",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "length" => Self::Length,
            "substr" => Self::Substr,
            "index" => Self::Index,
            "split" => Self::Split,
            "sub" => Self::Sub,
            "gsub" => Self::Gsub,
            "gensub" => Self::Gensub,
            "match" => Self::Match,
            "sprintf" => Self::Sprintf,
            "sin" => Self::Sin,
            "cos" => Self::Cos,
            "atan2" => Self::Atan2,
            "exp" => Self::Exp,
            "log" => Self::Log,
            "sqrt" => Self::Sqrt,
            "int" => Self::Int,
            "rand" => Self::Rand,
            "srand" => Self::Srand,
            "tolower" => Self::Tolower,
            "toupper" => Self::Toupper,
            "system" => Self::System,
            "close" => Self::Close,
            "fflush" => Self::Fflush,
            "systime" => Self::Systime,
            "strftime" => Self::Strftime,
            "mktime" => Self::Mktime,
            "strtonum" => Self::Strtonum,
            "and" => Self::And,
            "or" => Self::Or,
            "xor" => Self::Xor,
            "lshift" => Self::Lshift,
            "rshift" => Self::Rshift,
            "compl" => Self::Compl,
            "asort" => Self::Asort,
            "asorti" => Self::Asorti,
            _ => return None,
        })
    }
}

/// `getline`이 읽는 곳.
#[derive(Debug)]
pub enum Source {
    /// 지금 읽고 있는 입력.
    Main,
    File(Box<Expr>),
    Command(Box<Expr>),
}

#[derive(Debug)]
pub enum Expr {
    Number(f64),
    Str(Rc<str>),
    /// 정규식 글자. 혼자 쓰이면 `$0`과 맞춰 본다. 번호는 `Program::regexes`의 것이다.
    Regex(usize),
    Var(VarRef),
    Field(Box<Expr>),
    Index(VarRef, Vec<Expr>),
    /// 왼쪽 값, 함께 하는 셈(`+=` 등), 오른쪽 값.
    Assign(Box<Expr>, Option<Binary>, Box<Expr>),
    Condition(Box<Expr>, Box<Expr>, Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Negate(Box<Expr>),
    Plus(Box<Expr>),
    Binary(Binary, Box<Expr>, Box<Expr>),
    Compare(Compare, Box<Expr>, Box<Expr>),
    /// `~`와 `!~`. 첫 값은 `!~`인가다.
    Match(bool, Box<Expr>, Box<Expr>),
    Concat(Box<Expr>, Box<Expr>),
    /// `(i, j) in 배열`.
    In(Vec<Expr>, VarRef),
    /// 앞에 붙은 것인가, 더하는 양(1 또는 -1), 왼쪽 값.
    Increment(bool, f64, Box<Expr>),
    /// 함수의 번호와 인자.
    Call(usize, Vec<Expr>),
    Builtin(Builtin, Vec<Expr>),
    Getline(Source, Option<Box<Expr>>),
    /// 괄호로 묶은 여러 식. `print`의 인자나 `in`의 왼쪽에서만 쓴다.
    Group(Vec<Expr>),
}

impl Expr {
    pub fn is_lvalue(&self) -> bool {
        matches!(self, Self::Var(_) | Self::Field(_) | Self::Index(..))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Redirect {
    Truncate,
    Append,
    Pipe,
}

#[derive(Debug)]
pub enum Stmt {
    Expr(Expr),
    Print(Vec<Expr>, Option<(Redirect, Expr)>),
    Printf(Vec<Expr>, Option<(Redirect, Expr)>),
    If(Expr, Box<Stmt>, Option<Box<Stmt>>),
    While(Expr, Box<Stmt>),
    Do(Box<Stmt>, Expr),
    For(Option<Expr>, Option<Expr>, Option<Expr>, Box<Stmt>),
    ForIn(VarRef, VarRef, Box<Stmt>),
    Block(Vec<Stmt>),
    Next,
    NextFile,
    Exit(Option<Expr>),
    Return(Option<Expr>),
    Break,
    Continue,
    /// 배열과, 지울 원소의 첨자. 첨자가 없으면 배열을 비운다.
    Delete(VarRef, Option<Vec<Expr>>),
    /// 이 뒤의 문장이 있는 줄. 오류 메시지에 쓴다.
    Line(usize),
}

#[derive(Debug)]
pub enum Pattern {
    Begin,
    End,
    BeginFile,
    EndFile,
    Always,
    Expr(Expr),
    Range(Expr, Expr),
}

#[derive(Debug)]
pub struct Rule {
    /// 규칙이 시작하는 줄.
    pub line: usize,
    pub pattern: Pattern,
    /// 없으면 `{ print }`다.
    pub action: Option<Vec<Stmt>>,
}

#[derive(Debug)]
pub struct Function {
    pub name: String,
    /// 매개변수의 수 (지역 변수 포함).
    pub parameters: usize,
    /// 매개변수마다, 몸통에서 배열로 쓰는가.
    pub arrays: Vec<bool>,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Default)]
pub struct Program {
    pub rules: Vec<Rule>,
    pub functions: Vec<Function>,
    /// 전역 변수의 이름들. 번호가 `VarRef::Global`의 것이다.
    pub globals: Vec<String>,
    pub regexes: Vec<Regex>,
    /// 읽으면서 알릴 것들: 줄 번호와 말.
    pub warnings: Vec<(usize, String)>,
}

/// 언제나 같은 번호를 쓰는 전역 변수들.
pub const SPECIAL: &[&str] = &[
    "NF",
    "NR",
    "FNR",
    "FS",
    "OFS",
    "ORS",
    "RS",
    "SUBSEP",
    "CONVFMT",
    "OFMT",
    "RSTART",
    "RLENGTH",
    "FILENAME",
    "ENVIRON",
    "ARGC",
    "ARGV",
    "RT",
    "IGNORECASE",
];

pub const NF: usize = 0;
pub const NR: usize = 1;
pub const FNR: usize = 2;
pub const FS: usize = 3;
pub const OFS: usize = 4;
pub const ORS: usize = 5;
pub const RS: usize = 6;
pub const SUBSEP: usize = 7;
pub const CONVFMT: usize = 8;
pub const OFMT: usize = 9;
pub const RSTART: usize = 10;
pub const RLENGTH: usize = 11;
pub const FILENAME: usize = 12;
pub const ENVIRON: usize = 13;
pub const ARGC: usize = 14;
pub const ARGV: usize = 15;
pub const RT: usize = 16;
pub const IGNORECASE: usize = 17;
