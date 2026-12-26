use super::{Arithmetic, BinaryOp, Comparison, Node, UnaryOp, Value};

type Result<T> = std::result::Result<T, &'static str>;

pub(super) fn parse(source: &str) -> Result<Node> {
    if source.len() > 4096 {
        return Err("expression exceeds 4096 bytes");
    }
    let mut parser = Parser {
        rest: source,
        remaining: 128,
    };
    let root = parser.expr(0, 0)?;
    if !parser.rest.trim().is_empty() {
        return Err("unexpected expression token");
    }
    Ok(root)
}

struct Parser<'a> {
    rest: &'a str,
    remaining: usize,
}

const OPERATORS: &[(&str, BinaryOp, u8)] = &[
    ("||", BinaryOp::Or, 1),
    ("&&", BinaryOp::And, 2),
    ("==", BinaryOp::Compare(Comparison::Eq), 3),
    ("!=", BinaryOp::Compare(Comparison::Ne), 3),
    ("<=", BinaryOp::Compare(Comparison::Le), 4),
    (">=", BinaryOp::Compare(Comparison::Ge), 4),
    ("<", BinaryOp::Compare(Comparison::Lt), 4),
    (">", BinaryOp::Compare(Comparison::Gt), 4),
    ("+", BinaryOp::Arithmetic(Arithmetic::Add), 5),
    ("-", BinaryOp::Arithmetic(Arithmetic::Sub), 5),
    ("*", BinaryOp::Arithmetic(Arithmetic::Mul), 6),
    ("/", BinaryOp::Arithmetic(Arithmetic::Div), 6),
];

impl Parser<'_> {
    fn expr(&mut self, min: u8, depth: usize) -> Result<Node> {
        if depth >= 32 || self.remaining == 0 {
            return Err("expression too complex");
        }
        self.remaining -= 1;
        self.rest = self.rest.trim_start();
        let mut node = if let Some(rest) = self.rest.strip_prefix('(') {
            self.rest = rest;
            let inner = self.expr(0, depth + 1)?;
            self.rest = self
                .rest
                .trim_start()
                .strip_prefix(')')
                .ok_or("expected closing parenthesis")?;
            inner
        } else if let Some(rest) = self.rest.strip_prefix('!') {
            self.rest = rest;
            Node::Unary(UnaryOp::Not, Box::new(self.expr(7, depth + 1)?))
        } else if let Some(rest) = self.rest.strip_prefix('-') {
            self.rest = rest;
            Node::Unary(UnaryOp::Negate, Box::new(self.expr(7, depth + 1)?))
        } else {
            self.atom()?
        };
        loop {
            self.rest = self.rest.trim_start();
            if min <= 3
                && let Some(rest) = self.rest.strip_prefix("=~")
            {
                self.rest = rest.trim_start();
                let Node::Literal(Value::String(pattern)) = self.atom()? else {
                    return Err("expected a pattern in quotes");
                };
                let pattern = fancy_regex::Regex::new(&pattern).map_err(|_| "invalid pattern")?;
                node = Node::Match(Box::new(node), pattern);
                continue;
            }
            let Some(&(token, op, prec)) = OPERATORS
                .iter()
                .find(|(token, ..)| self.rest.starts_with(token))
            else {
                break;
            };
            if prec < min {
                break;
            }
            self.rest = &self.rest[token.len()..];
            let rhs = self.expr(prec + 1, depth + 1)?;
            node = Node::Binary(op, Box::new(node), Box::new(rhs));
        }
        Ok(node)
    }

    fn atom(&mut self) -> Result<Node> {
        let first = self.rest.as_bytes().first().ok_or("expected expression")?;
        if first.is_ascii_digit() {
            let len = self
                .rest
                .bytes()
                .take_while(|b| b.is_ascii_digit() || *b == b'.')
                .count();
            let (number, rest) = self.rest.split_at(len);
            self.rest = rest;
            return serde_json::from_str(number)
                .map(Node::Literal)
                .map_err(|_| "invalid number");
        }
        if *first == b'"' {
            let mut input = serde_json::Deserializer::from_str(self.rest).into_iter::<Value>();
            let value = input
                .next()
                .ok_or("expected literal")?
                .map_err(|_| "invalid literal")?;
            self.rest = &self.rest[input.byte_offset()..];
            return Ok(Node::Literal(value));
        }
        let len = self
            .rest
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.'))
            .count();
        let (word, rest) = self.rest.split_at(len);
        self.rest = rest;
        match word {
            "true" => Ok(Node::Literal(true.into())),
            "false" => Ok(Node::Literal(false.into())),
            "null" => Ok(Node::Literal(Value::Null)),
            "has" => {
                let name = rest
                    .strip_prefix('(')
                    .and_then(|rest| rest.split_once(')'))
                    .map(|(name, rest)| (name.trim(), rest));
                let Some((name, rest)) = name.filter(|(name, _)| field(name)) else {
                    return Err("expected has(field)");
                };
                self.rest = rest;
                Ok(Node::Has(name.to_owned()))
            }
            _ if !field(word) => Err("expected field or literal"),
            _ => Ok(Node::Field(word.to_owned())),
        }
    }
}

fn field(name: &str) -> bool {
    let key =
        |key: &str| !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    name.split('.').all(key)
}
