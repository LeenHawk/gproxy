//! Multipart bodies, both `form-data` and the `related` form of Google uploads.
use super::Result;
use crate::family::{self, error};
use bytes::Bytes;
use futures_util::stream;
use gproxy_protocol::transport::{Body, Request};
use http::{HeaderValue, header};
use serde_json::{Map, Value};

pub(crate) struct Part {
    pub name: Option<String>,
    pub filename: Option<String>,
    pub mime: Option<String>,
    pub data: Bytes,
}

impl Part {
    /// Without the content.
    pub fn head(field: &multer::Field<'_>) -> Self {
        let mime = field.headers().get(header::CONTENT_TYPE);
        Self {
            name: field.name().map(Into::into),
            filename: field.file_name().map(Into::into),
            mime: mime.and_then(|v| v.to_str().ok()).map(Into::into),
            data: Bytes::new(),
        }
    }

    pub fn text(&self) -> Result<&str> {
        std::str::from_utf8(&self.data).map_err(|_| error("form", "a text field is not UTF-8"))
    }
}

pub(super) fn is_multipart(request: &Request) -> bool {
    content_type(request)
        .get(..10)
        .is_some_and(|kind| kind.eq_ignore_ascii_case("multipart/"))
}

pub(super) fn content_type(request: &Request) -> &str {
    let value = request.headers.get(header::CONTENT_TYPE);
    value.and_then(|v| v.to_str().ok()).unwrap_or("").trim()
}

/// The result does not borrow the request, because a borrowed body cannot be
/// held across an await.
pub(crate) fn read(request: &Request) -> impl Future<Output = Result<Vec<Part>>> + Send + use<> {
    let input = open(request);
    async move {
        let (boundary, body) = input?;
        let body = stream::iter([Ok::<_, std::convert::Infallible>(body)]);
        let invalid = |_| error("form", "malformed multipart body");
        let mut form = multer::Multipart::new(body, boundary);
        let mut parts = Vec::new();
        while let Some(field) = form.next_field().await.map_err(invalid)? {
            let mut part = Part::head(&field);
            part.data = field.bytes().await.map_err(invalid)?;
            parts.push(part);
        }
        Ok(parts)
    }
}

fn open(request: &Request) -> Result<(String, Bytes)> {
    Ok((boundary(request)?, family::bytes(&request.body)?.clone()))
}

pub(super) fn boundary(request: &Request) -> Result<String> {
    content_type(request)
        .split(';')
        .skip(1)
        .filter_map(|param| param.split_once('='))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("boundary"))
        .map(|(_, value)| value.trim().trim_matches('"').to_owned())
        .filter(|boundary| is_multipart(request) && !boundary.is_empty())
        .ok_or_else(|| error("content-type", "expected multipart with a boundary"))
}

/// Text fields as the JSON body they stand for. Each field has a fixed type,
/// so that a numeric prompt remains a string.
pub(super) fn fields(parts: &[Part], numbers: &[&str], flags: &[&str]) -> Result<Value> {
    let mut fields = Map::new();
    for part in parts {
        let name = part.name.as_deref();
        let name = name.ok_or_else(|| error("form", "a part has no field name"))?;
        let text = part.text()?;
        let value = if numbers.contains(&name) {
            let number = text.trim().parse::<i64>();
            number
                .map_err(|_| error(name, "expected an integer"))?
                .into()
        } else if flags.contains(&name) {
            let flag = text.trim().parse::<bool>();
            flag.map_err(|_| error(name, "expected true or false"))?
                .into()
        } else {
            text.into()
        };
        if fields.insert(name.into(), value).is_some() {
            return Err(error(name, "duplicate form field"));
        }
    }
    Ok(fields.into())
}

/// Builds a request body part by part.
pub(super) struct Writer {
    boundary: String,
    body: Vec<u8>,
}

impl Writer {
    pub fn new() -> Self {
        Self {
            boundary: family::id("gproxy-"),
            body: Vec::new(),
        }
    }

    pub fn field(&mut self, name: &str, value: &str) {
        self.open();
        self.line(&format!("Content-Disposition: form-data; name=\"{name}\""));
        self.content(value.as_bytes());
    }

    pub fn file(
        &mut self,
        name: &str,
        filename: &str,
        mime: Option<&str>,
        data: &[u8],
    ) -> Result<()> {
        // The escapes that browsers use for quoted parameters.
        let filename = filename
            .replace('"', "%22")
            .replace('\r', "%0D")
            .replace('\n', "%0A");
        self.open();
        self.line(&format!(
            "Content-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\""
        ));
        if let Some(mime) = mime {
            self.mime(mime)?;
        }
        self.content(data);
        Ok(())
    }

    /// A part of a `multipart/related` body has no name.
    pub fn related(&mut self, mime: &str, data: &[u8]) -> Result<()> {
        self.open();
        self.mime(mime)?;
        self.content(data);
        Ok(())
    }

    pub fn finish(mut self, subtype: &str, request: &mut Request) -> Result<()> {
        let end = format!("--{}--", self.boundary);
        self.line(&end);
        let kind = format!("multipart/{subtype}; boundary={}", self.boundary);
        let kind = HeaderValue::from_str(&kind)
            .map_err(|_| error("content-type", "invalid multipart type"))?;
        request.headers.insert(header::CONTENT_TYPE, kind);
        request.body = Body::Complete(self.body.into());
        Ok(())
    }

    fn open(&mut self) {
        let start = format!("--{}", self.boundary);
        self.line(&start);
    }

    fn mime(&mut self, mime: &str) -> Result<()> {
        if HeaderValue::from_str(mime).is_err() {
            return Err(error("content-type", "invalid media type"));
        }
        self.line(&format!("Content-Type: {mime}"));
        Ok(())
    }

    fn content(&mut self, data: &[u8]) {
        self.line("");
        self.body.extend_from_slice(data);
        self.line("");
    }

    fn line(&mut self, text: &str) {
        self.body.extend_from_slice(text.as_bytes());
        self.body.extend_from_slice(b"\r\n");
    }
}
