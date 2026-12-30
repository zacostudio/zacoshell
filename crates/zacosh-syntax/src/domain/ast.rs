//! 쉘 프로그램의 추상 구문 트리(AST). bash 문법을 기준으로 한다.

use std::sync::{Arc, OnceLock};

/// 스크립트 전체, 또는 명령 치환 안의 명령 목록.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub items: Vec<ListItem>,
}

/// 목록의 한 항목: `;`, `&`, 줄바꿈으로 끝나는 AND-OR 목록.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListItem {
    pub and_or: AndOr,
    /// `&`로 끝나면 백그라운드로 실행한다.
    pub background: bool,
    /// 이 항목 뒤에서 줄이 끝난다. bash는 줄 단위로 읽어 실행하므로, 확장 오류가 나면
    /// 같은 줄의 남은 명령을 버릴 때 이 표시를 쓴다.
    pub ends_line: bool,
}

/// `&&`와 `||`로 이어진 파이프라인들. 왼쪽부터 차례로 평가한다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AndOr {
    pub first: Pipeline,
    pub rest: Vec<(AndOrOp, Pipeline)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AndOrOp {
    /// `&&`
    And,
    /// `||`
    Or,
}

/// `|`로 이어진 명령들.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pipeline {
    /// 앞에 `!`가 붙었다.
    pub negated: bool,
    /// 앞에 `time`이 붙었다.
    pub timed: Option<TimeFormat>,
    pub commands: Vec<Command>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeFormat {
    /// `time`
    Default,
    /// `time -p`
    Posix,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Simple(SimpleCommand),
    /// 복합 명령, 그 리디렉션, 시작하는 줄 번호.
    Compound(CompoundCommand, Vec<Redirect>, usize),
    FunctionDefinition(FunctionDefinition),
}

/// 단순 명령: 변수 할당, 명령 이름과 인자, 리디렉션.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimpleCommand {
    /// 명령이 시작한 줄(1부터). 실행 중 오류 메시지에 쓴다.
    pub line: usize,
    pub assignments: Vec<Assignment>,
    pub words: Vec<CommandWord>,
    pub redirects: Vec<Redirect>,
}

/// 명령 이름 또는 인자.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandWord {
    Word(Word),
    /// `declare`, `local`, `export`, `readonly`, `typeset` 뒤에 온 `이름=값` 인자.
    /// 일반 인자와 달리 필드 분할과 글롭을 하지 않고, 배열 리터럴도 쓸 수 있다.
    Assignment(Assignment),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assignment {
    pub name: String,
    /// `이름[첨자]=값`의 첨자.
    pub index: Option<Word>,
    /// `+=`이면 덧붙인다.
    pub append: bool,
    pub value: AssignmentValue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssignmentValue {
    Scalar(Word),
    /// `이름=(값 [키]=값 ...)`
    Array(Vec<ArrayElement>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArrayElement {
    pub key: Option<Word>,
    pub value: Word,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompoundCommand {
    /// `{ ...; }`
    BraceGroup(Vec<ListItem>),
    /// `( ... )`
    Subshell(Vec<ListItem>),
    /// `if`와 `elif` 가지들, 그리고 `else`.
    If {
        branches: Vec<IfBranch>,
        else_body: Option<Vec<ListItem>>,
    },
    While {
        condition: Vec<ListItem>,
        body: Vec<ListItem>,
    },
    Until {
        condition: Vec<ListItem>,
        body: Vec<ListItem>,
    },
    /// `words`가 `None`이면 `in`이 생략된 것이며 위치 매개변수를 순회한다.
    For {
        variable: String,
        words: Option<Vec<Word>>,
        body: Vec<ListItem>,
    },
    /// `for (( 초기화; 조건; 갱신 ))`
    ArithmeticFor {
        init: Word,
        condition: Word,
        update: Word,
        body: Vec<ListItem>,
    },
    /// `select 이름 [in 단어...]`
    Select {
        variable: String,
        words: Option<Vec<Word>>,
        body: Vec<ListItem>,
    },
    Case {
        subject: Word,
        arms: Vec<CaseArm>,
    },
    /// `(( 식 ))`
    Arithmetic(Word),
    /// `[[ 식 ]]`
    Conditional(ConditionalExpression),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IfBranch {
    pub condition: Vec<ListItem>,
    pub body: Vec<ListItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseArm {
    pub patterns: Vec<Word>,
    pub body: Vec<ListItem>,
    pub terminator: CaseTerminator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseTerminator {
    /// `;;`: `case`를 끝낸다.
    Break,
    /// `;&`: 다음 가지의 본문을 이어서 실행한다.
    FallThrough,
    /// `;;&`: 다음 가지의 패턴부터 다시 검사한다.
    TestNext,
}

/// `[[ ]]` 안의 식.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConditionalExpression {
    /// 단어 하나: 빈 문자열이 아니면 참.
    Word(Word),
    /// `-f 파일`, `-z 문자열` 등.
    Unary {
        op: String,
        operand: Word,
    },
    /// `==`, `!=`, `=~`, `<`, `>`, `-eq` 등. `==`와 `!=`의 오른쪽은 패턴, `=~`의 오른쪽은 정규식이다.
    Binary {
        left: Word,
        op: String,
        right: Word,
    },
    Not(Box<ConditionalExpression>),
    And(Box<ConditionalExpression>, Box<ConditionalExpression>),
    Or(Box<ConditionalExpression>, Box<ConditionalExpression>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionDefinition {
    pub name: String,
    pub body: Box<CompoundCommand>,
    pub redirects: Vec<Redirect>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Redirect {
    File {
        fd: Option<u32>,
        op: RedirectOp,
        target: Word,
    },
    /// `{이름}>파일`: 쉘이 비어 있는 fd를 골라 열고 그 번호를 변수에 넣는다. `{이름}>&-`는 그 fd를 닫는다.
    Named {
        name: String,
        redirect: Box<Redirect>,
    },
    HereDoc {
        fd: Option<u32>,
        body: HereDocBody,
    },
    /// `<<< 단어`
    HereString {
        fd: Option<u32>,
        word: Word,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedirectOp {
    /// `<`
    Input,
    /// `>`
    Output,
    /// `>>`
    Append,
    /// `>|`
    Clobber,
    /// `<>`
    ReadWrite,
    /// `<&`
    DupInput,
    /// `>&`
    DupOutput,
    /// `&>`: 표준 출력과 표준 오류를 함께 보낸다.
    OutputBoth,
    /// `&>>`
    AppendBoth,
}

/// here-document 본문. `<<-`의 탭 제거는 이미 적용된 상태다.
///
/// 본문은 리디렉션 연산자가 있는 줄이 끝난 뒤에야 읽을 수 있으므로,
/// 파서가 리디렉션 노드를 먼저 만들고 본문을 나중에 채운다.
/// 파싱이 성공해 AST가 반환된 뒤에는 항상 채워져 있다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HereDocBody(Arc<OnceLock<Word>>);

impl HereDocBody {
    pub(crate) fn pending() -> Self {
        Self(Arc::new(OnceLock::new()))
    }

    pub(crate) fn fill(&self, body: Word) {
        self.0
            .set(body)
            .expect("here-document 본문은 한 번만 채운다");
    }

    pub fn word(&self) -> &Word {
        self.0
            .get()
            .expect("파싱이 끝난 here-document는 본문이 채워져 있다")
    }
}

/// 단어: 확장되기 전의 조각들.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word {
    pub parts: Vec<WordPart>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WordPart {
    /// 따옴표 밖의 글자. 중괄호 확장, 틸드 확장, 필드 분할, 글롭의 대상이다.
    Literal(String),
    /// 작은따옴표 안의 글자, 백슬래시로 이스케이프한 글자, `$'...'`를 풀어낸 글자. 그대로 쓴다.
    QuotedLiteral(String),
    /// 큰따옴표 안. 안쪽의 `Literal`은 따옴표 안의 글자로 취급한다.
    DoubleQuoted(Vec<WordPart>),
    /// `$name`, `${name}`, `${name:-word}` 등.
    Parameter(ParameterExpansion),
    /// `$(...)`와 백틱.
    CommandSubstitution(Program),
    /// `$((...))`. 안의 식은 확장을 거친 뒤 계산한다.
    Arithmetic(Word),
    /// `<(...)`(`output`이 거짓)와 `>(...)`(참).
    ProcessSubstitution { output: bool, program: Program },
    /// 형식이 잘못된 `${...}`. bash처럼 구문 오류가 아니라 확장할 때 오류를 낸다. 원문을 담는다.
    BadSubstitution(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParameterExpansion {
    /// 변수 이름, 위치 매개변수 번호, 또는 특수 매개변수(`@ * # ? - $ !`) 한 글자.
    pub name: String,
    /// `${name[첨자]}`의 첨자. `@`와 `*`도 여기에 글자로 들어온다.
    pub index: Option<Word>,
    /// `${!name}`: 간접 참조. 첨자가 `@`나 `*`이면 배열의 키 목록이다.
    pub indirect: bool,
    pub op: Option<ParameterOp>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParameterOp {
    /// `${#name}`
    Length,
    /// `${name-word}` 계열. `colon`이면 빈 값도 설정되지 않은 것으로 본다.
    Substitute {
        kind: SubstituteKind,
        colon: bool,
        word: Word,
    },
    /// `${name#pattern}`(`longest`가 거짓), `${name##pattern}`(참)
    RemovePrefix { longest: bool, pattern: Word },
    /// `${name%pattern}`, `${name%%pattern}`
    RemoveSuffix { longest: bool, pattern: Word },
    /// `${name:offset}`, `${name:offset:length}`. 둘 다 산술식이다.
    Substring { offset: Word, length: Option<Word> },
    /// `${name/pattern/replacement}` 계열.
    Replace {
        mode: ReplaceMode,
        pattern: Word,
        replacement: Word,
    },
    /// `${name^pattern}`, `${name^^pattern}`(대문자), `${name,pattern}`, `${name,,pattern}`(소문자).
    CaseModify {
        upper: bool,
        all: bool,
        pattern: Word,
    },
    /// `${name~pattern}`(첫 글자), `${name~~pattern}`(모든 글자): 대소문자를 뒤집는다.
    CaseToggle { all: bool, pattern: Word },
    /// `${name@Q}` 등의 변환. 글자 하나다.
    Transform(char),
    /// `${!prefix*}`(`at`이 거짓), `${!prefix@}`(참): 접두사로 시작하는 변수 이름들.
    NamesWithPrefix { at: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubstituteKind {
    /// `-`: 기본값 사용
    Default,
    /// `=`: 기본값 할당
    Assign,
    /// `?`: 오류
    Error,
    /// `+`: 대체값 사용
    Alternative,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplaceMode {
    /// `/`: 첫 일치
    First,
    /// `//`: 모든 일치
    All,
    /// `/#`: 앞에서 일치
    Prefix,
    /// `/%`: 뒤에서 일치
    Suffix,
}
