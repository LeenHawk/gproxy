//! Answer ListModels and GetModel from the active configuration. The list spans
//! every provider and does not depend on scheduling or upstream availability.
//! Only a provider with its own route for the operation is asked instead.
use super::{Runtime, records::json};
use crate::{
    Error, Route,
    api::invalid,
    billing::policy::{Caller, Candidate},
    engine::routing::Provider,
    protocol::{
        Dialect, Operation, OperationKind, claude::models as c, gemini::models as g,
        openai::models as o,
    },
    transport::{Request, Response},
};
use http::StatusCode;
use std::collections::BTreeSet;

const OWNER: &str = "gpmux";
/// The largest page of Claude and Gemini.
const PAGE: usize = 1000;
const OPENAI_PAGE: usize = 10_000;

pub(super) fn answers(kind: OperationKind) -> bool {
    matches!(kind, OperationKind::ListModels | OperationKind::GetModel)
}

/// None if a provider's own route serves this caller. The request names no
/// model for a list, so permissions are checked for each listed model instead
/// of the request as a whole.
pub(super) fn reply(
    rt: &Runtime,
    caller: &Caller<'_>,
    route: &Route,
    request: &Request,
) -> Result<Option<Response>, Error> {
    let operation = route.operation;
    let dialect = operation.dialect();
    let providers: Vec<_> = rt
        .router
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
        return match dialect {
            Dialect::Claude => json(StatusCode::OK, &claude(name)),
            Dialect::Gemini => json(StatusCode::OK, &gemini(name)),
            _ => json(StatusCode::OK, &openai(name)),
        }
        .map(Some);
    }

    let page = Page::read(dialect, request.query.as_deref())?;
    let names: BTreeSet<&str> = providers
        .iter()
        .flat_map(|provider| provider.models.keys().map(String::as_str))
        .collect();
    let mut names: Vec<_> = names
        .into_iter()
        .filter(|name| page.active && visible(rt, caller, operation, &providers, name))
        .collect();
    if page.descending {
        names.reverse();
    }
    let (names, more) = page.cut(&names)?;
    let first = names.first().map(|name| (*name).to_owned());
    let last = names.last().map(|name| (*name).to_owned());
    match dialect {
        Dialect::Claude => json(
            StatusCode::OK,
            &c::ListModelsResponseBody {
                data: names.iter().map(|name| claude(name)).collect(),
                first_id: first,
                has_more: more,
                last_id: last,
                ..
            },
        ),
        Dialect::Gemini => json(
            StatusCode::OK,
            &g::ListModelsResponseBody {
                models: Some(names.iter().map(|name| gemini(name)).collect()),
                next_page_token: last.filter(|_| more),
                ..
            },
        ),
        _ => json(
            StatusCode::OK,
            &o::ListModelsResponseBody {
                data: names.iter().map(|name| openai(name)).collect(),
                object: o::ListObject::List,
                // Codex requires this field and keeps its bundled catalog if
                // the list is empty.
                models: page.codex.then(Vec::new),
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

fn openai(name: &str) -> o::Model {
    o::Model {
        id: name.to_owned(),
        created: Some(0),
        object: Some(o::ModelObject::Model),
        owned_by: Some(OWNER.to_owned()),
        ..
    }
}

fn claude(name: &str) -> c::ModelInfo {
    c::ModelInfo {
        id: name.to_owned(),
        allowed_fallback_models: None,
        capabilities: None,
        // The epoch stands for an unknown date.
        created_at: "1970-01-01T00:00:00Z".to_owned(),
        display_name: name.to_owned(),
        max_input_tokens: None,
        max_tokens: None,
        type_: c::ModelType::Model,
        ..
    }
}

fn gemini(name: &str) -> g::Model {
    g::Model {
        name: format!("models/{name}"),
        base_model_id: name.to_owned(),
        version: String::new(),
        display_name: Some(name.to_owned()),
        ..
    }
}
