//! The host owns each pending login and stores only a completed credential.
use super::{Account, Material, Provider};
use gproxy_channel::channel::{QuotaAllowance, QuotaValue};
use gproxy_upstream::{
    AuthorizationCode, AuthorizationRequest, AuthorizationStart, CredentialContext,
    DeviceAuthorization, DevicePoll, LoginContext, LoginMode, login,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum LoginRequest {
    AuthorizationCode {
        #[serde(default)]
        redirect_uri: String,
        variant: Option<String>,
    },
    DeviceCode {
        variant: Option<String>,
    },
}

enum Flow {
    Browser {
        verifier: String,
        start: AuthorizationStart,
    },
    Device {
        auth: DeviceAuthorization,
        next: Instant,
    },
}

pub struct Login {
    flow: Flow,
    variant: Option<String>,
    state: String,
}

#[derive(Serialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Challenge {
    AuthorizationCode {
        authorize_url: String,
        redirect_uri: String,
    },
    DeviceCode {
        user_code: String,
        verification_uri: String,
        verification_uri_complete: Option<String>,
        interval_secs: u64,
        expires_at_ms: Option<i64>,
    },
}

pub enum Progress {
    Pending(u64),
    Ready(Material),
}

impl Provider {
    fn login_context<'a>(&'a self, variant: Option<&'a str>) -> LoginContext<'a> {
        LoginContext {
            provider: self.view(),
            client: self.client.as_ref(),
            variant,
        }
    }

    pub async fn login(&self, input: LoginRequest) -> Result<(Login, Challenge), &'static str> {
        let (mode, variant) = match &input {
            LoginRequest::AuthorizationCode { variant, .. } => {
                (LoginMode::AuthorizationCode, variant.clone())
            }
            LoginRequest::DeviceCode { variant } => (LoginMode::DeviceCode, variant.clone()),
        };
        if let Some(id) = &variant
            && !self
                .channel
                .login_variants()
                .iter()
                .any(|v| v.mode == mode && v.id == id)
        {
            return Err("unknown login variant");
        }
        let state = login::pkce(32)
            .map_err(|_| "cannot create login state")?
            .verifier;
        let context = self.login_context(variant.as_deref());
        let (flow, challenge) = match input {
            LoginRequest::AuthorizationCode { redirect_uri, .. } => {
                let oauth = self
                    .channel
                    .oauth_authorization_code()
                    .ok_or("authorization code not supported")?;
                let keys = login::pkce(oauth.pkce_verifier_bytes())
                    .map_err(|_| "cannot create verifier")?;
                let start = oauth
                    .authorize(
                        context,
                        AuthorizationRequest {
                            redirect_uri: &redirect_uri,
                            state: &state,
                            code_challenge: &keys.challenge,
                        },
                    )
                    .await
                    .map_err(|_| "authorization failed")?;
                let challenge = Challenge::AuthorizationCode {
                    authorize_url: start.authorize_url.clone(),
                    redirect_uri: start.redirect_uri.clone(),
                };
                (
                    Flow::Browser {
                        verifier: keys.verifier,
                        start,
                    },
                    challenge,
                )
            }
            LoginRequest::DeviceCode { .. } => {
                let oauth = self
                    .channel
                    .oauth_device_code()
                    .ok_or("device code not supported")?;
                let auth = oauth
                    .start(context)
                    .await
                    .map_err(|_| "device login failed")?;
                let challenge = Challenge::DeviceCode {
                    user_code: auth.user_code.clone(),
                    verification_uri: auth.verification_uri.clone(),
                    verification_uri_complete: auth.verification_uri_complete.clone(),
                    interval_secs: auth.interval_secs,
                    expires_at_ms: auth.expires_at_ms,
                };
                let next = poll_time(auth.interval_secs)?;
                (Flow::Device { auth, next }, challenge)
            }
        };
        Ok((
            Login {
                flow,
                variant,
                state,
            },
            challenge,
        ))
    }

    pub async fn finish(
        &self,
        login: &mut Login,
        callback: Option<&str>,
    ) -> Result<Progress, &'static str> {
        let variant = login.variant.as_deref();
        let context = self.login_context(variant);
        let credential = match &mut login.flow {
            Flow::Browser { verifier, start } => {
                let (code, state) = login::authorization_code(callback, None, None)
                    .map_err(|_| "invalid authorization callback")?;
                if state.as_deref() != Some(login.state.as_str()) {
                    return Err("authorization state mismatch");
                }
                let oauth = self
                    .channel
                    .oauth_authorization_code()
                    .ok_or("authorization code not supported")?;
                oauth
                    .exchange(
                        context,
                        AuthorizationCode {
                            code: &code,
                            redirect_uri: &start.redirect_uri,
                            code_verifier: verifier,
                            state: &login.state,
                            provider_state: &start.provider_state,
                        },
                    )
                    .await
                    .map_err(|_| "authorization exchange failed")?
            }
            Flow::Device { auth, next } => {
                if auth.expires_at_ms.is_some_and(|at| {
                    at <= SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis() as i64
                }) {
                    return Err("device authorization expired");
                }
                if let Some(delay) = next.checked_duration_since(Instant::now()) {
                    return Ok(Progress::Pending(delay.as_secs() + 1));
                }
                let oauth = self
                    .channel
                    .oauth_device_code()
                    .ok_or("device code not supported")?;
                match oauth
                    .poll(context, auth)
                    .await
                    .map_err(|_| "device polling failed")?
                {
                    DevicePoll::Ready(credential) => credential,
                    DevicePoll::Denied => return Err("device authorization denied"),
                    DevicePoll::Expired => return Err("device authorization expired"),
                    status => {
                        if let DevicePoll::SlowDown { interval_secs } = status {
                            auth.interval_secs = interval_secs;
                        }
                        *next = poll_time(auth.interval_secs)?;
                        return Ok(Progress::Pending(auth.interval_secs));
                    }
                }
            }
        };
        let acquired = self.channel.acquired_credential(variant, credential);
        Ok(Progress::Ready(Material {
            auth_kind: acquired.auth_kind.unwrap_or_else(|| "oauth".into()),
            secret: acquired.secret,
            metadata: acquired.metadata,
            expires_at_ms: acquired.expires_at_ms,
        }))
    }

    pub async fn quota(&self, account: &Account) -> Result<Value, &'static str> {
        let query = self
            .channel
            .quota_query()
            .ok_or("quota query not supported")?;
        let snapshot = query
            .query(CredentialContext {
                provider: self.view(),
                credential: account.view(&self.id),
                client: self.client.as_ref(),
            })
            .await
            .map_err(|_| "quota query failed")?;
        let entries: Vec<_> = snapshot.entries.into_iter().map(quota_entry).collect();
        Ok(json!({"observed_at_ms":snapshot.observed_at_ms,"entries":entries}))
    }
}

fn poll_time(interval: u64) -> Result<Instant, &'static str> {
    Instant::now()
        .checked_add(Duration::from_secs(interval.max(1)))
        .ok_or("invalid device polling interval")
}

fn allowance(kind: &str, v: QuotaAllowance) -> Value {
    json!({"kind":kind,"used":v.used,"limit":v.limit,"remaining":v.remaining,"used_percent":v.used_percent,
        "unlimited":v.unlimited,"unit":v.unit,"period_start_ms":v.period_start_ms,"period_end_ms":v.period_end_ms,
        "reset_behavior":format!("{:?}",v.reset_behavior).to_lowercase()})
}

fn quota_entry(entry: gproxy_channel::channel::QuotaEntry) -> Value {
    let value = match entry.value {
        QuotaValue::Window(v) => allowance("window", v),
        QuotaValue::RateLimit(v) => allowance("rate_limit", v),
        QuotaValue::Budget(v) => allowance("budget", v),
        QuotaValue::Balance(v) => json!({"kind":"balance","remaining":v.remaining,"unit":v.unit}),
        QuotaValue::Breakdown(rows) => json!({"kind":"breakdown","rows":rows}),
    };
    json!({
        "id":entry.id, "source_id":entry.source_id, "label":entry.label,
        "subject":format!("{:?}",entry.subject).to_lowercase(),
        "model_scope":entry.model_scope, "value":value
    })
}
