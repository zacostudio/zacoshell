//! `awk`의 값과 배열.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::domain::awk::format::{looks_numeric, to_number};

#[derive(Debug, Clone)]
pub(super) enum Value {
    /// 값을 준 적이 없다. 수로는 0이고 글로는 빈 글이다.
    Uninit,
    Num(f64),
    Str(Rc<str>),
    /// 입력에서 온 글 (필드, `getline`, 명령줄의 `변수=값`). 수처럼 생겼으면 수로 비교한다.
    Input(Rc<str>),
}

impl Value {
    pub(super) fn text(text: &str) -> Self {
        Self::Str(Rc::from(text))
    }

    pub(super) fn number(&self) -> f64 {
        match self {
            Self::Uninit => 0.0,
            Self::Num(number) => *number,
            Self::Str(text) | Self::Input(text) => to_number(text),
        }
    }

    /// 비교할 때 수로 볼 값인가.
    pub(super) fn is_numeric(&self) -> bool {
        match self {
            Self::Uninit | Self::Num(_) => true,
            Self::Str(_) => false,
            Self::Input(text) => looks_numeric(text),
        }
    }

    pub(super) fn truthy(&self) -> bool {
        match self {
            Self::Uninit => false,
            Self::Num(number) => *number != 0.0,
            Self::Str(text) => !text.is_empty(),
            Self::Input(text) => {
                if looks_numeric(text) {
                    to_number(text) != 0.0
                } else {
                    !text.is_empty()
                }
            }
        }
    }
}

/// 넣은 순서를 기억하는 배열. `for (k in a)`가 넣은 순서로 돈다.
#[derive(Debug, Default)]
pub(super) struct Table {
    index: HashMap<Rc<str>, usize>,
    entries: Vec<Option<(Rc<str>, Value)>>,
    live: usize,
}

impl Table {
    pub(super) fn len(&self) -> usize {
        self.live
    }

    pub(super) fn contains(&self, key: &str) -> bool {
        self.index.contains_key(key)
    }

    pub(super) fn get(&self, key: &str) -> Option<&Value> {
        let at = *self.index.get(key)?;
        self.entries[at].as_ref().map(|(_, value)| value)
    }

    /// 원소를 읽는다. 없으면 빈 값으로 만들어 둔다 (awk에서는 읽기만 해도 생긴다).
    pub(super) fn get_or_create(&mut self, key: &str) -> Value {
        if let Some(value) = self.get(key) {
            return value.clone();
        }
        self.set(key, Value::Uninit);
        Value::Uninit
    }

    pub(super) fn set(&mut self, key: &str, value: Value) {
        if let Some(at) = self.index.get(key) {
            if let Some(entry) = &mut self.entries[*at] {
                entry.1 = value;
            }
            return;
        }
        let key: Rc<str> = Rc::from(key);
        self.index.insert(key.clone(), self.entries.len());
        self.entries.push(Some((key, value)));
        self.live += 1;
    }

    pub(super) fn remove(&mut self, key: &str) {
        if let Some(at) = self.index.remove(key) {
            self.entries[at] = None;
            self.live -= 1;
            // 빈 자리가 많이 쌓이면 줄인다.
            if self.entries.len() > 32 && self.live * 2 < self.entries.len() {
                self.entries.retain(Option::is_some);
                for (at, entry) in self.entries.iter().enumerate() {
                    if let Some((key, _)) = entry {
                        self.index.insert(key.clone(), at);
                    }
                }
            }
        }
    }

    pub(super) fn clear(&mut self) {
        self.index.clear();
        self.entries.clear();
        self.live = 0;
    }

    pub(super) fn keys(&self) -> Vec<Rc<str>> {
        self.entries
            .iter()
            .flatten()
            .map(|(key, _)| key.clone())
            .collect()
    }

    pub(super) fn values(&self) -> Vec<Value> {
        self.entries
            .iter()
            .flatten()
            .map(|(_, value)| value.clone())
            .collect()
    }
}

pub(super) type Array = Rc<RefCell<Table>>;

/// 변수 하나가 든 것.
#[derive(Debug, Clone)]
pub(super) enum Slot {
    Uninit,
    Scalar(Value),
    Array(Array),
}
