//! Settings of the instance that concern every client of the proxy.
use super::{Document, Result};
use crate::{management::ManagementError, observability::RedactedNames};
use http::HeaderName;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, net::IpAddr};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ClientSettings {
    /// IP addresses of reverse proxies whose `X-Forwarded-For` is believed.
    /// Loopback always is.
    pub trusted_proxies: Vec<String>,
    /// Web origins whose scripts may call the proxy and the OAuth endpoints.
    pub cors_origins: Vec<String>,
    /// Client headers forwarded upstream in addition to those of each channel.
    pub forward_headers: Vec<String>,
    pub oauth_clients: OAuthClients,
}

/// The OAuth clients that may act for a user. Both lists have to contain a
/// client. Without a list every client is allowed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "AllowedOAuthClients"))]
pub struct OAuthClients {
    pub everyone: Option<Vec<String>>,
    pub users: BTreeMap<String, Vec<String>>,
}

impl OAuthClients {
    pub fn allows(&self, user: &str, client: &str) -> bool {
        self.everyone
            .iter()
            .chain(self.users.get(user))
            .all(|list| list.iter().any(|id| id == client))
    }
}

/// The form in which browsers send an origin.
pub fn origin(value: &str) -> Option<String> {
    let url = url::Url::parse(value.trim()).ok()?;
    let bare = matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none();
    bare.then(|| url.origin().ascii_serialization())
}

impl ClientSettings {
    pub fn trusts(&self, peer: IpAddr) -> bool {
        let peer = peer.to_canonical();
        peer.is_loopback()
            || self
                .trusted_proxies
                .iter()
                .any(|entry| entry.parse() == Ok(peer))
    }
}

impl Document {
    /// Bring the entries to the form in which they are compared.
    pub(crate) fn normalize_clients(&mut self) -> Result<()> {
        let clients = &mut self.clients;
        entries(
            "clients.trusted_proxies",
            "expected an IP address",
            &mut clients.trusted_proxies,
            |entry| Some(entry.parse::<IpAddr>().ok()?.to_canonical().to_string()),
        )?;
        entries(
            "clients.cors_origins",
            "expected an HTTP(S) origin without a path, such as https://app.example.com",
            &mut clients.cors_origins,
            origin,
        )?;
        headers("clients.forward_headers", &mut clients.forward_headers)?;
        let RedactedNames {
            request_headers,
            response_headers,
            query_parameters,
        } = &mut self.redaction;
        headers("redaction.request_headers", request_headers)?;
        headers("redaction.response_headers", response_headers)?;
        entries(
            "redaction.query_parameters",
            "expected a parameter name",
            query_parameters,
            |entry| Some(entry.to_ascii_lowercase()).filter(|entry| !entry.is_empty()),
        )
    }
}

fn headers(field: &str, values: &mut Vec<String>) -> Result<()> {
    entries(field, "expected a header name", values, |entry| {
        Some(entry.parse::<HeaderName>().ok()?.as_str().to_owned())
    })
}

fn entries(
    field: &str,
    reason: &str,
    values: &mut Vec<String>,
    read: impl Fn(&str) -> Option<String>,
) -> Result<()> {
    let mut result = Vec::with_capacity(values.len());
    for value in values.iter() {
        let value = read(value.trim()).ok_or_else(|| ManagementError::InvalidField {
            field: field.into(),
            reason: reason.into(),
        })?;
        if !result.contains(&value) {
            result.push(value);
        }
    }
    *values = result;
    Ok(())
}
