//! TXT records that prove control of a domain.
use super::Settings;
use crate::Result;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;
use std::{path::PathBuf, time::Duration};
use tokio::{process::Command, time};
use wreq::{Client, RequestBuilder};

const API: &str = "https://api.cloudflare.com/client/v4";
const TIMEOUT: Duration = Duration::from_secs(120);

enum Provider {
    None,
    Cloudflare { client: Client, token: String },
    Command(PathBuf),
}

/// The records of one order.
pub struct Records {
    provider: Provider,
    added: Vec<Record>,
}

struct Record {
    name: String,
    value: String,
    /// The zone and the record at Cloudflare.
    ids: Option<(String, String)>,
}

#[derive(Deserialize)]
struct Reply<T> {
    success: bool,
    #[serde(default)]
    errors: Vec<Problem>,
    result: Option<T>,
}

#[derive(Deserialize)]
struct Problem {
    message: String,
}

#[derive(Deserialize)]
struct Entry {
    id: String,
}

async fn ask<T: DeserializeOwned>(request: RequestBuilder, token: &str) -> Result<T> {
    let reply = request.bearer_auth(token).send().await?;
    let status = reply.status();
    let reply: Reply<T> = serde_json::from_slice(&reply.bytes().await?)
        .map_err(|_| format!("Cloudflare answered {status}"))?;
    match reply.result {
        Some(result) if reply.success => Ok(result),
        _ => {
            let errors: Vec<_> = reply.errors.into_iter().map(|e| e.message).collect();
            Err(format!("Cloudflare: {status} {}", errors.join("; ")).into())
        }
    }
}

/// The zone is the longest parent of the domain that the token can see.
async fn zone(client: &Client, token: &str, domain: &str) -> Result<String> {
    let mut name = domain;
    while name.contains('.') {
        let request = client.get(format!("{API}/zones?name={name}"));
        let zones: Vec<Entry> = ask(request, token).await?;
        if let Some(zone) = zones.into_iter().next() {
            return Ok(zone.id);
        }
        name = name.split_once('.').map_or("", |(_, parent)| parent);
    }
    Err(format!("the Cloudflare token has no zone for {domain}").into())
}

async fn call(program: &PathBuf, action: &str, name: &str, value: &str) -> Result<()> {
    let mut command = Command::new(program);
    command.args([action, name, value]).kill_on_drop(true);
    let status = time::timeout(TIMEOUT, command.status())
        .await
        .map_err(|_| "the DNS command took too long")?
        .map_err(|e| format!("cannot run {}: {e}", program.display()))?;
    match status.success() {
        true => Ok(()),
        false => Err(format!("the DNS command failed to {action} {name}: {status}").into()),
    }
}

impl Records {
    pub fn new(settings: &Settings) -> Result<Self> {
        let provider = match (&settings.cloudflare_token, &settings.dns_command) {
            (Some(token), _) => Provider::Cloudflare {
                client: Client::builder()
                    .https_only(true)
                    .timeout(Duration::from_secs(30))
                    .build()?,
                token: token.clone(),
            },
            (None, Some(program)) => Provider::Command(program.clone()),
            (None, None) => Provider::None,
        };
        Ok(Self {
            provider,
            added: Vec::new(),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
    }

    pub async fn add(&mut self, domain: &str, value: String) -> Result<()> {
        let name = format!("_acme-challenge.{domain}");
        let ids = match &self.provider {
            Provider::None => return Err("no way to change DNS is configured".into()),
            Provider::Command(program) => {
                call(program, "add", &name, &value).await?;
                None
            }
            Provider::Cloudflare { client, token } => {
                let zone = zone(client, token, domain).await?;
                let body = json!({"type": "TXT", "name": name, "content": value, "ttl": 60});
                let request = client
                    .post(format!("{API}/zones/{zone}/dns_records"))
                    .header("content-type", "application/json")
                    .body(body.to_string());
                let record: Entry = ask(request, token).await?;
                Some((zone, record.id))
            }
        };
        self.added.push(Record { name, value, ids });
        Ok(())
    }

    /// A record that stays behind does no harm.
    pub async fn remove(self) {
        for Record { name, value, ids } in self.added {
            let removed = match (&self.provider, ids) {
                (Provider::Command(program), _) => call(program, "remove", &name, &value).await,
                (Provider::Cloudflare { client, token }, Some((zone, id))) => {
                    let request = client.delete(format!("{API}/zones/{zone}/dns_records/{id}"));
                    ask::<Entry>(request, token).await.map(drop)
                }
                _ => Ok(()),
            };
            if let Err(error) = removed {
                tracing::warn!(%error, name, "cannot remove a DNS record");
            }
        }
    }
}
