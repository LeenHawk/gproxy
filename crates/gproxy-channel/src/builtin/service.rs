//! Supplementary vendor CLI routes. Only the caller's own view exists here:
//! identity, usage and resource lists come from the gateway, never from the
//! shared account.
use super::{Account, CHANNELS, Provider, failed, transport};
use crate::Failure;
use futures_util::future::BoxFuture;
use gproxy_protocol::transport::{Request, Response};
use http::{HeaderMap, Method, StatusCode, header};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use v4_channel::channel::{
    ResourceAccess, ServiceClass, ServiceContext, ServiceRoute, ServiceView,
};
use v4_upstream::{
    CallerIdentity, CallerRole, CallerUsage, CredentialContext, ResourceBindingRecord,
    ServiceCaller, UpstreamError, UpstreamFuture,
};

/// A resource created upstream through the gateway.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Binding {
    pub upstream_id: String,
    pub credential_id: String,
    /// Public metadata returned at creation.
    pub summary: Value,
}

#[derive(Debug, Clone, Default)]
pub struct CallerTotals {
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// Decimal USD.
    pub cost: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub struct HostError;

/// The gateway's facts about one caller. Every answer is limited to resources
/// and usage of that caller.
pub trait Caller: Send + Sync {
    fn totals(&self) -> BoxFuture<'_, Result<CallerTotals, HostError>>;
    fn bindings<'a>(&'a self, kind: &'a str) -> BoxFuture<'a, Result<Vec<Binding>, HostError>>;
    fn bind<'a>(&'a self, kind: &'a str, binding: Binding) -> BoxFuture<'a, Result<(), HostError>>;
    fn unbind<'a>(&'a self, kind: &'a str, id: &'a str) -> BoxFuture<'a, Result<(), HostError>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// Answered by the gateway.
    Local,
    /// Reads vendor data that is the same for every caller.
    Shared,
    /// Acts on a resource through the credential that created it.
    Owned,
    /// Changes the shared account.
    Change,
}

/// None for unknown paths and for model operations, which have their own
/// metered routes.
pub fn service(channel: &str, method: &Method, path: &str) -> Option<Reach> {
    let services = CHANNELS.get(channel)?.services()?;
    reach(services.route(method, path)?)
}

fn reach(route: &ServiceRoute) -> Option<Reach> {
    // It would pair a device with the shared account.
    if route.path_template.starts_with("/backend-api/wham/remote/") {
        return None;
    }
    Some(match route.class {
        ServiceClass::Prefix => return None,
        ServiceClass::Catalog if route.path_template.starts_with("/backend-api/codex/") => {
            return None;
        }
        ServiceClass::Catalog if route.method == Method::GET => Reach::Shared,
        ServiceClass::Catalog => Reach::Change,
        ServiceClass::Resource { access, .. } => match access {
            ResourceAccess::List => Reach::Local,
            ResourceAccess::Item if route.method == Method::GET => Reach::Owned,
            _ => Reach::Change,
        },
        _ => Reach::Local,
    })
}

impl Provider {
    /// `accounts` are the credentials this caller may use, the preferred one
    /// first. `identity` is an opaque name for the caller.
    pub async fn serve(
        &self,
        accounts: &[(Arc<Self>, Arc<Account>)],
        caller: &dyn Caller,
        identity: String,
        request: Request,
    ) -> Result<Response, Failure> {
        let services = self.channel.services().ok_or_else(super::unsupported)?;
        let reach = services
            .route(&request.method, &request.path)
            .and_then(reach)
            .ok_or_else(super::unsupported)?;
        let clients: Vec<_> = accounts
            .iter()
            .map(|(provider, account)| provider.client(account))
            .collect();
        let contexts: Vec<CredentialContext<'_>> = accounts
            .iter()
            .zip(&clients)
            .map(|((provider, account), client)| provider.context(account, client))
            .collect();
        let account = *contexts
            .first()
            .ok_or_else(|| Failure::Transport("no usable credential".into()))?;
        let facts = Facts {
            caller,
            identity: CallerIdentity {
                id: identity,
                display_name: None,
            },
        };
        let response = services
            .call(ServiceContext {
                account,
                accounts: &contexts,
                caller: &facts,
                view: ServiceView::Caller,
                request: v4_protocol::WireRequest {
                    method: request.method,
                    path: request.path,
                    query: request.query,
                    headers: request.headers,
                    body: transport::body(request.body),
                },
            })
            .await
            .map_err(failed)?;
        let mut response = transport::response(response);
        // A rejected credential of the gateway is not the caller's.
        if reach != Reach::Local
            && matches!(
                response.status,
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
            )
        {
            return Err(Failure::Rejected(response.status));
        }
        response.headers = public(&response.headers);
        Ok(response)
    }
}

/// Vendor headers can name the account, its organization or its limits.
fn public(headers: &HeaderMap) -> HeaderMap {
    let mut kept = HeaderMap::new();
    for name in [
        header::CONTENT_TYPE,
        header::CONTENT_ENCODING,
        header::CONTENT_DISPOSITION,
        header::CACHE_CONTROL,
        header::ETAG,
        header::LAST_MODIFIED,
        header::RETRY_AFTER,
    ] {
        if let Some(value) = headers.get(&name) {
            kept.insert(name, value.clone());
        }
    }
    kept
}

struct Facts<'a> {
    caller: &'a dyn Caller,
    identity: CallerIdentity,
}

fn host(_: HostError) -> UpstreamError {
    UpstreamError::Host("caller facts are unavailable".into())
}

fn record(kind: &str, binding: Binding) -> ResourceBindingRecord {
    ResourceBindingRecord {
        kind: kind.to_owned(),
        upstream_id: binding.upstream_id,
        credential_id: binding.credential_id,
        summary: binding.summary,
    }
}

impl ServiceCaller for Facts<'_> {
    fn role(&self) -> CallerRole {
        CallerRole::Member
    }

    fn identity(&self) -> &CallerIdentity {
        &self.identity
    }

    fn usage<'a>(&'a self) -> UpstreamFuture<'a, CallerUsage> {
        Box::pin(async move {
            let totals = self.caller.totals().await.map_err(host)?;
            Ok(CallerUsage {
                input_tokens: totals.input_tokens,
                output_tokens: totals.output_tokens,
                cost: totals.cost,
                windows: Vec::new(),
            })
        })
    }

    /// The gateway does not report limits of its own as vendor windows.
    fn window_usage<'a>(&'a self) -> UpstreamFuture<'a, CallerUsage> {
        Box::pin(async { Ok(CallerUsage::default()) })
    }

    fn find_binding<'a>(
        &'a self,
        kind: &'a str,
        upstream_id: &'a str,
    ) -> UpstreamFuture<'a, Option<ResourceBindingRecord>> {
        Box::pin(async move {
            let bindings = self.caller.bindings(kind).await.map_err(host)?;
            Ok(bindings
                .into_iter()
                .find(|binding| binding.upstream_id == upstream_id)
                .map(|binding| record(kind, binding)))
        })
    }

    fn list_bindings<'a>(
        &'a self,
        kind: &'a str,
    ) -> UpstreamFuture<'a, Vec<ResourceBindingRecord>> {
        Box::pin(async move {
            let bindings = self.caller.bindings(kind).await.map_err(host)?;
            Ok(bindings.into_iter().map(|b| record(kind, b)).collect())
        })
    }

    fn save_binding<'a>(&'a self, record: ResourceBindingRecord) -> UpstreamFuture<'a, ()> {
        Box::pin(async move {
            let binding = Binding {
                upstream_id: record.upstream_id,
                credential_id: record.credential_id,
                summary: record.summary,
            };
            self.caller.bind(&record.kind, binding).await.map_err(host)
        })
    }

    fn delete_binding<'a>(&'a self, kind: &'a str, upstream_id: &'a str) -> UpstreamFuture<'a, ()> {
        Box::pin(async move { self.caller.unbind(kind, upstream_id).await.map_err(host) })
    }
}
