//! Rewrite rules. Each becomes one rewrite, or two if it edits requests and replies. A rule whose filters cannot be expressed is left
//! out. Without a filter it would reach requests it was not meant for.
use super::{
    document::{Data, matches_all},
    operations,
    report::Report,
    source::RewriteRule,
};
use gyrcora::{
    config::{Document, RewriteGroup, RuleSet, RuleSetBinding},
    expression::{Expression, Scalar},
    observability::is_secret_parameter,
    protocol::operation::{DuplexOperation, openai::ResponsesWebSocket},
    rewrite::{
        Action, CacheBreakpoint, CacheTarget, Edit, Rule, Rules, SystemText, Target, TextPosition,
        masked,
    },
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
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
const NAMES: &str = "it also renames tools where Responses has them, v4 changed the request only";

const REFUSED: &str = "it is malformed, v4 refused it";
const SECRET: &str =
    "its header filter depends on part of a credential. v5 conditions see only a digest of it";

/// Never sent by a channel, neither from the caller nor from a rule.
const UNSENT: [&str; 14] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "host",
    "content-length",
    "authorization",
    "x-api-key",
    "x-goog-api-key",
    "api-key",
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
    // Single rules have no switch in v5. Those switched off get a set of their own.
    let sets = data.rewrite_rule_sets.iter();
    for (set, enabled) in sets.flat_map(|set| [(set, true), (set, false)]) {
        let mut rows = data
            .rewrite_rules
            .iter()
            .filter(|r| r.rule_set_id == set.id && r.enabled == enabled)
            .peekable();
        if !enabled && rows.peek().is_none() {
            continue;
        }
        let mut groups: Vec<RewriteGroup> = Vec::new();
        let mut last = None;
        let responses = data.provider_rule_sets.iter().any(|binding| {
            binding.rule_set_id == set.id
                && document.providers.iter().any(|provider| {
                    provider.id == binding.provider_id
                        && RESPONSES_CHANNELS.contains(&provider.channel.as_str())
                })
        });
        for row in rows {
            let owner = format!("rewrite rule {} of set {}", row.id, set.name);
            let mut notes = Notes::new();
            let number = report.table(RULES).migrated + 1;
            match rules(row, number, responses, &mut notes) {
                Ok(rules) => {
                    // Neighbours that edit the same places for the same requests belong together.
                    let kind = Some((
                        &row.phase,
                        &row.target,
                        &row.target_name,
                        &row.paths,
                        &row.filter_header_pattern,
                        &row.filter_header,
                    ));
                    if kind != last || whole(row) {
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
                    report.skipped(RULES, "left out, see the warnings");
                    report.warn(format!("{owner}: left out, {reason}"));
                }
            }
        }
        let name = Some(set.name.trim()).filter(|name| !name.is_empty());
        let name = name.unwrap_or(&set.id);
        if !enabled {
            if !groups.is_empty() {
                document.rule_sets.push(RuleSet {
                    id: format!("{}_disabled", set.id),
                    name: format!("{name} (disabled rules)"),
                    enabled,
                    groups,
                });
            }
            continue;
        }
        document.rule_sets.push(RuleSet {
            id: set.id.clone(),
            name: name.to_owned(),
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

fn rules(row: &RewriteRule, number: u64, responses: bool, notes: &mut Notes) -> Result<Vec<Rule>> {
    let phases: &[bool] = match row.phase.as_str() {
        "request" => &[true],
        "response" => &[false],
        "both" => &[true, false],
        _ => return Err(REFUSED),
    };
    let (mut targets, action, dialect) = edit(row, notes)?;
    if responses {
        let names = preset_names(row)?;
        if !names.is_empty() {
            notes.insert(NAMES);
        }
        targets.extend(names);
    }
    let unsent =
        matches!(targets.first(), Some(Target::Header(name)) if UNSENT.contains(&name.as_str()));
    let phases: Vec<bool> = phases
        .iter()
        .copied()
        .filter(|&request| !(request && unsent))
        .collect();
    if phases.is_empty() {
        return Err("it had no effect in v4 either, which never sent this header of a request");
    }

    let mut conditions = Vec::new();
    if let Some(filter) = json::<HeaderFilter>(&row.filter_header)? {
        conditions.push(filter.condition()?);
    }
    if let Some(pattern) = &row.filter_header_pattern {
        conditions.push(header_lines(pattern)?);
    }
    let dialect = dialect.as_deref();
    match json::<Vec<OperationKey>>(&row.filter_operation_keys)? {
        Some(filter) => conditions.push(operation_filter(&filter, dialect)?),
        None => conditions.extend(dialect.map(dialect_filter)),
    }
    if let Some(pattern) = row.filter_model_pattern.as_deref()
        && (pattern.is_empty() || !matches_all(pattern))
    {
        conditions.push(model_filter(pattern));
    }
    if let Some(pattern) = &row.filter_event_pattern {
        // Whole bodies pass, whatever the event. Events without a name never do.
        let pattern = quoted(pattern);
        conditions.push(format!(
            "(!has(event.type) || event.type != \"\" && event.type =~ {pattern})"
        ));
    }
    let when = match conditions.is_empty() {
        true => None,
        false => Some(
            Expression::parse(&conditions.join(" && "))
                .map_err(|_| "its filters do not fit into one condition")?,
        ),
    };
    let body = json::<Value>(&row.filter_body)?
        .map(|filter| body_filter(&filter))
        .transpose()?;

    let rules: Vec<_> = phases
        .iter()
        .enumerate()
        .map(|(index, &request)| {
            let name = match phases.len() {
                1 => format!("v4_rule_{number}"),
                _ => format!("v4_rule_{number}_{}", index + 1),
            };
            let edit = Edit {
                when: when.clone(),
                body: body.clone(),
                targets: targets.clone(),
                action: action.clone(),
            };
            match request {
                true => Rule::Request {
                    name,
                    request: edit,
                },
                false => Rule::Response {
                    name,
                    response: edit,
                },
            }
        })
        .collect();
    Rules::new(rules.clone()).map_err(|error| error.reason)?;
    Ok(rules)
}

/// Whether a rule edits the body as a whole and stands for itself.
fn whole(row: &RewriteRule) -> bool {
    row.target == "body" && row.paths.as_deref().is_none_or(|paths| paths == "null")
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
        _ if whole(row) => match row.action.as_str() {
            "json_patch" => "JSON Patch",
            "system_text" => "System prompt",
            "cache_breakpoint" => "Cache breakpoint",
            _ => "Whole body",
        }
        .into(),
        (Some(name), _) if row.target != "body" => name.trim().into(),
        (_, Some(path)) => path.split('.').next().unwrap_or_default().into(),
        _ => String::new(),
    }
}

fn json<T: DeserializeOwned>(text: &Option<String>) -> Result<Option<T>> {
    serde_json::from_str(text.as_deref().unwrap_or("null")).map_err(|_| REFUSED)
}

/// The dialect is that of an edit of the prompt.
fn edit(row: &RewriteRule, notes: &mut Notes) -> Result<(Vec<Target>, Action, Option<String>)> {
    let name = row.target_name.as_deref().unwrap_or_default().trim();
    let targets = match row.target.as_str() {
        "body" => match json::<Vec<String>>(&row.paths)? {
            Some(paths) => paths.into_iter().map(field).collect(),
            None => vec![Target::Body],
        },
        "header" => vec![Target::Header(name.to_ascii_lowercase())],
        "query" => vec![Target::Query(name.to_owned())],
        _ => return Err(REFUSED),
    };
    let value = || serde_json::from_str::<Value>(&row.replacement).map_err(|_| REFUSED);
    let nested = targets
        .iter()
        .any(|target| matches!(target, Target::Json { path, .. } if path.contains('.')));
    let replies = row.phase != "request";
    let action = match row.action.as_str() {
        "replace" => replacement(row),
        "set" => {
            if replies && nested {
                notes.insert(PARENT);
            }
            Action::Set(value()?)
        }
        "delete" => Action::Remove,
        "merge" => {
            if replies {
                notes.insert(PARENT);
            }
            Action::Merge(value()?)
        }
        "json_patch" => {
            notes.insert(PATCH);
            Action::JsonPatch(value()?)
        }
        "header_set" => Action::Set(row.replacement.clone().into()),
        "header_merge" => Action::Merge(row.replacement.clone().into()),
        "system_text" => {
            #[derive(Deserialize)]
            struct Config {
                dialect: String,
                text: String,
                position: TextPosition,
            }
            let config: Config = serde_json::from_value(value()?).map_err(|_| REFUSED)?;
            let action = Action::SystemText(SystemText {
                text: config.text,
                position: config.position,
            });
            return Ok((targets, action, Some(config.dialect)));
        }
        "cache_breakpoint" => {
            #[derive(Deserialize)]
            struct Config {
                dialect: String,
                target: CacheTarget,
                index: Option<i64>,
                ttl: Option<String>,
            }
            let config: Config = serde_json::from_value(value()?).map_err(|_| REFUSED)?;
            let action = Action::CacheBreakpoint(CacheBreakpoint {
                target: config.target,
                index: config.index,
                ttl: config.ttl,
            });
            return Ok((targets, action, Some(config.dialect)));
        }
        _ => return Err(REFUSED),
    };
    Ok((targets, action, None))
}

fn field(path: String) -> Target {
    Target::Json { path, event: None }
}

/// The places that the OpenCode preset lacks for Responses.
fn preset_names(row: &RewriteRule) -> Result<Vec<Target>> {
    let paths = json::<Value>(&row.paths)?.map(|paths| paths.to_string());
    let places = match (row.phase.as_str(), paths.as_deref()) {
        ("request", Some(PRESET_REQUEST)) => &RESPONSES_REQUEST[..],
        ("response", Some(PRESET_RESPONSE)) => &RESPONSES_RESPONSE[..],
        _ => return Ok(Vec::new()),
    };
    if row.target != "body" || row.action != "replace" {
        return Ok(Vec::new());
    }
    let target = |&(path, event): &(&str, Option<&str>)| Target::Json {
        path: path.to_owned(),
        event: event.map(str::to_owned),
    };
    Ok(places.iter().map(target).collect())
}

/// A pattern that only matches one whole text is a comparison.
fn replacement(row: &RewriteRule) -> Action {
    let text = row
        .pattern
        .strip_prefix('^')
        .and_then(|pattern| pattern.strip_suffix('$'))
        .and_then(literal)
        .filter(|_| !whole(row) && !row.replacement.contains('$'));
    match text {
        Some(text) => Action::Replace {
            from: text.into(),
            to: row.replacement.clone().into(),
        },
        None => Action::ReplaceMatch {
            pattern: row.pattern.clone(),
            with: row.replacement.clone(),
        },
    }
}

const SPECIAL: &str = r"\.+*?()|[]{}^$";

/// The text that a pattern without any operator matches.
fn literal(pattern: &str) -> Option<String> {
    let mut text = String::new();
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        text.push(match c {
            '\\' => chars.next().filter(char::is_ascii_punctuation)?,
            c if SPECIAL.contains(c) => return None,
            c => c,
        });
    }
    Some(text)
}

fn escaped(text: &str) -> String {
    let mut pattern = String::new();
    for c in text.chars() {
        if SPECIAL.contains(c) {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern
}

fn quoted(text: &str) -> String {
    Value::from(text).to_string()
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum HeaderFilter {
    Eq { name: String, value: String },
    Ne { name: String, value: String },
    Exists { name: String },
    NotExists { name: String },
}

impl HeaderFilter {
    /// Fields spell a hyphen as an underscore. Another name is looked up in the lines.
    fn condition(self) -> Result<String> {
        let (Self::Eq { name, .. }
        | Self::Ne { name, .. }
        | Self::Exists { name }
        | Self::NotExists { name }) = &self;
        let name = name.to_ascii_lowercase();
        let secret = is_secret_parameter(&name);
        let value = |value: &str| match secret {
            true => masked(value),
            false => value.to_owned(),
        };
        if name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            let field = format!("request.headers.{}", name.replace('-', "_"));
            return Ok(match &self {
                Self::Eq { value: v, .. } => format!("{field} == {}", quoted(&value(v))),
                Self::Ne { value: v, .. } => format!("{field} != {}", quoted(&value(v))),
                Self::Exists { .. } => format!("has({field})"),
                Self::NotExists { .. } => format!("!has({field})"),
            });
        }
        let start = format!("^{}: ", escaped(&name));
        let line = |pattern: &str| format!("request.header_lines =~ {}", quoted(pattern));
        let equal = |v: &str| line(&format!("{start}{}$", escaped(&value(v))));
        Ok(match &self {
            Self::Eq { value: v, .. } => equal(v),
            Self::Ne { value: v, .. } => format!("{} && !({})", line(&start), equal(v)),
            Self::Exists { .. } => line(&start),
            Self::NotExists { .. } => format!("!({})", line(&start)),
        })
    }
}

/// v4 searched every `name: value` line, and so does v5, except that a credential is a digest.
/// A pattern for one still works if it asks for the header or the scheme, or for the whole value.
fn header_lines(pattern: &str) -> Result<String> {
    let insensitive = format!("(?i){pattern}");
    let condition = format!("request.header_lines =~ {}", quoted(&insensitive));
    let regex = Expression::parse(&condition).map_err(|_| REFUSED)?;
    let plain = pattern.replace('\\', "").to_ascii_lowercase();
    let secrets: BTreeSet<&str> = plain
        .match_indices(':')
        .map(|(end, _)| {
            let named = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
            let start = plain[..end].trim_end_matches(named).len();
            &plain[start..end]
        })
        .filter(|name| is_secret_parameter(name))
        .collect();
    let recognized = |name: &&str| {
        ["", "Bearer "].iter().any(|scheme| {
            let line = format!("{name}: {}", masked(&format!("{scheme}-")));
            regex.test(|_| Some(Scalar::Text(&line)))
        })
    };
    if secrets.iter().all(recognized) && (!secrets.is_empty() || !plain.contains("sk-")) {
        return Ok(condition);
    }
    let whole = pattern
        .strip_prefix('^')
        .and_then(|pattern| pattern.strip_suffix('$'))
        .and_then(literal);
    let (name, value) = whole
        .as_deref()
        .and_then(|line| line.split_once(": "))
        .ok_or(SECRET)?;
    HeaderFilter::Eq {
        name: name.to_owned(),
        value: value.to_owned(),
    }
    .condition()
}

/// v4 looked at the upstream name and at the name in its list of models, which differ for variants.
/// Public names have the provider in front.
fn model_filter(pattern: &str) -> String {
    let glob: String = pattern
        .chars()
        .map(|c| match c {
            '*' => ".*".to_owned(),
            '?' => ".".to_owned(),
            c => escaped(c.encode_utf8(&mut [0; 4])),
        })
        .collect();
    format!(
        "(request.model =~ {} || model.id =~ {})",
        quoted(&format!("^{glob}$")),
        quoted(&format!("^[^/]+/{glob}$"))
    )
}

#[derive(Deserialize)]
struct OperationKey {
    operation: String,
    dialect: String,
}

const SOCKET: &str = "openai_responses_websocket";

/// Edits of the prompt applied to one dialect of v4.
fn dialect_filter(dialect: &str) -> String {
    let transport = |name| {
        format!("request.dialect == \"openai_responses\" && request.transport == \"{name}\"")
    };
    match dialect {
        SOCKET => transport("websocket"),
        "openai" => transport("http"),
        other => format!("request.dialect == {}", quoted(other)),
    }
}

fn operation_filter(keys: &[OperationKey], dialect: Option<&str>) -> Result<String> {
    /// Whether the reply is streamed and whether it runs over a WebSocket, if that matters.
    type Form = (Option<bool>, Option<bool>);
    const GENERATE: &str = "generate_content";
    const RESPONSES: &str = "openai_responses";
    let mut socket = false;
    let mut streamed: BTreeMap<(&str, bool), BTreeSet<&str>> = BTreeMap::new();
    let mut plain: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for key in keys {
        if dialect.is_some_and(|dialect| dialect != key.dialect) {
            continue;
        }
        // Some pairs never existed, and matched nothing in v4 either.
        let Some((operation, stream)) = operations::find(&key.operation, &key.dialect) else {
            continue;
        };
        let kind = operation.kind().as_str();
        if operation == ResponsesWebSocket::OPERATION {
            // Its turns went by the name without streaming.
            socket |= key.operation == GENERATE;
        } else if operations::streams(operation) {
            let dialects = streamed.entry((kind, stream)).or_default();
            dialects.insert(operation.dialect().as_str());
        } else {
            let dialects = plain.entry(kind).or_default();
            dialects.insert(operation.dialect().as_str());
        }
    }
    // Operations with the same form and dialects share a term.
    let mut terms: BTreeMap<(Form, Option<BTreeSet<&str>>), BTreeSet<&str>> = BTreeMap::new();
    let mut add = |kind: &'static str, form: Form, dialects: BTreeSet<&'static str>| {
        let some = Some(dialects).filter(|some| *some != operations::dialects(kind));
        terms.entry((form, some)).or_default().insert(kind);
    };
    let http = streamed
        .get(&(GENERATE, true))
        .is_some_and(|dialects| dialects.contains(RESPONSES));
    if socket && !http {
        add(GENERATE, (None, Some(true)), operations::dialects(GENERATE));
    }
    for (&(kind, stream), dialects) in &streamed {
        let both = streamed.get(&(kind, !stream)) == Some(dialects);
        if both && !stream {
            continue;
        }
        // Calls on a WebSocket count as streamed.
        let http = kind == GENERATE && stream && http && !socket;
        let form = ((!both).then_some(stream), http.then_some(false));
        add(kind, form, dialects.clone());
    }
    for (kind, dialects) in plain {
        add(kind, (None, None), dialects);
    }
    let one_of = |field: &str, names: &BTreeSet<&str>| {
        let names: Vec<_> = names.iter().copied().collect();
        match names.as_slice() {
            [name] => format!("{field} == {}", quoted(name)),
            names => format!("{field} =~ {}", quoted(&format!("^({})$", names.join("|")))),
        }
    };
    let terms: Vec<_> = terms
        .iter()
        .map(|(((stream, socket), dialects), kinds)| {
            let mut term = vec![one_of("request.operation", kinds)];
            term.extend(stream.map(|stream| format!("request.streaming == {stream}")));
            term.extend(socket.map(|socket| {
                let name = if socket { "websocket" } else { "http" };
                format!("request.transport == {}", quoted(name))
            }));
            term.extend(
                dialects
                    .as_ref()
                    .map(|names| one_of("request.dialect", names)),
            );
            term.join(" && ")
        })
        .collect();
    match terms.as_slice() {
        [] => Err("its operation filter matched nothing in v4 either"),
        [term] => Ok(term.clone()),
        terms => Ok(format!("({})", terms.join(" || "))),
    }
}

/// v4 took a JMESPath expression, or a comparison of one field.
fn body_filter(filter: &Value) -> Result<String> {
    if let Some(source) = filter.as_str() {
        return Ok(source.to_owned());
    }
    // Quoted JSON is a literal of JMESPath.
    let literal = |value: &Value| format!("`{}`", value.to_string().replace('`', "\\`"));
    let path = filter["path"].as_str().ok_or(REFUSED)?;
    let index = |key: &str| key.bytes().all(|b| b.is_ascii_digit());
    let (mut parent, mut field) = (String::new(), String::new());
    let mut last = "";
    for key in path.split('.') {
        if key.is_empty() || key == "*" {
            return Err(REFUSED);
        }
        parent.clone_from(&field);
        last = key;
        match index(key) {
            true => field.push_str(&format!("[{key}]")),
            false if field.is_empty() => field = quoted(key),
            false => field.push_str(&format!(".{}", quoted(key))),
        }
    }
    if parent.is_empty() {
        parent.push('@');
    }
    let exists = match index(last) {
        true => format!("type({parent}) == 'array' && length({parent}) > `{last}`"),
        false => {
            let last = literal(&last.into());
            format!("type({parent}) == 'object' && contains(keys({parent}), {last})")
        }
    };
    let value = || filter.get("value").map(literal).ok_or(REFUSED);
    match filter["op"].as_str() {
        // A missing field reads as null.
        Some("eq") if filter["value"].is_null() => {
            Ok(format!("{exists} && {field} == {}", value()?))
        }
        Some("eq") => Ok(format!("{field} == {}", value()?)),
        Some("ne") => Ok(format!("{exists} && {field} != {}", value()?)),
        Some("exists") => Ok(exists),
        Some("not_exists") => Ok(format!("!({exists})")),
        _ => Err(REFUSED),
    }
}
