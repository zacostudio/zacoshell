//! `find`가 식을 어떤 차례로 확인할지 정하고, `-D`로 그 과정을 보여 준다.
//!
//! 값싼 조건을 먼저 확인하도록 차례를 바꾼다. 동작(`-print` 등)은 넘어가지 않으므로 결과는 같다. 바꾸는 규칙과
//! 보여 주는 꼴은 GNU find 4.8을 실행해 보고 같게 맞췄다. `-D rates`의 횟수가 차례에 따라 달라지기 때문이다.

use std::cell::Cell;
use std::fmt::Write;

/// 술어 하나를 확인하는 데 드는 품. 뒤로 갈수록 비싸다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Cost {
    Nothing,
    Inode,
    Kind,
    Stat,
    LinkName,
    Access,
    Disk,
    LaterCommand,
    Command,
    User,
}

impl Cost {
    const COUNT: usize = Self::User as usize + 1;

    fn name(self) -> &'static str {
        match self {
            Self::Nothing => "Nothing",
            Self::Inode => "InodeNumber",
            Self::Kind => "Type",
            Self::Stat => "StatInfo",
            Self::LinkName => "LinkName",
            Self::Access => "AccessInfo",
            Self::Disk => "SyncDiskHit",
            Self::LaterCommand => "EventualExec",
            Self::Command => "ImmediateExec",
            Self::User => "UserInteraction",
        }
    }
}

/// 술어가 파일에 대해 미리 알아야 하는 것.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Needs {
    pub stat: bool,
    pub kind: bool,
    pub inode: bool,
}

/// 이름만 보는 술어의 종류. `-daystart`가 이름을 바꾸어도 그대로다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum NameTest {
    #[default]
    None,
    Glob,
    Regex,
}

/// 술어의 성질.
#[derive(Debug, Clone, Copy)]
pub(super) struct Traits {
    pub cost: Cost,
    /// 참일 것으로 어림한 비율.
    pub rate: f32,
    pub needs: Needs,
    /// 확인하는 것만으로 무언가 일어난다 (`-print`, `-prune`).
    pub acts: bool,
    pub pattern: NameTest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Shape {
    /// 술어. 값은 술어들 가운데의 번호다.
    Primary(usize),
    Not,
    And,
    Or,
    Comma,
    Open,
    Close,
}

impl Shape {
    fn is_binary(self) -> bool {
        matches!(self, Self::And | Self::Or | Self::Comma)
    }

    /// 묶는 힘. 클수록 먼저 묶인다.
    fn strength(self) -> u8 {
        match self {
            Self::Comma => 1,
            Self::Or => 2,
            Self::And => 3,
            _ => 0,
        }
    }
}

/// 식에 적힌 것 하나. 적지 않은 `-a`와 `-print`도 넣는다.
#[derive(Debug, Clone)]
pub(super) struct Token {
    pub shape: Shape,
    pub name: String,
    pub argument: Option<String>,
    pub traits: Traits,
}

impl Token {
    pub fn operator(shape: Shape, name: &str) -> Self {
        Self {
            shape,
            name: name.to_string(),
            argument: None,
            traits: Traits {
                cost: Cost::Nothing,
                rate: 1.0,
                needs: Needs::default(),
                acts: false,
                pattern: NameTest::None,
            },
        }
    }

    /// 이 뒤에 다른 식이 오면 사이에 `-a`가 있는 셈인가.
    fn ends_operand(&self) -> bool {
        matches!(self.shape, Shape::Primary(_) | Shape::Close)
    }

    fn starts_operand(&self) -> bool {
        matches!(self.shape, Shape::Primary(_) | Shape::Open | Shape::Not)
    }
}

/// 토큰을 하나 덧붙인다. 식 두 개가 나란하면 사이에 `-a`를 넣는다.
pub(super) fn push(tokens: &mut Vec<Token>, token: Token) {
    if token.starts_operand() && tokens.last().is_some_and(Token::ends_operand) {
        tokens.push(Token::operator(Shape::And, "-a"));
    }
    tokens.push(token);
}

/// 식의 나무.
#[derive(Debug)]
pub(super) struct Node {
    pub shape: Shape,
    name: String,
    argument: Option<String>,
    pub traits: Traits,
    pub left: Option<Box<Node>>,
    pub right: Option<Box<Node>>,
    /// 확인한 횟수와 그 가운데 참이었던 횟수.
    pub visits: Cell<u64>,
    pub successes: Cell<u64>,
    /// 자리를 바꾸기 전에 묶음의 맨 위에 있었다.
    top: bool,
}

/// 나무에서 떼어 내 옮기는 술어. 나무에 매달린 상자를 그대로 옮긴다.
type Piece = Box<Node>;

type Branch = Option<Box<Node>>;

impl Node {
    fn new(token: Token, left: Branch, right: Branch) -> Box<Self> {
        let mut node = Box::new(Self {
            shape: token.shape,
            name: token.name,
            argument: token.argument,
            traits: token.traits,
            left,
            right,
            visits: Cell::new(0),
            successes: Cell::new(0),
            top: false,
        });
        node.estimate();
        node
    }

    /// 오른쪽에 `inner`만 둔 연산자. 식의 맨 앞이나 다른 연산자로 묶인 덩어리를 같은 사슬에 끼울 때 쓴다.
    fn holding(shape: Shape, inner: Box<Self>) -> Box<Self> {
        let name = match shape {
            Shape::Or => "-o",
            Shape::Comma => ",",
            _ => "-a",
        };
        let rate = match shape {
            Shape::Comma => 1.0,
            _ => inner.traits.rate,
        };
        let mut node = Self::new(Token::operator(shape, name), None, Some(inner));
        node.traits.rate = rate;
        node
    }

    /// 연산자가 참일 비율을 양쪽의 비율로 어림한다. 없는 쪽은 언제나 참으로 친다.
    fn estimate(&mut self) {
        let rate = |side: &Branch| side.as_ref().map_or(1.0, |node| node.traits.rate);
        let (left, right) = (rate(&self.left), rate(&self.right));
        self.traits.rate = match self.shape {
            Shape::And => left * right,
            Shape::Or => left + right,
            Shape::Comma => 1.0,
            Shape::Not => 1.0 - right,
            _ => return,
        }
        .clamp(0.0, 1.0);
    }

    /// 이 아래에서 가장 많이 드는 품.
    fn highest_cost(&self) -> Cost {
        [&self.left, &self.right]
            .into_iter()
            .flatten()
            .map(|side| side.highest_cost())
            .fold(self.traits.cost, Cost::max)
    }

    /// 이 아래에 동작이 있는가.
    fn acts_below(&self) -> bool {
        self.traits.acts
            || [&self.left, &self.right]
                .into_iter()
                .flatten()
                .any(|side| side.acts_below())
    }
}

/// `-D`로 고른 것 가운데 나무를 다루는 동안 필요한 것.
#[derive(Debug, Clone, Copy)]
pub(super) struct Report {
    pub tree: bool,
    pub optimiser: bool,
    /// `-O` 뒤의 숫자.
    pub level: u32,
}

/// `Predicate List:`의 한 줄.
pub(super) fn list(tokens: &[Token]) -> String {
    let mut out = "Predicate List:\n".to_string();
    for token in tokens {
        let _ = write!(out, "[{}] ", token.name);
    }
    out.push('\n');
    out
}

/// 토큰들을 나무로 묶는다. `closed`면 마지막 `)`는 사용자가 적은 것이 아니라 `find`가 붙인 것이다.
pub(super) fn tree(tokens: Vec<Token>, closed: bool) -> Result<Box<Node>, String> {
    // 붙인 `)` 뒤에는 `-a -print`가 온다.
    let own_close = closed.then(|| tokens.len() - 3);
    let mut reader = Reader {
        tokens: tokens.into_iter().map(Some).collect(),
        at: 0,
        own_close,
    };
    let node = reader.operand("")?;
    let node = reader.operators(node, 0)?;
    match reader.shape() {
        None => Ok(node),
        _ => Err("you have too many ')'".to_string()),
    }
}

const NO_CLOSE: &str = "invalid expression; expected to find a ')' but didn't see one. Perhaps you need an extra predicate after '('";

struct Reader {
    tokens: Vec<Option<Token>>,
    at: usize,
    own_close: Option<usize>,
}

impl Reader {
    fn shape(&self) -> Option<Shape> {
        self.tokens.get(self.at)?.as_ref().map(|token| token.shape)
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get_mut(self.at)?.take();
        self.at += 1;
        token
    }

    /// 연산자 `before` 뒤에 올 식.
    fn operand(&mut self, before: &str) -> Result<Box<Node>, String> {
        let at = self.at;
        let Some(token) = self.next() else {
            return Err(if before == "(" {
                NO_CLOSE.to_string()
            } else {
                "invalid expression".to_string()
            });
        };
        match token.shape {
            Shape::Primary(_) => Ok(Node::new(token, None, None)),
            Shape::Not => {
                let inner = self.operand(&token.name)?;
                Ok(Node::new(token, None, Some(inner)))
            }
            Shape::Open => {
                if self.shape() == Some(Shape::Close) && self.own_close != Some(self.at) {
                    return Err(
                        "invalid expression; empty parentheses are not allowed.".to_string()
                    );
                }
                let inner = self.operand(&token.name)?;
                let inner = self.operators(inner, 0)?;
                match self.next() {
                    Some(_) => Ok(inner),
                    None => Err("invalid expression; I was expecting to find a ')' somewhere but did not see one.".to_string()),
                }
            }
            Shape::Close if before.is_empty() => Err("you have too many ')'".to_string()),
            Shape::Close if before == "(" => Err(NO_CLOSE.to_string()),
            Shape::Close if self.own_close == Some(at) => {
                Err(format!("expected an expression after '{before}'"))
            }
            Shape::Close => Err(format!("expected an expression between '{before}' and ')'")),
            Shape::And | Shape::Or | Shape::Comma => Err(format!(
                "invalid expression; you have used a binary operator '{}' with nothing before it.",
                token.name
            )),
        }
    }

    /// `left` 뒤에 이어지는, `weakest`보다 세게 묶이는 연산자들.
    fn operators(&mut self, mut left: Box<Node>, weakest: u8) -> Result<Box<Node>, String> {
        while let Some(shape) = self.shape()
            && shape.is_binary()
            && shape.strength() > weakest
            && let Some(token) = self.next()
        {
            let right = self.operand(&token.name)?;
            let right = self.operators(right, shape.strength())?;
            left = Node::new(token, Some(left), Some(right));
        }
        Ok(left)
    }
}

/// 나무를 보여 주는 여러 줄. `priced`가 거짓이면 품을 아직 매기지 않은 것이다.
fn draw(out: &mut String, node: &Node, depth: usize, priced: bool) {
    let pad = " ".repeat(depth * 4);
    let _ = write!(out, "{pad}pred=[{}", node.name);
    if let Some(argument) = &node.argument {
        let _ = write!(out, " {argument}");
    }
    let kind = match node.shape {
        Shape::And => "bi_op prec=and",
        Shape::Or => "bi_op prec=or",
        Shape::Comma => "bi_op prec=comma",
        Shape::Not => "uni_op prec=negate",
        _ => "primary prec=no",
    };
    // `-printf`의 품은 형식을 읽을 때 이미 안다.
    let cost = if priced || matches!(node.name.as_str(), "-printf" | "-fprintf") {
        node.traits.cost.name()
    } else {
        "Unknown"
    };
    let _ = writeln!(
        out,
        "] type={kind} cost={cost} est_success_rate={} {}side effects {}",
        significant(f64::from(node.traits.rate), true),
        if node.traits.acts { "" } else { "no " },
        needs(node.traits.needs),
    );
    if node.left.is_none() && node.right.is_none() {
        let _ = writeln!(out, "{pad}no children.");
        return;
    }
    for (side, name) in [(&node.left, "left"), (&node.right, "right")] {
        match side {
            Some(side) => {
                let _ = writeln!(out, "{pad}{name}:");
                draw(out, side, depth + 1, priced);
            }
            None => {
                let _ = writeln!(out, "{pad}no {name}.");
            }
        }
    }
}

fn needs(needs: Needs) -> String {
    let names: Vec<&str> = [
        (needs.stat, "stat"),
        (needs.inode, "inode"),
        (needs.kind, "type"),
    ]
    .into_iter()
    .filter_map(|(needed, name)| needed.then_some(name))
    .collect();
    if names.is_empty() {
        String::new()
    } else {
        format!("Needs {}", names.join(","))
    }
}

fn significant(value: f64, zeros: bool) -> String {
    general(value, 4, zeros)
}

/// C의 `%.*g`: 유효 숫자 `digits`자리로 적는다. `zeros`면 끝의 0을 남긴다 (`%#g`).
pub(super) fn general(value: f64, digits: usize, zeros: bool) -> String {
    let last = digits.max(1) - 1;
    let scientific = format!("{value:.last$e}");
    let (number, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let trim = |text: String| match text.contains('.') && !zeros {
        true => text.trim_end_matches('0').trim_end_matches('.').to_string(),
        false => text,
    };
    if (-4..=last as i32).contains(&exponent) {
        return trim(format!("{value:.*}", (last as i32 - exponent) as usize));
    }
    let sign = if exponent < 0 { '-' } else { '+' };
    format!("{}e{sign}{:02}", trim(number.to_string()), exponent.abs())
}

/// 나무를 한 줄의 식으로 적는다. `counted`면 실제로 참이었던 비율도 적는다.
pub(super) fn line(node: &Node, counted: bool) -> String {
    let mut out = String::new();
    write_line(&mut out, node, counted);
    out.push('\n');
    out
}

fn write_line(out: &mut String, node: &Node, counted: bool) {
    if let Some(left) = &node.left {
        write_grouped(out, left, counted);
    }
    if node.traits.needs.stat {
        out.push_str("[call stat] ");
    }
    if node.traits.needs.kind {
        out.push_str("[need type] ");
    }
    if node.traits.needs.inode {
        out.push_str("[need inum] ");
    }
    out.push_str(&node.name);
    if let Some(argument) = &node.argument {
        let _ = write!(out, " {argument}");
    }
    let _ = write!(
        out,
        " [est success rate {}] ",
        significant(f64::from(node.traits.rate), false)
    );
    if counted {
        let (successes, visits) = (node.successes.get(), node.visits.get());
        let _ = write!(out, "[real success rate {successes}/{visits}");
        if visits == 0 {
            out.push_str("=_] ");
        } else {
            let rate = successes as f64 / visits as f64;
            let _ = write!(out, "={}] ", significant(rate, false));
        }
    }
    if let Some(right) = &node.right {
        write_grouped(out, right, counted);
    }
}

fn write_grouped(out: &mut String, mut node: &Node, counted: bool) {
    // 사슬에 끼우려고 넣은 연산자는 적지 않는다.
    while node.left.is_none()
        && matches!(node.shape, Shape::And | Shape::Or)
        && let Some(right) = &node.right
    {
        node = right;
    }
    if matches!(node.shape, Shape::Primary(_)) {
        write_line(out, node, counted);
    } else {
        out.push_str(" ( ");
        write_line(out, node, counted);
        out.push_str(" ) ");
    }
}

/// 차례를 정한다. 보여 줄 것은 `out`에 적는다.
pub(super) fn optimise(node: Box<Node>, report: Report, out: &mut String) -> Box<Node> {
    let shown = report.tree || report.optimiser;
    if shown {
        out.push_str("Eval Tree:\n");
        draw(out, &node, 0, false);
    }
    let mut node = node;
    reorder(&mut node, report, out);
    swap_sides(&mut node, report, out);
    if shown {
        out.push_str("Optimized Eval Tree:\n");
        draw(out, &node, 0, true);
        out.push_str("Optimized command line:\n");
    }
    node
}

/// 사슬의 맨 앞(가장 먼저 확인하는 것)도 연산자의 오른쪽에 오게 한다.
fn normalise(node: &mut Box<Node>, shape: Shape) {
    if node.shape.is_binary() {
        let shape = node.shape;
        if let Some(left) = &mut node.left {
            normalise(left, shape);
        }
    } else {
        replace(node, |inner| Node::holding(shape, inner));
    }
}

fn replace(slot: &mut Box<Node>, change: impl FnOnce(Box<Node>) -> Box<Node>) {
    let empty = Node::new(Token::operator(Shape::Close, ""), None, None);
    *slot = change(std::mem::replace(slot, empty));
}

/// 같은 연산자로 이어진 사슬에서 값싼 것을 먼저 확인하도록 옮긴다. 동작이 있으면 참을 돌려준다.
///
/// 동작이 없는 술어만 옮기고, 옮긴 것은 그보다 앞서 확인하던 동작 바로 뒤까지만 간다.
fn reorder(root: &mut Box<Node>, report: Report, out: &mut String) -> bool {
    normalise(root, Shape::And);
    if report.tree || report.optimiser {
        out.push_str("Normalized Eval Tree:\n");
        draw(out, root, 0, true);
    }
    let shape = root.shape;
    let mut acts = false;
    // 나중에 확인하는 것부터 하나씩 떼어 본다.
    let mut chain: Vec<Piece> = Vec::new();
    let mut waiting = Waiting::default();
    let mut rest = {
        let mut taken = None;
        replace(root, |node| {
            taken = Some(node);
            Node::new(Token::operator(Shape::Close, ""), None, None)
        });
        taken
    };
    while let Some(node) = rest {
        let mut link = if node.shape == shape {
            node
        } else {
            Node::holding(shape, node)
        };
        rest = link.left.take();
        let Some(right) = &mut link.right else {
            continue;
        };
        match right.shape {
            Shape::Not => {
                if let Some(inner) = &mut right.right {
                    right.traits.acts = reorder(inner, report, out);
                }
            }
            shape if shape.is_binary() => {
                // 동작이 있다는 표시는 원래 맨 위에 있던 연산자에 남는다. 맨 위의 것이 바뀌었으면 여기서는
                // 동작이 없는 것으로 보인다. GNU가 이렇게 한다.
                right.top = true;
                let found = reorder(right, report, out);
                mark(right, found);
            }
            _ if shape != Shape::Comma && !right.traits.acts => {
                match waiting.place(right, report, out) {
                    Some(place) => {
                        waiting.lists[place].push(link);
                        continue;
                    }
                    None => {
                        chain.push(link);
                        continue;
                    }
                }
            }
            _ => {}
        }
        if right.traits.acts {
            acts = true;
            waiting.settle(&mut chain, report, out);
        }
        chain.push(link);
    }
    waiting.settle(&mut chain, report, out);
    if let Some(node) = joined(chain) {
        *root = node;
    }
    acts
}

/// 자리를 바꾸기 전에 맨 위에 있던 연산자에 동작이 있는지를 적는다.
fn mark(node: &mut Node, acts: bool) {
    if node.top {
        node.top = false;
        node.traits.acts = acts;
    } else if let Some(left) = &mut node.left {
        mark(left, acts);
    }
}

/// 나중에 확인하는 것부터 늘어놓은 연산자들을 왼쪽으로 잇는다.
fn joined(chain: Vec<Piece>) -> Branch {
    chain.into_iter().rev().fold(None, |left, mut link| {
        link.left = left;
        Some(link)
    })
}

/// 자리를 옮기려고 떼어 둔 술어들: 이름만 보는 것, (`-O0`의) 정규식, 그리고 품마다 하나씩.
#[derive(Default)]
struct Waiting {
    lists: [Vec<Piece>; Cost::COUNT + 2],
}

impl Waiting {
    /// 술어를 떼어 둘 자리. 그대로 둘 것이면 `None`이다.
    fn place(&self, node: &Node, report: Report, out: &mut String) -> Option<usize> {
        let level = report.level;
        let mut say = |text: std::fmt::Arguments<'_>| {
            if report.optimiser {
                let _ = writeln!(out, "-O{level}: {text}");
            }
        };
        let mut shown = node.name.clone();
        if let Some(argument) = &node.argument {
            let _ = write!(shown, " {argument}");
        }
        let cost = node.traits.cost;
        if level == 0 && node.traits.pattern == NameTest::Regex {
            return Some(1);
        }
        if node.traits.pattern != NameTest::None || (cost == Cost::Nothing && level > 0) {
            say(format_args!(
                "promoting cheap predicate {shown} into name_list"
            ));
            return Some(0);
        }
        let highest = match level {
            0 | 1 => return None,
            2 => Cost::Kind,
            _ => Cost::User,
        };
        (cost <= highest).then(|| {
            say(format_args!(
                "categorising predicate {shown} by cost ({})",
                cost.name()
            ));
            2 + cost as usize
        })
    }

    /// 떼어 둔 것들을 여기에 놓는다. 싼 것일수록 먼저 확인한다.
    fn settle(&mut self, chain: &mut Vec<Piece>, report: Report, out: &mut String) {
        let mut sorted: Vec<Vec<Piece>> = Vec::new();
        for list in &mut self.lists {
            // 나중에 떼어 낸 것이 위에 있다.
            let list: Vec<Piece> = std::mem::take(list).into_iter().rev().collect();
            if !list.is_empty() {
                sorted.push(sort(list, report, out));
            }
        }
        chain.extend(sorted.into_iter().rev().flatten());
    }
}

/// 품이 같은 것들을 늘어놓는다. `-a`면 거짓이기 쉬운 것, `-o`면 참이기 쉬운 것을 먼저 확인하려는 것이다.
///
/// 처음 만난, 자기보다 작지 않은 것의 바로 뒤에 끼운다. 이래서는 셋부터 다 정렬되지 않지만 GNU가 이렇게 한다.
fn sort(list: Vec<Piece>, report: Report, out: &mut String) -> Vec<Piece> {
    let Some(mut node) = joined(list) else {
        return Vec::new();
    };
    let mut show = |title: &str, node: &Node| {
        if report.optimiser {
            let _ = writeln!(out, "{title}:");
            draw(out, node, 2, true);
        }
    };
    show("predlist before merge sort", &node);
    re_estimate(&mut node);
    let mut sorted: Vec<Piece> = Vec::new();
    let mut rest = Some(node);
    while let Some(mut link) = rest {
        rest = link.left.take();
        let rate = |link: &Node| {
            let rate = link.right.as_ref().map_or(1.0, |node| node.traits.rate);
            if link.shape == Shape::Or { -rate } else { rate }
        };
        let own = rate(&link);
        let at = sorted
            .iter()
            .position(|other| rate(other) >= own)
            .map_or(0, |at| at + 1);
        sorted.insert(at, link);
    }
    let Some(mut node) = joined(sorted) else {
        return Vec::new();
    };
    show("predlist after merge sort", &node);
    re_estimate(&mut node);
    let mut sorted = Vec::new();
    let mut rest = Some(node);
    while let Some(mut link) = rest {
        rest = link.left.take();
        sorted.push(link);
    }
    sorted
}

/// 사슬에 있는 연산자들의 비율을 다시 어림한다.
fn re_estimate(node: &mut Node) {
    if let Some(left) = &mut node.left {
        re_estimate(left);
    }
    node.estimate();
}

/// 이웃한 두 술어 가운데 뒤의 것이 더 싸면 자리를 바꾼다.
fn swap_sides(node: &mut Node, report: Report, out: &mut String) {
    while swap(node, report, out) {}
    for side in [&mut node.left, &mut node.right].into_iter().flatten() {
        swap_sides(side, report, out);
    }
}

fn swap(node: &mut Node, report: Report, out: &mut String) -> bool {
    let reason = if !node.shape.is_binary() {
        Some("Not a binary operation")
    } else if let (Some(left), Some(right)) = (&node.left, &node.right) {
        if let Some(before) = &left.right {
            if before.acts_below() {
                Some("Left subtree has side-effects")
            } else if right.acts_below() {
                Some("Right subtree has side-effects")
            } else {
                let (first, second) = (before.traits, right.traits);
                match before.highest_cost().cmp(&right.highest_cost()) {
                    std::cmp::Ordering::Less => Some("efficient as-is"),
                    // GNU는 `,`의 양쪽도 바꾼다. 그러면 마지막 것이 아니라 앞의 것이 답이 된다. 그 잘못은 따르지
                    // 않는다.
                    std::cmp::Ordering::Greater if node.shape == Shape::Comma => {
                        Some("Not 'AND' or 'OR'")
                    }
                    std::cmp::Ordering::Greater => None,
                    std::cmp::Ordering::Equal => {
                        if report.optimiser {
                            let _ = writeln!(
                                out,
                                "Success rates: l={:.6}, r={:.6}",
                                first.rate, second.rate
                            );
                        }
                        match node.shape {
                            Shape::Or if second.rate >= first.rate => {
                                Some("Operation is OR; right success rate >= left")
                            }
                            Shape::And if second.rate <= first.rate => {
                                Some("Operation is AND; right success rate <= left")
                            }
                            Shape::Comma => Some("Not 'AND' or 'OR'"),
                            _ => None,
                        }
                    }
                }
            }
        } else {
            Some("Left arm has no child on RHS")
        }
    } else {
        Some("Doesn't have two arms")
    };
    if report.optimiser {
        let _ = match reason {
            Some(reason) => writeln!(out, "Not an arm swap candidate ({reason}):"),
            None => writeln!(out, "Performing arm swap on:"),
        };
        draw(out, node, 0, true);
    }
    if reason.is_some() {
        return false;
    }
    if let Some(left) = &mut node.left {
        std::mem::swap(&mut left.right, &mut node.right);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test(name: &str, cost: Cost, rate: f32) -> Token {
        Token {
            shape: Shape::Primary(0),
            name: name.to_string(),
            argument: None,
            traits: Traits {
                cost,
                rate,
                needs: Needs {
                    stat: false,
                    kind: false,
                    inode: false,
                },
                acts: false,
                pattern: if name == "-name" {
                    NameTest::Glob
                } else {
                    NameTest::None
                },
            },
        }
    }

    fn planned(tokens: Vec<Token>, level: u32) -> String {
        let report = Report {
            tree: false,
            optimiser: false,
            level,
        };
        let tree = tree(tokens, false).expect("식");
        line(&optimise(tree, report, &mut String::new()), false)
    }

    #[test]
    fn cheap_tests_are_moved_forward() {
        let words = || {
            let mut tokens = Vec::new();
            push(&mut tokens, test("-size", Cost::Stat, 0.01));
            push(&mut tokens, test("-type", Cost::Kind, 0.9));
            push(&mut tokens, test("-name", Cost::Nothing, 0.1));
            tokens
        };
        let order = |level| {
            let text = planned(words(), level);
            let mut names = vec!["-size", "-type", "-name"];
            names.sort_by_key(|name| text.find(name));
            names
        };
        // 순서는 GNU find 4.8의 `-D opt`가 적는 것이다.
        for level in 0..3 {
            assert_eq!(order(level), ["-name", "-type", "-size"], "-O{level}");
        }
    }

    #[test]
    fn broken_expressions_are_told_as_gnu_does() {
        let open = Token::operator(Shape::Open, "(");
        let message = tree(vec![open, test("-name", Cost::Nothing, 0.1)], false).expect_err("오류");
        assert!(message.contains("expecting to find a ')'"), "{message}");
        let or = Token::operator(Shape::Or, "-o");
        let message = tree(vec![or, test("-name", Cost::Nothing, 0.1)], false).expect_err("오류");
        assert!(message.contains("binary operator '-o'"), "{message}");
    }

    #[test]
    fn numbers_are_written_like_printf_g() {
        for (value, digits, zeros, text) in [
            (0.875, 4, true, "0.8750"),
            (1.0, 4, true, "1.000"),
            (0.00001521, 4, true, "1.521e-05"),
            (0.5, 6, false, "0.5"),
            (1234567.0, 6, false, "1.23457e+06"),
            (0.0, 6, false, "0"),
        ] {
            assert_eq!(general(value, digits, zeros), text);
        }
    }
}
