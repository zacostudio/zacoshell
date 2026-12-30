//! 파서 테스트. AST를 짧은 표기로 바꿔 기대값과 비교한다.
//!
//! 표기: 단순 명령 `(cmd [이름=값] 단어... 리디렉션...)`, 파이프라인 `(pipe a b)`, `!`는 `(not a)`,
//! `&&`/`||`는 `(and a b)`/`(or a b)`, 목록은 `; `로 잇고 백그라운드는 ` &`를 붙인다.
//! 단어 안에서 작은따옴표와 이스케이프는 `'...'`, 매개변수는 `${...}`, 명령 치환은 `$(...)`,
//! 산술 확장은 `$[...]`로 적는다. 리디렉션은 `fd연산자:대상`이다.

use super::Parser;
use crate::domain::ast::*;
use crate::domain::error::ParseError;

fn parse(source: &str) -> Result<Program, ParseError> {
    Parser::new(source).parse_program()
}

/// 파싱 결과의 짧은 표기. 오류는 `ERROR: ...` 또는 `INCOMPLETE: ...`로 적는다.
fn dump(source: &str) -> String {
    match parse(source) {
        Ok(program) => list(&program.items),
        Err(error) if error.incomplete => format!("INCOMPLETE: {}", error.message),
        Err(error) => format!("ERROR: {}", error.message),
    }
}

fn list(items: &[ListItem]) -> String {
    let shown: Vec<String> = items
        .iter()
        .map(|item| {
            let suffix = if item.background { " &" } else { "" };
            format!("{}{suffix}", and_or(&item.and_or))
        })
        .collect();
    shown.join("; ")
}

fn and_or(node: &AndOr) -> String {
    let mut shown = pipeline(&node.first);
    for (op, next) in &node.rest {
        let name = match op {
            AndOrOp::And => "and",
            AndOrOp::Or => "or",
        };
        shown = format!("({name} {shown} {})", pipeline(next));
    }
    shown
}

fn pipeline(node: &Pipeline) -> String {
    let commands: Vec<String> = node.commands.iter().map(command).collect();
    let shown = match commands.as_slice() {
        [only] => only.clone(),
        _ => format!("(pipe {})", commands.join(" ")),
    };
    let shown = match node.timed {
        Some(TimeFormat::Default) => format!("(time {shown})").replace(" (pipe )", ""),
        Some(TimeFormat::Posix) => format!("(time-p {shown})").replace(" (pipe )", ""),
        None => shown,
    };
    if node.negated {
        format!("(not {shown})")
    } else {
        shown
    }
}

fn command(node: &Command) -> String {
    match node {
        Command::Simple(simple) => {
            let mut shown = vec!["cmd".to_string()];
            shown.extend(simple.assignments.iter().map(assignment));
            shown.extend(simple.words.iter().map(|w| match w {
                CommandWord::Word(w) => word(w),
                CommandWord::Assignment(a) => assignment(a),
            }));
            shown.extend(simple.redirects.iter().map(redirect));
            format!("({})", shown.join(" "))
        }
        Command::Compound(inner, redirects, _) if redirects.is_empty() => compound(inner),
        Command::Compound(inner, redirects, _) => {
            format!(
                "(redirected {}{})",
                compound(inner),
                redirect_suffix(redirects)
            )
        }
        Command::FunctionDefinition(function) => format!(
            "(fn {} {}{})",
            function.name,
            compound(&function.body),
            redirect_suffix(&function.redirects)
        ),
    }
}

fn assignment(node: &Assignment) -> String {
    let index = match &node.index {
        Some(index) => format!("[{}]", word(index)),
        None => String::new(),
    };
    let op = if node.append { "+=" } else { "=" };
    let value = match &node.value {
        AssignmentValue::Scalar(value) => word(value),
        AssignmentValue::Array(elements) => {
            let shown: Vec<String> = elements
                .iter()
                .map(|element| match &element.key {
                    Some(key) => format!("[{}]={}", word(key), word(&element.value)),
                    None => word(&element.value),
                })
                .collect();
            format!("({})", shown.join(" "))
        }
    };
    format!("[{}{index}{op}{value}]", node.name)
}

fn conditional(node: &ConditionalExpression) -> String {
    match node {
        ConditionalExpression::Word(w) => word(w),
        ConditionalExpression::Unary { op, operand } => format!("({op} {})", word(operand)),
        ConditionalExpression::Binary { left, op, right } => {
            format!("({} {op} {})", word(left), word(right))
        }
        ConditionalExpression::Not(inner) => format!("(! {})", conditional(inner)),
        ConditionalExpression::And(a, b) => format!("({} && {})", conditional(a), conditional(b)),
        ConditionalExpression::Or(a, b) => format!("({} || {})", conditional(a), conditional(b)),
    }
}

fn redirect_suffix(redirects: &[Redirect]) -> String {
    redirects
        .iter()
        .map(|r| format!(" {}", redirect(r)))
        .collect()
}

fn compound(node: &CompoundCommand) -> String {
    match node {
        CompoundCommand::BraceGroup(body) => format!("{{ {} }}", list(body)),
        CompoundCommand::Subshell(body) => format!("(subshell {})", list(body)),
        CompoundCommand::If {
            branches,
            else_body,
        } => {
            let mut shown = "(if".to_string();
            for branch in branches {
                shown += &format!(" [{}] [{}]", list(&branch.condition), list(&branch.body));
            }
            if let Some(body) = else_body {
                shown += &format!(" else [{}]", list(body));
            }
            shown + ")"
        }
        CompoundCommand::While { condition, body } => {
            format!("(while [{}] [{}])", list(condition), list(body))
        }
        CompoundCommand::Until { condition, body } => {
            format!("(until [{}] [{}])", list(condition), list(body))
        }
        CompoundCommand::For {
            variable,
            words,
            body,
        } => {
            let items = match words {
                Some(words) => format!(" in ({})", join_words(words, " ")),
                None => String::new(),
            };
            format!("(for {variable}{items} [{}])", list(body))
        }
        CompoundCommand::ArithmeticFor {
            init,
            condition,
            update,
            body,
        } => format!(
            "(for3 [{}] [{}] [{}] [{}])",
            word(init),
            word(condition),
            word(update),
            list(body)
        ),
        CompoundCommand::Select {
            variable,
            words,
            body,
        } => {
            let items = match words {
                Some(words) => format!(" in ({})", join_words(words, " ")),
                None => String::new(),
            };
            format!("(select {variable}{items} [{}])", list(body))
        }
        CompoundCommand::Arithmetic(expression) => format!("(arith {})", word(expression)),
        CompoundCommand::Conditional(expression) => format!("(cond {})", conditional(expression)),
        CompoundCommand::Case { subject, arms } => {
            let mut shown = format!("(case {}", word(subject));
            for arm in arms {
                let marker = match arm.terminator {
                    CaseTerminator::Break => "",
                    CaseTerminator::FallThrough => " ;&",
                    CaseTerminator::TestNext => " ;;&",
                };
                shown += &format!(
                    " ({}{marker} [{}])",
                    join_words(&arm.patterns, "|"),
                    list(&arm.body)
                );
            }
            shown + ")"
        }
    }
}

fn join_words(words: &[Word], separator: &str) -> String {
    words.iter().map(word).collect::<Vec<_>>().join(separator)
}

fn redirect(node: &Redirect) -> String {
    let show_fd = |fd: &Option<u32>| fd.map(|n| n.to_string()).unwrap_or_default();
    match node {
        Redirect::File { fd, op, target } => {
            let op = match op {
                RedirectOp::Input => "<",
                RedirectOp::Output => ">",
                RedirectOp::Append => ">>",
                RedirectOp::Clobber => ">|",
                RedirectOp::ReadWrite => "<>",
                RedirectOp::DupInput => "<&",
                RedirectOp::DupOutput => ">&",
                RedirectOp::OutputBoth => "&>",
                RedirectOp::AppendBoth => "&>>",
            };
            format!("{}{op}:{}", show_fd(fd), word(target))
        }
        Redirect::Named {
            name,
            redirect: inner,
        } => format!("{{{name}}}{}", redirect(inner)),
        Redirect::HereDoc { fd, body } => format!("{}<<:{}", show_fd(fd), word(body.word())),
        Redirect::HereString { fd, word: text } => format!("{}<<<:{}", show_fd(fd), word(text)),
    }
}

fn word(node: &Word) -> String {
    node.parts.iter().map(part).collect()
}

fn part(node: &WordPart) -> String {
    match node {
        WordPart::Literal(text) => text.clone(),
        WordPart::QuotedLiteral(text) => format!("'{text}'"),
        WordPart::DoubleQuoted(parts) => {
            format!("\"{}\"", parts.iter().map(part).collect::<String>())
        }
        WordPart::Parameter(parameter) => {
            let bang = if parameter.indirect { "!" } else { "" };
            let index = match &parameter.index {
                Some(index) => format!("[{}]", word(index)),
                None => String::new(),
            };
            let name = format!("{bang}{}{index}", parameter.name);
            let doubled = |flag: bool, symbol: &str| {
                if flag {
                    symbol.repeat(2)
                } else {
                    symbol.to_string()
                }
            };
            match &parameter.op {
                None => format!("${{{name}}}"),
                Some(ParameterOp::Length) => format!("${{#{name}}}"),
                Some(ParameterOp::Substitute {
                    kind,
                    colon,
                    word: value,
                }) => {
                    let colon = if *colon { ":" } else { "" };
                    let symbol = match kind {
                        SubstituteKind::Default => '-',
                        SubstituteKind::Assign => '=',
                        SubstituteKind::Error => '?',
                        SubstituteKind::Alternative => '+',
                    };
                    format!("${{{name}{colon}{symbol}{}}}", word(value))
                }
                Some(ParameterOp::RemovePrefix { longest, pattern }) => {
                    format!("${{{name}{}{}}}", doubled(*longest, "#"), word(pattern))
                }
                Some(ParameterOp::RemoveSuffix { longest, pattern }) => {
                    format!("${{{name}{}{}}}", doubled(*longest, "%"), word(pattern))
                }
                Some(ParameterOp::Substring { offset, length }) => match length {
                    Some(length) => format!("${{{name}:{}:{}}}", word(offset), word(length)),
                    None => format!("${{{name}:{}}}", word(offset)),
                },
                Some(ParameterOp::Replace {
                    mode,
                    pattern,
                    replacement,
                }) => {
                    let mode = match mode {
                        ReplaceMode::First => "/",
                        ReplaceMode::All => "//",
                        ReplaceMode::Prefix => "/#",
                        ReplaceMode::Suffix => "/%",
                    };
                    format!("${{{name}{mode}{}/{}}}", word(pattern), word(replacement))
                }
                Some(ParameterOp::CaseModify {
                    upper,
                    all,
                    pattern,
                }) => {
                    let symbol = if *upper { "^" } else { "," };
                    format!("${{{name}{}{}}}", doubled(*all, symbol), word(pattern))
                }
                Some(ParameterOp::CaseToggle { all, pattern }) => {
                    format!("${{{name}{}{}}}", doubled(*all, "~"), word(pattern))
                }
                Some(ParameterOp::Transform(kind)) => format!("${{{name}@{kind}}}"),
                Some(ParameterOp::NamesWithPrefix { at }) => {
                    format!("${{!{name}{}}}", if *at { "@" } else { "*" })
                }
            }
        }
        WordPart::CommandSubstitution(program) => format!("$({})", list(&program.items)),
        WordPart::Arithmetic(expression) => format!("$[{}]", word(expression)),
        WordPart::ProcessSubstitution { output, program } => {
            format!(
                "{}({})",
                if *output { ">" } else { "<" },
                list(&program.items)
            )
        }
        WordPart::BadSubstitution(raw) => format!("<bad {raw}>"),
    }
}

#[track_caller]
fn check(source: &str, expected: &str) {
    assert_eq!(dump(source), expected, "source: {source:?}");
}

// ---- 단순 명령 ----

#[test]
fn simple_commands_and_lists() {
    check("", "");
    check("\n\n  # 주석뿐\n", "");
    check("echo hello world", "(cmd echo hello world)");
    check("a; b\nc", "(cmd a); (cmd b); (cmd c)");
    check("sleep 1 & echo done", "(cmd sleep 1) &; (cmd echo done)");
    check("a &", "(cmd a) &");
}

#[test]
fn comments_and_line_continuations() {
    check(
        "echo a # comment\necho b \\\n c",
        "(cmd echo a); (cmd echo b c)",
    );
    check("echo a#b", "(cmd echo a#b)");
    check("ec\\\nho hi", "(cmd echo hi)");
}

#[test]
fn crlf_line_endings_are_read_as_lf() {
    check(
        "echo a\r\nif b\r\nthen c\r\nfi\r\n",
        "(cmd echo a); (if [(cmd b)] [(cmd c)])",
    );
}

#[test]
fn assignments_come_only_before_the_command_name() {
    check(
        "a=1 b= c=\"x y\" cmd arg",
        "(cmd [a=1] [b=] [c=\"x y\"] cmd arg)",
    );
    check("a=1", "(cmd [a=1])");
    check("echo a=1", "(cmd echo a=1)");
    check("1a=b", "(cmd 1a=b)");
    check("=b", "(cmd =b)");
    check("'a'=b", "(cmd 'a'=b)");
    check("a=$b$(c)", "(cmd [a=${b}$((cmd c))])");
}

#[test]
fn reserved_words_are_plain_words_outside_command_position() {
    check("echo if then fi", "(cmd echo if then fi)");
    check("{ echo }; }", "{ (cmd echo }) }");
    check("'if' a", "(cmd 'if' a)");
}

// ---- 따옴표 ----

#[test]
fn quoting() {
    check(
        "echo 'a b' \"c $d\" e\\ f",
        "(cmd echo 'a b' \"c ${d}\" e' 'f)",
    );
    check("echo '' \"\"", "(cmd echo '' \"\")");
    check("echo 'a'\\''b'", "(cmd echo 'a'b')");
    check("echo \"a\\\"b\\$c\\\\d\\e\"", "(cmd echo \"a\"b$c\\d\\e\")");
    check("echo \"a\\\nb\"", "(cmd echo \"ab\")");
    check("echo a\"b\"'c'", "(cmd echo a\"b\"'c')");
    check("echo \"multi\nline\"", "(cmd echo \"multi\nline\")");
}

// ---- 파이프라인과 AND-OR ----

#[test]
fn pipelines() {
    check("a | b | c", "(pipe (cmd a) (cmd b) (cmd c))");
    check("a |\n\n b", "(pipe (cmd a) (cmd b))");
    check("! a", "(not (cmd a))");
    check("! a | b", "(not (pipe (cmd a) (cmd b)))");
}

#[test]
fn and_or_lists_are_left_associative() {
    check("a && b || c", "(or (and (cmd a) (cmd b)) (cmd c))");
    check("a || b && c", "(and (or (cmd a) (cmd b)) (cmd c))");
    check("a &&\n\n b", "(and (cmd a) (cmd b))");
    check(
        "a | b && ! c &",
        "(and (pipe (cmd a) (cmd b)) (not (cmd c))) &",
    );
}

// ---- 리디렉션 ----

#[test]
fn redirections() {
    check(
        "cmd <in >out 2>>err 2>&1 <&- >|f <>rw",
        "(cmd cmd <:in >:out 2>>:err 2>&:1 <&:- >|:f <>:rw)",
    );
    check(">f", "(cmd >:f)");
    check("> f cmd a", "(cmd cmd a >:f)");
    check("a=1 <in cmd", "(cmd [a=1] cmd <:in)");
    check("cmd >\"$dir/out file\"", "(cmd cmd >:\"${dir}/out file\")");
}

#[test]
fn a_number_is_an_fd_only_when_it_touches_the_operator() {
    check("echo 2>f", "(cmd echo 2>:f)");
    check("echo 2 >f", "(cmd echo 2 >:f)");
    check("echo a2>f", "(cmd echo a2 >:f)");
    check("echo 10<f", "(cmd echo 10<:f)");
}

#[test]
fn here_documents() {
    check(
        "cat <<EOF\nhello $name\nEOF\necho after",
        "(cmd cat <<:\"hello ${name}\n\"); (cmd echo after)",
    );
    check("cat <<EOF\nEOF\n", "(cmd cat <<:\"\")");
    check(
        "cat <<EOF\nlast line is the delimiter\nEOF",
        "(cmd cat <<:\"last line is the delimiter\n\")",
    );
    check("cat 3<<EOF\nx\nEOF\n", "(cmd cat 3<<:\"x\n\")");
}

#[test]
fn a_quoted_here_document_delimiter_disables_expansion() {
    check("cat <<'EOF'\n$x `y`\nEOF\n", "(cmd cat <<:'$x `y`\n')");
    check("cat <<\"EOF\"\n$x\nEOF\n", "(cmd cat <<:'$x\n')");
    check("cat <<\\EOF\n$x\nEOF\n", "(cmd cat <<:'$x\n')");
}

#[test]
fn here_document_bodies_follow_double_quote_rules_except_for_quotes() {
    check(
        "cat <<EOF\n\"q\" \\$x \\\\ $(cmd) \\\"\nEOF\n",
        "(cmd cat <<:\"\"q\" $x \\ $((cmd cmd)) \\\"\n\")",
    );
}

#[test]
fn here_document_tab_stripping_and_ordering() {
    check(
        "cat <<-EOF\n\tline\n\t\tindented\n\tEOF\n",
        "(cmd cat <<:\"line\nindented\n\")",
    );
    check("cat <<EOF\n\tkept\nEOF\n", "(cmd cat <<:\"\tkept\n\")");
    check(
        "cat <<A <<B\na\nA\nb\nB\n",
        "(cmd cat <<:\"a\n\" <<:\"b\n\")",
    );
    check(
        "cat <<EOF | wc -l\nx\nEOF\necho next",
        "(pipe (cmd cat <<:\"x\n\") (cmd wc -l)); (cmd echo next)",
    );
    check(
        "if cat <<EOF\nx\nEOF\nthen a; fi",
        "(if [(cmd cat <<:\"x\n\")] [(cmd a)])",
    );
}

// ---- 복합 명령 ----

#[test]
fn groups_and_subshells() {
    check("{ a; b; }", "{ (cmd a); (cmd b) }");
    check("{\n a\n b\n}", "{ (cmd a); (cmd b) }");
    check("(a; b)", "(subshell (cmd a); (cmd b))");
    check("( (a) )", "(subshell (subshell (cmd a)))");
    check("{ a; } >f 2>&1", "(redirected { (cmd a) } >:f 2>&:1)");
    check("(a) | { b; }", "(pipe (subshell (cmd a)) { (cmd b) })");
}

#[test]
fn if_commands() {
    check("if a; then b; fi", "(if [(cmd a)] [(cmd b)])");
    check(
        "if a\nthen b\nelif c\nthen d\nelse e\nfi",
        "(if [(cmd a)] [(cmd b)] [(cmd c)] [(cmd d)] else [(cmd e)])",
    );
    check(
        "if a; b; then c; d; else e; fi",
        "(if [(cmd a); (cmd b)] [(cmd c); (cmd d)] else [(cmd e)])",
    );
    check(
        "if if a; then b; fi; then c; fi",
        "(if [(if [(cmd a)] [(cmd b)])] [(cmd c)])",
    );
}

#[test]
fn loops() {
    check("while a; do b; done", "(while [(cmd a)] [(cmd b)])");
    check("until a\ndo\n b\ndone", "(until [(cmd a)] [(cmd b)])");
    check(
        "while a; do b; done <in | c",
        "(pipe (redirected (while [(cmd a)] [(cmd b)]) <:in) (cmd c))",
    );
}

#[test]
fn for_loops() {
    check(
        "for x in a b c; do echo $x; done",
        "(for x in (a b c) [(cmd echo ${x})])",
    );
    check("for x in a\ndo :\ndone", "(for x in (a) [(cmd :)])");
    check("for x\nin a\ndo :\ndone", "(for x in (a) [(cmd :)])");
    check("for x in; do :; done", "(for x in () [(cmd :)])");
    check("for x do :; done", "(for x [(cmd :)])");
    check("for x; do :; done", "(for x [(cmd :)])");
    check("for x\ndo :; done", "(for x [(cmd :)])");
}

#[test]
fn case_commands() {
    check(
        "case $x in a|b) echo ab;; (c) echo c;& *) ;; esac",
        "(case ${x} (a|b [(cmd echo ab)]) (c ;& [(cmd echo c)]) (* []))",
    );
    check(
        "case x in\n  a)\n    echo a\n    ;;\n  b) echo b\nesac",
        "(case x (a [(cmd echo a)]) (b [(cmd echo b)]))",
    );
    check("case x in esac", "(case x)");
    check("case x\nin\nesac", "(case x)");
    check(
        "case \"$x\" in 'a b') c;; esac",
        "(case \"${x}\" ('a b' [(cmd c)]))",
    );
}

#[test]
fn function_definitions() {
    check("f() { echo hi; }", "(fn f { (cmd echo hi) })");
    check("f ( )\n( a ) >log", "(fn f (subshell (cmd a)) >:log)");
    check("f() if a; then b; fi", "(fn f (if [(cmd a)] [(cmd b)]))");
    check("f() { a; }; f", "(fn f { (cmd a) }); (cmd f)");
}

// ---- 확장 ----

#[test]
fn simple_parameters() {
    check(
        "echo $a ${b} $1 $# $? $@ $* $- ${10} $$ $!",
        "(cmd echo ${a} ${b} ${1} ${#} ${?} ${@} ${*} ${-} ${10} ${$} ${!})",
    );
    check("echo $a_b.c $12", "(cmd echo ${a_b}.c ${1}2)");
    check("echo $ $% a$ \"$\"", "(cmd echo $ $% a$ \"$\")");
}

#[test]
fn parameter_operators() {
    check(
        "echo ${a:-x} ${a-x} ${a:=x} ${a=x} ${a:?x} ${a?x} ${a:+x} ${a+x}",
        "(cmd echo ${a:-x} ${a-x} ${a:=x} ${a=x} ${a:?x} ${a?x} ${a:+x} ${a+x})",
    );
    check(
        "echo ${#a} ${#} ${#1} ${#?} ${a#p} ${a##p*} ${a%p} ${a%%p}",
        "(cmd echo ${#a} ${#} ${#1} ${#?} ${a#p} ${a##p*} ${a%p} ${a%%p})",
    );
    check("echo ${a:-} ${a#}", "(cmd echo ${a:-} ${a#})");
}

#[test]
fn words_inside_parameter_operators() {
    check("echo ${a:-b c}", "(cmd echo ${a:-b c})");
    check(
        "echo ${a:-$b} ${a:-${b:-c}}",
        "(cmd echo ${a:-${b}} ${a:-${b:-c}})",
    );
    check(
        "echo ${a:-'x }'} ${a:-\\}}",
        "(cmd echo ${a:-'x }'} ${a:-'}'})",
    );
    check("echo \"${a:-b c}\"", "(cmd echo \"${a:-b c}\")");
    check("echo \"${a:-'b'}\"", "(cmd echo \"${a:-'b'}\")");
    check("echo \"${a:-\"b c\"}\"", "(cmd echo \"${a:-\"b c\"}\")");
    check("echo ${a:-$(b)}", "(cmd echo ${a:-$((cmd b))})");
}

#[test]
fn command_substitutions() {
    check(
        "echo $(ls -l | wc) `date`",
        "(cmd echo $((pipe (cmd ls -l) (cmd wc))) $((cmd date)))",
    );
    check("echo $()", "(cmd echo $())");
    check(
        "echo \"$(echo \"a b\")\"",
        "(cmd echo \"$((cmd echo \"a b\"))\")",
    );
    check("echo $(a; b)c", "(cmd echo $((cmd a); (cmd b))c)");
    check(
        "echo $(echo $(echo x))",
        "(cmd echo $((cmd echo $((cmd echo x)))))",
    );
    check("echo $(\n a\n b\n)", "(cmd echo $((cmd a); (cmd b)))");
}

#[test]
fn command_substitution_can_hold_any_command() {
    check(
        "x=$(case a in a) echo y;; esac)",
        "(cmd [x=$((case a (a [(cmd echo y)])))])",
    );
    check("echo $( (a) )", "(cmd echo $((subshell (cmd a))))");
    check(
        "echo $(cat <<EOF\nbody )\nEOF\n)",
        "(cmd echo $((cmd cat <<:\"body )\n\")))",
    );
    check("echo $(echo ')')", "(cmd echo $((cmd echo ')')))");
}

#[test]
fn backquotes() {
    check("echo `echo \\$x`", "(cmd echo $((cmd echo ${x})))");
    check(
        "echo `echo \\`date\\``",
        "(cmd echo $((cmd echo $((cmd date)))))",
    );
    check(
        "echo \"`echo \\\"a b\\\"`\"",
        "(cmd echo \"$((cmd echo \"a b\"))\")",
    );
    check("echo `a\\b`", "(cmd echo $((cmd a'b')))");
}

#[test]
fn arithmetic_expansions() {
    check("echo $((1 + $x))", "(cmd echo $[1 + ${x}])");
    check("echo $(( (1+2)*3 ))", "(cmd echo $[ (1+2)*3 ])");
    check("echo \"$((a<b))\"", "(cmd echo \"$[a<b]\")");
    check("echo $(($(a)+`b`))", "(cmd echo $[$((cmd a))+$((cmd b))])");
}

#[test]
fn double_parenthesis_that_is_not_arithmetic_is_a_command_substitution() {
    check(
        "echo $((echo a); echo b)",
        "(cmd echo $((subshell (cmd echo a)); (cmd echo b)))",
    );
}

// ---- 오류 ----

#[test]
fn syntax_errors() {
    let unexpected = |token: &str| format!("ERROR: syntax error near unexpected token `{token}'");
    check("a )", &unexpected(")"));
    check("a ;; b", &unexpected(";;"));
    check("a; ; b", &unexpected(";"));
    check("&", &unexpected("&"));
    check("| a", &unexpected("|"));
    check("a | | b", &unexpected("|"));
    check("a && && b", &unexpected("&&"));
    check("a &&\n; b", &unexpected(";"));
    check("fi", &unexpected("fi"));
    check("if then a; fi", &unexpected("then"));
    check("if a; then fi", &unexpected("fi"));
    check("while a; do done", &unexpected("done"));
    check("( )", &unexpected(")"));
    check("{ }", &unexpected("}"));
    check("for x in a do :; done", &unexpected("done"));
    check("case x in a) b;; c esac", &unexpected("esac"));
    check("cmd > ;", &unexpected(";"));
    check("cmd 2> | a", &unexpected("|"));
    check("f() { a; } b", &unexpected("b"));
    check("a b() { c; }", &unexpected("("));
}

#[test]
fn other_syntax_errors() {
    check(
        "f() echo hi",
        "ERROR: syntax error near unexpected token `echo'",
    );
    check(
        "function f echo",
        "ERROR: syntax error near unexpected token `echo'",
    );
    check(
        "echo a=(1 2)",
        "ERROR: syntax error near unexpected token `('",
    );
    check("a=(1 | 2)", "ERROR: syntax error near unexpected token `|'");
    check(
        "for ((i=0; i<3)); do :; done",
        "ERROR: syntax error: expected three expressions in `for ((...))'",
    );
    check(
        "[[ a b ]]",
        "ERROR: syntax error in conditional expression: unexpected token `b'",
    );
    check(
        "[[ a == ]]",
        "ERROR: syntax error in conditional expression: unexpected token `]]'",
    );
    check(
        "[[ a; ]]",
        "ERROR: syntax error in conditional expression: unexpected token `;'",
    );
}

#[test]
fn malformed_parameter_expansions_fail_at_expansion_time_like_bash() {
    check("echo ${a!}", "(cmd echo <bad ${a!}>)");
    check("echo ${}", "(cmd echo <bad ${}>)");
    check("echo ${a:}", "(cmd echo <bad ${a:}>)");
    check("echo ${#a:-b}", "(cmd echo <bad ${#a:-b}>)");
    check("echo \"${a@z}\" x", "(cmd echo \"<bad ${a@z}>\" x)");
}

#[test]
fn here_documents_without_a_delimiter_end_at_eof_with_a_warning() {
    let (program, warnings) = Parser::new("cat <<EOF\nx\n").parse().unwrap();
    assert_eq!(list(&program.items), "(cmd cat <<:\"x\n\")");
    assert_eq!(warnings.len(), 1);
    assert_eq!(
        warnings[0].to_string(),
        "line 3: warning: here-document at line 1 delimited by end-of-file (wanted `EOF')"
    );
    check("cat <<EOF", "(cmd cat <<:\"\")");
    check("cat <<$x\nbody\n$x\n", "(cmd cat <<:\"body\n\")");
    check(
        "echo $(cat <<EOF)\nx\n",
        "(cmd echo $((cmd cat <<:))); (cmd x)",
    );
}

#[test]
fn incomplete_input_is_distinguished_from_wrong_input() {
    let incomplete = [
        "echo 'abc",
        "echo \"abc",
        "echo \"${a:-b",
        "echo `ls",
        "echo $(ls",
        "echo $((1+",
        "echo ${a",
        "echo ${a:-b",
        "a |",
        "a &&",
        "a ||\n",
        "(a",
        "{ a;",
        "if a",
        "if a; then b",
        "if a; then b; else",
        "while a; do",
        "for x",
        "for x in a",
        "case x",
        "case x in",
        "case x in a)",
        "f()",
        "f() {",
        "cmd >",
        "a=(1 2",
        "[[ a == b",
        "[[ -f x &&",
        "((1+2)",
        "for ((i=0;",
        "echo $'abc",
        "echo <(ls",
        "echo @(a|b",
        "echo ${a[1",
        "echo ${a/b",
        "function f",
        "select x",
    ];
    for source in incomplete {
        let error = parse(source).expect_err(source);
        assert!(error.incomplete, "{source:?} gave: {}", error.message);
    }
    let complete_but_wrong = ["a )", "fi", "[[ a b ]]", "a; ; b"];
    for source in complete_but_wrong {
        let error = parse(source).expect_err(source);
        assert!(!error.incomplete, "{source:?} gave: {}", error.message);
    }
}

#[test]
fn errors_carry_the_line_number() {
    let line_of = |source: &str| parse(source).unwrap_err().line;
    // bash처럼 입력이 줄바꿈 없이 끝나면 그다음 줄을 보고한다.
    assert_eq!(line_of("if true; then"), 2);
    assert_eq!(line_of("if true; then\n"), 2);
    assert_eq!(line_of("echo 'abc"), 1);
    assert_eq!(line_of(")"), 1);
    assert_eq!(line_of("echo a\necho b\n)"), 3);
    assert_eq!(line_of("echo a\n\n  if x; then\n  fi"), 4);
    assert_eq!(line_of("echo \"a\nb\nc\" )"), 3);
    assert_eq!(line_of("cat <<EOF\n1\n2\nEOF\n)"), 5);
    assert_eq!(
        parse("echo a\n)").unwrap_err().to_string(),
        "line 2: syntax error near unexpected token `)'"
    );
}

#[test]
fn nesting_has_a_limit_instead_of_overflowing_the_stack() {
    let nested = |depth: usize| format!("{}a{}", "( ".repeat(depth), " )".repeat(depth));
    assert!(parse(&nested(50)).is_ok());
    let error = parse(&nested(5000)).unwrap_err();
    assert_eq!(
        error.message,
        "syntax error: commands are nested too deeply"
    );
    assert!(!error.incomplete);

    let substitutions = format!("echo {}x{}", "$(echo ".repeat(5000), ")".repeat(5000));
    assert!(parse(&substitutions).is_err());
    let parameters = format!("echo {}x{}", "${a:-".repeat(5000), "}".repeat(5000));
    assert!(parse(&parameters).is_err());
    let backquotes = format!("echo {}", "`".repeat(5001));
    assert!(parse(&backquotes).is_err());
}

/// 어떤 입력에도 패닉 없이 `Ok`나 `Err`를 돌려줘야 한다.
/// 여러 문법 요소가 섞인 스크립트를 글자마다 잘라 보고, 잘린 끝에 문제를 일으킬 만한 글자를 붙여 본다.
#[test]
fn no_input_makes_the_parser_panic() {
    let corpus = [
        "a=1 b=\"x $y\" cmd 'q' e\\ f <in >out 2>&1 | wc -l && ! true || { a; b; } &\n",
        "if a; then b; elif c; then d; else e; fi; while a; do b; done; until a; do b; done\n",
        "for x in a b; do case $x in a|b) echo;; (c) :;& *) ;; esac; done\n",
        "f() { echo \"${a:-$(b `c`)}\" ${#a} ${a##*/} ${a%%.*} $((1 + (2 * $x))); } >log\n",
        "cat <<EOF <<-'END' | (cat)\nbody $x $(y) \\$z\nEOF\n\tliteral\n\tEND\necho 한글 $(( a ))\n",
        "a=(1 [k]=v \"x y\") b+=(z) c[1]=2; declare -A m=([a]=b); local x=1 y\n",
        "[[ -f $a && ( $b == *.txt || ! $c =~ ^(a|b)+$ ) ]] && (( i++ < 3 )) || time -p ls\n",
        "for ((i=0; i<3; i++)); do echo ${a[i]} ${#a[@]} ${!a[@]} ${a:1:2} ${a//x/y} ${a^^} ${a@Q}; done\n",
        "diff <(sort a) >(tee b) <<<\"$x\" &>out; echo $'a\\tb' @(x|y) | cat |& wc; function f { select o in a b; do break; done; }\n",
    ];
    let suffixes = [
        "", "'", "\"", "`", "$", "$(", "$((", "${", "${a:-", "\\", "(", ")", "{", "}", ";;", "|",
        "&&", "<<", "<<-X\n", ">", "\n", "\r\n", "#", "!", "esac", "fi", "done", "in", "[[", "]]",
        "((", "))", "=(", "[", "]", "$'", "<(", "<<<", "&>", ";;&", "/", ":", "@(", "=~ ",
    ];
    let mut tried = 0;
    for script in corpus {
        for (end, _) in script.char_indices().chain([(script.len(), ' ')]) {
            for suffix in suffixes {
                let _ = parse(&format!("{}{suffix}", &script[..end]));
                tried += 1;
            }
        }
        assert!(parse(script).is_ok(), "corpus entry must parse: {script:?}");
    }
    assert!(tried > 5000);
}

// ---- bash 확장 문법 ----

#[test]
fn array_assignments() {
    check("a=(1 2 3)", "(cmd [a=(1 2 3)])");
    check("a=()", "(cmd [a=()])");
    check("a+=(x \"y z\")", "(cmd [a+=(x \"y z\")])");
    check(
        "a=([k]=v [\"x y\"]=$z w)",
        "(cmd [a=([k]=v [\"x y\"]=${z} w)])",
    );
    check(
        "a=(\n  1 # 주석\n  2\n)\necho",
        "(cmd [a=(1 2)]); (cmd echo)",
    );
    check("a[1]=x b[$i]+=y c+=z", "(cmd [a[1]=x] [b[${i}]+=y] [c+=z])");
    check("a=(1) cmd", "(cmd [a=(1)] cmd)");
    check("a=$(x) b=(`y`)", "(cmd [a=$((cmd x))] [b=($((cmd y)))])");
}

#[test]
fn declaration_commands_take_assignment_arguments() {
    check(
        "declare -a a=(1 2) b=3 c",
        "(cmd declare -a [a=(1 2)] [b=3] c)",
    );
    check("local x=1", "(cmd local [x=1])");
    check("export PATH+=:/bin", "(cmd export [PATH+=:/bin])");
    check("readonly -A m=([a]=b)", "(cmd readonly -A [m=([a]=b)])");
    check("echo x=1", "(cmd echo x=1)");
}

#[test]
fn conditional_commands() {
    check("[[ -f $a ]]", "(cond (-f ${a}))");
    check("[[ $a == b* ]]", "(cond (${a} == b*))");
    check("[[ a < b && c > d ]]", "(cond ((a < b) && (c > d)))");
    check("[[ ! -z $a || $b ]]", "(cond ((! (-z ${a})) || ${b}))");
    check("[[ a || b && c ]]", "(cond (a || (b && c)))");
    check("[[ ( a || b ) && c ]]", "(cond ((a || b) && c))");
    check(
        "[[ $a =~ ^(x|y)+[[:space:]]$ ]]",
        "(cond (${a} =~ ^(x|y)+[[:space:]]$))",
    );
    check("[[ $a == @(x|y) ]]", "(cond (${a} == @(x|y)))");
    check(
        "[[ -n \"$a\" &&\n $b -eq 1 ]]",
        "(cond ((-n \"${a}\") && (${b} -eq 1)))",
    );
    check("[[ -f ]]", "(cond -f)");
    check("[[ a ]] && b", "(and (cond a) (cmd b))");
    check(
        "if [[ a ]]; then b; fi >f",
        "(redirected (if [(cond a)] [(cmd b)]) >:f)",
    );
    check("echo [[ a ]]", "(cmd echo [[ a ]])");
}

#[test]
fn arithmetic_commands_and_loops() {
    check("((i++))", "(arith i++)");
    check(
        "(( a = (1 + 2) * $b )) && c",
        "(and (arith  a = (1 + 2) * ${b} ) (cmd c))",
    );
    check("((a)); b", "(arith a); (cmd b)");
    check("( (a) )", "(subshell (subshell (cmd a)))");
    check("((a); b)", "(subshell (subshell (cmd a)); (cmd b))");
    check(
        "for ((i=0; i<3; i++)); do a; done",
        "(for3 [i=0] [ i<3] [ i++] [(cmd a)])",
    );
    check("for ((;;))\ndo a; done", "(for3 [] [] [] [(cmd a)])");
    check("for ((;;)) { a; }", "(for3 [] [] [] [(cmd a)])");
    check("for x in a; { b; }", "(for x in (a) [(cmd b)])");
    check("for 1x in a; do :; done", "(for 1x in (a) [(cmd :)])");
}

#[test]
fn select_time_and_function_keyword() {
    check(
        "select x in a b; do c; done",
        "(select x in (a b) [(cmd c)])",
    );
    check("select x; do c; done", "(select x [(cmd c)])");
    check("time a | b", "(time (pipe (cmd a) (cmd b)))");
    check("time -p a", "(time-p (cmd a))");
    check("! time a", "(not (time (cmd a)))");
    check("time", "(time)");
    check("echo time", "(cmd echo time)");
    check("function f { a; }", "(fn f { (cmd a) })");
    check("function f() ( a )", "(fn f (subshell (cmd a)))");
    check("function my-fn\n{ a; }", "(fn my-fn { (cmd a) })");
    check("my.fn() { a; }", "(fn my.fn { (cmd a) })");
}

#[test]
fn bash_redirections_and_pipes() {
    check("cat <<<\"$x y\"", "(cmd cat <<<:\"${x} y\")");
    check("cat <<< word", "(cmd cat <<<:word)");
    check("a &>f", "(cmd a &>:f)");
    check("a &>>f", "(cmd a &>>:f)");
    check("a |& b", "(pipe (cmd a 2>&:1) (cmd b))");
    check(
        "{ a; } |& b",
        "(pipe (redirected { (cmd a) } 2>&:1) (cmd b))",
    );
    check("a >&f", "(cmd a >&:f)");
}

#[test]
fn case_terminators() {
    check(
        "case x in a) b;;& c) d;& e) f;; esac",
        "(case x (a ;;& [(cmd b)]) (c ;& [(cmd d)]) (e [(cmd f)]))",
    );
}

#[test]
fn ansi_c_quoting() {
    check("echo $'a\\tb\\n'", "(cmd echo 'a\tb\n')");
    check(
        "echo $'\\x41\\101\\u00e9\\e'",
        "(cmd echo 'AA\u{e9}\u{1b}')",
    );
    check("echo $'it\\'s' $'\\\\'", "(cmd echo 'it's' '\\')");
    check("echo $'\\xed\\x95\\x9c'", "(cmd echo '한')");
    check("echo \"$'x'\"", "(cmd echo \"$'x'\")");
    check("echo $\"hi $x\"", "(cmd echo \"hi ${x}\")");
}

#[test]
fn process_substitutions_and_extended_globs() {
    check(
        "diff <(a) <(b | c)",
        "(cmd diff <((cmd a)) <((pipe (cmd b) (cmd c))))",
    );
    check("a > >(b)", "(cmd a >:>((cmd b)))");
    check("a <b", "(cmd a <:b)");
    check(
        "ls !(a|b) @(c) x+(d) ?(e)*(f)",
        "(cmd ls !(a|b) @(c) x+(d) ?(e)*(f))",
    );
    check("!(a)", "(not (subshell (cmd a)))");
    check(
        "if !(a); then b; fi",
        "(if [(not (subshell (cmd a)))] [(cmd b)])",
    );
}

#[test]
fn bash_parameter_expansions() {
    check(
        "echo ${a[1]} ${a[@]} ${a[$i+1]} ${a[\"k\"]}",
        "(cmd echo ${a[1]} ${a[@]} ${a[${i}+1]} ${a[\"k\"]})",
    );
    check(
        "echo ${#a[@]} ${!a[@]} ${!a} ${!a*} ${!a@}",
        "(cmd echo ${#a[@]} ${!a[@]} ${!a} ${!a*} ${!a@})",
    );
    check(
        "echo ${a:1} ${a:1:2} ${a: -1} ${a:$b:c?1:2}",
        "(cmd echo ${a:1} ${a:1:2} ${a: -1} ${a:${b}:c?1:2})",
    );
    check(
        "echo ${a/x/y} ${a//x/y} ${a/#x/y} ${a/%x/y} ${a/x} ${a//x}",
        "(cmd echo ${a/x/y} ${a//x/y} ${a/#x/y} ${a/%x/y} ${a/x/} ${a//x/})",
    );
    check(
        "echo ${a//\\//-} ${a/$b/\"c d\"}",
        "(cmd echo ${a//'/'/-} ${a/${b}/\"c d\"})",
    );
    check(
        "echo ${a^} ${a^^} ${a,} ${a,,} ${a^^[ab]}",
        "(cmd echo ${a^} ${a^^} ${a,} ${a,,} ${a^^[ab]})",
    );
    check(
        "echo ${a@Q} ${a[@]@A} ${@:2} ${*:1:3} ${!} ${a[1]:-x}",
        "(cmd echo ${a@Q} ${a[@]@A} ${@:2} ${*:1:3} ${!} ${a[1]:-x})",
    );
    check(
        "echo \"${a[@]:1:2}\" \"${a%%'x'}\"",
        "(cmd echo \"${a[@]:1:2}\" \"${a%%'x'}\")",
    );
}
