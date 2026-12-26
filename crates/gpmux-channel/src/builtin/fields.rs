//! Credential inputs are different from channel settings. The same definition
//! drives operator validation and the fields offered by the console.
use super::{ChannelDescriptor, Material, catalog};
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeMap;

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ChannelInfo {
    #[serde(flatten)]
    pub descriptor: ChannelDescriptor,
    pub credential_forms: Vec<CredentialForm>,
    pub choices: BTreeMap<&'static str, Vec<&'static str>>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct CredentialForm {
    pub id: &'static str,
    pub parts: Vec<CredentialField>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub file: Option<CredentialFile>,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum CredentialFile {
    ServiceAccount,
    Tokens,
    Cookies,
}

#[derive(Serialize, Default)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields))]
pub struct CredentialField {
    pub name: &'static str,
    pub required: bool,
    pub secret: bool,
    pub long: bool,
    pub extra: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prefix: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<&'static str>,
}

fn field(name: &'static str) -> CredentialField {
    CredentialField {
        name,
        ..Default::default()
    }
}
impl CredentialField {
    fn required(mut self) -> Self {
        self.required = true;
        self
    }
    fn secret(mut self) -> Self {
        self.secret = true;
        self
    }
    fn long(mut self) -> Self {
        self.long = true;
        self
    }
    fn extra(mut self) -> Self {
        self.extra = true;
        self
    }
    fn prefix(mut self, prefix: &'static str) -> Self {
        self.prefix = Some(prefix);
        self
    }
    fn hint(mut self, hint: &'static str) -> Self {
        self.placeholder = Some(hint);
        self
    }
}

/// Account facts these channels read from metadata, never from the flat secret.
const METADATA_FIELDS: [&str; 5] = [
    "chatgpt_account_id",
    "seat_id",
    "project_name",
    "uin",
    "owner_uin",
];

fn form(channel: &str, kind: &'static str) -> Option<CredentialForm> {
    let key = || field("api_key").secret().required();
    let access = || field("access_token").secret().required();
    let refresh = || field("refresh_token").secret();
    let private = || field("private_key").secret().long().required();
    let quota_key = || field("quota_api_key").secret().extra();
    let parts = match (channel, kind) {
        ("openai", "api_key") => vec![key(), quota_key()],
        ("claudeapi", "api_key") => {
            vec![key(), field("workspace_id").prefix("wrkspc_"), quota_key()]
        }
        ("cloudflare_ai_gateway", "api_key") => vec![
            key(),
            field("account_id"),
            field("gateway_id").hint("default"),
            quota_key(),
            field("quota_account_id").extra(),
        ],
        ("volcengine_agent" | "volcengine_coding", "api_key") => vec![
            key(),
            field("access_key_id").extra(),
            field("secret_access_key").secret().extra(),
            field("session_token").secret().extra(),
            field("seat_id").extra(),
            field("project_name").extra(),
        ],
        ("vertexexpress", "api_key") => vec![key(), field("location").hint("global")],
        ("claudecode", "api_key") => vec![key().prefix("sk-ant-oat")],
        (_, "api_key") => vec![key()],
        (_, "aws_access_key") => vec![
            field("access_key_id").required(),
            field("secret_access_key").secret().required(),
            field("session_token").secret(),
        ],
        (_, "service_account") => vec![
            field("client_email").required(),
            private(),
            field("project_id"),
            field("location").hint("us-central1"),
            field("token_uri").hint("https://oauth2.googleapis.com/token"),
        ],
        (_, "federation") => vec![
            // The rule can only be made once the gateway issued the key, and
            // the gateway fills in the rest.
            field("federation_rule_id").prefix("fdrl_"),
            field("organization_id"),
            field("service_account_id").prefix("svac_"),
            field("workspace_id").prefix("wrkspc_"),
            field("issuer").hint("https://").extra(),
            field("subject").hint("gproxy").extra(),
            field("audience").hint("https://api.anthropic.com").extra(),
            field("key_id").extra(),
            field("private_key").secret().long().extra(),
            quota_key(),
        ],
        ("claudeweb", "cookie") => vec![
            // Either one is enough. The channel prefers the full cookie.
            field("session_key").secret(),
            field("cookie").secret().long(),
            field("device_id"),
        ],
        ("playground", "cookie") => vec![
            field("cookie").secret().long().required(),
            field("auth_user").hint("0"),
        ],
        ("orcaterm", "oauth") => vec![
            field("cookie").secret().long().required(),
            field("uin").extra(),
            field("owner_uin").extra(),
        ],
        ("codex", "oauth") => vec![access(), refresh(), field("chatgpt_account_id")],
        ("claudecode", "oauth") => vec![refresh().required(), field("access_token").secret()],
        ("antigravity" | "geminicli", "oauth") => vec![
            refresh().required(),
            field("access_token").secret(),
            field("project_id"),
        ],
        ("copilotcli" | "commandcode", "oauth") => vec![access()],
        ("devin", "oauth") => vec![
            field("session_token").secret().required(),
            field("device_seed"),
            field("fingerprint"),
        ],
        ("cline", "oauth") => vec![access(), refresh(), field("user_id").extra()],
        ("factory", "oauth") => vec![access(), refresh(), field("organization_id")],
        ("kimi", "oauth") => vec![access(), refresh(), field("device_id")],
        ("workbuddy", "oauth") => vec![
            access(),
            refresh(),
            field("user_id").required(),
            field("domain"),
            field("enterprise_id"),
            field("department_full_name"),
        ],
        ("kiro", "oauth") => vec![
            access(),
            refresh(),
            field("profile_arn"),
            field("region"),
            field("client_id"),
            field("client_secret").secret(),
        ],
        // These subscriptions bind the tokens to a device during sign-in.
        ("google_ai_plan" | "trae", "oauth") => return None,
        (_, "oauth") => vec![access(), refresh()],
        _ => return None,
    };
    let file = match (channel, kind) {
        (_, "service_account") => Some(CredentialFile::ServiceAccount),
        ("playground", "cookie") => Some(CredentialFile::Cookies),
        ("orcaterm", "oauth") => None,
        (_, "oauth") => Some(CredentialFile::Tokens),
        _ => None,
    };
    Some(CredentialForm {
        id: kind,
        parts,
        file,
    })
}

/// Choices from the native channel codecs, shared by validation and API
/// export. A key only applies when the vendor declares it in config_keys.
pub fn options(name: &str) -> &'static [&'static str] {
    match name {
        "dialects" => &[
            "openai",
            "openai_chat",
            "claude",
            "gemini",
            "gemini_interactions",
            "openai_responses_websocket",
        ],
        "edition" => &["personal", "enterprise"],
        "account_type" => &["individual", "business", "enterprise"],
        "product" => &["platform", "code"],
        "oauth_provider" => &["wechat", "txcloud", "google", "github"],
        "fallback_mode" => &["off", "default", "models"],
        "agent_kind" => &["custom_agent", "antigravity"],
        "client_identity" => &["cli", "agent_sdk"],
        "login_provider" => &["github", "google"],
        _ => &[],
    }
}

pub fn channel_info() -> impl Iterator<Item = ChannelInfo> {
    catalog().map(|descriptor| {
        let credential_forms = descriptor
            .credential_kinds
            .iter()
            .filter_map(|kind| form(descriptor.id, kind))
            .collect();
        let choices = descriptor
            .config_keys
            .iter()
            .filter_map(|key| {
                let choices = options(key.name);
                (!choices.is_empty()).then(|| (key.name, choices.to_vec()))
            })
            .collect();
        ChannelInfo {
            choices,
            descriptor,
            credential_forms,
        }
    })
}

impl Material {
    pub fn from_fields(
        channel: &str,
        kind: &str,
        mut fields: BTreeMap<String, String>,
        public_base_url: Option<&str>,
        current: Option<&Self>,
    ) -> Result<Self, &'static str> {
        let form = channel_info()
            .find(|info| info.descriptor.id == channel)
            .and_then(|info| {
                info.credential_forms
                    .into_iter()
                    .find(|form| form.id == kind)
            })
            .ok_or("unsupported channel credential kind")?;
        // An empty field removes what the current credential has.
        let merged = current.is_some_and(|current| current.issuer().is_some());
        fields.retain(|_, v| merged || !v.trim().is_empty());
        if form
            .parts
            .iter()
            .any(|part| part.required && !fields.contains_key(part.name))
        {
            return Err("missing required credential field");
        }
        if fields
            .keys()
            .any(|name| !form.parts.iter().any(|part| part.name == name))
        {
            return Err("unknown field for this channel credential kind");
        }
        // Devin answers a malformed fingerprint with an opaque internal error.
        if channel == "devin"
            && fields.get("fingerprint").is_some_and(|value| {
                let value = value.trim();
                !matches!(value.len(), 430 | 732) || !value.bytes().all(|b| b.is_ascii_hexdigit())
            })
        {
            return Err("fingerprint must be 430 or 732 hexadecimal characters");
        }
        let mut metadata = BTreeMap::new();
        for name in METADATA_FIELDS {
            if let Some(value) = fields.remove(name) {
                metadata.insert(name, value);
            }
        }
        let raw = json!({"auth_kind":kind,"secret":fields,"metadata":metadata});
        let mut material = Self::import_value(channel, raw, public_base_url, current)?;
        if kind == "oauth"
            && material.secret.get("access_token").is_none()
            && material.secret.get("refresh_token").is_some()
        {
            material.expires_at_ms = Some(0);
        }
        Ok(material)
    }
}
