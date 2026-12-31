//! 배열 변수: 인덱스 배열과 연관 배열.
//!
//! 첨자를 어떻게 읽을지는 변수의 종류가 정한다. 인덱스 배열의 첨자는 산술식이고 연관 배열의 첨자는
//! 글자 그대로의 키다. 그래서 실행기는 첨자를 확장한 문자열로만 넘기고, 뜻은 여기서 정한다.

use std::collections::BTreeMap;

use crate::domain::model::shell_state::{AssignError, ShellState, Variable};
use crate::domain::service::arithmetic;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArrayValue {
    /// 첨자가 정수다. 비어 있는 자리가 있을 수 있다.
    Indexed(BTreeMap<i64, String>),
    /// 첨자가 문자열이다. bash는 순서를 정해 두지 않았고, 여기서는 키 순서다.
    Associative(BTreeMap<String, String>),
}

impl ArrayValue {
    pub fn len(&self) -> usize {
        match self {
            Self::Indexed(map) => map.len(),
            Self::Associative(map) => map.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn is_associative(&self) -> bool {
        matches!(self, Self::Associative(_))
    }

    /// 키와 값. 인덱스 배열은 첨자 순서다.
    pub fn entries(&self) -> Vec<(String, String)> {
        match self {
            Self::Indexed(map) => map
                .iter()
                .map(|(index, value)| (index.to_string(), value.clone()))
                .collect(),
            Self::Associative(map) => map
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        }
    }

    /// 인덱스 배열에서 음수 첨자는 끝에서부터 센다 (`-1`이 마지막 원소).
    fn resolve(map: &BTreeMap<i64, String>, index: i64) -> Option<i64> {
        if index >= 0 {
            return Some(index);
        }
        let end = map.keys().next_back().map_or(0, |last| last + 1);
        Some(index + end).filter(|index| *index >= 0)
    }

    fn get(&self, key: &str) -> Option<&String> {
        match self {
            Self::Indexed(map) => {
                let index = Self::resolve(map, key.trim().parse().ok()?)?;
                map.get(&index)
            }
            Self::Associative(map) => map.get(key),
        }
    }
}

/// `이름=(값 [키]=값 ...)`의 원소들: 키(확장한 글자)와 값.
pub type ArrayLiteral = Vec<(Option<String>, String)>;

fn bad_subscript(name: &str, subscript: &str) -> AssignError {
    AssignError {
        message: format!("{name}[{subscript}]: bad array subscript"),
        readonly: false,
    }
}

impl ShellState {
    /// 배열 변수인가.
    pub fn is_array(&self, name: &str) -> bool {
        self.array(name).is_some()
    }

    pub fn is_associative(&self, name: &str) -> bool {
        self.array(name).is_some_and(ArrayValue::is_associative)
    }

    pub fn array(&self, name: &str) -> Option<&ArrayValue> {
        if let Some(target) = self.referent(name) {
            return self.variable(&target)?.array.as_ref();
        }
        self.variable(name)?.array.as_ref()
    }

    /// 쉘이 그때그때 만들어 주는 배열 (`FUNCNAME`, `BASH_SOURCE`).
    fn dynamic_array(&self, name: &str) -> Option<Vec<String>> {
        match name {
            "FUNCNAME" => Some(self.frame_names()).filter(|names| !names.is_empty()),
            "BASH_SOURCE" => Some(
                self.frames
                    .iter()
                    .rev()
                    .map(|frame| frame.source.clone())
                    .collect(),
            ),
            // 지금 디렉터리가 맨 앞이고, 그 뒤로 `pushd`가 쌓은 것이 최근 것부터 온다.
            "DIRSTACK" => Some(
                std::iter::once(self.directory().to_string())
                    .chain(self.directory_stack.iter().rev().cloned())
                    .collect(),
            ),
            "BASH_LINENO" => Some(
                self.frames
                    .iter()
                    .rev()
                    .map(|frame| frame.line.to_string())
                    .collect(),
            ),
            "PIPESTATUS" => Some(
                self.pipe_status
                    .iter()
                    .map(|status| status.code().to_string())
                    .collect(),
            ),
            "BASH_VERSINFO" => Some(
                ["5", "3", "0", "1", "release", "x86_64-pc-msys"]
                    .map(str::to_string)
                    .to_vec(),
            ),
            _ => None,
        }
    }

    /// 배열 변수의 원소 수. 배열이 아니거나 값을 그때그때 만드는 변수면 `None`이다 ([`Self::elements`]로 센다).
    pub fn element_count(&self, name: &str) -> Option<usize> {
        if self.referent(name).is_some() || self.dynamic_array(name).is_some() {
            return None;
        }
        self.variable(name)?.array.as_ref().map(ArrayValue::len)
    }

    /// 변수의 원소들: 키와 값. 배열이 아닌 변수는 첨자 0의 원소 하나다.
    pub fn elements(&self, name: &str) -> Vec<(String, String)> {
        if let Some(target) = self.referent(name) {
            return self.elements(&target);
        }
        if let Some(values) = self.dynamic_array(name) {
            return values
                .into_iter()
                .enumerate()
                .map(|(index, value)| (index.to_string(), value))
                .collect();
        }
        match self.variable(name) {
            Some(Variable {
                array: Some(array), ..
            }) => array.entries(),
            Some(variable) if !variable.unset => vec![("0".to_string(), variable.value.clone())],
            _ => Vec::new(),
        }
    }

    /// 이미 뜻이 정해진 첨자로 원소를 읽는다. 인덱스 배열이면 `key`는 정수를 적은 글자다.
    pub fn element_at(&self, name: &str, key: &str) -> Option<String> {
        if let Some(target) = self.referent(name) {
            return self.element_at(&target, key);
        }
        if let Some(values) = self.dynamic_array(name) {
            let index: usize = key.trim().parse().ok()?;
            return values.get(index).cloned();
        }
        match self.variable(name)? {
            Variable {
                array: Some(array), ..
            } => array.get(key).cloned(),
            variable if !variable.unset && key.trim() == "0" => Some(variable.value.clone()),
            _ => None,
        }
    }

    /// 첨자를 변수의 종류에 맞게 읽는다: 연관 배열이면 그대로, 아니면 산술식으로 계산한다.
    fn key(&mut self, name: &str, subscript: &str) -> Result<String, AssignError> {
        if self.is_associative(name) {
            return Ok(subscript.to_string());
        }
        arithmetic::evaluate(subscript, self)
            .map(|index| index.to_string())
            .map_err(|error| AssignError {
                message: error.to_string(),
                readonly: false,
            })
    }

    /// `${이름[첨자]}`의 값.
    pub fn element(&mut self, name: &str, subscript: &str) -> Result<Option<String>, AssignError> {
        if let Some(target) = self.referent(name) {
            return self.element(&target, subscript);
        }
        let key = self.key(name, subscript)?;
        Ok(self.element_at(name, &key))
    }

    /// `이름[첨자]=값`.
    pub fn assign_element(
        &mut self,
        name: &str,
        subscript: &str,
        value: String,
        append: bool,
    ) -> Result<(), AssignError> {
        if let Some(target) = self.referent(name) {
            return self.assign_element(&target, subscript, value, append);
        }
        let key = self.key(name, subscript)?;
        self.assign_element_at(name, &key, value, append)
            .map_err(|error| match error.readonly {
                true => error,
                false if error.message.ends_with("bad array subscript") => {
                    bad_subscript(name, subscript)
                }
                false => error,
            })
    }

    /// 이미 뜻이 정해진 첨자의 원소에 값을 넣는다.
    pub fn assign_element_at(
        &mut self,
        name: &str,
        key: &str,
        value: String,
        append: bool,
    ) -> Result<(), AssignError> {
        if let Some(target) = self.referent(name) {
            return self.assign_element_at(&target, key, value, append);
        }
        self.check_writable(name)?;
        let current = self.element_at(name, key);
        let value = zacosh_kernel::domain::raw_bytes::joined(
            self.transformed(name, value, current, append)?,
        );
        let export = self.options.enabled("allexport");
        let variable = self
            .variables
            .entry(name.to_string())
            .or_insert_with(|| Variable {
                unset: true,
                ..Variable::default()
            });
        // 값 하나짜리 변수에 첨자로 넣으면 인덱스 배열이 되고, 원래 값은 0번 원소가 된다.
        if variable.array.is_none() {
            let mut map = BTreeMap::new();
            if !variable.unset {
                map.insert(0, std::mem::take(&mut variable.value));
            }
            variable.array = Some(ArrayValue::Indexed(map));
        }
        variable.unset = false;
        variable.exported |= export;
        match variable.array.as_mut() {
            Some(ArrayValue::Indexed(map)) => {
                let index = key
                    .trim()
                    .parse()
                    .ok()
                    .and_then(|index| ArrayValue::resolve(map, index))
                    .ok_or_else(|| bad_subscript(name, key))?;
                map.insert(index, value);
            }
            Some(ArrayValue::Associative(map)) => {
                map.insert(key.to_string(), value);
            }
            None => {}
        }
        Ok(())
    }

    /// `이름=(...)`와 `이름+=(...)`.
    pub fn assign_array(
        &mut self,
        name: &str,
        literal: ArrayLiteral,
        append: bool,
    ) -> Result<(), AssignError> {
        if let Some(target) = self.referent(name) {
            return self.assign_array(&target, literal, append);
        }
        self.check_writable(name)?;
        let associative = self.is_associative(name);
        if !append || !self.is_array(name) {
            // 덧붙이는 경우 값 하나짜리 변수의 값은 0번 원소로 남는다.
            let kept = self
                .variable(name)
                .filter(|variable| append && !variable.unset && variable.array.is_none())
                .map(|variable| variable.value.clone());
            let variable = self.declare(name);
            variable.unset = false;
            variable.value.clear();
            variable.array = Some(if associative {
                ArrayValue::Associative(BTreeMap::new())
            } else {
                ArrayValue::Indexed(kept.into_iter().map(|value| (0, value)).collect())
            });
        }
        if associative {
            // 키 없는 값은 bash 5.1부터 `키 값 키 값` 순서로 읽는다.
            let mut pending: Option<String> = None;
            for (key, value) in literal {
                match (key, pending.take()) {
                    (Some(key), _) => self.assign_element_at(name, &key, value, false)?,
                    (None, Some(key)) => self.assign_element_at(name, &key, value, false)?,
                    (None, None) => pending = Some(value),
                }
            }
            if let Some(key) = pending {
                self.assign_element_at(name, &key, String::new(), false)?;
            }
            return Ok(());
        }
        let mut next = match self.array(name) {
            Some(ArrayValue::Indexed(map)) => map.keys().next_back().map_or(0, |last| last + 1),
            _ => 0,
        };
        for (key, value) in literal {
            if let Some(key) = key {
                next = self.key(name, &key)?.parse().unwrap_or(next);
            }
            self.assign_element_at(name, &next.to_string(), value, false)?;
            next += 1;
        }
        Ok(())
    }

    /// `unset '이름[첨자]'`.
    pub fn unset_element(&mut self, name: &str, subscript: &str) -> Result<(), AssignError> {
        if let Some(target) = self.referent(name) {
            return self.unset_element(&target, subscript);
        }
        if !self.is_array(name) {
            // 값 하나짜리 변수의 0번 원소는 변수 자신이다.
            let key = self.key(name, subscript)?;
            return if key == "0" { self.unset(name) } else { Ok(()) };
        }
        self.check_writable(name).map_err(|_| AssignError {
            message: format!("{name}: cannot unset: readonly variable"),
            readonly: true,
        })?;
        let key = self.key(name, subscript)?;
        match self.variables.get_mut(name).and_then(|v| v.array.as_mut()) {
            Some(ArrayValue::Indexed(map)) => {
                let index = key
                    .parse()
                    .ok()
                    .and_then(|index| ArrayValue::resolve(map, index))
                    .ok_or_else(|| bad_subscript(name, subscript))?;
                map.remove(&index);
            }
            Some(ArrayValue::Associative(map)) => {
                map.remove(&key);
            }
            None => {}
        }
        Ok(())
    }

    /// `declare -a 이름`과 `declare -A 이름`: 변수를 배열로 만든다. 이미 배열이면 그대로 둔다.
    pub fn make_array(&mut self, name: &str, associative: bool) -> Result<(), AssignError> {
        let fail = |message: String| AssignError {
            message,
            readonly: false,
        };
        match self.array(name) {
            Some(array) if array.is_associative() == associative => return Ok(()),
            Some(ArrayValue::Indexed(_)) => {
                return Err(fail(format!(
                    "{name}: cannot convert indexed to associative array"
                )));
            }
            Some(ArrayValue::Associative(_)) => {
                return Err(fail(format!(
                    "{name}: cannot convert associative to indexed array"
                )));
            }
            None => {}
        }
        let variable = self.declare(name);
        let value = (!variable.unset).then(|| std::mem::take(&mut variable.value));
        variable.array = Some(if associative {
            ArrayValue::Associative(value.into_iter().map(|v| ("0".to_string(), v)).collect())
        } else {
            ArrayValue::Indexed(value.into_iter().map(|v| (0, v)).collect())
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> ShellState {
        ShellState::new(Vec::new(), "C:/", 1)
    }

    fn literal(items: &[(Option<&str>, &str)]) -> ArrayLiteral {
        items
            .iter()
            .map(|(key, value)| (key.map(str::to_string), value.to_string()))
            .collect()
    }

    #[test]
    fn indexed_arrays() {
        let mut state = state();
        state
            .assign_array(
                "a",
                literal(&[(None, "x"), (None, "y"), (Some("5"), "z"), (None, "w")]),
                false,
            )
            .unwrap();
        let keys: Vec<String> = state
            .elements("a")
            .into_iter()
            .map(|(key, _)| key)
            .collect();
        assert_eq!(keys, ["0", "1", "5", "6"]);
        assert_eq!(state.get("a"), Some("x"));
        assert_eq!(state.element("a", "1+4").unwrap().as_deref(), Some("z"));
        assert_eq!(state.element("a", "-1").unwrap().as_deref(), Some("w"));
        assert_eq!(state.element("a", "3").unwrap(), None);
        state
            .assign_array("a", literal(&[(None, "more")]), true)
            .unwrap();
        assert_eq!(state.element_at("a", "7").as_deref(), Some("more"));
        state
            .assign_element("a", "-1", "last".to_string(), false)
            .unwrap();
        assert_eq!(state.element_at("a", "7").as_deref(), Some("last"));
        state.unset_element("a", "0").unwrap();
        assert_eq!(state.get("a"), None);
        assert_eq!(state.array("a").unwrap().len(), 4);
        // 값 하나를 넣으면 0번 원소가 된다.
        state.set("a", "zero".to_string()).unwrap();
        assert_eq!(state.element_at("a", "0").as_deref(), Some("zero"));
    }

    #[test]
    fn a_scalar_becomes_an_array_when_subscripted() {
        let mut state = state();
        state.set("s", "first".to_string()).unwrap();
        assert_eq!(
            state.elements("s"),
            [("0".to_string(), "first".to_string())]
        );
        state
            .assign_element("s", "2", "third".to_string(), false)
            .unwrap();
        assert_eq!(state.array("s").unwrap().len(), 2);
        assert_eq!(state.get("s"), Some("first"));
        state
            .assign_array("t", literal(&[(None, "b")]), true)
            .unwrap();
        assert_eq!(state.elements("t").len(), 1);
    }

    #[test]
    fn associative_arrays_use_the_subscript_as_text() {
        let mut state = state();
        state.make_array("m", true).unwrap();
        state
            .assign_element("m", "a b", "1".to_string(), false)
            .unwrap();
        state
            .assign_element("m", "1+1", "2".to_string(), false)
            .unwrap();
        assert_eq!(state.element("m", "1+1").unwrap().as_deref(), Some("2"));
        assert_eq!(state.element("m", "2").unwrap(), None);
        state
            .assign_array(
                "m",
                literal(&[(Some("k"), "v"), (None, "p"), (None, "q")]),
                false,
            )
            .unwrap();
        assert_eq!(
            state.elements("m"),
            [
                ("k".to_string(), "v".to_string()),
                ("p".to_string(), "q".to_string())
            ]
        );
        assert!(state.make_array("m", false).is_err());
    }

    #[test]
    fn attributes_apply_to_each_element() {
        let mut state = state();
        state.declare("n").integer = true;
        state
            .assign_array("n", literal(&[(None, "1+1"), (None, "2*3")]), false)
            .unwrap();
        assert_eq!(state.elements("n")[1].1, "6");
        state
            .assign_element("n", "0", "5".to_string(), true)
            .unwrap();
        assert_eq!(state.get("n"), Some("7"));
        state.declare("n").readonly = true;
        assert!(
            state
                .assign_element("n", "0", "1".to_string(), false)
                .is_err()
        );
        assert!(state.unset_element("n", "0").is_err());
    }
}
