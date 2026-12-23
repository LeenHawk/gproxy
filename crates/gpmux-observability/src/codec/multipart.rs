use super::Blobs;
use crate::{
    Part, Payload, REDACTED, Redactor,
    redact::{is_secret_field, is_secret_parameter},
};

/// None if the body does not follow the multipart syntax.
pub(super) fn parts(
    redactor: &Redactor,
    blobs: &mut Blobs,
    body: &[u8],
    boundary: &str,
) -> Option<Vec<Part>> {
    if boundary.is_empty() || boundary.len() > 70 {
        return None;
    }
    let delimiter = format!("\r\n--{boundary}");
    let mut rest = body.strip_prefix(&delimiter.as_bytes()[2..])?;
    let mut parts = Vec::new();
    while !rest.starts_with(b"--") {
        let content = rest.strip_prefix(b"\r\n")?;
        let (part, tail) = split(content, delimiter.as_bytes())?;
        let (head, data) = split(part, b"\r\n\r\n")?;
        parts.push(read(redactor, blobs, &String::from_utf8_lossy(head), data));
        rest = tail;
    }
    Some(parts)
}

fn read(redactor: &Redactor, blobs: &mut Blobs, head: &str, data: &[u8]) -> Part {
    let mut name = String::new();
    let mut file_name = None;
    let mut mime = None;
    for line in head.split("\r\n") {
        let Some((header, value)) = line.split_once(':') else {
            continue;
        };
        if header.eq_ignore_ascii_case("content-type") {
            mime = Some(value.trim().to_owned());
        } else if header.eq_ignore_ascii_case("content-disposition") {
            name = parameter(value, "name").unwrap_or_default();
            file_name = parameter(value, "filename");
        }
    }
    let data = if is_secret_field(&name) || is_secret_parameter(&name) {
        Payload::Text(blobs.text(REDACTED))
    } else if file_name.is_some()
        || mime.as_deref().is_some_and(|m| {
            matches!(
                crate::Format::from_content_type(Some(m)),
                crate::Format::Media { .. }
            )
        })
    {
        Payload::Media(blobs.binary(data.to_vec(), mime))
    } else {
        match std::str::from_utf8(data) {
            Ok(text) => {
                let mut text = text.to_owned();
                redactor.string(&mut text, false);
                Payload::Text(blobs.text(&text))
            }
            Err(_) => Payload::Media(blobs.binary(data.to_vec(), mime)),
        }
    };
    Part {
        name: redactor.text(&name).to_string(),
        file_name: file_name.map(|v| redactor.text(&v).to_string()),
        data,
    }
}

fn parameter(disposition: &str, name: &str) -> Option<String> {
    disposition.split(';').find_map(|parameter| {
        let (key, value) = parameter.trim().split_once('=')?;
        key.eq_ignore_ascii_case(name)
            .then(|| value.trim_matches('"').to_owned())
    })
}

fn split<'a>(bytes: &'a [u8], separator: &[u8]) -> Option<(&'a [u8], &'a [u8])> {
    let start = bytes
        .windows(separator.len())
        .position(|window| window == separator)?;
    Some((&bytes[..start], &bytes[start + separator.len()..]))
}
