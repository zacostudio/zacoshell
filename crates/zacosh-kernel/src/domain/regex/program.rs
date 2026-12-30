//! 정규식을 명령열로 바꾸고, 여러 갈래를 한꺼번에 따라가며 찾는다 (Pike의 방식).
//!
//! 입력 길이와 정규식 크기의 곱에 비례하는 시간 안에 끝나고, POSIX가 요구하는 대로
//! 가장 왼쪽에서 시작하는 것 가운데 가장 긴 일치를 찾는다. 묶음이 갈무리한 구간은 여기서 구하지 않는다.
//! 역참조(`\1`)가 든 정규식은 이 방식으로 찾을 수 없어 명령열을 만들지 않는다.

use std::cell::RefCell;
use std::collections::HashMap;

use super::syntax::{Class, Node, is_word};

/// 명령열이 이보다 길어지면 만들지 않는다 (`a{1000}{1000}` 같은 것).
const SIZE_LIMIT: usize = 1 << 20;

#[derive(Debug, Clone, Copy)]
enum Assert {
    Start,
    End,
    WordBoundary,
    NotWordBoundary,
    WordStart,
    WordEnd,
    NoWordBefore,
    NoWordAfter,
}

#[derive(Debug, Clone, Copy)]
enum Inst {
    Char(char),
    Any,
    Class(u32),
    /// 두 갈래로 나뉜다.
    Split(u32, u32),
    Jump(u32),
    Assert(Assert),
    Match,
}

#[derive(Debug, Clone)]
struct Set {
    /// ASCII 글자는 표로 본다.
    ascii: [bool; 128],
    class: Class,
}

#[derive(Debug, Clone)]
pub(super) struct Program {
    insts: Vec<Inst>,
    sets: Vec<Set>,
    ignore_case: bool,
    /// `^`와 `$`가 줄마다 맞는다.
    multi_line: bool,
    /// 일치가 시작할 수 있는 첫 바이트들. 빈 문자열과도 일치할 수 있으면 없다.
    first: Option<Box<[bool; 256]>>,
    /// 일치가 입력의 맨 앞에서만 시작할 수 있다.
    anchored: bool,
    /// 일치하는지만 볼 때 쓰는 상태표. 찾아 가며 채운다.
    dfa: RefCell<Dfa>,
    /// 일치한 구간을 찾을 때 쓰는 갈래 목록들. 부를 때마다 새로 잡지 않으려고 둔다.
    scratch: RefCell<Scratch>,
}

/// 상태표에 아직 채우지 않은 칸.
const UNKNOWN: u32 = u32::MAX;
/// 일치가 있다는 것이 정해졌다.
const MATCHED: u32 = u32::MAX - 1;
/// 더는 일치할 수 없다.
const DEAD: u32 = u32::MAX - 2;
/// 상태가 이보다 많아지면 상태표를 버리고 갈래를 따라가는 방식으로 돌아간다.
const STATE_LIMIT: usize = 4096;

/// 상태 하나: 글자를 기다리는 명령들과, 바로 앞 글자에 대해 아는 것.
type StateKey = (Box<[u32]>, u8);

/// 입력의 맨 앞이거나, 여러 줄 방식에서 줄바꿈 바로 뒤다.
const AT_START: u8 = 1;
const AFTER_WORD: u8 = 2;

/// 갈래들을 한 묶음씩 상태로 삼아 만든 결정적 상태표 (게으른 DFA).
///
/// 일치가 있는지만 알려 준다. 입력의 어느 자리에서든 일치가 시작할 수 있도록 상태마다 첫 명령을 넣어 둔다.
/// `^`, `$`, 낱말 경계는 앞뒤 글자를 알아야 하므로, 다음 글자를 읽을 때 따진다.
#[derive(Debug, Clone, Default)]
struct Dfa {
    /// 상태 × ASCII 바이트 → 다음 상태.
    table: Vec<u32>,
    keys: Vec<StateKey>,
    index: HashMap<StateKey, u32>,
    /// ASCII 밖의 글자와 UTF-8이 아닌 바이트(`None`)로 가는 길.
    wide: HashMap<(u32, Option<char>), u32>,
    /// 상태마다, 입력이 거기서 끝나면 일치인가 (0: 모름, 1: 일치, 2: 아님).
    ends: Vec<u8>,
    seen: Vec<u32>,
    stamp: u32,
    stack: Vec<u32>,
    reached: Vec<u32>,
    gave_up: bool,
}

#[derive(Debug, Clone, Default)]
struct Scratch {
    current: Threads,
    next: Threads,
    stack: Vec<u32>,
}

/// 대소문자를 가리지 않을 때 견주는 꼴.
fn fold(c: char) -> char {
    if c.is_ascii() {
        c.to_ascii_lowercase()
    } else {
        c.to_lowercase().next().unwrap_or(c)
    }
}

struct Compiler {
    insts: Vec<Inst>,
    sets: Vec<Set>,
    ignore_case: bool,
    too_big: bool,
}

impl Compiler {
    fn push(&mut self, inst: Inst) -> usize {
        if self.insts.len() >= SIZE_LIMIT {
            self.too_big = true;
            return self.insts.len().saturating_sub(1);
        }
        self.insts.push(inst);
        self.insts.len() - 1
    }

    fn here(&self) -> u32 {
        self.insts.len() as u32
    }

    fn emit(&mut self, node: &Node) {
        if self.too_big {
            return;
        }
        match node {
            Node::Empty | Node::Backref(_) => {}
            Node::Char(c) => {
                let c = if self.ignore_case { fold(*c) } else { *c };
                self.push(Inst::Char(c));
            }
            Node::Any => {
                self.push(Inst::Any);
            }
            Node::Class(class) => {
                let mut ascii = [false; 128];
                for (code, slot) in ascii.iter_mut().enumerate() {
                    *slot = class.contains(code as u8 as char, self.ignore_case);
                }
                self.sets.push(Set {
                    ascii,
                    class: class.clone(),
                });
                self.push(Inst::Class(self.sets.len() as u32 - 1));
            }
            Node::Start => self.assert(Assert::Start),
            Node::End => self.assert(Assert::End),
            Node::WordBoundary => self.assert(Assert::WordBoundary),
            Node::NotWordBoundary => self.assert(Assert::NotWordBoundary),
            Node::WordStart => self.assert(Assert::WordStart),
            Node::WordEnd => self.assert(Assert::WordEnd),
            Node::NoWordBefore => self.assert(Assert::NoWordBefore),
            Node::NoWordAfter => self.assert(Assert::NoWordAfter),
            Node::Group(inner, _) => self.emit(inner),
            Node::Concat(nodes) => nodes.iter().for_each(|node| self.emit(node)),
            Node::Alternate(branches) => {
                let mut exits = Vec::new();
                for (index, branch) in branches.iter().enumerate() {
                    if index + 1 < branches.len() {
                        let split = self.push(Inst::Split(0, 0));
                        self.emit(branch);
                        exits.push(self.push(Inst::Jump(0)));
                        let next = self.here();
                        self.insts[split] = Inst::Split(split as u32 + 1, next);
                    } else {
                        self.emit(branch);
                    }
                }
                let end = self.here();
                for exit in exits {
                    self.insts[exit] = Inst::Jump(end);
                }
            }
            Node::Repeat { node, min, max } => {
                for _ in 0..*min {
                    self.emit(node);
                }
                match max {
                    None => {
                        // L: split(body, out); body; jump L
                        let split = self.push(Inst::Split(0, 0));
                        self.emit(node);
                        self.push(Inst::Jump(split as u32));
                        let out = self.here();
                        self.insts[split] = Inst::Split(split as u32 + 1, out);
                    }
                    Some(max) => {
                        let mut splits = Vec::new();
                        for _ in *min..*max {
                            splits.push(self.push(Inst::Split(0, 0)));
                            self.emit(node);
                        }
                        let out = self.here();
                        for split in splits {
                            self.insts[split] = Inst::Split(split as u32 + 1, out);
                        }
                    }
                }
            }
        }
    }

    fn assert(&mut self, assert: Assert) {
        self.push(Inst::Assert(assert));
    }
}

/// `node`와 일치하는 것이 시작할 수 있는 첫 바이트들을 `set`에 더한다. 빈 문자열과 일치할 수 있으면 참이다.
fn first_bytes(node: &Node, ignore_case: bool, set: &mut [bool; 256]) -> bool {
    let mut add = |c: char| {
        let mut buffer = [0u8; 4];
        set[c.encode_utf8(&mut buffer).as_bytes()[0] as usize] = true;
    };
    match node {
        Node::Char(c) => {
            add(*c);
            if ignore_case {
                c.to_lowercase().for_each(&mut add);
                c.to_uppercase().for_each(&mut add);
            }
            false
        }
        Node::Any => {
            set.fill(true);
            false
        }
        Node::Class(class) => {
            for code in 0..128u8 {
                if class.contains(code as char, ignore_case) {
                    set[code as usize] = true;
                }
            }
            // ASCII 밖의 글자는 하나하나 따지지 않는다.
            set[128..].fill(true);
            false
        }
        Node::Group(inner, _) => first_bytes(inner, ignore_case, set),
        Node::Concat(nodes) => nodes.iter().all(|node| first_bytes(node, ignore_case, set)),
        Node::Alternate(branches) => {
            let mut nullable = false;
            for branch in branches {
                nullable |= first_bytes(branch, ignore_case, set);
            }
            nullable
        }
        Node::Repeat { node, min, .. } => first_bytes(node, ignore_case, set) || *min == 0,
        Node::Backref(_) => {
            set.fill(true);
            true
        }
        // 글자를 먹지 않는 것들.
        _ => true,
    }
}

fn starts_anchored(node: &Node) -> bool {
    match node {
        Node::Start => true,
        Node::Group(inner, _) => starts_anchored(inner),
        Node::Concat(nodes) => nodes.first().is_some_and(starts_anchored),
        Node::Alternate(branches) => branches.iter().all(starts_anchored),
        _ => false,
    }
}

/// `at`에 있는 글자와 그 바이트 수. UTF-8이 아닌 바이트는 글자가 아닌 한 바이트로 본다. 끝이면 0바이트다.
pub(super) fn decode(hay: &[u8], at: usize) -> (Option<char>, usize) {
    let Some(&first) = hay.get(at) else {
        return (None, 0);
    };
    if first < 0x80 {
        return (Some(first as char), 1);
    }
    let width = match first {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => return (None, 1),
    };
    match hay.get(at..at + width).map(std::str::from_utf8) {
        Some(Ok(text)) => (text.chars().next(), width),
        _ => (None, 1),
    }
}

/// `at` 바로 앞의 글자.
fn before(hay: &[u8], at: usize) -> Option<char> {
    let last = *hay.get(at.checked_sub(1)?)?;
    if last < 0x80 {
        return Some(last as char);
    }
    let mut start = at - 1;
    while start > 0 && at - start < 4 && hay[start] & 0xC0 == 0x80 {
        start -= 1;
    }
    match decode(hay, start) {
        (Some(c), width) if start + width == at => Some(c),
        _ => None,
    }
}

/// 따라가고 있는 갈래들. 같은 명령에 먼저 닿은 갈래만 남긴다.
#[derive(Debug, Clone, Default)]
struct Threads {
    /// 명령의 자리와, 그 갈래의 일치가 시작한 자리.
    list: Vec<(u32, usize)>,
    /// 명령마다, 마지막으로 들어온 걸음의 번호.
    seen: Vec<u32>,
}

impl Program {
    /// 역참조가 있거나 너무 크면 `None`이다.
    pub fn new(node: &Node, ignore_case: bool) -> Option<Self> {
        if node.has_backref() {
            return None;
        }
        let mut compiler = Compiler {
            insts: Vec::new(),
            sets: Vec::new(),
            ignore_case,
            too_big: false,
        };
        compiler.emit(node);
        compiler.push(Inst::Match);
        if compiler.too_big {
            return None;
        }
        let mut set = Box::new([false; 256]);
        let nullable = first_bytes(node, ignore_case, &mut set);
        Some(Self {
            insts: compiler.insts,
            sets: compiler.sets,
            ignore_case,
            multi_line: false,
            first: (!nullable).then_some(set),
            anchored: starts_anchored(node),
            dfa: RefCell::default(),
            scratch: RefCell::default(),
        })
    }

    pub fn set_multi_line(&mut self) {
        self.multi_line = true;
        self.anchored = false;
        *self.dfa.borrow_mut() = Dfa::default();
    }

    fn holds(&self, assert: Assert, hay: &[u8], at: usize) -> bool {
        let word_before = || before(hay, at).is_some_and(is_word);
        let word_after = || decode(hay, at).0.is_some_and(is_word);
        match assert {
            Assert::Start => at == 0 || (self.multi_line && hay[at - 1] == b'\n'),
            Assert::End => at == hay.len() || (self.multi_line && hay[at] == b'\n'),
            Assert::WordBoundary => word_before() != word_after(),
            Assert::NotWordBoundary => word_before() == word_after(),
            Assert::WordStart => !word_before() && word_after(),
            Assert::WordEnd => word_before() && !word_after(),
            Assert::NoWordBefore => !word_before(),
            Assert::NoWordAfter => !word_after(),
        }
    }

    /// `pc`에서 글자를 먹지 않고 갈 수 있는 곳을 모두 따라가, 글자를 기다리는 명령들을 `threads`에 넣는다.
    #[allow(clippy::too_many_arguments)]
    fn add(
        &self,
        threads: &mut Threads,
        stack: &mut Vec<u32>,
        step: u32,
        pc: u32,
        start: usize,
        hay: &[u8],
        at: usize,
    ) {
        stack.push(pc);
        while let Some(pc) = stack.pop() {
            if threads.seen[pc as usize] == step {
                continue;
            }
            threads.seen[pc as usize] = step;
            match self.insts[pc as usize] {
                Inst::Jump(to) => stack.push(to),
                Inst::Split(first, second) => {
                    // 먼저 적힌 갈래가 먼저 나오도록 뒤의 것을 먼저 쌓는다.
                    stack.push(second);
                    stack.push(first);
                }
                Inst::Assert(assert) => {
                    if self.holds(assert, hay, at) {
                        stack.push(pc + 1);
                    }
                }
                _ => threads.list.push((pc, start)),
            }
        }
    }

    /// `from` 이후에서 가장 왼쪽의 가장 긴 일치를 찾는다. 바이트 자리로 돌려준다.
    /// `any`가 참이면 일치가 있다는 것을 알자마자 그 일치를 돌려준다 (가장 길지 않을 수 있다).
    pub fn find(&self, hay: &[u8], from: usize, any: bool) -> Option<(usize, usize)> {
        let mut scratch = self.scratch.borrow_mut();
        let Scratch {
            current,
            next,
            stack,
        } = &mut *scratch;
        self.find_with(hay, from, any, current, next, stack)
    }

    fn find_with(
        &self,
        hay: &[u8],
        from: usize,
        any: bool,
        current: &mut Threads,
        next: &mut Threads,
        stack: &mut Vec<u32>,
    ) -> Option<(usize, usize)> {
        let size = self.insts.len();
        for threads in [&mut *current, &mut *next] {
            threads.list.clear();
            threads.seen.clear();
            threads.seen.resize(size, 0);
        }
        stack.clear();
        let mut best: Option<(usize, usize)> = None;
        let mut at = from;
        // `current`에 갈래를 넣을 때 쓰는 걸음 번호. `next`에는 그다음 번호를 쓴다.
        let mut step = 1u32;
        loop {
            if best.is_none() {
                if current.list.is_empty() {
                    if self.anchored && at > 0 {
                        break;
                    }
                    // 따라가는 갈래가 없으면 일치가 시작할 수 있는 바이트까지 건너뛴다.
                    if let Some(first) = &self.first {
                        match hay[at.min(hay.len())..]
                            .iter()
                            .position(|byte| first[*byte as usize])
                        {
                            Some(skip) => at += skip,
                            None => break,
                        }
                    }
                }
                self.add(current, stack, step, 0, at, hay, at);
            }
            let (c, width) = decode(hay, at);
            if current.list.is_empty() {
                // 여기서 시작하는 갈래가 하나도 없다. 일치를 찾기 전이면 다음 자리에서 다시 시작해 본다.
                if best.is_some() || width == 0 {
                    break;
                }
                at += width;
                // 이 자리에서 남긴 표시가 다음 자리의 갈래를 막지 않게 새 번호를 쓴다.
                step += 2;
                continue;
            }
            let folded = match c {
                Some(c) if self.ignore_case => Some(fold(c)),
                c => c,
            };
            next.list.clear();
            for &(pc, start) in &current.list {
                if best.is_some_and(|(found, _)| start > found) {
                    continue;
                }
                let matched = match self.insts[pc as usize] {
                    Inst::Match => {
                        if best.is_none_or(|(found, end)| {
                            start < found || (start == found && at > end)
                        }) {
                            best = Some((start, at));
                        }
                        if any {
                            return best;
                        }
                        false
                    }
                    Inst::Char(expected) => folded == Some(expected),
                    Inst::Any => c.is_some(),
                    Inst::Class(set) => {
                        let set = &self.sets[set as usize];
                        match c {
                            Some(c) if c.is_ascii() => set.ascii[c as usize],
                            Some(c) => set.class.contains(c, self.ignore_case),
                            None => false,
                        }
                    }
                    _ => false,
                };
                if matched {
                    self.add(next, stack, step + 1, pc + 1, start, hay, at + width);
                }
            }
            if width == 0 {
                break;
            }
            at += width;
            step += 1;
            std::mem::swap(current, next);
        }
        best
    }

    fn accepts(&self, pc: u32, c: Option<char>, folded: Option<char>) -> bool {
        match self.insts[pc as usize] {
            Inst::Char(expected) => folded == Some(expected),
            Inst::Any => c.is_some(),
            Inst::Class(set) => {
                let set = &self.sets[set as usize];
                match c {
                    Some(c) if c.is_ascii() => set.ascii[c as usize],
                    Some(c) => set.class.contains(c, self.ignore_case),
                    None => false,
                }
            }
            _ => false,
        }
    }

    /// 상태의 명령들에서 글자를 먹지 않고 갈 수 있는 곳을 `dfa.reached`에 모은다.
    /// `next`는 다음 글자이고 `at_end`는 입력이 끝났는지다.
    fn reach(&self, dfa: &mut Dfa, state: u32, next: Option<char>, at_end: bool) {
        let (pcs, flags) = &dfa.keys[state as usize];
        let flags = *flags;
        dfa.stamp += 1;
        dfa.reached.clear();
        dfa.stack.clear();
        // 뒤에서부터 쌓아 앞의 명령이 먼저 나오게 한다.
        dfa.stack.extend(pcs.iter().rev());
        let word_before = flags & AFTER_WORD != 0;
        let word_after = next.is_some_and(is_word);
        while let Some(pc) = dfa.stack.pop() {
            if dfa.seen[pc as usize] == dfa.stamp {
                continue;
            }
            dfa.seen[pc as usize] = dfa.stamp;
            match self.insts[pc as usize] {
                Inst::Jump(to) => dfa.stack.push(to),
                Inst::Split(first, second) => {
                    dfa.stack.push(second);
                    dfa.stack.push(first);
                }
                Inst::Assert(assert) => {
                    let holds = match assert {
                        Assert::Start => flags & AT_START != 0,
                        Assert::End => at_end || (self.multi_line && next == Some('\n')),
                        Assert::WordBoundary => word_before != word_after,
                        Assert::NotWordBoundary => word_before == word_after,
                        Assert::WordStart => !word_before && word_after,
                        Assert::WordEnd => word_before && !word_after,
                        Assert::NoWordBefore => !word_before,
                        Assert::NoWordAfter => !word_after,
                    };
                    if holds {
                        dfa.stack.push(pc + 1);
                    }
                }
                _ => dfa.reached.push(pc),
            }
        }
    }

    fn intern(&self, dfa: &mut Dfa, key: StateKey) -> u32 {
        if let Some(state) = dfa.index.get(&key) {
            return *state;
        }
        if dfa.keys.len() >= STATE_LIMIT {
            dfa.gave_up = true;
            return DEAD;
        }
        let state = dfa.keys.len() as u32;
        dfa.keys.push(key.clone());
        dfa.index.insert(key, state);
        dfa.table.resize(dfa.table.len() + 128, UNKNOWN);
        dfa.ends.push(0);
        state
    }

    /// `state`에서 글자 `c`(UTF-8이 아닌 바이트면 `None`)를 읽고 가는 상태.
    fn advance(&self, dfa: &mut Dfa, state: u32, c: Option<char>) -> u32 {
        self.reach(dfa, state, c, false);
        let folded = match c {
            Some(c) if self.ignore_case => Some(fold(c)),
            c => c,
        };
        let mut pending = Vec::with_capacity(dfa.reached.len() + 1);
        for &pc in &dfa.reached {
            if matches!(self.insts[pc as usize], Inst::Match) {
                return MATCHED;
            }
            if self.accepts(pc, c, folded) {
                pending.push(pc + 1);
            }
        }
        if !self.anchored {
            pending.push(0);
        } else if pending.is_empty() {
            return DEAD;
        }
        pending.sort_unstable();
        pending.dedup();
        let flags = if c.is_some_and(is_word) {
            AFTER_WORD
        } else if self.multi_line && c == Some('\n') {
            AT_START
        } else {
            0
        };
        self.intern(dfa, (pending.into_boxed_slice(), flags))
    }

    /// 일치하는 부분이 있는가. 상태표가 너무 커지면 갈래를 따라가는 방식으로 답한다.
    pub fn is_match(&self, hay: &[u8]) -> bool {
        let mut dfa = self.dfa.borrow_mut();
        let dfa = &mut *dfa;
        if dfa.gave_up {
            return self.find(hay, 0, true).is_some();
        }
        if dfa.keys.is_empty() {
            dfa.seen = vec![0; self.insts.len()];
            self.intern(dfa, (vec![0].into_boxed_slice(), AT_START));
        }
        let mut state = 0u32;
        let mut at = 0;
        while at < hay.len() {
            let byte = hay[at];
            let next = if byte < 128 {
                at += 1;
                let slot = state as usize * 128 + byte as usize;
                match dfa.table[slot] {
                    UNKNOWN => {
                        let next = self.advance(dfa, state, Some(byte as char));
                        if dfa.gave_up {
                            return self.find(hay, 0, true).is_some();
                        }
                        dfa.table[slot] = next;
                        next
                    }
                    next => next,
                }
            } else {
                let (c, width) = decode(hay, at);
                at += width;
                match dfa.wide.get(&(state, c)) {
                    Some(next) => *next,
                    None => {
                        let next = self.advance(dfa, state, c);
                        if dfa.gave_up {
                            return self.find(hay, 0, true).is_some();
                        }
                        dfa.wide.insert((state, c), next);
                        next
                    }
                }
            };
            match next {
                MATCHED => return true,
                DEAD => return false,
                next => state = next,
            }
        }
        if dfa.ends[state as usize] == 0 {
            self.reach(dfa, state, None, true);
            let matched = dfa
                .reached
                .iter()
                .any(|pc| matches!(self.insts[*pc as usize], Inst::Match));
            dfa.ends[state as usize] = if matched { 1 } else { 2 };
        }
        dfa.ends[state as usize] == 1
    }
}
