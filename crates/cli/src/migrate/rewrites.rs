//! Rewrite rules. v4 edited the text of a message, v5 edits single fields. A rule is carried over if its edits and all of its filters can
//! be expressed. Without a filter it would reach requests it was not meant for.
use super::{
    document::{Data, glob, matches_all},
    operations,
    report::Report,
    source::RewriteRule,
};
use gpmux::{
    billing::policy::{Group, ModelMember, UpstreamMember},
    config::{Document, RewriteGroup, RuleSet, RuleSetBinding},
    expression::Expression,
    protocol::operation::{DuplexOperation, openai::ResponsesWebSocket},
    rewrite::{Action, Edit, Rule, Rules, Target},
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

const SETS: &str = "rewrite_rule_sets";
const RULES: &str = "rewrite_rules";
const BINDINGS: &str = "provider_rewrite_rule_sets";

type Result<T> = std::result::Result<T, &'static str>;
/// How a converted rule differs from the original.
type Notes = BTreeSet<&'static str>;

const PARENT: &str =
    "it leaves replies alone where the object around the field is missing, v4 created it";
const PATCH: &str = "v4 refused messages that the patch did not fit, v5 lets them pass";
const ERRORS: &str = "it also edits error replies, v4 left them alone";
const EVENTS: &str = "it edits stream events only, v4 also applied it to whole bodies";
const SOCKETS: &str = "it also applies to Responses over WebSocket";
const NAMES: &str = "it also renames tools where Responses has them, v4 changed the request only";
const SCALAR: &str = "its filter only finds a field that holds text, a number, a flag or null";
const FIXED: &str = "its model filter is now a fixed list of the present models";
const PRESENT: &str = "its model filter covers the present providers only";

/// Every upstream credential replaces these after the rewrites.
const CREDENTIALS: [&str; 8] = [
    "authorization",
    "x-api-key",
    "api-key",
    "x-goog-api-key",
    "cookie",
    "proxy-authorization",
    "openai-organization",
    "openai-project",
];

/// Where the OpenCode preset of v4 renamed tools. It knew Claude messages only, so
/// an upstream that speaks Responses got the new names and never gave the old back.
const PRESET_REQUEST: &str = r#"["tools.*.name","tool_choice.name","messages.*.content.*.name","messages.*.content.*.tool_name","messages.*.content.*.content.*.tool_name"]"#;
const PRESET_RESPONSE: &str = r#"["content.*.name","content.*.tool_name","message.content.*.name","message.content.*.tool_name","content_block.name","content_block.tool_name"]"#;
/// The same places in Responses, with the event if the path alone is ambiguous.
const RESPONSES_REQUEST: [(&str, Option<&str>); 1] = [("input.*.name", None)];
const RESPONSES_RESPONSE: [(&str, Option<&str>); 4] = [
    ("output.*.name", None),
    ("response.output.*.name", None),
    ("item.name", None),
    ("name", Some("response.function_call_arguments.done")),
];
const RESPONSES_CHANNELS: [&str; 2] = ["codex", "openai"];

pub fn convert(data: &Data, document: &mut Document, report: &mut Report) {
    let names = data
        .providers
        .iter()
        .map(|p| (p.id.clone(), p.name.clone()));
    let mut models = Models {
        providers: names.collect(),
        ..Default::default()
    };
    for set in &data.rewrite_rule_sets {
        let mut groups: Vec<RewriteGroup> = Vec::new();
        let mut last = None;
        let responses = data.provider_rule_sets.iter().any(|binding| {
            binding.rule_set_id == set.id
                && document.providers.iter().any(|provider| {
                    provider.id == binding.provider_id
                        && RESPONSES_CHANNELS.contains(&provider.channel.as_str())
                })
        });
        for row in data
            .rewrite_rules
            .iter()
            .filter(|r| r.rule_set_id == set.id)
        {
            if !row.enabled {
                report.skipped(RULES, "disabled in v4");
                continue;
            }
            let owner = format!("rewrite rule {} of set {}", row.id, set.name);
            let mut notes = Notes::new();
            let number = report.table(RULES).migrated + 1;
            match rules(row, number, responses, &mut models, document, &mut notes) {
                Ok(rules) => {
                    // Neighbours that edit the same places for the same requests belong together.
                    let kind = Some((
                        &row.phase,
                        &row.target,
                        &row.target_name,
                        &row.paths,
                        &row.filter_header_pattern,
                    ));
                    if kind != last || row.action == "json_patch" {
                        groups.push(RewriteGroup {
                            name: title(row),
                            rewrites: Vec::new(),
                        });
                        last = kind;
                    }
                    let names = &mut groups.last_mut().expect("just added").rewrites;
                    for rule in rules {
                        let (Rule::Request { name, .. } | Rule::Response { name, .. }) = &rule;
                        names.push(name.clone());
                        document.rewrites.push(rule);
                    }
                    report.migrated(RULES);
                    for note in notes {
                        report.warn(format!("{owner}, now v4_rule_{number}: {note}"));
                    }
                }
                // Values may be secrets and stay out of the report.
                Err(reason) => {
                    report.skipped(RULES, "cannot be expressed in v5");
                    report.warn(format!("{owner}: left out, {reason}"));
                }
            }
        }
        let name = Some(set.name.trim()).filter(|name| !name.is_empty());
        document.rule_sets.push(RuleSet {
            id: set.id.clone(),
            name: name.unwrap_or(&set.id).to_owned(),
            enabled: set.enabled,
            groups,
        });
        report.migrated(SETS);
    }
    let known = |id: &str| data.rewrite_rule_sets.iter().any(|set| set.id == id);
    for _ in data.rewrite_rules.iter().filter(|r| !known(&r.rule_set_id)) {
        report.skipped(RULES, "its set does not exist");
    }
    for row in &data.provider_rule_sets {
        let provider = data.providers.iter().any(|p| p.id == row.provider_id);
        if !provider || !known(&row.rule_set_id) {
            report.skipped(BINDINGS, "its provider or set does not exist");
            continue;
        }
        let bindings = document
            .provider_rule_sets
            .entry(row.provider_id.clone())
            .or_default();
        if bindings.iter().any(|b| b.rule_set == row.rule_set_id) {
            report.skipped(BINDINGS, "listed twice");
            continue;
        }
        bindings.push(RuleSetBinding {
            rule_set: row.rule_set_id.clone(),
            enabled: row.enabled,
        });
        report.migrated(BINDINGS);
    }
}

fn rules(
    row: &RewriteRule,
    number: u64,
    responses: bool,
    models: &mut Models,
    document: &mut Document,
    notes: &mut Notes,
) -> Result<Vec<Rule>> {
    let phases: &[bool] = match row.phase.as_str() {
        "request" => &[true],
        "response" => &[false],
        "both" => &[true, false],
        _ => return Err("its phase is unknown"),
    };
    let mut edits = edits(row, notes)?;
    if responses {
        let names = preset_names(row)?;
        if !names.is_empty() {
            notes.insert(NAMES);
        }
        edits.extend(names);
    }
    let edits = joined(row, edits);
    // The first edit decides for the others, which would no longer see what it saw.
    let leads = matches!(edits.first(), Some((_, Action::Insert(_))));
    if row.filter_header.as_deref().is_some_and(|f| f != "null") {
        return Err("structured header filters require manual conversion");
    }
    let mut shared = Vec::new();
    if let Some(pattern) = &row.filter_header_pattern {
        shared.push(header_filter(pattern)?);
    }
    if let Some(filter) = json::<Vec<OperationKey>>(&row.filter_operation_keys)? {
        shared.push(operation_filter(&filter, notes)?);
    }
    let body = json::<Value>(&row.filter_body)?;
    if let Some(pattern) = &row.filter_model_pattern {
        shared.extend(models.filter(pattern, document, notes)?);
    }

    let total = phases.len() * edits.len();
    let mut rules = Vec::new();
    for &request in phases {
        let mut conditions = shared.clone();
        if let Some(filter) = &body {
            conditions.push(body_filter(filter, request, &edits, notes)?);
        }
        let when = match conditions.is_empty() {
            true => None,
            false => Some(
                Expression::parse(&conditions.join(" && "))
                    .map_err(|_| "its filters do not fit into one condition")?,
            ),
        };
        if !request && row.target == "body" {
            notes.insert(ERRORS);
        }
        let first = rules.len() + 1;
        for (index, (targets, action)) in edits.iter().enumerate() {
            let numbered = |number_in_rule| match total {
                1 => format!("v4_rule_{number}"),
                _ => format!("v4_rule_{number}_{number_in_rule}"),
            };
            let name = numbered(first + index);
            let previous = || numbered(first + index - 1);
            let moved = index > 0
                && matches!(action, Action::Remove)
                && matches!(edits[index - 1].1, Action::SetFrom(_));
            let after = match (moved, leads && index > 0) {
                (true, _) => Some(previous()),
                (false, true) => Some(numbered(first)),
                (false, false) => None,
            };
            let edit = Edit {
                when: match after {
                    Some(name) => Some(Expression::parse(&format!("changed.{name}"))?),
                    None => when.clone(),
                },
                targets: targets.clone(),
                action: match action {
                    Action::SetFrom(_) => Action::SetFrom(previous()),
                    action => action.clone(),
                },
            };
            rules.push(match request {
                true => Rule::Request {
                    name,
                    request: edit,
                },
                false => Rule::Response {
                    name,
                    response: edit,
                },
            });
        }
    }
    Rules::new(rules.clone()).map_err(|error| error.reason)?;
    Ok(rules)
}

/// The steps of a JSON Patch keep their order. Otherwise one edit covers all of its fields.
fn joined(row: &RewriteRule, edits: Vec<(Target, Action)>) -> Vec<(Vec<Target>, Action)> {
    let mut result: Vec<(Vec<Target>, Action)> = Vec::new();
    for (target, action) in edits {
        match result.iter_mut().find(|(_, other)| *other == action) {
            Some((targets, _)) if row.action != "json_patch" => targets.push(target),
            _ => result.push((vec![target], action)),
        }
    }
    result
}

/// A name for the rules that edit the same places.
fn title(row: &RewriteRule) -> String {
    let paths = json::<Vec<String>>(&row.paths)
        .ok()
        .flatten()
        .unwrap_or_default();
    let known = json::<Value>(&row.paths).ok().flatten();
    match known.map(|paths| paths.to_string()).as_deref() {
        Some(PRESET_REQUEST) => return "Tool names in requests".into(),
        Some(PRESET_RESPONSE) => return "Tool names in responses".into(),
        _ => {}
    }
    match (&row.target_name, paths.first()) {
        _ if row.action == "json_patch" => "JSON Patch".into(),
        (Some(name), _) if row.target != "body" => name.trim().into(),
        (_, Some(path)) => path.split('.').next().unwrap_or_default().into(),
        _ => String::new(),
    }
}

fn json<T: DeserializeOwned>(text: &Option<String>) -> Result<Option<T>> {
    serde_json::from_str(text.as_deref().unwrap_or("null")).map_err(|_| "it is malformed")
}

fn edits(row: &RewriteRule, notes: &mut Notes) -> Result<Vec<(Target, Action)>> {
    let name = row.target_name.as_deref().unwrap_or_default().trim();
    if row.target == "body" {
        let events = match &row.filter_event_pattern {
            None => vec![None],
            Some(pattern) => {
                let names = literals(pattern)
                    .ok_or("its event filter is a regular expression, not a list of names")?;
                notes.insert(EVENTS);
                names.into_iter().map(Some).collect()
            }
        };
        let fields = fields(row, notes)?;
        let target = |path: &String, event: &Option<String>| Target::Json {
            path: path.clone(),
            event: event.clone(),
        };
        return Ok(fields
            .iter()
            .flat_map(|(path, action)| {
                let events = events.iter();
                events.map(move |event| (target(path, event), action.clone()))
            })
            .collect());
    }
    let target = match row.target.as_str() {
        "header" if CREDENTIALS.contains(&name.to_ascii_lowercase().as_str()) => {
            return Err(
                "v5 replaces this header with the provider's credential. Set it in the encrypted \
                 settings of the provider",
            );
        }
        "header" => Target::Header(name.to_ascii_lowercase()),
        "query" => Target::Query(name.to_owned()),
        _ => return Err("its target is unknown"),
    };
    let actions = match row.action.as_str() {
        "replace" => replacements(row)?,
        "header_set" if row.target == "header" => vec![Action::Set(row.replacement.clone().into())],
        "header_merge" => return Err("v5 cannot add to the value of a header"),
        _ => return Err("its action does not fit its target"),
    };
    Ok(actions
        .into_iter()
        .map(|action| (target.clone(), action))
        .collect())
}

/// The edits that the OpenCode preset lacks for Responses.
fn preset_names(row: &RewriteRule) -> Result<Vec<(Target, Action)>> {
    let paths = json::<Value>(&row.paths)?.map(|paths| paths.to_string());
    let places = match (row.phase.as_str(), paths.as_deref()) {
        ("request", Some(PRESET_REQUEST)) => &RESPONSES_REQUEST[..],
        ("response", Some(PRESET_RESPONSE)) => &RESPONSES_RESPONSE[..],
        _ => return Ok(Vec::new()),
    };
    if row.target != "body" || row.action != "replace" {
        return Ok(Vec::new());
    }
    let actions = replacements(row)?;
    Ok(places
        .iter()
        .flat_map(|(path, event)| {
            actions.iter().map(move |action| {
                let target = Target::Json {
                    path: (*path).to_owned(),
                    event: event.map(str::to_owned),
                };
                (target, action.clone())
            })
        })
        .collect())
}

/// The edits of a JSON body, by path.
fn fields(row: &RewriteRule, notes: &mut Notes) -> Result<Vec<(String, Action)>> {
    let value = || {
        serde_json::from_str::<Value>(&row.replacement).map_err(|_| "its value is not valid JSON")
    };
    match row.action.as_str() {
        "system_text" => return Err("v5 rules cannot insert system text"),
        "cache_breakpoint" => return Err("v5 rules cannot place cache breakpoints"),
        "json_patch" => return patch(&row.replacement, notes),
        _ => {}
    }
    let paths: Vec<String> = json(&row.paths)?
        .ok_or("it edits the text of the whole message, v5 edits single fields")?;
    let actions = match row.action.as_str() {
        "replace" => replacements(row)?,
        "set" => {
            if row.phase != "request" && paths.iter().any(|path| path.contains('.')) {
                notes.insert(PARENT);
            }
            vec![Action::Set(value()?)]
        }
        "delete" => vec![Action::Remove],
        "merge" => {
            let Value::Object(fields) = value()? else {
                return Err("its value is not a JSON object");
            };
            if row.phase != "request" {
                notes.insert(PARENT);
            }
            let mut edits = Vec::new();
            for path in &paths {
                leaves(path, &fields, &mut edits)?;
            }
            return Ok(edits);
        }
        _ => return Err("its action is unknown"),
    };
    Ok(paths
        .iter()
        .flat_map(|path| {
            actions
                .iter()
                .map(move |action| (path.clone(), action.clone()))
        })
        .collect())
}

/// Merging an object sets each of its values.
fn leaves(
    path: &str,
    fields: &Map<String, Value>,
    edits: &mut Vec<(String, Action)>,
) -> Result<()> {
    for (key, value) in fields {
        let path = format!("{path}.{}", segment(key)?);
        match value {
            Value::Object(fields) => leaves(&path, fields, edits)?,
            value => edits.push((path, Action::Set(value.clone()))),
        }
    }
    Ok(())
}

fn segment(key: &str) -> Result<&str> {
    if key.is_empty() || key == "*" || key.contains('.') {
        return Err("a v5 path cannot name one of its fields");
    }
    Ok(key)
}

fn patch(text: &str, notes: &mut Notes) -> Result<Vec<(String, Action)>> {
    #[derive(Deserialize)]
    struct Step {
        op: String,
        from: Option<String>,
        path: String,
        value: Option<Value>,
    }
    let steps: Vec<Step> = serde_json::from_str(text)
        .map_err(|_| "its JSON Patch has steps that v5 cannot express")?;
    notes.insert(PATCH);
    let unfit = "its JSON Patch has steps that v5 cannot express";
    let pointer = |text: &str| -> Result<Vec<String>> {
        let keys: Vec<_> = text
            .split('/')
            .skip(1)
            .map(|key| key.replace("~1", "/").replace("~0", "~"))
            .collect();
        for key in &keys {
            segment(key)?;
        }
        Ok(keys)
    };
    let mut edits = Vec::new();
    for step in steps {
        let keys = pointer(&step.path)?;
        let last = keys.last().ok_or(unfit)?;
        let position = last.bytes().all(|b| b.is_ascii_digit());
        let item = position || last == "-";
        let path = keys.join(".");
        match (step.op.as_str(), step.value, step.from) {
            ("add", Some(value), _) if position => edits.push((path, Action::Insert(value))),
            ("add", Some(value), _) if !item => edits.push((path, Action::Set(value))),
            ("replace", Some(value), _) => edits.push((path, Action::Set(value))),
            ("remove", ..) => edits.push((path, Action::Remove)),
            ("move", _, Some(from)) if !item => {
                let from = pointer(&from)?.join(".");
                if from.is_empty() {
                    return Err(unfit);
                }
                edits.push((from.clone(), Action::Capture));
                // The name of the capture is known once the rules are numbered.
                edits.push((path, Action::SetFrom(String::new())));
                edits.push((from, Action::Remove));
            }
            _ => return Err(unfit),
        }
    }
    Ok(edits)
}

/// A pattern that only matches whole texts is a comparison.
fn replacements(row: &RewriteRule) -> Result<Vec<Action>> {
    let texts = literals(&row.pattern).filter(|_| !row.replacement.contains('$'));
    let Some(texts) = texts else {
        return Ok(vec![Action::ReplaceMatch {
            pattern: row.pattern.clone(),
            with: row.replacement.clone(),
        }]);
    };
    Ok(texts
        .into_iter()
        .map(|text| Action::Replace {
            from: text.into(),
            to: row.replacement.clone().into(),
        })
        .collect())
}

/// The texts matched by `^text$` or `^(one|two)$`.
fn literals(pattern: &str) -> Option<Vec<String>> {
    let inner = pattern.strip_prefix('^')?.strip_suffix('$')?;
    let group = inner
        .strip_prefix("(?:")
        .or_else(|| inner.strip_prefix('('))
        .and_then(|inner| inner.strip_suffix(')'));
    match group {
        Some(group) => group.split('|').map(literal).collect(),
        None => Some(vec![literal(inner)?]),
    }
}

fn literal(pattern: &str) -> Option<String> {
    let mut text = String::new();
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        text.push(match c {
            '\\' => chars.next().filter(char::is_ascii_punctuation)?,
            '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$' => {
                return None;
            }
            c => c,
        });
    }
    Some(text)
}

fn quoted(text: &str) -> String {
    Value::from(text).to_string()
}

/// v4 searched every `name: value` line. A pattern that starts with the name
/// of a header is a condition on that header.
fn header_filter(pattern: &str) -> Result<String> {
    let (name, value) = pattern
        .strip_prefix('^')
        .and_then(|pattern| pattern.split_once(": "))
        .filter(|(name, _)| {
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        .ok_or("its header filter does not start with the name of one header")?;
    let name = name.to_ascii_lowercase();
    if CREDENTIALS.contains(&name.as_str()) {
        return Err("v5 conditions cannot read the credentials of a request");
    }
    if value.contains('|') {
        return Err("its header filter has alternatives, which may name other headers");
    }
    Ok(format!(
        "request.headers.{} =~ {}",
        name.replace('-', "_"),
        quoted(&format!("(?i)^{value}"))
    ))
}

/// Comparisons with texts and types joined by `&&`, the part of JMESPath that
/// v5 conditions can say.
fn jmespath(source: &str, side: &str, inserts: Option<&str>) -> Result<String> {
    const OTHER: &str = "its body filter is a JMESPath expression beyond simple comparisons";
    let mut texts = BTreeSet::new();
    let mut terms = Vec::new();
    for term in source.split("&&") {
        let (left, equal, right) = match term.split_once("==") {
            Some((left, right)) => (left.trim(), true, right.trim()),
            None => {
                let (left, right) = term.split_once("!=").ok_or(OTHER)?;
                (left.trim(), false, right.trim())
            }
        };
        let value = right
            .strip_prefix('\'')
            .and_then(|value| value.strip_suffix('\''))
            .filter(|value| !value.contains(['\'', '\\']))
            .ok_or(OTHER)?;
        let typed = left
            .strip_prefix("type(")
            .and_then(|left| left.strip_suffix(')'));
        let path = typed.unwrap_or(left).trim();
        if !path.split('.').all(plain) || path.starts_with(|c: char| c.is_ascii_digit()) {
            return Err(OTHER);
        }
        match (typed.is_some(), equal, value) {
            (true, true, "string") => {
                texts.insert(path);
                terms.push((path, format!("{side}.body.{path} =~ \"\"")));
            }
            // Inserting does nothing unless the field is a list.
            (true, true, "array") if inserts == Some(path) => {}
            (true, ..) => return Err(OTHER),
            (false, true, _) => {
                texts.insert(path);
                terms.push((path, format!("{side}.body.{path} == {}", quoted(value))));
            }
            (false, false, _) => {
                terms.push((path, format!("{side}.body.{path} != {}", quoted(value))));
            }
        }
    }
    // A missing field differs from every text in JMESPath, but not in v5.
    if terms.is_empty() || terms.iter().any(|(path, _)| !texts.contains(path)) {
        return Err(OTHER);
    }
    let terms: Vec<_> = terms.into_iter().map(|(_, term)| term).collect();
    Ok(terms.join(" && "))
}

fn plain(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[derive(Deserialize)]
struct OperationKey {
    operation: String,
    dialect: String,
}

fn operation_filter(keys: &[OperationKey], notes: &mut Notes) -> Result<String> {
    const SOCKET: (&str, &str) = ("generate_content", "openai_responses");
    let mut groups: BTreeMap<(&str, Option<bool>), BTreeSet<&str>> = BTreeMap::new();
    let mut socket = false;
    for key in keys {
        let (operation, stream) = operations::find(&key.operation, &key.dialect)
            .ok_or("its operation filter names an unknown operation")?;
        if operation == ResponsesWebSocket::OPERATION {
            socket = true;
            continue;
        }
        let stream = operations::streams(operation).then_some(stream);
        groups
            .entry((operation.kind().as_str(), stream))
            .or_default()
            .insert(operation.dialect().as_str());
    }
    let streamed = groups
        .get(&(SOCKET.0, Some(true)))
        .is_some_and(|dialects| dialects.contains(SOCKET.1));
    match (socket, streamed) {
        (true, false) => {
            return Err(
                "it was for Responses over WebSocket only, which v5 rules cannot tell from HTTP",
            );
        }
        (false, true) => {
            notes.insert(SOCKETS);
        }
        _ => {}
    }
    // Streamed and not streamed together need no condition.
    let kinds: BTreeSet<_> = groups.keys().map(|(kind, _)| *kind).collect();
    for kind in kinds {
        if groups.contains_key(&(kind, Some(true)))
            && groups.get(&(kind, Some(true))) == groups.get(&(kind, Some(false)))
        {
            groups.remove(&(kind, Some(false)));
            let dialects = groups.remove(&(kind, Some(true))).unwrap_or_default();
            groups.insert((kind, None), dialects);
        }
    }
    let groups: Vec<_> = groups
        .into_iter()
        .map(|((operation, stream), dialects)| {
            let mut terms = vec![format!("request.operation == {}", quoted(operation))];
            if let Some(stream) = stream {
                terms.push(format!("request.streaming == {stream}"));
            }
            if dialects != operations::dialects(operation) {
                let names: Vec<_> = dialects.into_iter().collect();
                terms.push(match names.as_slice() {
                    [name] => format!("request.dialect == {}", quoted(name)),
                    names => format!(
                        "request.dialect =~ {}",
                        quoted(&format!("^({})$", names.join("|")))
                    ),
                });
            }
            terms.join(" && ")
        })
        .collect();
    match groups.as_slice() {
        [] => Err("its operation filter is empty and matches nothing"),
        [group] => Ok(group.clone()),
        groups => Ok(format!("({})", groups.join(" || "))),
    }
}

fn body_filter(
    filter: &Value,
    request: bool,
    edits: &[(Vec<Target>, Action)],
    notes: &mut Notes,
) -> Result<String> {
    let side = if request { "request" } else { "response" };
    let inserts = match edits.first() {
        Some((targets, Action::Insert(_))) => match targets.as_slice() {
            [Target::Json { path, .. }] => path.rsplit_once('.').map(|(list, _)| list),
            _ => None,
        },
        _ => None,
    };
    if let Some(source) = filter.as_str() {
        if inserts.is_none() && edits.len() > 1 {
            return Err("its edits may change the fields that its body filter reads");
        }
        return jmespath(source, side, inserts);
    }
    let path = filter["path"].as_str().unwrap_or_default();
    if !path.split('.').all(plain) {
        return Err("a v5 condition cannot name the field of its body filter");
    }
    // v4 judged the message once, v5 before every edit.
    let root = |path: &str| path.split('.').next().map(str::to_owned);
    let mut targets = edits.iter().flat_map(|(targets, _)| targets);
    let own = targets.any(|target| match target {
        Target::Json { path: edited, .. } => edited.starts_with('*') || root(edited) == root(path),
        _ => false,
    });
    if own && edits.len() > 1 && inserts.is_none() {
        return Err("its edits change the field that its body filter reads");
    }
    let field = format!("{side}.body.{path}");
    let value = || match &filter["value"] {
        Value::Array(_) | Value::Object(_) => {
            Err("its body filter compares with a list or an object")
        }
        value => Ok(value.to_string()),
    };
    match filter["op"].as_str() {
        Some("eq") => Ok(format!("{field} == {}", value()?)),
        Some("ne") => {
            notes.insert(SCALAR);
            Ok(format!("{field} != {}", value()?))
        }
        Some("exists") => {
            notes.insert(SCALAR);
            Ok(format!("({field} == null || {field} != null)"))
        }
        Some("not_exists") => Err("a v5 condition cannot ask for a missing field"),
        _ => Err("its body filter is malformed"),
    }
}

/// Conditions by pattern. Rules with the same filter share their model groups.
#[derive(Default)]
struct Models {
    conditions: BTreeMap<String, String>,
    /// The v4 name of each provider, which starts its public names.
    providers: BTreeMap<String, String>,
}

impl Models {
    /// v4 looked at the name the client used and at the upstream name.
    fn filter(
        &mut self,
        pattern: &str,
        document: &mut Document,
        notes: &mut Notes,
    ) -> Result<Option<String>> {
        if !pattern.is_empty() && matches_all(pattern) {
            return Ok(None);
        }
        let exact = !pattern.contains(['*', '?']);
        let prefix = pattern
            .strip_suffix('*')
            .filter(|prefix| !prefix.contains(['*', '?']));
        if !exact {
            notes.insert(if prefix.is_some() { PRESENT } else { FIXED });
        }
        if let Some(condition) = self.conditions.get(pattern) {
            return Ok(Some(condition.clone()));
        }

        // v4 compared the name without the provider. Only variants differ from
        // the upstream name, which has its own condition.
        let variants: BTreeSet<String> = document
            .providers
            .iter()
            .filter_map(|provider| Some((self.providers.get(&provider.id)?, &provider.models)))
            .flat_map(|(owner, models)| {
                models.iter().filter(move |(name, native)| {
                    name.strip_prefix(owner.as_str())
                        .and_then(|rest| rest.strip_prefix('/'))
                        .is_some_and(|bare| bare != *native && glob(pattern, bare))
                })
            })
            .map(|(name, _)| name.clone())
            .collect();
        let (mut public, mut upstream) = (Vec::new(), Vec::new());
        if let Some(prefix) = prefix {
            let member = ModelMember::Prefix(prefix.to_owned());
            public.push(member.clone());
            upstream.extend(document.providers.iter().map(|provider| UpstreamMember {
                provider: provider.id.clone(),
                model: member.clone(),
            }));
        } else {
            let names: BTreeSet<_> = document
                .providers
                .iter()
                .flat_map(|provider| provider.models.keys())
                .filter(|name| glob(pattern, name))
                .collect();
            public.extend(names.into_iter().cloned().map(ModelMember::Id));
        }
        for name in variants {
            let member = ModelMember::Id(name);
            if !public.contains(&member) {
                public.push(member);
            }
        }
        if !exact && prefix.is_none() {
            for provider in &document.providers {
                let names: BTreeSet<_> = provider
                    .upstream_models()
                    .filter(|name| glob(pattern, name))
                    .collect();
                upstream.extend(names.into_iter().map(|name| UpstreamMember {
                    provider: provider.id.clone(),
                    model: ModelMember::Id(name.clone()),
                }));
            }
        }

        let id = format!("v4_rewrite_models_{}", self.conditions.len() + 1);
        let groups = &mut document.accounting.rules.groups;
        let mut conditions = Vec::new();
        if exact {
            conditions.push(format!("request.model == {}", quoted(pattern)));
        }
        if !public.is_empty() {
            conditions.push(format!("model.groups.{id}"));
            groups.public_models.push(group(&id, pattern, public));
        }
        if !upstream.is_empty() {
            conditions.push(format!("upstream.groups.{id}"));
            groups.upstream_models.push(group(&id, pattern, upstream));
        }
        if conditions.is_empty() {
            return Err("its model filter matches no migrated model");
        }
        let condition = format!("({})", conditions.join(" || "));
        self.conditions
            .insert(pattern.to_owned(), condition.clone());
        Ok(Some(condition))
    }
}

fn group<M>(id: &str, pattern: &str, members: Vec<M>) -> Group<M> {
    Group {
        id: id.to_owned(),
        name: pattern.to_owned(),
        description: "Models of a v4 rewrite rule".into(),
        members,
    }
}
