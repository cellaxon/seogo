//! Structured filter conditions, written as TOML tables or JSON objects:
//!
//! ```text
//! { field = "status", eq = "active" }      { field = "status", ne = "left" }
//! { field = "team", in = ["01", "02"] }    { field = "id", matches = "^0[1-8]$" }
//! { field = "advisor", exists = true }     { field = "tags", contains = "x" }
//! { all = [ ... ] }   { any = [ ... ] }   { not = { ... } }
//! ```
//! Several operators in one table are combined with AND.

use crate::util::{nfc, value_str};
use regex::Regex;
use serde_json::Value;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub enum Filter {
    True,
    All(Vec<Filter>),
    Any(Vec<Filter>),
    Not(Box<Filter>),
    Eq(String, Value),
    Ne(String, Value),
    In(String, Vec<Value>),
    Matches(String, Arc<Regex>),
    Exists(String, bool),
    Contains(String, String),
}

impl Filter {
    /// Whether it asks for this value of the field by name.
    pub fn names(&self, field: &str, value: &str) -> bool {
        match self {
            Filter::All(l) | Filter::Any(l) => l.iter().any(|f| f.names(field, value)),
            Filter::Eq(k, v) => k == field && value_str(v) == value,
            Filter::In(k, l) => k == field && l.iter().any(|v| value_str(v) == value),
            _ => false,
        }
    }

    pub fn parse(v: Option<&Value>) -> Result<Filter, String> {
        match v {
            None | Some(Value::Null) => Ok(Filter::True),
            Some(v) => Self::from_value(v),
        }
    }

    pub fn from_value(v: &Value) -> Result<Filter, String> {
        let obj = match v {
            Value::Object(o) => o,
            Value::Array(items) => return Ok(Filter::All(items.iter().map(Self::from_value).collect::<Result<_, _>>()?)),
            _ => return Err(format!("filter must be an object, got {v}")),
        };
        const KEYS: [&str; 11] = ["field", "all", "any", "not", "eq", "ne", "in", "matches", "exists", "contains", "_"];
        // short form: {"status": "active", "team": {"in": ["a", "b"]}}
        if !obj.is_empty() && obj.keys().all(|k| !KEYS.contains(&k.as_str())) {
            let mut list = Vec::new();
            for (field, val) in obj {
                list.push(match val {
                    Value::Object(ops) => {
                        let mut o = ops.clone();
                        o.insert("field".into(), Value::String(field.clone()));
                        Self::from_value(&Value::Object(o))?
                    }
                    Value::Array(items) => Filter::In(field.clone(), items.clone()),
                    v => Filter::Eq(field.clone(), v.clone()),
                });
            }
            return Ok(if list.len() == 1 { list.pop().unwrap() } else { Filter::All(list) });
        }
        let mut parts = Vec::new();
        let field = obj.get("field").map(value_str);
        for (k, val) in obj {
            let need = || field.clone().ok_or_else(|| format!("filter operator {k} needs `field`"));
            match k.as_str() {
                "field" => {}
                "all" | "any" => {
                    let items = val.as_array().ok_or_else(|| format!("{k} must be an array"))?;
                    let list = items.iter().map(Self::from_value).collect::<Result<Vec<_>, _>>()?;
                    parts.push(if k == "all" { Filter::All(list) } else { Filter::Any(list) });
                }
                "not" => parts.push(Filter::Not(Box::new(Self::from_value(val)?))),
                "eq" => parts.push(Filter::Eq(need()?, val.clone())),
                "ne" => parts.push(Filter::Ne(need()?, val.clone())),
                "in" => parts.push(Filter::In(need()?, val.as_array().cloned().ok_or("in must be an array")?)),
                "matches" => {
                    let re = crate::util::regex(&nfc(&value_str(val))).map_err(|e| format!("filter regex: {e}"))?;
                    parts.push(Filter::Matches(need()?, re));
                }
                "exists" => parts.push(Filter::Exists(need()?, val.as_bool().ok_or("exists must be a boolean")?)),
                "contains" => parts.push(Filter::Contains(need()?, value_str(val))),
                other => return Err(format!("unknown filter operator {other}")),
            }
        }
        if parts.is_empty() {
            return Err("empty filter".into());
        }
        Ok(if parts.len() == 1 { parts.pop().unwrap() } else { Filter::All(parts) })
    }

    /// The fields it asks for.
    pub fn fields(&self) -> Vec<&str> {
        match self {
            Filter::True => Vec::new(),
            Filter::All(v) | Filter::Any(v) => v.iter().flat_map(Filter::fields).collect(),
            Filter::Not(f) => f.fields(),
            Filter::Eq(k, _) | Filter::Ne(k, _) | Filter::In(k, _) | Filter::Matches(k, _) | Filter::Exists(k, _) | Filter::Contains(k, _) => vec![k],
        }
    }

    /// Evaluate against a field getter.
    pub fn eval(&self, get: &dyn Fn(&str) -> Option<Value>) -> bool {
        match self {
            Filter::True => true,
            Filter::All(v) => v.iter().all(|f| f.eval(get)),
            Filter::Any(v) => v.iter().any(|f| f.eval(get)),
            Filter::Not(f) => !f.eval(get),
            Filter::Eq(k, want) => get(k).is_some_and(|v| loose_eq(&v, want)),
            Filter::Ne(k, want) => !get(k).is_some_and(|v| loose_eq(&v, want)),
            Filter::In(k, list) => get(k).is_some_and(|v| list.iter().any(|w| loose_eq(&v, w))),
            Filter::Matches(k, re) => get(k).is_some_and(|v| match &v {
                Value::Array(a) => a.iter().any(|x| re.is_match(&nfc(&value_str(x)))),
                _ => re.is_match(&nfc(&value_str(&v))),
            }),
            Filter::Exists(k, want) => get(k).is_some_and(|v| !v.is_null()) == *want,
            Filter::Contains(k, s) => get(k).is_some_and(|v| match &v {
                Value::Array(a) => a.iter().any(|x| nfc(&value_str(x)) == nfc(s)),
                _ => nfc(&value_str(&v)).contains(&*nfc(s)),
            }),
        }
    }
}

/// Equality that treats `"true"` and `true`, `"5"` and `5` as equal, and the
/// two ways to write accents and Korean letters; an array field equals a value
/// when it contains it.
pub fn loose_eq(a: &Value, b: &Value) -> bool {
    if a == b {
        return true;
    }
    if let Value::Array(items) = a {
        return items.iter().any(|x| loose_eq(x, b));
    }
    !a.is_object() && !b.is_object() && nfc(&value_str(a)) == nfc(&value_str(b))
}
