//! Vendor CLI routes for ordinary callers. A caller needs permission for the
//! provider, the credential and the operation. The calls are not metered.
use super::{sanitize, supply::now_ms};
use crate::{
    api::Error,
    billing::{Identity, policy},
    cache::{Cache, CasOutcome, Replacement},
    channel::{
        Failure,
        builtin::{self, Binding, Caller, CallerTotals, HostError, Reach},
    },
    config::{Manager, Provider, Snapshot},
    engine::execution::Entrance,
    standard::{Bound, Channels, Services},
    store::{
        Store,
        ledger::{LedgerAccess, LedgerQuery},
        supply,
    },
    transport::{Request, Response},
};
use futures_util::future::BoxFuture;
use http::Method;
use std::{sync::Arc, time::Duration};

/// The operation names that policy rules use for these routes.
pub const READ: &str = "vendor_service";
pub const CHANGE: &str = "vendor_service_change";

const RETAINED: Duration = Duration::from_secs(30 * 86_400);
const MAX_BINDINGS: usize = 1000;

fn invalid(reason: &str) -> Error {
    Error::InvalidRequest {
        field: "provider".into(),
        reason: reason.into(),
    }
}

fn missing() -> Error {
    Error::Resource(crate::resource::Error::NotFound)
}

struct Target<'a> {
    provider: &'a Provider,
    profile: Arc<Bound>,
    reach: Reach,
}

impl Channels {
    /// Serves a route that a vendor CLI uses beside its model calls. The path
    /// is the vendor's own. Without a provider ID, exactly one permitted
    /// provider has to offer the route.
    pub async fn serve(
        &self,
        manager: &Manager,
        entrance: &Entrance,
        provider: Option<&str>,
        mut request: Request,
    ) -> Result<Response, Error> {
        let snapshot = manager.snapshot();
        let verified = entrance.verify(manager.store()).await?;
        let caller = snapshot
            .accounting
            .caller(&verified.caller, verified.grant.as_ref())
            .map_err(Error::Accounting)?;
        let target = self.route(&snapshot, &caller, provider, &request.method, &request.path)?;

        let ids = usable(manager.store(), &snapshot, &caller, target.provider).await?;
        let mut accounts = Vec::new();
        for id in ids {
            // An existing resource needs the credential that created it.
            if !accounts.is_empty() && !matches!(target.reach, Reach::Owned | Reach::Change) {
                break;
            }
            let connection = snapshot
                .connection(
                    &self.client_of(&target.profile, id).await,
                    &target.provider.id,
                    id,
                    None,
                )
                .map_err(|_| Error::Unavailable)?;
            let bound = Arc::new(
                self.vendor_profile(
                    &target.provider.id,
                    &target.profile,
                    &snapshot.network,
                    &connection,
                )
                .await
                .map_err(|_| Error::Unavailable)?,
            );
            if let Ok(account) = self.credentials.vendor(id, &bound).await {
                accounts.push((bound, account));
            }
        }
        let (bound, _) = accounts.first().ok_or(Error::NoTarget)?;

        sanitize(&mut request);
        request.query = without_key(request.query.as_deref());
        let identity = &verified.caller.identity;
        let scope = blake3::hash(identity.namespace().as_bytes()).to_hex();
        let facts = Facts {
            store: manager.store(),
            cache: &*self.cache,
            identity,
            prefix: format!("vendor-binding:{scope}:{}:", target.provider.id),
        };
        bound
            .serve(&accounts, &facts, scope.to_string(), request)
            .await
            .map_err(|error| match error {
                Failure::InvalidResponse(_) => missing(),
                error => Error::Upstream(error),
            })
    }

    fn route<'a>(
        &'a self,
        snapshot: &'a Snapshot,
        caller: &policy::Caller<'_>,
        id: Option<&str>,
        method: &Method,
        path: &str,
    ) -> Result<Target<'a>, Error> {
        let read = caller.request(READ, None);
        let change = caller.request(CHANGE, None);
        if read.is_err() && change.is_err() {
            return Err(Error::Forbidden);
        }
        let mut found = None;
        let mut refused = false;
        for provider in &snapshot.document.providers {
            if !provider.enabled || id.is_some_and(|id| id != provider.id) {
                continue;
            }
            let Some(profile) = provider
                .profile
                .as_ref()
                .and_then(|name| self.profiles.get(name))
            else {
                continue;
            };
            if profile.vendor.is_none() || profile.services == Services::Off {
                continue;
            }
            let Some(reach) = builtin::service(&provider.channel, method, path) else {
                continue;
            };
            let candidate = policy::Candidate {
                provider: &provider.id,
                channel: &provider.channel,
                upstream_model: None,
            };
            if !caller.can_use_provider(&provider.id) {
                continue;
            }
            let permission = match reach {
                Reach::Change => &change,
                _ => &read,
            };
            let allowed = permission
                .as_ref()
                .is_ok_and(|request| request.authorize(candidate).is_ok());
            if !allowed || (reach == Reach::Change && profile.services != Services::Full) {
                refused = true;
                continue;
            }
            let target = Target {
                provider,
                profile,
                reach,
            };
            if found.replace(target).is_some() {
                return Err(invalid(
                    "several providers offer this route; use /providers/{provider}",
                ));
            }
        }
        found.ok_or_else(|| match refused {
            true => Error::Forbidden,
            false => missing(),
        })
    }
}

/// Exhausted accounts still answer these routes.
async fn usable<'a>(
    store: &Store,
    snapshot: &Snapshot,
    caller: &policy::Caller<'_>,
    provider: &'a Provider,
) -> Result<Vec<&'a str>, Error> {
    let permitted: Vec<&str> = provider
        .credentials
        .iter()
        .map(|credential| credential.id.as_str())
        .filter(|id| caller.can_use_credential(id))
        .filter(|id| !snapshot.accounting.credential_policy(id).disabled)
        .collect();
    let supply = store
        .supply(&permitted)
        .await
        .map_err(|_| Error::Unavailable)?;
    let now = now_ms();
    Ok(permitted
        .into_iter()
        .filter(|id| {
            supply
                .credentials
                .get(*id)
                .is_some_and(|state| state.invalid.is_none())
        })
        .filter(|id| {
            !supply
                .limits
                .get(&supply::Subject::credential(id))
                .into_iter()
                .flatten()
                .any(|state| {
                    let reading = &state.reading;
                    reading.dimension == "http/401"
                        && reading.exhausted() == Some(true)
                        && !reading.outdated(now)
                })
        })
        .collect())
}

/// Google clients put the gateway key in the query.
fn without_key(query: Option<&str>) -> Option<String> {
    let kept: Vec<&str> = query?
        .split('&')
        .filter(|pair| pair.split('=').next() != Some("key"))
        .collect();
    (!kept.is_empty()).then(|| kept.join("&"))
}

struct Facts<'a> {
    store: &'a Store,
    cache: &'a dyn Cache,
    identity: &'a Identity,
    prefix: String,
}

impl Facts<'_> {
    async fn edit(
        &self,
        kind: &str,
        edit: impl Fn(&mut Vec<Binding>) + Send + Sync,
    ) -> Result<(), HostError> {
        let key = format!("{}{kind}", self.prefix);
        loop {
            let entry = self.cache.get(&key).await.map_err(|_| HostError)?;
            let version = entry.as_ref().map(|entry| entry.version);
            let mut bindings = decode(entry.map(|entry| entry.value))?;
            edit(&mut bindings);
            let replacement = Replacement {
                value: serde_json::to_vec(&bindings).map_err(|_| HostError)?,
                ttl: RETAINED,
            };
            let outcome = self
                .cache
                .compare_exchange(&key, version, Some(replacement))
                .await
                .map_err(|_| HostError)?;
            if outcome != CasOutcome::Conflict {
                return Ok(());
            }
        }
    }
}

fn decode(value: Option<Vec<u8>>) -> Result<Vec<Binding>, HostError> {
    value.map_or(Ok(Vec::new()), |value| {
        serde_json::from_slice(&value).map_err(|_| HostError)
    })
}

impl Caller for Facts<'_> {
    fn totals(&self) -> BoxFuture<'_, Result<CallerTotals, HostError>> {
        Box::pin(async move {
            let access = LedgerAccess::from(self.identity);
            let stats = self
                .store
                .ledger_stats(access, &LedgerQuery::default(), None)
                .await
                .map_err(|_| HostError)?;
            let Some(stats) = stats.into_iter().next() else {
                return Ok(CallerTotals::default());
            };
            let (input, output) = self
                .store
                .ledger_tokens(access)
                .await
                .map_err(|_| HostError)?;
            let tokens = |count| u64::try_from(count).unwrap_or(0);
            Ok(CallerTotals {
                input_tokens: tokens(input),
                output_tokens: tokens(output),
                cost: stats.amounts.get("USD").map(|amounts| {
                    let billionths = amounts.total().max(0);
                    format!(
                        "{}.{:09}",
                        billionths / 1_000_000_000,
                        billionths % 1_000_000_000
                    )
                }),
            })
        })
    }

    fn bindings<'a>(&'a self, kind: &'a str) -> BoxFuture<'a, Result<Vec<Binding>, HostError>> {
        Box::pin(async move {
            let key = format!("{}{kind}", self.prefix);
            let entry = self.cache.get(&key).await.map_err(|_| HostError)?;
            decode(entry.map(|entry| entry.value))
        })
    }

    fn bind<'a>(&'a self, kind: &'a str, binding: Binding) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async move {
            self.edit(kind, |bindings| {
                bindings.retain(|b| b.upstream_id != binding.upstream_id);
                bindings.push(binding.clone());
                let excess = bindings.len().saturating_sub(MAX_BINDINGS);
                bindings.drain(..excess);
            })
            .await
        })
    }

    fn unbind<'a>(&'a self, kind: &'a str, id: &'a str) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async move {
            self.edit(kind, |bindings| bindings.retain(|b| b.upstream_id != id))
                .await
        })
    }
}
