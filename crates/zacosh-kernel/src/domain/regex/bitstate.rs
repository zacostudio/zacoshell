//! 갈무리한 구간을 구하는 두 번째 방식: 가 본 곳을 적어 두며 되돌아간다.
//!
//! `backtrack`은 대부분의 정규식에서 곧바로 답을 찾지만, `((a+)+)c|a*b` 같은 것은 앞 갈래를 버리기까지
//! 지수 시간이 걸린다. 그런 경우에만 이 방식으로 넘어온다. 정규식을 명령열로 바꾸고 (명령, 자리)마다
//! 한 번만 가 보므로, 시간과 메모리가 일치한 구간의 길이와 명령 수의 곱을 넘지 않는다.
//!
//! 갈래를 고르는 순서는 `backtrack`과 같다: 먼저 적힌 선택, 되도록 많은 되풀이. 다른 곳이 하나 있다.
//! `(a*){0,2}`처럼 횟수가 정해진 되풀이에서 글자를 먹지 않는 되풀이가 묶음에 남을 수 있다.
//! 역참조가 든 정규식은 다루지 못한다. 가 본 곳의 결과가 앞에서 갈무리한 것에 달려 있기 때문이다.

use super::backtrack::{Captures, Matcher};
use super::syntax::Node;

/// 명령이 이보다 많아지면 이 방식을 쓰지 않는다.
const SIZE_LIMIT: usize = 1 << 18;
/// 가 본 곳을 적는 표의 한도 (비트 수). 128MiB다.
const TABLE_LIMIT: usize = 1 << 30;

enum Op<'a> {
    /// 글자 하나를 먹는 것 (`Char`, `Any`, `Class`).
    Eat(&'a Node),
    /// 자리만 따지는 것 (`^`, `$`, 낱말 경계).
    Look(&'a Node),
    /// 두 갈래. 앞의 것을 먼저 가 본다.
    Split(usize, usize),
    Jump(usize),
    /// 묶음의 시작(짝수 칸)이나 끝(홀수 칸)을 적는다.
    Save(usize),
    Match,
}

/// 명령열을 만들지 못했다 (너무 크거나 역참조가 있다).
struct TooBig;

fn compile<'a>(node: &'a Node, ops: &mut Vec<Op<'a>>) -> Result<(), TooBig> {
    if ops.len() > SIZE_LIMIT {
        return Err(TooBig);
    }
    match node {
        Node::Empty => {}
        Node::Char(_) | Node::Any | Node::Class(_) => ops.push(Op::Eat(node)),
        Node::Start
        | Node::End
        | Node::WordBoundary
        | Node::NotWordBoundary
        | Node::WordStart
        | Node::WordEnd
        | Node::NoWordBefore
        | Node::NoWordAfter => ops.push(Op::Look(node)),
        Node::Backref(_) => return Err(TooBig),
        Node::Group(inner, 0) => compile(inner, ops)?,
        Node::Group(inner, index) => {
            ops.push(Op::Save(index * 2));
            compile(inner, ops)?;
            ops.push(Op::Save(index * 2 + 1));
        }
        Node::Concat(nodes) => {
            for node in nodes {
                compile(node, ops)?;
            }
        }
        Node::Alternate(branches) => {
            // 갈래마다: Split(이 갈래, 다음 갈래); 갈래; Jump(끝).
            let mut exits = Vec::new();
            for (number, branch) in branches.iter().enumerate() {
                let last = number + 1 == branches.len();
                let split = ops.len();
                if !last {
                    ops.push(Op::Split(split + 1, 0));
                }
                compile(branch, ops)?;
                if !last {
                    exits.push(ops.len());
                    ops.push(Op::Jump(0));
                    let next = ops.len();
                    ops[split] = Op::Split(split + 1, next);
                }
            }
            let end = ops.len();
            for exit in exits {
                ops[exit] = Op::Jump(end);
            }
        }
        Node::Repeat { node, min, max } => {
            for _ in 0..*min {
                compile(node, ops)?;
            }
            match max {
                None => {
                    let split = ops.len();
                    ops.push(Op::Split(split + 1, 0));
                    compile(node, ops)?;
                    ops.push(Op::Jump(split));
                    let end = ops.len();
                    ops[split] = Op::Split(split + 1, end);
                }
                Some(max) => {
                    let mut splits = Vec::new();
                    for _ in *min..*max {
                        splits.push(ops.len());
                        ops.push(Op::Split(ops.len() + 1, 0));
                        compile(node, ops)?;
                    }
                    let end = ops.len();
                    for split in splits {
                        ops[split] = Op::Split(split + 1, end);
                    }
                }
            }
        }
    }
    Ok(())
}

/// 할 일 하나.
enum Job {
    /// 이 명령을 이 자리에서 해 본다.
    Try(usize, usize),
    /// 되돌아가며 칸을 옛 값으로 돌린다.
    Restore(usize, Option<usize>),
}

/// `start`에서 시작해 `end`에서 끝나는 일치의 묶음들.
///
/// 바깥의 `None`은 이 방식을 쓸 수 없다는 뜻이고 (역참조, 너무 큰 정규식이나 입력), 안쪽의 `None`은
/// 그런 일치가 없다는 뜻이다.
pub(super) fn captures(
    matcher: &Matcher<'_>,
    start: usize,
    end: usize,
) -> Option<Option<Captures>> {
    let mut ops = Vec::new();
    compile(matcher.node, &mut ops).ok()?;
    ops.push(Op::Match);
    let width = end - start + 1;
    let bits = ops.len().checked_mul(width)?;
    if bits > TABLE_LIMIT {
        return None;
    }
    let mut visited = vec![0u64; bits.div_ceil(64)];
    let mut slots: Vec<Option<usize>> = vec![None; (matcher.groups + 1) * 2];
    let mut jobs = vec![Job::Try(0, start)];
    while let Some(job) = jobs.pop() {
        let (mut pc, mut at) = match job {
            Job::Restore(slot, old) => {
                slots[slot] = old;
                continue;
            }
            Job::Try(pc, at) => (pc, at),
        };
        loop {
            let bit = pc * width + (at - start);
            if visited[bit / 64] & (1 << (bit % 64)) != 0 {
                break;
            }
            visited[bit / 64] |= 1 << (bit % 64);
            match &ops[pc] {
                Op::Eat(node) => {
                    // `end`를 넘어가면 `end`에서 끝날 수 없다.
                    if at >= end || !matcher.eats(node, at) {
                        break;
                    }
                    pc += 1;
                    at += 1;
                }
                Op::Look(node) => {
                    if !matcher.looks(node, at) {
                        break;
                    }
                    pc += 1;
                }
                Op::Split(first, second) => {
                    jobs.push(Job::Try(*second, at));
                    pc = *first;
                }
                Op::Jump(target) => pc = *target,
                Op::Save(slot) => {
                    jobs.push(Job::Restore(*slot, slots[*slot]));
                    slots[*slot] = Some(at);
                    pc += 1;
                }
                Op::Match => {
                    if at != end {
                        break;
                    }
                    let mut captures: Captures = slots
                        .chunks(2)
                        .map(|pair| match (pair[0], pair[1]) {
                            (Some(from), Some(to)) if from <= to => Some((from, to)),
                            _ => None,
                        })
                        .collect();
                    captures[0] = Some((start, end));
                    return Some(Some(captures));
                }
            }
        }
    }
    Some(None)
}
