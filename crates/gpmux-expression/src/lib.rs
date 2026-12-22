//! Bounded, read-only predicates and numeric expressions. Each consumer defines its own field vocabulary.
#![forbid(unsafe_code)]

mod parse;

use serde::{Deserialize, Serialize};
pub use serde_json::{Number, Value};
use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Bool,
    Number,
    Text,
    Null,
    /// An explicitly allowed JSON path whose scalar type is known only at runtime.
    Dynamic,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "String")]
pub struct Expression {
    source: String,
    root: Node,
}

#[derive(Debug, Clone)]
enum Node {
    Literal(Value),
    Field(String),
    Unary(&'static str, Box<Node>),
    Binary(&'static str, Box<Node>, Box<Node>),
}

impl Serialize for Expression {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.source)
    }
}

impl TryFrom<String> for Expression {
    type Error = &'static str;

    fn try_from(source: String) -> Result<Self, Self::Error> {
        let root = parse::parse(&source)?;
        Ok(Self { source, root })
    }
}

impl Expression {
    pub fn parse(source: &str) -> Result<Self, &'static str> {
        source.to_owned().try_into()
    }

    /// Check both branches even if one would short-circuit at runtime.
    pub fn validate(
        &self,
        expected: Kind,
        field: impl Fn(&str) -> Option<Kind>,
    ) -> Result<(), &'static str> {
        require(self.root.kind(&field)?, expected)
    }

    /// Missing data and type mismatches never authorize a match.
    pub fn test(&self, field: impl Fn(&str) -> Option<Value>) -> bool {
        self.root.eval(&field) == Some(Value::Bool(true))
    }

    /// Preserve integer precision for direct field lookups.
    pub fn number(&self, field: impl Fn(&str) -> Option<Value>) -> Option<Number> {
        match self.root.eval(&field)? {
            Value::Number(n) => Some(n),
            _ => None,
        }
    }
}

fn require(actual: Kind, expected: Kind) -> Result<(), &'static str> {
    if actual == expected || actual == Kind::Dynamic {
        Ok(())
    } else {
        Err("expression type mismatch")
    }
}

impl Node {
    fn kind(&self, field: &impl Fn(&str) -> Option<Kind>) -> Result<Kind, &'static str> {
        use Kind::*;
        Ok(match self {
            Self::Literal(Value::Bool(_)) => Bool,
            Self::Literal(Value::Number(_)) => Number,
            Self::Literal(Value::String(_)) => Text,
            Self::Literal(_) => Null,
            Self::Field(name) => field(name).ok_or("field unavailable in this expression")?,
            Self::Unary(op, arg) => {
                let expected = if *op == "!" { Bool } else { Number };
                require(arg.kind(field)?, expected)?;
                expected
            }
            Self::Binary(op, left, right) => {
                let (a, b) = (left.kind(field)?, right.kind(field)?);
                match *op {
                    "==" | "!=" => {
                        if a != Dynamic && b != Dynamic && a != b {
                            return Err("incompatible comparison");
                        }
                        Bool
                    }
                    "&&" | "||" => {
                        require(a, Bool)?;
                        require(b, Bool)?;
                        Bool
                    }
                    _ => {
                        require(a, Number)?;
                        require(b, Number)?;
                        if matches!(*op, "<" | "<=" | ">" | ">=") {
                            Bool
                        } else {
                            Number
                        }
                    }
                }
            }
        })
    }

    fn eval(&self, field: &impl Fn(&str) -> Option<Value>) -> Option<Value> {
        match self {
            Self::Literal(value) => Some(value.clone()),
            Self::Field(name) => field(name).filter(|v| !v.is_object() && !v.is_array()),
            Self::Unary(op, node) => {
                let v = node.eval(field)?;
                Some(if *op == "!" {
                    (!v.as_bool()?).into()
                } else {
                    (-v.as_f64()?).into()
                })
            }
            Self::Binary(op, left, right) => {
                let a = left.eval(field);
                if matches!(*op, "&&" | "||") {
                    let decisive = *op == "||";
                    let l = a.as_ref().and_then(Value::as_bool);
                    if l == Some(decisive) {
                        return Some(decisive.into());
                    }
                    let r = right.eval(field)?.as_bool()?;
                    return (l.is_some() || r == decisive).then(|| r.into());
                }
                let (a, b) = (a?, right.eval(field)?);
                if matches!(*op, "==" | "!=") {
                    let equal = if a.is_number() && b.is_number() {
                        compare_numbers(a.as_number()?, b.as_number()?).is_eq()
                    } else if std::mem::discriminant(&a) == std::mem::discriminant(&b)
                        || a.is_null()
                        || b.is_null()
                    {
                        a == b
                    } else {
                        return None;
                    };
                    return Some((equal == (*op == "==")).into());
                }
                if matches!(*op, "<" | "<=" | ">" | ">=") {
                    let order = compare_numbers(a.as_number()?, b.as_number()?);
                    return Some(
                        match *op {
                            "<" => order.is_lt(),
                            "<=" => order.is_le(),
                            ">" => order.is_gt(),
                            _ => order.is_ge(),
                        }
                        .into(),
                    );
                }
                let (x, y) = (a.as_f64()?, b.as_f64()?);
                let n = match *op {
                    "+" => x + y,
                    "-" => x - y,
                    "*" => x * y,
                    "/" if y != 0.0 => x / y,
                    _ => return None,
                };
                n.is_finite().then(|| n.into())
            }
        }
    }
}

/// Both predicates and ordering compare integers without rounding through f64.
pub fn compare_numbers(a: &Number, b: &Number) -> Ordering {
    let integer = |v: &Number| {
        v.as_i64()
            .map(i128::from)
            .or_else(|| v.as_u64().map(i128::from))
    };
    match (integer(a), integer(b)) {
        (Some(x), Some(y)) => x.cmp(&y),
        _ => a
            .as_f64()
            .partial_cmp(&b.as_f64())
            .unwrap_or(Ordering::Equal),
    }
}
