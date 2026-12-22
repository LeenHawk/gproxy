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

/// Expression inputs borrow text from the current record or configuration.
#[derive(Debug, PartialEq)]
pub enum Scalar<'a> {
    Text(&'a str),
    Number(Number),
    Bool(bool),
    Null,
}

impl<'a> Scalar<'a> {
    pub fn from_json(value: &'a Value) -> Option<Self> {
        Some(match value {
            Value::String(s) => Self::Text(s),
            Value::Number(n) => Self::Number(n.clone()),
            Value::Bool(b) => Self::Bool(*b),
            Value::Null => Self::Null,
            _ => return None,
        })
    }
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
        mut field: impl FnMut(&str) -> Option<Kind>,
    ) -> Result<(), &'static str> {
        require(self.root.kind(&mut field)?, expected)
    }

    /// Missing data and type mismatches never authorize a match.
    pub fn test<'a>(&'a self, field: impl Fn(&str) -> Option<Scalar<'a>>) -> bool {
        self.root.eval(&field) == Some(Scalar::Bool(true))
    }

    /// Preserve integer precision for direct field lookups.
    pub fn number<'a>(&'a self, field: impl Fn(&str) -> Option<Scalar<'a>>) -> Option<Number> {
        match self.root.eval(&field)? {
            Scalar::Number(n) => Some(n),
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
    fn kind(&self, field: &mut impl FnMut(&str) -> Option<Kind>) -> Result<Kind, &'static str> {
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

    fn eval<'a>(&'a self, field: &impl Fn(&str) -> Option<Scalar<'a>>) -> Option<Scalar<'a>> {
        use Scalar::*;
        match self {
            Self::Literal(value) => Scalar::from_json(value),
            Self::Field(name) => field(name),
            Self::Unary(op, node) => match (*op, node.eval(field)?) {
                ("!", Bool(b)) => Some(Bool(!b)),
                ("-", Number(n)) => serde_json::Number::from_f64(-n.as_f64()?).map(Number),
                _ => None,
            },
            Self::Binary(op @ ("&&" | "||"), left, right) => {
                let decisive = *op == "||";
                let left = left.eval(field);
                if left == Some(Bool(decisive)) {
                    return left;
                }
                let Bool(b) = right.eval(field)? else {
                    return None;
                };
                (matches!(left, Some(Bool(_))) || b == decisive).then_some(Bool(b))
            }
            Self::Binary(op, left, right) => {
                let (a, b) = (left.eval(field)?, right.eval(field)?);
                match (&a, &b) {
                    (Number(x), Number(y)) => numeric(op, x, y),
                    (Text(_), Text(_)) | (Bool(_), Bool(_)) | (Null, _) | (_, Null) => match *op {
                        "==" => Some(Bool(a == b)),
                        "!=" => Some(Bool(a != b)),
                        _ => None,
                    },
                    _ => None,
                }
            }
        }
    }
}

fn numeric(op: &str, x: &Number, y: &Number) -> Option<Scalar<'static>> {
    let n = match op {
        "+" => x.as_f64()? + y.as_f64()?,
        "-" => x.as_f64()? - y.as_f64()?,
        "*" => x.as_f64()? * y.as_f64()?,
        "/" => x.as_f64()? / y.as_f64()?,
        _ => {
            let order = compare_numbers(x, y);
            return Some(Scalar::Bool(match op {
                "==" => order.is_eq(),
                "!=" => !order.is_eq(),
                "<" => order.is_lt(),
                "<=" => order.is_le(),
                ">" => order.is_gt(),
                ">=" => order.is_ge(),
                _ => return None,
            }));
        }
    };
    Number::from_f64(n).map(Scalar::Number)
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
