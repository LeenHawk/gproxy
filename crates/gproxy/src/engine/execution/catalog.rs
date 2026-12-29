//! Answer ListModels and GetModel from the active configuration. The list spans
//! every provider and does not depend on scheduling or upstream availability.
//! Only a provider with its own route for the operation is asked instead.
mod facts;

use super::{Runtime, Session, records::json};
use crate::{
    Error, Route,
    api::invalid,
    billing::policy::{Caller, Candidate},
    engine::routing::Provider,
    protocol::{
        Dialect, Operation, OperationKind, claude::models as c, gemini::models as g,
        openai::models as o,
    },
    transport::Response,
};
use facts::Known;
use http::StatusCode;
use std::collections::BTreeMap;

/// The largest page of Claude and Gemini.
const PAGE: usize = 1000;
const OPENAI_PAGE: usize = 10_000;

pub(super) fn answers(kind: OperationKind) -> bool {
    matches!(kind, OperationKind::ListModels | OperationKind::GetModel)
}

/// None if a provider's own route serves this caller. The request names no
/// model for a list, so permissions are checked for each listed model instead
/// of the request as a whole.
pub(super) async fn reply(
    session: &Session,
    caller: &Caller<'_>,
    route: &Route,
    query: Option<&str>,
) -> Result<Option<Response>, Error> {
    let rt = &*session.runtime;
    let short = |product| match &session.mount {
        Some(mount) => mount.short(product),
        None => product,
    };
    let operation = route.operation;
    let dialect = operation.dialect();
    let providers: Vec<_> = session
        .providers()
        .filter(|provider| serves(rt, provider, operation))
        .collect();
    if providers
        .iter()
        .any(|provider| routed(rt, caller, provider, route))
    {
        return Ok(None);
    }
    if operation.kind() == OperationKind::GetModel {
        // An unknown model and a hidden one are indistinguishable.
        let name = route
            .model
            .as_deref()
            .filter(|name| visible(rt, caller, operation, &providers, name))
            .ok_or(Error::Resource(crate::resource::Error::NotFound))?;
        let known = Known::load(rt, &providers).await?;
        let facts = known.of(&providers, name);
        let name = short(name);
        return match dialect {
            Dialect::Claude => json(StatusCode::OK, &facts::claude(name, facts)),
            Dialect::Gemini => json(StatusCode::OK, &facts::gemini(name, facts)),
            _ => json(StatusCode::OK, &facts::openai(name, facts)),
        }
        .map(Some);
    }

    let page = Page::read(dialect, query)?;
    // A full name replaces the bare one that it hides on a mount.
    let mut products = BTreeMap::new();
    for product in providers.iter().flat_map(|provider| provider.models.keys()) {
        let name = short(product);
        if name != product || !products.contains_key(name) {
            products.insert(name, product.as_str());
        }
    }
    let mut names: Vec<_> = products
        .iter()
        .filter(|(_, product)| page.active && visible(rt, caller, operation, &providers, product))
        .map(|(name, _)| *name)
        .collect();
    if page.descending {
        names.reverse();
    }
    let (names, more) = page.cut(&names)?;
    let first = names.first().map(|name| (*name).to_owned());
    let last = names.last().map(|name| (*name).to_owned());
    let known = Known::load(rt, &providers).await?;
    let known = |name: &str| known.of(&providers, products[name]);
    match dialect {
        Dialect::Claude => json(
            StatusCode::OK,
            &c::ListModelsResponseBody {
                data: names
                    .iter()
                    .map(|name| facts::claude(name, known(name)))
                    .collect(),
                first_id: first,
                has_more: more,
                last_id: last,
                ..
            },
        ),
        Dialect::Gemini => json(
            StatusCode::OK,
            &g::ListModelsResponseBody {
                models: Some(
                    names
                        .iter()
                        .map(|name| facts::gemini(name, known(name)))
                        .collect(),
                ),
                next_page_token: last.filter(|_| more),
                ..
            },
        ),
        _ => json(
            StatusCode::OK,
            &o::ListModelsResponseBody {
                data: names
                    .iter()
                    .map(|name| facts::openai(name, known(name)))
                    .collect(),
                object: o::ListObject::List,
                models: page
                    .codex
                    .then(|| facts::codex(names.iter().map(|name| (*name, known(name))))),
                first_id: page.paged.then_some(first),
                has_more: page.paged.then_some(more),
                last_id: page.paged.then_some(last),
                ..
            },
        ),
    }
    .map(Some)
}

/// Whether the provider contributes its models to this operation.
fn serves(rt: &Runtime, provider: &Provider, operation: Operation) -> bool {
    rt.routes
        .get(&provider.id)
        .is_some_and(|table| !table.disabled(operation))
}

/// Whether planning would find this provider's own route for the caller.
fn routed(rt: &Runtime, caller: &Caller<'_>, provider: &Provider, route: &Route) -> bool {
    let operation = route.operation;
    let product = route.model.as_deref();
    let Some(table) = rt.routes.get(&provider.id) else {
        return false;
    };
    let reaches = |model: Option<&str>| {
        let candidate = Candidate {
            provider: &provider.id,
            channel: &provider.channel,
            upstream_model: model,
        };
        table.routed(operation, model)
            && caller
                .request(operation.kind().as_str(), product)
                .is_ok_and(|request| request.authorize(candidate).is_ok())
    };
    let reached = match product {
        Some(name) => provider.natives(name).any(|model| reaches(Some(model))),
        None => reaches(None),
    };
    reached && credentials(rt, provider).any(|id| caller.can_use_credential(id))
}

/// Limits and failures are temporary and do not change the list.
fn credentials<'a>(rt: &'a Runtime, provider: &'a Provider) -> impl Iterator<Item = &'a str> {
    provider
        .credentials
        .iter()
        .map(|credential| credential.id.as_str())
        .filter(move |id| !rt.accounting.credential_policy(id).disabled)
}

fn visible(
    rt: &Runtime,
    caller: &Caller<'_>,
    operation: Operation,
    providers: &[&Provider],
    product: &str,
) -> bool {
    let candidates: Vec<_> = providers
        .iter()
        .flat_map(|provider| {
            let natives = provider.natives(product);
            natives.map(move |model| (provider, model))
        })
        .flat_map(|(provider, model)| {
            let candidate = Candidate {
                provider: &provider.id,
                channel: &provider.channel,
                upstream_model: Some(model),
            };
            credentials(rt, provider).map(move |id| (candidate, id))
        })
        .collect();
    caller.can_call(operation.kind().as_str(), product, &candidates)
}

/// The part of the list a client asked for. Without a limit it gets all of it.
struct Page {
    /// The parameter's name and the model before the page.
    after: Option<(String, String)>,
    before: Option<String>,
    limit: Option<usize>,
    descending: bool,
    paged: bool,
    codex: bool,
    active: bool,
}

impl Page {
    fn read(dialect: Dialect, query: Option<&str>) -> Result<Self, Error> {
        let openai = !matches!(dialect, Dialect::Claude | Dialect::Gemini);
        let mut page = Self {
            after: None,
            before: None,
            limit: None,
            // OpenAI lists the newest first and orders ties by ID the same way.
            descending: openai,
            paged: false,
            codex: false,
            active: true,
        };
        let mut lifecycle = None;
        for (name, value) in form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
            match (dialect, name.as_ref()) {
                (Dialect::Claude, "after_id") | (Dialect::Gemini, "pageToken" | "page_token") => {
                    page.after = cursor(&value).map(|id| (name.into_owned(), id));
                }
                (Dialect::Claude, "before_id") => page.before = cursor(&value),
                (Dialect::Claude, "limit") => page.limit = Some(size(&name, &value, PAGE)?),
                // Every configured model is in use.
                (Dialect::Claude, "lifecycle[]" | "lifecycle") => {
                    *lifecycle.get_or_insert(false) |= value == "active";
                }
                (Dialect::Gemini, "pageSize" | "page_size") => {
                    let limit: usize = value
                        .parse()
                        .map_err(|_| invalid(&name, "expected a page size"))?;
                    page.limit = Some(limit.min(PAGE)).filter(|limit| *limit > 0);
                }
                (_, "after") if openai => {
                    page.paged = true;
                    page.after = cursor(&value).map(|id| (name.into_owned(), id));
                }
                (_, "limit") if openai => {
                    page.paged = true;
                    page.limit = Some(size(&name, &value, OPENAI_PAGE)?);
                }
                (_, "order") if openai => {
                    page.paged = true;
                    page.descending = match value.as_ref() {
                        "asc" => false,
                        "desc" => true,
                        _ => return Err(invalid("order", "expected asc or desc")),
                    };
                }
                (_, "client_version") if openai => page.codex = true,
                _ => {}
            }
        }
        page.active = lifecycle.unwrap_or(true);
        Ok(page)
    }

    /// The names on this page, and whether more follow in its direction.
    fn cut<'n, 'm>(&self, names: &'n [&'m str]) -> Result<(&'n [&'m str], bool), Error> {
        let find = |field: &str, id: &str| {
            names
                .iter()
                .position(|name| *name == id)
                .ok_or_else(|| invalid(field, "no such model in the list"))
        };
        let limit = self.limit.unwrap_or(names.len());
        if let Some(id) = &self.before {
            if self.after.is_some() {
                return Err(invalid("before_id", "cannot be combined with after_id"));
            }
            let end = find("before_id", id)?;
            let start = end.saturating_sub(limit);
            return Ok((&names[start..end], start > 0));
        }
        let start = match &self.after {
            Some((field, id)) => find(field, id)? + 1,
            None => 0,
        };
        let end = names.len().min(start + limit);
        Ok((&names[start..end], end < names.len()))
    }
}

fn cursor(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_owned())
}

fn size(field: &str, value: &str, max: usize) -> Result<usize, Error> {
    value
        .parse()
        .ok()
        .filter(|limit| (1..=max).contains(limit))
        .ok_or_else(|| invalid(field, &format!("expected a number from 1 to {max}")))
}
