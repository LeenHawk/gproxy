//! Listing. OpenAI continues after a file ID, Claude and Gemini after an opaque
//! token. Clients of the latter receive the last file ID as their token.
use super::{Result, collection, metadata::Stored, request};
use crate::{
    Applied, Context, Reply,
    family::{collect, error, json_response, parse},
    media::report_unknown,
};
use gpmux_protocol::{
    Dialect::{self, Claude, Gemini, OpenAi},
    Operation,
    claude::files as c,
    gemini::files as g,
    openai::files as o,
    transport::{Body, Request},
};
use http::Method;

/// Bounds the search for the file that a client continues after.
const PAGES: usize = 100;

#[derive(Default)]
struct Query {
    limit: Option<i64>,
    /// The page token of the target.
    token: Option<String>,
    /// Continue after this file.
    after: Option<String>,
}

struct Page {
    files: Vec<Stored>,
    /// Where the next page starts, a file ID for OpenAI.
    next: Option<String>,
}

pub(crate) async fn list<C: Context>(
    cx: &mut C,
    source: Operation,
    target: Operation,
    input: Request,
) -> std::result::Result<(Request, Reply), C::Error> {
    let turn = cx.turn();
    let dialect = target.dialect();
    let raw = input.query.as_deref().unwrap_or_default();
    let mut query = decode(source.dialect(), raw, &turn.applied)?;
    let max = match dialect {
        OpenAi => 10_000,
        Claude => 1_000,
        _ => 100,
    };
    if query.limit.is_some_and(|limit| limit > max) {
        query.limit = Some(max);
        let reason = "the target returns shorter pages";
        turn.applied.loss("limit", reason);
    }
    // Only OpenAI can start after a file. Elsewhere find the page that has it.
    let mut after = None;
    if dialect == OpenAi {
        query.after = query.after.or(query.token.take());
    } else if let Some(id) = query.after.take() {
        let mut token = None;
        for _ in 0..PAGES {
            let request = encode(dialect, Some(max), token.as_deref(), None);
            let response = cx
                .exchange(crate::Step::Lookup("find_file"), target, request)
                .await?;
            if !response.status.is_success() {
                return Err(error("after", "the upstream did not list its files").into());
            }
            let page = Page::parse(dialect, &response.body, &Applied::default())?;
            let found = page.files.iter().position(|file| file.id == id);
            query.token = token;
            match (found, page.next) {
                (Some(at), Some(next)) if at + 1 == page.files.len() => {
                    query.token = Some(next);
                    after = Some(None);
                }
                (Some(_), _) => after = Some(Some(id.clone())),
                (None, Some(next)) => {
                    token = Some(next);
                    continue;
                }
                (None, None) => {}
            }
            break;
        }
        if after.is_none() {
            return Err(error("after", "no file has this ID").into());
        }
    }
    let after = after.flatten();
    // The page has to be the one in which the file was found.
    let limit = if after.is_some() {
        Some(max)
    } else {
        query.limit
    };
    let request = encode(
        dialect,
        limit,
        query.token.as_deref(),
        query.after.as_deref(),
    );
    let reply = Reply::new(source, move |response| async move {
        let response = collect(response, turn.limit).await?;
        let report = &turn.applied;
        let mut page = Page::parse(dialect, &response.body, report)?;
        if let Some(id) = after {
            // Deleted since it was found, its place in the list is lost.
            let at = page.files.iter().position(|file| file.id == id);
            let at = at.ok_or_else(|| error("after", "no file has this ID"))?;
            page.files.drain(..=at);
        }
        let limit = query.limit.and_then(|limit| usize::try_from(limit).ok());
        let cut = limit.is_some_and(|limit| page.files.len() > limit);
        page.files.truncate(limit.unwrap_or(usize::MAX));
        let more = cut || page.next.is_some();
        let next = page.next.filter(|_| !cut);
        let first = page.files.first().map(|file| file.id.clone());
        let last = page.files.last().map(|file| file.id.clone());
        let files = page.files.into_iter();
        match source.dialect() {
            Claude => {
                let data = files.map(|file| file.claude(report));
                let body = c::ListFilesResponseBody {
                    data: data.collect::<Result<_>>()?,
                    next_page: Some(next),
                    // Clients of the earlier beta continue after the last ID.
                    has_more: Some(more),
                    first_id: first,
                    last_id: last,
                    ..
                };
                json_response(response, &body)
            }
            Gemini => {
                let files = files.map(|file| file.gemini(report));
                let body = g::ListFilesResponseBody {
                    files: Some(Some(files.collect::<Result<_>>()?)),
                    next_page_token: next.map(Some),
                    ..
                };
                json_response(response, &body)
            }
            _ => {
                let data = files.map(|file| file.openai(report));
                let body = o::ListFilesResponseBody {
                    object: "list".into(),
                    data: data.collect::<Result<_>>()?,
                    has_more: more,
                    first_id: first.unwrap_or_default(),
                    last_id: last.unwrap_or_default(),
                    ..
                };
                json_response(response, &body)
            }
        }
    });
    Ok((request, reply))
}

impl Page {
    fn parse(dialect: Dialect, body: &Body, report: &Applied) -> Result<Self> {
        match dialect {
            Claude => {
                let page: c::ListFilesResponseBody = parse(body)?;
                report_unknown(&page.rest, report);
                let files = page.data.into_iter();
                let files = files.map(|file| Stored::from_claude(file, report));
                Ok(Self {
                    files: files.collect::<Result<_>>()?,
                    next: page.next_page.flatten(),
                })
            }
            Gemini => {
                let page: g::ListFilesResponseBody = parse(body)?;
                report_unknown(&page.rest, report);
                let files = page.files.flatten().unwrap_or_default().into_iter();
                let files = files.map(|file| Stored::from_gemini(file, report));
                let next = page.next_page_token.flatten();
                Ok(Self {
                    files: files.collect::<Result<_>>()?,
                    next: next.filter(|token| !token.is_empty()),
                })
            }
            _ => {
                let page: o::ListFilesResponseBody = parse(body)?;
                report_unknown(&page.rest, report);
                let next = page.data.last().map(|file| file.id.clone());
                let files = page.data.into_iter();
                Ok(Self {
                    files: files
                        .map(|file| Stored::from_openai(file, report))
                        .collect(),
                    next: next.filter(|_| page.has_more),
                })
            }
        }
    }
}

/// A filter that the target lacks fails, because dropping it would return
/// files the client excluded.
fn decode(dialect: Dialect, raw: &str, report: &Applied) -> Result<Query> {
    let unsupported = |name: &str| error(name, "the target cannot filter or sort its files");
    let mut query = Query::default();
    for (name, value) in form_urlencoded::parse(raw.as_bytes()) {
        let value = value.into_owned();
        match (dialect, &*name) {
            (OpenAi | Claude, "limit") | (Gemini, "pageSize" | "page_size") => {
                let limit = value.parse();
                query.limit = Some(limit.map_err(|_| error(&name, "expected an integer"))?);
            }
            (OpenAi, "after") | (Claude, "after_id") => query.after = Some(value),
            (Claude, "page") | (Gemini, "pageToken" | "page_token") => query.token = Some(value),
            (OpenAi, "purpose") if value == "user_data" => {}
            (OpenAi, "order") if value == "desc" => {
                report.loss("order", "the target determines the order");
            }
            (OpenAi, "purpose" | "order")
            | (Claude, "before_id" | "scope_id" | "ids" | "ids[]") => {
                return Err(unsupported(&name));
            }
            (Gemini, "key" | "alt" | "$alt" | "prettyPrint") => {}
            _ => report.unknown(&name),
        }
    }
    Ok(query)
}

fn encode(
    dialect: Dialect,
    limit: Option<i64>,
    token: Option<&str>,
    after: Option<&str>,
) -> Request {
    let (size, page) = if dialect == Gemini {
        ("pageSize", "pageToken")
    } else {
        ("limit", "page")
    };
    let mut query = form_urlencoded::Serializer::new(String::new());
    if let Some(limit) = limit {
        query.append_pair(size, &limit.to_string());
    }
    if let Some(token) = token {
        query.append_pair(page, token);
    }
    if let Some(after) = after {
        query.append_pair("after", after);
    }
    let query = query.finish();
    let mut request = request(dialect, Method::GET, collection(dialect).into());
    request.query = Some(query).filter(|query| !query.is_empty());
    request
}
