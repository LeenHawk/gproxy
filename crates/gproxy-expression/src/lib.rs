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
    /// The values of a repeated header. One that fits is enough, and `!=` needs all
    /// of them to differ.
    Texts(&'a [Value]),
    /// A list or an object. It is there, and no more is known about it.
    Nested,
}

impl<'a> Scalar<'a> {
    pub fn from_json(value: &'a Value) -> Self {
        match value {
            Value::String(s) => Self::Text(s),
            Value::Number(n) => Self::Number(n.clone()),
            Value::Bool(b) => Self::Bool(*b),
            Value::Null => Self::Null,
            Value::Array(_) | Value::Object(_) => Self::Nested,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "String")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(type = "string"))]
pub struct Expression {
    source: String,
    root: Node,
}

impl PartialEq for Expression {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source
    }
}

#[derive(Debug, Clone)]
enum Node {
    Literal(Value),
    Field(String),
    Has(String),
    Unary(UnaryOp, Box<Node>),
    Binary(BinaryOp, Box<Node>, Box<Node>),
    Match(Box<Node>, fancy_regex::Regex),
}

#[derive(Debug, Clone, Copy)]
enum UnaryOp {
    Not,
    Negate,
}

#[derive(Debug, Clone, Copy)]
enum BinaryOp {
    And,
    Or,
    Compare(Comparison),
    Arithmetic(Arithmetic),
}

#[derive(Debug, Clone, Copy)]
enum Comparison {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, Copy)]
enum Arithmetic {
    Add,
    Sub,
    Mul,
    Div,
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

    /// Whether [`Self::test`] could still succeed, judged only by the fields already known.
    pub fn may_match<'a>(
        &'a self,
        known: impl Fn(&str) -> bool,
        field: impl Fn(&str) -> Option<Scalar<'a>>,
    ) -> bool {
        self.root.may_match(&known, &field)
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
            Self::Has(name) => {
                field(name).ok_or("field unavailable in this expression")?;
                Bool
            }
            Self::Unary(op, arg) => {
                let expected = match op {
                    UnaryOp::Not => Bool,
                    UnaryOp::Negate => Number,
                };
                require(arg.kind(field)?, expected)?;
                expected
            }
            Self::Match(text, _) => {
                require(text.kind(field)?, Text)?;
                Bool
            }
            Self::Binary(op, left, right) => {
                let (a, b) = (left.kind(field)?, right.kind(field)?);
                match op {
                    BinaryOp::Compare(Comparison::Eq | Comparison::Ne) => {
                        if a != Dynamic && b != Dynamic && a != b {
                            return Err("incompatible comparison");
                        }
                        Bool
                    }
                    BinaryOp::And | BinaryOp::Or => {
                        require(a, Bool)?;
                        require(b, Bool)?;
                        Bool
                    }
                    BinaryOp::Compare(_) => {
                        require(a, Number)?;
                        require(b, Number)?;
                        Bool
                    }
                    BinaryOp::Arithmetic(_) => {
                        require(a, Number)?;
                        require(b, Number)?;
                        Number
                    }
                }
            }
        })
    }

    fn known(&self, known: &impl Fn(&str) -> bool) -> bool {
        match self {
            Self::Literal(_) => true,
            Self::Field(name) | Self::Has(name) => known(name),
            Self::Unary(_, arg) | Self::Match(arg, _) => arg.known(known),
            Self::Binary(_, left, right) => left.known(known) && right.known(known),
        }
    }

    fn may_match<'a>(
        &'a self,
        known: &impl Fn(&str) -> bool,
        field: &impl Fn(&str) -> Option<Scalar<'a>>,
    ) -> bool {
        match self {
            Self::Binary(BinaryOp::And, left, right) => {
                left.may_match(known, field) && right.may_match(known, field)
            }
            Self::Binary(BinaryOp::Or, left, right) => {
                left.may_match(known, field) || right.may_match(known, field)
            }
            _ => !self.known(known) || self.eval(field) == Some(Scalar::Bool(true)),
        }
    }

    fn eval<'a>(&'a self, field: &impl Fn(&str) -> Option<Scalar<'a>>) -> Option<Scalar<'a>> {
        use Scalar::*;
        match self {
            Self::Literal(value) => Some(Scalar::from_json(value)),
            Self::Field(name) => field(name),
            Self::Has(name) => Some(Bool(field(name).is_some())),
            Self::Unary(op, node) => match (op, node.eval(field)?) {
                (UnaryOp::Not, Bool(b)) => Some(Bool(!b)),
                (UnaryOp::Negate, Number(n)) => {
                    serde_json::Number::from_f64(-n.as_f64()?).map(Number)
                }
                _ => None,
            },
            Self::Match(node, pattern) => match node.eval(field)? {
                Text(text) => pattern.is_match(text).ok().map(Bool),
                Texts(texts) => Some(Bool(texts.iter().any(|text| {
                    let text = text.as_str().unwrap_or_default();
                    pattern.is_match(text).unwrap_or(false)
                }))),
                _ => None,
            },
            Self::Binary(op, left, right) => match op {
                BinaryOp::And => logical(false, left.eval(field), || right.eval(field)),
                BinaryOp::Or => logical(true, left.eval(field), || right.eval(field)),
                BinaryOp::Compare(op) => op.eval(&left.eval(field)?, &right.eval(field)?).map(Bool),
                BinaryOp::Arithmetic(op) => match (left.eval(field)?, right.eval(field)?) {
                    (Number(x), Number(y)) => op.eval(&x, &y).map(Number),
                    _ => None,
                },
            },
        }
    }
}

fn logical<'a>(
    decisive: bool,
    left: Option<Scalar<'a>>,
    right: impl FnOnce() -> Option<Scalar<'a>>,
) -> Option<Scalar<'a>> {
    if left == Some(Scalar::Bool(decisive)) {
        return left;
    }
    let Scalar::Bool(b) = right()? else {
        return None;
    };
    (matches!(left, Some(Scalar::Bool(_))) || b == decisive).then_some(Scalar::Bool(b))
}

impl Comparison {
    fn eval(self, a: &Scalar<'_>, b: &Scalar<'_>) -> Option<bool> {
        use Scalar::*;
        match (a, b) {
            (Number(x), Number(y)) => Some(self.accepts(compare_numbers(x, y))),
            (Text(_), Text(_)) | (Bool(_), Bool(_)) | (Null, _) | (_, Null) => match self {
                Self::Eq => Some(a == b),
                Self::Ne => Some(a != b),
                Self::Lt | Self::Le | Self::Gt | Self::Ge => None,
            },
            (Texts(texts), Text(other)) | (Text(other), Texts(texts)) => {
                let found = texts.iter().any(|text| text.as_str() == Some(other));
                match self {
                    Self::Eq => Some(found),
                    Self::Ne => Some(!found),
                    Self::Lt | Self::Le | Self::Gt | Self::Ge => None,
                }
            }
            _ => None,
        }
    }

    fn accepts(self, order: Ordering) -> bool {
        match self {
            Self::Eq => order.is_eq(),
            Self::Ne => order.is_ne(),
            Self::Lt => order.is_lt(),
            Self::Le => order.is_le(),
            Self::Gt => order.is_gt(),
            Self::Ge => order.is_ge(),
        }
    }
}

impl Arithmetic {
    fn eval(self, x: &Number, y: &Number) -> Option<Number> {
        let (x, y) = (x.as_f64()?, y.as_f64()?);
        Number::from_f64(match self {
            Self::Add => x + y,
            Self::Sub => x - y,
            Self::Mul => x * y,
            Self::Div => x / y,
        })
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
