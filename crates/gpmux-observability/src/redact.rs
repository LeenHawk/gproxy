use http::{
    HeaderMap,
    header::{CONTENT_LOCATION, LOCATION, REFERER},
};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::ops::Deref;

pub const REDACTED: &str = "[REDACTED]";
/// Replaces a tool argument string that is not valid JSON, for example because
/// the stream was cut off.
pub const WITHHELD: &str = "[WITHHELD]";

/// Endings of field names that hold secrets in any context.
const SECRET_NAMES: &[&str] = &[
    "accesskey",
    "assertion",
    "codeverifier",
    "devicecode",
    "apikey",
    "authorization",
    "clientsecret",
    "cookie",
    "cookies",
    "credential",
    "credentials",
    "encryptionkey",
    "jwt",
    "passphrase",
    "passwd",
    "password",
    "privatekey",
    "secret",
    "secretkey",
    "sessionkey",
    "signingkey",
    "subscriptionkey",
    "token",
];

/// Endings that only look like one of the above.
const PUBLIC_NAMES: &[&str] = &[
    "bostoken",
    "eostoken",
    "firsttoken",
    "pagetoken",
    "padtoken",
    "pertoken",
];

const UNRESERVED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// Text that went through a [`Redactor`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Redacted(String);

impl Deref for Redacted {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

/// Headers in their original order, including repeated names.
pub type Headers = Vec<(String, Redacted)>;

/// Removes credentials by field name, and by value for the secrets it knows.
/// It does not search prose for things that look like a secret.
#[derive(Clone, Default)]
pub struct Redactor {
    secrets: std::sync::Arc<[String]>,
    names: std::sync::Arc<RedactedNames>,
}

/// Lower-case names redacted in addition to the built-in ones.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RedactedNames {
    pub request_headers: Vec<String>,
    pub response_headers: Vec<String>,
    pub query_parameters: Vec<String>,
}

impl Redactor {
    /// Pass the caller's key and the upstream credential of the exchange.
    /// Empty values are ignored.
    pub fn new(secrets: impl IntoIterator<Item = String>) -> Self {
        let mut secrets: Vec<_> = secrets.into_iter().filter(|s| !s.is_empty()).collect();
        let encoded: Vec<_> = secrets
            .iter()
            .map(|secret| utf8_percent_encode(secret, UNRESERVED).to_string())
            .filter(|encoded| !secrets.contains(encoded))
            .collect();
        secrets.extend(encoded);
        // A secret may contain another one.
        secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
        Self {
            secrets: secrets.into(),
            names: Default::default(),
        }
    }

    pub fn with_names(mut self, names: &RedactedNames) -> Self {
        self.names = names.clone().into();
        self
    }

    pub fn has_secrets(&self) -> bool {
        !self.secrets.is_empty()
    }

    pub fn text(&self, text: &str) -> Redacted {
        let mut text = text.to_owned();
        self.known(&mut text);
        Redacted(text)
    }

    pub fn request_headers(&self, headers: &HeaderMap) -> Headers {
        self.headers(headers, &self.names.request_headers)
    }

    pub fn response_headers(&self, headers: &HeaderMap) -> Headers {
        self.headers(headers, &self.names.response_headers)
    }

    fn headers(&self, headers: &HeaderMap, names: &[String]) -> Headers {
        headers
            .iter()
            .map(|(name, value)| {
                let value = if value.is_sensitive()
                    || is_secret_parameter(name.as_str())
                    || names.iter().any(|listed| listed == name.as_str())
                {
                    Redacted(REDACTED.into())
                } else {
                    let value = String::from_utf8_lossy(value.as_bytes());
                    if is_url(&value) || [LOCATION, CONTENT_LOCATION, REFERER].contains(name) {
                        self.url(&value)
                    } else {
                        self.text(&value)
                    }
                };
                (name.as_str().to_owned(), value)
            })
            .collect()
    }

    /// Redact user information, query and fragment parameters.
    pub fn url(&self, url: &str) -> Redacted {
        let (rest, fragment) = split(url, '#');
        let (base, query) = split(rest, '?');
        let mut out = match base.split_once("://") {
            Some((scheme, rest)) => {
                let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
                match authority.rsplit_once('@') {
                    Some((_, host)) => format!("{scheme}://{REDACTED}@{host}{path}"),
                    None => base.to_owned(),
                }
            }
            None => base.to_owned(),
        };
        for (separator, parameters) in [('?', query), ('#', fragment)] {
            let Some(parameters) = parameters else {
                continue;
            };
            out.push(separator);
            for (index, parameter) in parameters.split('&').enumerate() {
                if index > 0 {
                    out.push('&');
                }
                let (name, value) = split(parameter, '=');
                if value.is_some_and(|value| {
                    let name = percent_decode_str(name).decode_utf8_lossy();
                    is_secret_parameter(&name)
                        || self.listed(&name)
                        || self.contains(&percent_decode_str(value).decode_utf8_lossy())
                }) {
                    out.push_str(name);
                    out.push('=');
                    out.push_str(REDACTED);
                } else {
                    out.push_str(parameter);
                }
            }
        }
        self.known(&mut out);
        Redacted(out)
    }

    /// Redact secret fields in place, also inside strings that hold JSON.
    pub fn json(&self, value: &mut Value) {
        self.value(value, Context::default());
    }

    /// Redact one string and report whether it changed. `arguments` is set for
    /// strings that must be JSON; if they are not, they are withheld.
    pub(crate) fn string(&self, text: &mut String, arguments: bool) -> bool {
        if data_url(text).is_some() {
            return self.known(text);
        }
        if is_url(text) {
            let redacted = self.url(text).0;
            let changed = redacted != *text;
            *text = redacted;
            return changed;
        }
        let mut changed = false;
        if arguments || text.trim_start().starts_with(['{', '[']) {
            match serde_json::from_str::<Value>(text) {
                Ok(mut value) => {
                    if self.value(&mut value, Context::default()) {
                        *text = value.to_string();
                        changed = true;
                    }
                }
                Err(_) if arguments && !text.trim().is_empty() => {
                    *text = WITHHELD.into();
                    return true;
                }
                Err(_) => {}
            }
        }
        self.known(text) || changed
    }

    fn listed(&self, parameter: &str) -> bool {
        let mut names = self.names.query_parameters.iter();
        names.any(|name| name.eq_ignore_ascii_case(parameter))
    }

    fn contains(&self, text: &str) -> bool {
        self.secrets.iter().any(|secret| text.contains(secret))
    }

    fn known(&self, text: &mut String) -> bool {
        let mut changed = false;
        for secret in self.secrets.iter() {
            if text.contains(secret.as_str()) {
                *text = text.replace(secret.as_str(), REDACTED);
                changed = true;
            }
        }
        changed
    }

    fn value(&self, value: &mut Value, context: Context) -> bool {
        match value {
            Value::Object(map) => self.object(map, context),
            Value::Array(items) => {
                let mut changed = false;
                for item in items {
                    changed |= self.value(item, context);
                }
                changed
            }
            Value::String(text) if context.secret => {
                let changed = !text.is_empty() && text != REDACTED;
                if changed {
                    *text = REDACTED.into();
                }
                changed
            }
            Value::String(text) => self.string(text, false),
            Value::Number(_) if context.secret => {
                *value = REDACTED.into();
                true
            }
            _ => false,
        }
    }

    fn object(&self, map: &mut Map<String, Value>, context: Context) -> bool {
        let mut changed = false;
        if map.keys().any(|key| self.contains(key)) {
            *map = std::mem::take(map)
                .into_iter()
                .map(|(key, value)| (self.text(&key).0, value))
                .collect();
            changed = true;
        }
        // A log probability names the token it belongs to.
        let logprob = map.contains_key("logprob");
        // Lists of named values, such as form fields and headers.
        let secret_entry = ["name", "key"].iter().any(|key| {
            map.get(*key)
                .and_then(Value::as_str)
                .is_some_and(is_secret_parameter)
        });
        for (key, child) in map.iter_mut() {
            let named = if context.headers {
                is_secret_parameter(key)
            } else {
                (is_secret_field(key) && !(logprob && key == "token"))
                    || (key == "value" && secret_entry)
            };
            // Below `properties`, a name describes a schema instead of a value.
            let schema = context.properties && !child.is_string();
            let child_context = Context {
                secret: context.secret || (named && !schema),
                delta: context.delta || key == "delta",
                headers: matches!(key.as_str(), "headers" | "http_headers" | "extra_headers"),
                properties: matches!(
                    key.as_str(),
                    "properties" | "patternProperties" | "definitions" | "$defs"
                ),
            };
            changed |= match child {
                // Fragments of arguments are checked after they were joined.
                Value::String(text)
                    if !child_context.secret
                        && !child_context.delta
                        && matches!(key.as_str(), "arguments" | "partial_json") =>
                {
                    self.string(text, true)
                }
                _ => self.value(child, child_context),
            };
        }
        changed
    }
}

#[derive(Clone, Copy, Default)]
struct Context {
    secret: bool,
    delta: bool,
    headers: bool,
    properties: bool,
}

fn is_url(text: &str) -> bool {
    let scheme = text
        .find(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '+' | '-' | '.'))
        .unwrap_or(0);
    scheme > 0 && text[scheme..].starts_with("://") && !text.contains(char::is_whitespace)
}

/// The parameters and the content of a base64 data URL.
pub(crate) fn data_url(text: &str) -> Option<(&str, &str)> {
    let (parameters, data) = text.strip_prefix("data:")?.split_once(',')?;
    let parameters = parameters.strip_suffix(";base64")?;
    (!parameters.contains(char::is_whitespace)).then_some((parameters, data))
}

fn split(text: &str, separator: char) -> (&str, Option<&str>) {
    match text.split_once(separator) {
        Some((head, tail)) => (head, Some(tail)),
        None => (text, None),
    }
}

fn normalize(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

pub fn is_secret_field(name: &str) -> bool {
    let name = normalize(name);
    let ends = |names: &[&str]| names.iter().any(|ending| name.ends_with(ending));
    ends(SECRET_NAMES) && !ends(PUBLIC_NAMES)
}

/// Headers, query parameters and form fields. Their names are less ambiguous
/// than those in JSON, so shorter endings are enough.
pub fn is_secret_parameter(name: &str) -> bool {
    if is_secret_field(name) {
        return true;
    }
    let name = normalize(name);
    match name.as_str() {
        "idempotencykey" | "secwebsocketkey" | "pagetoken" | "nextpagetoken" => false,
        // Browsers pass the API key as a WebSocket subprotocol.
        "secwebsocketprotocol" | "code" | "assertion" | "clientassertion" => true,
        _ => ["key", "token", "auth", "signature", "sig", "attestation"]
            .iter()
            .any(|secret| name.ends_with(secret)),
    }
}
