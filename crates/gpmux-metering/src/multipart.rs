//! Observe only the small, single-line form fields used by media operations.
//! A file, prompt or oversized line is skipped through the next delimiter.
use crate::RequestFacts;

pub struct Multipart {
    boundary: Vec<u8>,
    line: Vec<u8>,
    skip_line: bool,
    headers: bool,
    field: Option<Field>,
    facts: RequestFacts,
}

enum Field {
    Model,
    Size,
    Quality,
    Count,
    Seconds,
}

impl Multipart {
    pub fn new(content_type: &str) -> Option<Self> {
        let (mime, args) = content_type.split_once(';')?;
        if !mime.trim().eq_ignore_ascii_case("multipart/form-data") {
            return None;
        }
        let boundary = parameter(args, "boundary")?;
        if !(1..=70).contains(&boundary.len()) {
            return None;
        }
        Some(Self {
            boundary: format!("--{boundary}").into_bytes(),
            line: Vec::new(),
            skip_line: false,
            headers: false,
            field: None,
            facts: RequestFacts::default(),
        })
    }

    pub fn push(&mut self, bytes: &[u8]) {
        for chunk in bytes.split_inclusive(|b| *b == b'\n') {
            let limit = if self.headers || self.field.is_some() {
                1024
            } else {
                self.boundary.len() + 4
            };
            if self.line.len() + chunk.len() > limit {
                self.skip_line = true;
            }
            if !self.skip_line {
                self.line.extend_from_slice(chunk);
            }
            if chunk.ends_with(b"\n") {
                if !self.skip_line {
                    self.end_line();
                } else if !self.headers {
                    self.field = None;
                }
                self.line.clear();
                self.skip_line = false;
            }
        }
    }

    fn end_line(&mut self) {
        let line = self.line.strip_suffix(b"\r\n").unwrap_or(&self.line);
        if line == self.boundary {
            self.headers = true;
            self.field = None;
            return;
        }
        if self.headers {
            if line.is_empty() {
                self.headers = false;
            } else if let Ok(header) = std::str::from_utf8(line)
                && let Some((name, value)) = header.split_once(':')
                && name.eq_ignore_ascii_case("content-disposition")
                && parameter(value, "filename").is_none()
            {
                self.field = match parameter(value, "name") {
                    Some("model") => Some(Field::Model),
                    Some("size") => Some(Field::Size),
                    Some("quality") => Some(Field::Quality),
                    Some("n") => Some(Field::Count),
                    Some("seconds") => Some(Field::Seconds),
                    _ => None,
                };
            }
        } else if let Some(field) = self.field.take()
            && let Ok(value) = std::str::from_utf8(line)
        {
            match field {
                Field::Model => self.facts.model = Some(value.to_owned()),
                Field::Size => self.facts.size = Some(value.to_owned()),
                Field::Quality => self.facts.quality = Some(value.to_owned()),
                Field::Count => self.facts.count = value.parse().ok(),
                Field::Seconds => self.facts.seconds = value.parse().ok(),
            }
        }
    }

    pub fn finish(self) -> RequestFacts {
        self.facts
    }
}

fn parameter<'a>(args: &'a str, key: &str) -> Option<&'a str> {
    args.split(';').find_map(|part| {
        let (name, value) = part.split_once('=')?;
        name.trim()
            .eq_ignore_ascii_case(key)
            .then(|| value.trim().trim_matches('"'))
    })
}
