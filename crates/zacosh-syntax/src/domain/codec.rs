//! AST를 바이트로 싸고 푼다. 쉘이 백그라운드 서브쉘을 새 프로세스로 띄울 때, 실행할 명령과 함수 본문을
//! 이렇게 넘긴다. 푼 것은 싼 것과 같다 (줄 번호까지).

use zacosh_kernel::domain::pack::{Packer, Unpacker};

use super::ast::{
    AndOr, AndOrOp, ArrayElement, Assignment, AssignmentValue, CaseArm, CaseTerminator, Command,
    CommandWord, CompoundCommand, ConditionalExpression, FunctionDefinition, HereDocBody, IfBranch,
    ListItem, ParameterExpansion, ParameterOp, Pipeline, Program, Redirect, RedirectOp,
    ReplaceMode, SimpleCommand, SubstituteKind, TimeFormat, Word, WordPart,
};

pub fn pack_program(packer: &mut Packer, program: &Program) {
    let Program { items } = program;
    pack_items(packer, items);
}

pub fn unpack_program(unpacker: &mut Unpacker<'_>) -> Option<Program> {
    Some(Program {
        items: unpack_items(unpacker)?,
    })
}

fn pack_items(packer: &mut Packer, items: &[ListItem]) {
    packer.list(items, |packer, item| {
        let ListItem {
            and_or,
            background,
            ends_line,
        } = item;
        pack_and_or(packer, and_or);
        packer.flag(*background);
        packer.flag(*ends_line);
    });
}

fn unpack_items(unpacker: &mut Unpacker<'_>) -> Option<Vec<ListItem>> {
    unpacker.list(|unpacker| {
        Some(ListItem {
            and_or: unpack_and_or(unpacker)?,
            background: unpacker.flag()?,
            ends_line: unpacker.flag()?,
        })
    })
}

pub fn pack_and_or(packer: &mut Packer, node: &AndOr) {
    let AndOr { first, rest } = node;
    pack_pipeline(packer, first);
    packer.list(rest, |packer, (op, pipeline)| {
        packer.byte(match op {
            AndOrOp::And => 0,
            AndOrOp::Or => 1,
        });
        pack_pipeline(packer, pipeline);
    });
}

pub fn unpack_and_or(unpacker: &mut Unpacker<'_>) -> Option<AndOr> {
    Some(AndOr {
        first: unpack_pipeline(unpacker)?,
        rest: unpacker.list(|unpacker| {
            let op = match unpacker.byte()? {
                0 => AndOrOp::And,
                1 => AndOrOp::Or,
                _ => return None,
            };
            Some((op, unpack_pipeline(unpacker)?))
        })?,
    })
}

fn pack_pipeline(packer: &mut Packer, pipeline: &Pipeline) {
    let Pipeline {
        negated,
        timed,
        commands,
    } = pipeline;
    packer.flag(*negated);
    packer.byte(match timed {
        None => 0,
        Some(TimeFormat::Default) => 1,
        Some(TimeFormat::Posix) => 2,
    });
    packer.list(commands, pack_command);
}

fn unpack_pipeline(unpacker: &mut Unpacker<'_>) -> Option<Pipeline> {
    Some(Pipeline {
        negated: unpacker.flag()?,
        timed: match unpacker.byte()? {
            0 => None,
            1 => Some(TimeFormat::Default),
            2 => Some(TimeFormat::Posix),
            _ => return None,
        },
        commands: unpacker.list(unpack_command)?,
    })
}

fn pack_command(packer: &mut Packer, command: &Command) {
    match command {
        Command::Simple(simple) => {
            packer.byte(0);
            let SimpleCommand {
                line,
                assignments,
                words,
                redirects,
            } = simple;
            packer.size(*line);
            packer.list(assignments, pack_assignment);
            packer.list(words, |packer, word| match word {
                CommandWord::Word(word) => {
                    packer.byte(0);
                    pack_word(packer, word);
                }
                CommandWord::Assignment(assignment) => {
                    packer.byte(1);
                    pack_assignment(packer, assignment);
                }
            });
            packer.list(redirects, pack_redirect);
        }
        Command::Compound(compound, redirects, line) => {
            packer.byte(1);
            pack_compound(packer, compound);
            packer.list(redirects, pack_redirect);
            packer.size(*line);
        }
        Command::FunctionDefinition(definition) => {
            packer.byte(2);
            pack_function(packer, definition);
        }
    }
}

fn unpack_command(unpacker: &mut Unpacker<'_>) -> Option<Command> {
    Some(match unpacker.byte()? {
        0 => Command::Simple(SimpleCommand {
            line: unpacker.size()?,
            assignments: unpacker.list(unpack_assignment)?,
            words: unpacker.list(|unpacker| {
                Some(match unpacker.byte()? {
                    0 => CommandWord::Word(unpack_word(unpacker)?),
                    1 => CommandWord::Assignment(unpack_assignment(unpacker)?),
                    _ => return None,
                })
            })?,
            redirects: unpacker.list(unpack_redirect)?,
        }),
        1 => Command::Compound(
            unpack_compound(unpacker)?,
            unpacker.list(unpack_redirect)?,
            unpacker.size()?,
        ),
        2 => Command::FunctionDefinition(unpack_function(unpacker)?),
        _ => return None,
    })
}

pub fn pack_function(packer: &mut Packer, definition: &FunctionDefinition) {
    let FunctionDefinition {
        name,
        body,
        redirects,
    } = definition;
    packer.text(name);
    pack_compound(packer, body);
    packer.list(redirects, pack_redirect);
}

pub fn unpack_function(unpacker: &mut Unpacker<'_>) -> Option<FunctionDefinition> {
    Some(FunctionDefinition {
        name: unpacker.text()?,
        body: Box::new(unpack_compound(unpacker)?),
        redirects: unpacker.list(unpack_redirect)?,
    })
}

fn pack_assignment(packer: &mut Packer, assignment: &Assignment) {
    let Assignment {
        name,
        index,
        append,
        value,
    } = assignment;
    packer.text(name);
    packer.maybe(index.as_ref(), pack_word);
    packer.flag(*append);
    match value {
        AssignmentValue::Scalar(word) => {
            packer.byte(0);
            pack_word(packer, word);
        }
        AssignmentValue::Array(elements) => {
            packer.byte(1);
            packer.list(elements, |packer, element| {
                let ArrayElement { key, value } = element;
                packer.maybe(key.as_ref(), pack_word);
                pack_word(packer, value);
            });
        }
    }
}

fn unpack_assignment(unpacker: &mut Unpacker<'_>) -> Option<Assignment> {
    Some(Assignment {
        name: unpacker.text()?,
        index: unpacker.maybe(unpack_word)?,
        append: unpacker.flag()?,
        value: match unpacker.byte()? {
            0 => AssignmentValue::Scalar(unpack_word(unpacker)?),
            1 => AssignmentValue::Array(unpacker.list(|unpacker| {
                Some(ArrayElement {
                    key: unpacker.maybe(unpack_word)?,
                    value: unpack_word(unpacker)?,
                })
            })?),
            _ => return None,
        },
    })
}

fn pack_words(packer: &mut Packer, words: Option<&Vec<Word>>) {
    packer.maybe(words, |packer, words| packer.list(words, pack_word));
}

fn unpack_words(unpacker: &mut Unpacker<'_>) -> Option<Option<Vec<Word>>> {
    unpacker.maybe(|unpacker| unpacker.list(unpack_word))
}

fn pack_compound(packer: &mut Packer, compound: &CompoundCommand) {
    match compound {
        CompoundCommand::BraceGroup(items) => {
            packer.byte(0);
            pack_items(packer, items);
        }
        CompoundCommand::Subshell(items) => {
            packer.byte(1);
            pack_items(packer, items);
        }
        CompoundCommand::If {
            branches,
            else_body,
        } => {
            packer.byte(2);
            packer.list(branches, |packer, branch| {
                let IfBranch { condition, body } = branch;
                pack_items(packer, condition);
                pack_items(packer, body);
            });
            packer.maybe(else_body.as_ref(), |packer, body| pack_items(packer, body));
        }
        CompoundCommand::While { condition, body } => {
            packer.byte(3);
            pack_items(packer, condition);
            pack_items(packer, body);
        }
        CompoundCommand::Until { condition, body } => {
            packer.byte(4);
            pack_items(packer, condition);
            pack_items(packer, body);
        }
        CompoundCommand::For {
            variable,
            words,
            body,
        } => {
            packer.byte(5);
            packer.text(variable);
            pack_words(packer, words.as_ref());
            pack_items(packer, body);
        }
        CompoundCommand::ArithmeticFor {
            init,
            condition,
            update,
            body,
        } => {
            packer.byte(6);
            pack_word(packer, init);
            pack_word(packer, condition);
            pack_word(packer, update);
            pack_items(packer, body);
        }
        CompoundCommand::Select {
            variable,
            words,
            body,
        } => {
            packer.byte(7);
            packer.text(variable);
            pack_words(packer, words.as_ref());
            pack_items(packer, body);
        }
        CompoundCommand::Case { subject, arms } => {
            packer.byte(8);
            pack_word(packer, subject);
            packer.list(arms, |packer, arm| {
                let CaseArm {
                    patterns,
                    body,
                    terminator,
                } = arm;
                packer.list(patterns, pack_word);
                pack_items(packer, body);
                packer.byte(match terminator {
                    CaseTerminator::Break => 0,
                    CaseTerminator::FallThrough => 1,
                    CaseTerminator::TestNext => 2,
                });
            });
        }
        CompoundCommand::Arithmetic(word) => {
            packer.byte(9);
            pack_word(packer, word);
        }
        CompoundCommand::Conditional(expression) => {
            packer.byte(10);
            pack_conditional(packer, expression);
        }
    }
}

fn unpack_compound(unpacker: &mut Unpacker<'_>) -> Option<CompoundCommand> {
    Some(match unpacker.byte()? {
        0 => CompoundCommand::BraceGroup(unpack_items(unpacker)?),
        1 => CompoundCommand::Subshell(unpack_items(unpacker)?),
        2 => CompoundCommand::If {
            branches: unpacker.list(|unpacker| {
                Some(IfBranch {
                    condition: unpack_items(unpacker)?,
                    body: unpack_items(unpacker)?,
                })
            })?,
            else_body: unpacker.maybe(unpack_items)?,
        },
        3 => CompoundCommand::While {
            condition: unpack_items(unpacker)?,
            body: unpack_items(unpacker)?,
        },
        4 => CompoundCommand::Until {
            condition: unpack_items(unpacker)?,
            body: unpack_items(unpacker)?,
        },
        5 => CompoundCommand::For {
            variable: unpacker.text()?,
            words: unpack_words(unpacker)?,
            body: unpack_items(unpacker)?,
        },
        6 => CompoundCommand::ArithmeticFor {
            init: unpack_word(unpacker)?,
            condition: unpack_word(unpacker)?,
            update: unpack_word(unpacker)?,
            body: unpack_items(unpacker)?,
        },
        7 => CompoundCommand::Select {
            variable: unpacker.text()?,
            words: unpack_words(unpacker)?,
            body: unpack_items(unpacker)?,
        },
        8 => CompoundCommand::Case {
            subject: unpack_word(unpacker)?,
            arms: unpacker.list(|unpacker| {
                Some(CaseArm {
                    patterns: unpacker.list(unpack_word)?,
                    body: unpack_items(unpacker)?,
                    terminator: match unpacker.byte()? {
                        0 => CaseTerminator::Break,
                        1 => CaseTerminator::FallThrough,
                        2 => CaseTerminator::TestNext,
                        _ => return None,
                    },
                })
            })?,
        },
        9 => CompoundCommand::Arithmetic(unpack_word(unpacker)?),
        10 => CompoundCommand::Conditional(unpack_conditional(unpacker)?),
        _ => return None,
    })
}

fn pack_conditional(packer: &mut Packer, expression: &ConditionalExpression) {
    match expression {
        ConditionalExpression::Word(word) => {
            packer.byte(0);
            pack_word(packer, word);
        }
        ConditionalExpression::Unary { op, operand } => {
            packer.byte(1);
            packer.text(op);
            pack_word(packer, operand);
        }
        ConditionalExpression::Binary { left, op, right } => {
            packer.byte(2);
            pack_word(packer, left);
            packer.text(op);
            pack_word(packer, right);
        }
        ConditionalExpression::Not(inner) => {
            packer.byte(3);
            pack_conditional(packer, inner);
        }
        ConditionalExpression::And(left, right) => {
            packer.byte(4);
            pack_conditional(packer, left);
            pack_conditional(packer, right);
        }
        ConditionalExpression::Or(left, right) => {
            packer.byte(5);
            pack_conditional(packer, left);
            pack_conditional(packer, right);
        }
    }
}

fn unpack_conditional(unpacker: &mut Unpacker<'_>) -> Option<ConditionalExpression> {
    Some(match unpacker.byte()? {
        0 => ConditionalExpression::Word(unpack_word(unpacker)?),
        1 => ConditionalExpression::Unary {
            op: unpacker.text()?,
            operand: unpack_word(unpacker)?,
        },
        2 => ConditionalExpression::Binary {
            left: unpack_word(unpacker)?,
            op: unpacker.text()?,
            right: unpack_word(unpacker)?,
        },
        3 => ConditionalExpression::Not(Box::new(unpack_conditional(unpacker)?)),
        4 => ConditionalExpression::And(
            Box::new(unpack_conditional(unpacker)?),
            Box::new(unpack_conditional(unpacker)?),
        ),
        5 => ConditionalExpression::Or(
            Box::new(unpack_conditional(unpacker)?),
            Box::new(unpack_conditional(unpacker)?),
        ),
        _ => return None,
    })
}

fn pack_fd(packer: &mut Packer, fd: Option<u32>) {
    packer.maybe(fd.as_ref(), |packer, fd| packer.number(u64::from(*fd)));
}

fn unpack_fd(unpacker: &mut Unpacker<'_>) -> Option<Option<u32>> {
    unpacker.maybe(|unpacker| u32::try_from(unpacker.number()?).ok())
}

fn pack_redirect(packer: &mut Packer, redirect: &Redirect) {
    match redirect {
        Redirect::File { fd, op, target } => {
            packer.byte(0);
            pack_fd(packer, *fd);
            packer.byte(match op {
                RedirectOp::Input => 0,
                RedirectOp::Output => 1,
                RedirectOp::Append => 2,
                RedirectOp::Clobber => 3,
                RedirectOp::ReadWrite => 4,
                RedirectOp::DupInput => 5,
                RedirectOp::DupOutput => 6,
                RedirectOp::OutputBoth => 7,
                RedirectOp::AppendBoth => 8,
            });
            pack_word(packer, target);
        }
        Redirect::Named { name, redirect } => {
            packer.byte(1);
            packer.text(name);
            pack_redirect(packer, redirect);
        }
        Redirect::HereDoc { fd, body } => {
            packer.byte(2);
            pack_fd(packer, *fd);
            pack_word(packer, body.word());
        }
        Redirect::HereString { fd, word } => {
            packer.byte(3);
            pack_fd(packer, *fd);
            pack_word(packer, word);
        }
    }
}

fn unpack_redirect(unpacker: &mut Unpacker<'_>) -> Option<Redirect> {
    Some(match unpacker.byte()? {
        0 => Redirect::File {
            fd: unpack_fd(unpacker)?,
            op: match unpacker.byte()? {
                0 => RedirectOp::Input,
                1 => RedirectOp::Output,
                2 => RedirectOp::Append,
                3 => RedirectOp::Clobber,
                4 => RedirectOp::ReadWrite,
                5 => RedirectOp::DupInput,
                6 => RedirectOp::DupOutput,
                7 => RedirectOp::OutputBoth,
                8 => RedirectOp::AppendBoth,
                _ => return None,
            },
            target: unpack_word(unpacker)?,
        },
        1 => Redirect::Named {
            name: unpacker.text()?,
            redirect: Box::new(unpack_redirect(unpacker)?),
        },
        2 => {
            let fd = unpack_fd(unpacker)?;
            let body = HereDocBody::pending();
            body.fill(unpack_word(unpacker)?);
            Redirect::HereDoc { fd, body }
        }
        3 => Redirect::HereString {
            fd: unpack_fd(unpacker)?,
            word: unpack_word(unpacker)?,
        },
        _ => return None,
    })
}

fn pack_word(packer: &mut Packer, word: &Word) {
    let Word { parts } = word;
    packer.list(parts, pack_part);
}

fn unpack_word(unpacker: &mut Unpacker<'_>) -> Option<Word> {
    Some(Word {
        parts: unpacker.list(unpack_part)?,
    })
}

fn pack_part(packer: &mut Packer, part: &WordPart) {
    match part {
        WordPart::Literal(text) => {
            packer.byte(0);
            packer.text(text);
        }
        WordPart::QuotedLiteral(text) => {
            packer.byte(1);
            packer.text(text);
        }
        WordPart::DoubleQuoted(parts) => {
            packer.byte(2);
            packer.list(parts, pack_part);
        }
        WordPart::Parameter(expansion) => {
            packer.byte(3);
            let ParameterExpansion {
                name,
                index,
                indirect,
                op,
            } = expansion;
            packer.text(name);
            packer.maybe(index.as_ref(), pack_word);
            packer.flag(*indirect);
            packer.maybe(op.as_ref(), pack_operation);
        }
        WordPart::CommandSubstitution(program) => {
            packer.byte(4);
            pack_program(packer, program);
        }
        WordPart::Arithmetic(word) => {
            packer.byte(5);
            pack_word(packer, word);
        }
        WordPart::ProcessSubstitution { output, program } => {
            packer.byte(6);
            packer.flag(*output);
            pack_program(packer, program);
        }
        WordPart::BadSubstitution(text) => {
            packer.byte(7);
            packer.text(text);
        }
    }
}

fn unpack_part(unpacker: &mut Unpacker<'_>) -> Option<WordPart> {
    Some(match unpacker.byte()? {
        0 => WordPart::Literal(unpacker.text()?),
        1 => WordPart::QuotedLiteral(unpacker.text()?),
        2 => WordPart::DoubleQuoted(unpacker.list(unpack_part)?),
        3 => WordPart::Parameter(ParameterExpansion {
            name: unpacker.text()?,
            index: unpacker.maybe(unpack_word)?,
            indirect: unpacker.flag()?,
            op: unpacker.maybe(unpack_operation)?,
        }),
        4 => WordPart::CommandSubstitution(unpack_program(unpacker)?),
        5 => WordPart::Arithmetic(unpack_word(unpacker)?),
        6 => WordPart::ProcessSubstitution {
            output: unpacker.flag()?,
            program: unpack_program(unpacker)?,
        },
        7 => WordPart::BadSubstitution(unpacker.text()?),
        _ => return None,
    })
}

fn pack_operation(packer: &mut Packer, operation: &ParameterOp) {
    match operation {
        ParameterOp::Length => packer.byte(0),
        ParameterOp::Substitute { kind, colon, word } => {
            packer.byte(1);
            packer.byte(match kind {
                SubstituteKind::Default => 0,
                SubstituteKind::Assign => 1,
                SubstituteKind::Error => 2,
                SubstituteKind::Alternative => 3,
            });
            packer.flag(*colon);
            pack_word(packer, word);
        }
        ParameterOp::RemovePrefix { longest, pattern } => {
            packer.byte(2);
            packer.flag(*longest);
            pack_word(packer, pattern);
        }
        ParameterOp::RemoveSuffix { longest, pattern } => {
            packer.byte(3);
            packer.flag(*longest);
            pack_word(packer, pattern);
        }
        ParameterOp::Substring { offset, length } => {
            packer.byte(4);
            pack_word(packer, offset);
            packer.maybe(length.as_ref(), pack_word);
        }
        ParameterOp::Replace {
            mode,
            pattern,
            replacement,
        } => {
            packer.byte(5);
            packer.byte(match mode {
                ReplaceMode::First => 0,
                ReplaceMode::All => 1,
                ReplaceMode::Prefix => 2,
                ReplaceMode::Suffix => 3,
            });
            pack_word(packer, pattern);
            pack_word(packer, replacement);
        }
        ParameterOp::CaseModify {
            upper,
            all,
            pattern,
        } => {
            packer.byte(6);
            packer.flag(*upper);
            packer.flag(*all);
            pack_word(packer, pattern);
        }
        ParameterOp::CaseToggle { all, pattern } => {
            packer.byte(7);
            packer.flag(*all);
            pack_word(packer, pattern);
        }
        ParameterOp::Transform(letter) => {
            packer.byte(8);
            packer.number(u64::from(u32::from(*letter)));
        }
        ParameterOp::NamesWithPrefix { at } => {
            packer.byte(9);
            packer.flag(*at);
        }
    }
}

fn unpack_operation(unpacker: &mut Unpacker<'_>) -> Option<ParameterOp> {
    Some(match unpacker.byte()? {
        0 => ParameterOp::Length,
        1 => ParameterOp::Substitute {
            kind: match unpacker.byte()? {
                0 => SubstituteKind::Default,
                1 => SubstituteKind::Assign,
                2 => SubstituteKind::Error,
                3 => SubstituteKind::Alternative,
                _ => return None,
            },
            colon: unpacker.flag()?,
            word: unpack_word(unpacker)?,
        },
        2 => ParameterOp::RemovePrefix {
            longest: unpacker.flag()?,
            pattern: unpack_word(unpacker)?,
        },
        3 => ParameterOp::RemoveSuffix {
            longest: unpacker.flag()?,
            pattern: unpack_word(unpacker)?,
        },
        4 => ParameterOp::Substring {
            offset: unpack_word(unpacker)?,
            length: unpacker.maybe(unpack_word)?,
        },
        5 => ParameterOp::Replace {
            mode: match unpacker.byte()? {
                0 => ReplaceMode::First,
                1 => ReplaceMode::All,
                2 => ReplaceMode::Prefix,
                3 => ReplaceMode::Suffix,
                _ => return None,
            },
            pattern: unpack_word(unpacker)?,
            replacement: unpack_word(unpacker)?,
        },
        6 => ParameterOp::CaseModify {
            upper: unpacker.flag()?,
            all: unpacker.flag()?,
            pattern: unpack_word(unpacker)?,
        },
        7 => ParameterOp::CaseToggle {
            all: unpacker.flag()?,
            pattern: unpack_word(unpacker)?,
        },
        8 => ParameterOp::Transform(char::from_u32(u32::try_from(unpacker.number()?).ok()?)?),
        9 => ParameterOp::NamesWithPrefix {
            at: unpacker.flag()?,
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::parser::Parser;

    fn parse(source: &str) -> Result<Program, crate::domain::error::ParseError> {
        Parser::new(source).parse_program()
    }

    fn round_trip(source: &str) {
        let program = parse(source).unwrap_or_else(|error| panic!("{source}: {error:?}"));
        let mut packer = Packer::new();
        pack_program(&mut packer, &program);
        let bytes = packer.finish();
        let mut unpacker = Unpacker::new(&bytes);
        let back = unpack_program(&mut unpacker);
        assert_eq!(back.as_ref(), Some(&program), "{source}");
        assert!(unpacker.is_empty(), "{source}");
    }

    #[test]
    fn every_kind_of_command_comes_back_the_same() {
        for source in [
            "echo hi",
            "a=1 b[2]=x c+=(1 [k]=v 3) env d=4 cmd \"$x\" 'q' $'\\n' > out 2>&1 < in >> log &> all &>> all2 <> rw >| force",
            "! time -p a | b && c || d; e &\nf",
            "{ a; b; } > x 2>&1 &",
            "( a; b ) | c",
            "if a; then b; elif c; then d; else e; fi",
            "while a; do b; done; until c; do d; done",
            "for x in 1 \"$y\" *.txt; do echo $x; done; for y; do :; done",
            "for ((i = 0; i < 3; i++)); do echo $i; done",
            "select x in a b; do break; done",
            "case $x in a|b) echo 1 ;; c) echo 2 ;& d) echo 3 ;;& *) ;; esac",
            "(( x + 1 )); [[ -f a && ( $b == c* || ! -z $d ) ]]; [[ $a =~ ^x ]]",
            "f() { local a=1; return 2; } > log\nfunction g { echo; }",
            "cat <<EOF\nline $x $(cmd) `old`\nEOF\ncat <<-'RAW'\n\traw $x\n\tRAW\ncat <<< \"here $y\"",
            "echo ${#a} ${a:-b} ${a:=b} ${a:?b} ${a:+b} ${a-b} ${a#p} ${a##p} ${a%p} ${a%%p}",
            "echo ${a:1} ${a:1:2} ${a/p/r} ${a//p/r} ${a/#p/r} ${a/%p/r} ${a^} ${a^^} ${a,} ${a,,} ${a~} ${a~~}",
            "echo ${a@Q} ${!p*} ${!p@} ${!a} ${a[1]} ${a[@]} ${#a[@]} ${!a[@]} $((1 + $x)) $(echo $(inner))",
            "diff <(a) >(b); exec {fd}> file; exec {fd}>&-",
            "echo ${a:bad}} ${}",
        ] {
            round_trip(source);
        }
    }

    #[test]
    fn line_numbers_are_kept() {
        let program = parse("a\n\nb\n{ c; }\n").unwrap();
        let mut packer = Packer::new();
        pack_program(&mut packer, &program);
        let bytes = packer.finish();
        let back = unpack_program(&mut Unpacker::new(&bytes)).unwrap();
        let lines: Vec<usize> = back
            .items
            .iter()
            .map(|item| match &item.and_or.first.commands[0] {
                Command::Simple(simple) => simple.line,
                Command::Compound(_, _, line) => *line,
                Command::FunctionDefinition(_) => 0,
            })
            .collect();
        assert_eq!(lines, [1, 3, 4]);
    }

    #[test]
    fn broken_bytes_give_nothing() {
        let program = parse("if a; then b; fi | c \"$x\"").unwrap();
        let mut packer = Packer::new();
        pack_program(&mut packer, &program);
        let bytes = packer.finish();
        // 어디서 잘려도 죽지 않는다.
        for length in 0..bytes.len() {
            assert!(unpack_program(&mut Unpacker::new(&bytes[..length])).is_none());
        }
        // 종류를 모르는 값.
        assert!(unpack_program(&mut Unpacker::new(&[1, 0, 0, 1, 99])).is_none());
    }
}
