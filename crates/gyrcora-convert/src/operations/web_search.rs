//! The Codex search endpoint, served by a model with hosted search and page tools.
//! Commands stay in their native form, because only the model can resolve references
//! to earlier results in the supplied context.
use super::{
    Result,
    generate::{self, Answer, reasoning, task},
    unknown,
};
use crate::{
    Reply,
    family::{json_response, parse},
    state::Turn,
};
use gyrcora_ir::generation::{Execution, Field, Tool, ToolKind};
use gyrcora_protocol::{Dialect, Operation, openai::web_search as w, transport::Request};
use serde_json::{Value, json};

const TASK: &str = "Execute the web commands in the message with the available search and page \
tools. `input` is earlier context for resolving page and result references. `search_query` \
searches the web. `literature_search_query` searches for scientific papers, prefer primary \
sources. `open` reads the referenced page, near `lineno` if given. `find` locates the pattern \
in that page. `click` follows the given link of the page. Use the other commands only as far \
as the tools support them. Respect the domains and recency of a query, the settings and the \
requested response length. Skip commands and references that cannot be resolved, and say so. \
Never invent page contents, link IDs or results, and do not answer from memory. Return the \
findings with the URL of every source, which later commands use as its reference.";

pub(super) fn prepare(
    source: Operation,
    target: Operation,
    request: Request,
    turn: Turn,
) -> Result<(Request, Reply)> {
    let body: w::WebSearchRequestBody = parse(&request.body)?;
    unknown(&body.rest, &turn.applied);
    let data = json!({
        "commands": body.commands,
        "settings": body.settings,
        "input": body.input,
    });
    let tools = tools(target.dialect(), body.commands, body.settings, &turn);
    let mut input = task(body.model, TASK, data.to_string());
    input.reasoning = reasoning(body.reasoning, &turn);
    input.tools = Field::Value(tools);
    input.sampling.max_output_tokens = body.max_output_tokens.map_or(Field::Absent, Field::Value);
    let native = generate::request(target, input, &turn)?;
    let reply = Reply::new(source, move |response| async move {
        let mut answer = generate::answer(target, response, &turn).await?;
        if answer.cut {
            turn.applied
                .loss("output", "the findings end at the output limit");
        }
        let results = results(&mut answer);
        let body = w::WebSearchResponseBody {
            output: answer.text,
            results,
            ..
        };
        json_response(generate::reopen(answer.envelope), &body)
    });
    Ok((native, reply))
}

fn tools(
    target: Dialect,
    commands: Option<w::SearchCommands>,
    settings: Option<w::SearchSettings>,
    turn: &Turn,
) -> Vec<Tool> {
    let report = &turn.applied;
    let (mut allowed, mut blocked, mut size) = (Vec::new(), Vec::new(), None);
    if let Some(settings) = settings {
        size = settings.search_context_size.map(|size| match size {
            w::SearchContextSize::Low => "low".to_owned(),
            w::SearchContextSize::Medium => "medium".to_owned(),
            w::SearchContextSize::High => "high".to_owned(),
        });
        if let Some(filters) = settings.filters {
            allowed = filters.allowed_domains.unwrap_or_default();
            blocked = filters.blocked_domains.unwrap_or_default();
        }
        if settings.user_location.is_some()
            || settings.external_web_access.is_some()
            || settings.image_settings.is_some()
            || settings.allowed_callers.is_some()
        {
            report.loss("settings", "only the prompt states these settings");
        }
    }
    // Claude takes one of the two lists.
    let (allows, blocks) = match target {
        Dialect::Claude => (true, allowed.is_empty()),
        Dialect::Gemini => (false, false),
        _ => (true, false),
    };
    let unenforced = (!allows && !allowed.is_empty()) || (!blocks && !blocked.is_empty());
    if unenforced {
        report.loss("settings.filters", "only the prompt restricts the domains");
    }
    allowed.retain(|_| allows);
    blocked.retain(|_| blocks);

    let mut reads = false;
    if let Some(commands) = commands {
        reads = commands.open.is_some() || commands.click.is_some() || commands.find.is_some();
        if commands.image_query.is_some()
            || commands.screenshot.is_some()
            || commands.finance.is_some()
            || commands.weather.is_some()
            || commands.sports.is_some()
            || commands.time.is_some()
        {
            report.loss(
                "commands",
                "answered by web search instead of its own source",
            );
        }
    }
    let hosted = |name: &str, kind| Tool {
        name: name.into(),
        description: None,
        kind,
        execution: Execution::Server,
        cache_control: None,
        defer_loading: None,
    };
    // The search tool of OpenAI opens pages itself.
    let fetch = (reads && target != Dialect::OpenAiResponses).then(|| {
        hosted(
            "web_fetch",
            ToolKind::WebFetch {
                max_uses: None,
                allowed_domains: allowed.clone(),
            },
        )
    });
    let search = ToolKind::WebSearch {
        allowed_domains: allowed,
        blocked_domains: blocked,
        context_size: size,
        max_uses: None,
        location: None,
    };
    [hosted("web_search", search)]
        .into_iter()
        .chain(fetch)
        .collect()
}

/// Codex shows the results to the user, while the model only reads the text. A source
/// that the text does not name is appended to it.
fn results(answer: &mut Answer) -> Option<Option<Vec<Value>>> {
    let missing: Vec<_> = answer
        .links
        .iter()
        .filter(|link| !answer.text.contains(&link.url))
        .map(|link| match link.title.as_str() {
            "" => format!("- {}", link.url),
            title => format!("- {title}: {}", link.url),
        })
        .collect();
    if !missing.is_empty() {
        answer.text.push_str("\n\nSources:\n");
        answer.text.push_str(&missing.join("\n"));
    }
    let results = answer.links.iter().map(|link| {
        json!({
            "type": "text_result",
            "ref_id": link.url,
            "url": link.url,
            "title": link.title,
        })
    });
    let results: Vec<_> = results.collect();
    (!results.is_empty()).then_some(Some(results))
}
