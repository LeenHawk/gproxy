//! Compiles the endpoint URLs of a profile, which are keyed by operation.
use super::{operation_key, trusted, wire};
use crate::{
    channel::builtin::Endpoints,
    protocol::{Operation, Transport},
};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
};

pub(super) type Invalid = (String, &'static str);

pub(super) fn compile(urls: &BTreeMap<String, String>) -> Result<Endpoints, Invalid> {
    let mut endpoints = Endpoints::default();
    if urls.is_empty() {
        return Ok(endpoints);
    }
    let mut operations = HashMap::new();
    for operation in wire::all() {
        operations.insert(operation_key(operation, false), (operation, false));
        if wire::streams(operation) {
            operations.insert(operation_key(operation, true), (operation, true));
        }
    }
    for (key, url) in urls {
        operations
            .get(key)
            .ok_or("unknown operation in endpoints")
            .and_then(|&(operation, stream)| {
                check(operation, url)?;
                endpoints.insert(operation, stream, url)
            })
            .map_err(|reason| (key.clone(), reason))?;
    }
    Ok(endpoints)
}

/// Endpoint URLs receive the credential, like the base URL.
fn check(operation: Operation, url: &str) -> Result<(), &'static str> {
    let http = match operation.transport() {
        Transport::Http => Cow::Borrowed(url),
        Transport::WebSocket => Cow::Owned(
            url.strip_prefix("wss://")
                .map(|rest| format!("https://{rest}"))
                .or_else(|| {
                    url.strip_prefix("ws://")
                        .map(|rest| format!("http://{rest}"))
                })
                .ok_or("a WebSocket endpoint must be a wss URL (or loopback ws)")?,
        ),
    };
    trusted(&http)
}
