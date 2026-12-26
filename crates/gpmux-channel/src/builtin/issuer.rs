//! Credentials for which the gateway is its own OpenID Connect issuer.
use super::Material;
use gproxy_upstream::{PUBLISHED_ISSUER_KEY, PUBLISHED_ISSUER_PATH};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const KIND: &str = "federation";
/// No other member of a key is ever published.
const PUBLIC: [&str; 9] = ["kty", "crv", "x", "y", "n", "e", "kid", "alg", "use"];
const IDS: [&str; 4] = [
    "federation_rule_id",
    "organization_id",
    "service_account_id",
    "workspace_id",
];

/// What the vendor has to know about the issuer. Nothing of it is secret.
#[derive(Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Issuer {
    pub issuer: String,
    pub subject: String,
    pub audience: String,
    /// None if this gateway cannot be reached under the issuer URL. The keys
    /// have to be registered by hand then.
    pub discovery_url: Option<String>,
    /// The public keys as a JSON document.
    pub jwks: String,
    /// When a new key begins to sign.
    pub next_key_at_ms: Option<i64>,
    /// IDs the vendor assigned.
    pub ids: BTreeMap<String, String>,
}

impl Material {
    /// None for every other kind of credential.
    pub fn issuer(&self) -> Option<Issuer> {
        let facts = self
            .metadata
            .get(PUBLISHED_ISSUER_KEY)
            .filter(|_| self.auth_kind == KIND)?;
        let text = |name: &str| facts.get(name).and_then(Value::as_str).map(str::to_owned);
        let keys = match facts.get("jwks").and_then(Value::as_array) {
            Some(keys) => keys.clone(),
            None => facts.get("jwk").cloned().into_iter().collect(),
        };
        let keys: Vec<Value> = keys
            .iter()
            .filter_map(Value::as_object)
            .map(|key| {
                let members = key.iter().filter(|(name, _)| PUBLIC.contains(&&***name));
                Value::Object(members.map(|(k, v)| (k.clone(), v.clone())).collect())
            })
            .collect();
        Some(Issuer {
            issuer: text("issuer")?,
            subject: text("subject").unwrap_or_default(),
            audience: text("audience").unwrap_or_default(),
            discovery_url: text("discovery_url"),
            jwks: serde_json::to_string_pretty(&json!({ "keys": keys })).ok()?,
            next_key_at_ms: facts.get("next_key_at_ms").and_then(Value::as_i64),
            ids: IDS
                .into_iter()
                .filter_map(|name| Some((name.to_owned(), text(name)?)))
                .collect(),
        })
    }

    /// Generate another signing key. A key that the vendor fetches here is
    /// published some time before it signs.
    pub fn renew_issuer_key(
        &self,
        channel: &str,
        public_base_url: Option<&str>,
    ) -> Result<Self, &'static str> {
        if self.issuer().is_none() {
            return Err("the credential has no issuer");
        }
        let raw = json!({
            "auth_kind": KIND,
            "secret": { "private_key": null, "key_id": null },
            "metadata": self.metadata,
        });
        Self::import_value(channel, raw, public_base_url, Some(self))
    }
}

impl Issuer {
    /// Where the documents of an issuer are served, below its origin.
    pub const PATH: &str = PUBLISHED_ISSUER_PATH;

    /// The last part of its URL, if that is one this gateway makes.
    pub fn id(&self) -> Option<&str> {
        let (origin, id) = self.issuer.rsplit_once('/')?;
        origin.ends_with(Self::PATH).then_some(id)
    }

    pub fn configuration(&self) -> Value {
        let issuer = &self.issuer;
        json!({
            "issuer": issuer,
            "jwks_uri": format!("{issuer}/.well-known/jwks.json"),
            "response_types_supported": ["id_token"],
            "subject_types_supported": ["public"],
            "id_token_signing_alg_values_supported": ["ES256"],
        })
    }
}
