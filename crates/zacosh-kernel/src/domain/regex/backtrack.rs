//! 되돌아가며 맞춰 보는 방식. 묶음이 갈무리한 구간을 구할 때와 역참조(`\1`)가 든 정규식에 쓴다.
//!
//! 글자 자리로 일한다. 여러 선택이 모두 맞으면 먼저 적힌 것을 고르므로, 가장 긴 일치가 필요하면
//! 끝나야 할 자리를 정해 주고 부른다.

use std::cell::Cell;

use super::syntax::{Node, is_word};

/// 갈무리한 구간들. 0번은 일치한 전체다.
pub(super) type Captures = Vec<Option<(usize, usize)>>;

pub(super) struct Matcher<'a> {
    pub node: &'a Node,
    pub groups: usize,
    pub ignore_case: bool,
    /// `^`와 `$`가 줄마다 맞는다.
    pub multi_line: bool,
    pub chars: &'a [char],
    /// 앞으로 더 해 볼 수 있는 걸음 수. 다 쓰면 모든 갈래가 맞지 않는 것으로 끝난다.
    pub budget: Cell<u64>,
}

type Next<'n> = &'n mut dyn FnMut(usize, &mut Captures) -> bool;

impl Matcher<'_> {
    /// `start`에서 시작하는 일치를 찾는다. `end`를 주면 거기서 끝나는 일치만 받는다.
    pub fn captures(&self, start: usize, end: Option<usize>) -> Option<Captures> {
        let mut captures: Captures = vec![None; self.groups + 1];
        let mut found = None;
        let matched = self.step(self.node, start, &mut captures, &mut |at, _| {
            if end.is_some_and(|end| end != at) {
                return false;
            }
            found = Some(at);
            true
        });
        matched.then(|| {
            captures[0] = Some((start, found.unwrap_or(start)));
            captures
        })
    }

    /// `start`에서 시작하는 일치 가운데 가장 긴 것이 끝나는 자리. 모든 갈래를 다 가 본다.
    pub fn longest(&self, start: usize) -> Option<usize> {
        let mut captures: Captures = vec![None; self.groups + 1];
        let mut best = None;
        self.step(self.node, start, &mut captures, &mut |at, _| {
            if best.is_none_or(|best| at > best) {
                best = Some(at);
            }
            // 더 긴 것이 있는지 계속 찾는다. 끝까지 닿았으면 더 볼 것이 없다.
            at == self.chars.len()
        });
        best
    }

    /// 걸음 수를 다 써서 그만두었는가. 그랬다면 "일치가 없다"는 답은 믿을 수 없다.
    pub fn exhausted(&self) -> bool {
        self.budget.get() == 0
    }

    /// 글자 하나를 먹는 노드가 `at`의 글자와 맞는가.
    pub fn eats(&self, node: &Node, at: usize) -> bool {
        let Some(found) = self.chars.get(at) else {
            return false;
        };
        match node {
            Node::Char(c) => self.same(*found, *c),
            Node::Any => true,
            Node::Class(class) => class.contains(*found, self.ignore_case),
            _ => false,
        }
    }

    /// 자리만 따지는 노드가 `at`에서 맞는가.
    pub fn looks(&self, node: &Node, at: usize) -> bool {
        let chars = self.chars;
        let word_before = at
            .checked_sub(1)
            .and_then(|index| chars.get(index))
            .copied()
            .is_some_and(is_word);
        let word_after = chars.get(at).copied().is_some_and(is_word);
        match node {
            Node::Start => at == 0 || (self.multi_line && chars[at - 1] == '\n'),
            Node::End => at == chars.len() || (self.multi_line && chars[at] == '\n'),
            Node::WordBoundary => word_before != word_after,
            Node::NotWordBoundary => word_before == word_after,
            Node::WordStart => !word_before && word_after,
            Node::WordEnd => word_before && !word_after,
            Node::NoWordBefore => !word_before,
            Node::NoWordAfter => !word_after,
            _ => false,
        }
    }

    fn same(&self, a: char, b: char) -> bool {
        a == b || (self.ignore_case && a.to_lowercase().eq(b.to_lowercase()))
    }

    /// `node`를 `at`에서 맞춰 보고, 맞으면 나머지(`next`)를 이어서 맞춘다.
    fn step(&self, node: &Node, at: usize, captures: &mut Captures, next: Next<'_>) -> bool {
        let left = self.budget.get();
        if left == 0 {
            return false;
        }
        self.budget.set(left - 1);
        let chars = self.chars;
        let before = |at: usize| at.checked_sub(1).and_then(|i| chars.get(i)).copied();
        let word_before = |at: usize| before(at).is_some_and(is_word);
        let word_after = |at: usize| chars.get(at).copied().is_some_and(is_word);
        match node {
            Node::Empty => next(at, captures),
            Node::Char(c) => {
                chars.get(at).is_some_and(|found| self.same(*found, *c)) && next(at + 1, captures)
            }
            Node::Any => at < chars.len() && next(at + 1, captures),
            Node::Class(class) => {
                chars
                    .get(at)
                    .is_some_and(|c| class.contains(*c, self.ignore_case))
                    && next(at + 1, captures)
            }
            Node::Start => {
                (at == 0 || (self.multi_line && chars[at - 1] == '\n')) && next(at, captures)
            }
            Node::End => {
                (at == chars.len() || (self.multi_line && chars[at] == '\n')) && next(at, captures)
            }
            Node::WordBoundary => word_before(at) != word_after(at) && next(at, captures),
            Node::NotWordBoundary => word_before(at) == word_after(at) && next(at, captures),
            Node::WordStart => !word_before(at) && word_after(at) && next(at, captures),
            Node::WordEnd => word_before(at) && !word_after(at) && next(at, captures),
            Node::NoWordBefore => !word_before(at) && next(at, captures),
            Node::NoWordAfter => !word_after(at) && next(at, captures),
            Node::Backref(index) => {
                // 일치에 참여하지 않은 묶음을 가리키면 맞지 않는다.
                let Some((from, to)) = captures.get(*index).copied().flatten() else {
                    return false;
                };
                let length = to - from;
                at + length <= chars.len()
                    && (0..length).all(|offset| self.same(chars[from + offset], chars[at + offset]))
                    && next(at + length, captures)
            }
            Node::Group(inner, index) => {
                let saved = captures[*index];
                let index = *index;
                let matched = self.step(inner, at, captures, &mut |end, captures| {
                    let previous = captures[index];
                    captures[index] = Some((at, end));
                    if next(end, captures) {
                        return true;
                    }
                    captures[index] = previous;
                    false
                });
                if !matched {
                    captures[index] = saved;
                }
                matched
            }
            Node::Concat(nodes) => self.sequence(nodes, at, captures, next),
            Node::Alternate(branches) => branches
                .iter()
                .any(|branch| self.step(branch, at, captures, next)),
            Node::Repeat { node, min, max } => self.repeat(node, *min, *max, 0, at, captures, next),
        }
    }

    fn sequence(&self, nodes: &[Node], at: usize, captures: &mut Captures, next: Next<'_>) -> bool {
        match nodes.split_first() {
            None => next(at, captures),
            Some((first, rest)) => self.step(first, at, captures, &mut |at, captures| {
                self.sequence(rest, at, captures, next)
            }),
        }
    }

    /// 되도록 많이 되풀이해 보고, 안 되면 하나씩 줄인다.
    #[allow(clippy::too_many_arguments)]
    fn repeat(
        &self,
        node: &Node,
        min: u32,
        max: Option<u32>,
        count: u32,
        at: usize,
        captures: &mut Captures,
        next: Next<'_>,
    ) -> bool {
        if max.is_none_or(|max| count < max) {
            let more = self.step(node, at, captures, &mut |end, captures| {
                // 글자를 하나도 먹지 않는 되풀이는 끝없이 돌 수 있으므로 한 번으로 끝낸다.
                if end == at && count >= min {
                    return false;
                }
                self.repeat(node, min, max, count + 1, end, captures, next)
            });
            if more {
                return true;
            }
        }
        count >= min && next(at, captures)
    }
}
