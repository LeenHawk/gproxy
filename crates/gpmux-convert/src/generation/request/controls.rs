//! Request controls whose mapping depends on more than one field.
use super::{
    Result,
    fields::{Fields, Path, value},
};
use crate::generation::{Report, error};
use bytes::Bytes;
use gpmux_ir::{
    Origin,
    generation::{
        CacheControl, Content, Continuation, Field, Json, Modality, Part, Reasoning, Sampling,
        Sealed, ThinkingBudget, ThinkingMode,
    },
};
use gpmux_protocol::Dialect;
use serde_json::{Map, Value, json};

/// The request-level marker that turns automatic prefix caching off.
pub(super) const CACHE_OFF: &str = "off";
/// Only the marked blocks are cached.
pub(super) const CACHE_EXPLICIT: &str = "explicit";
pub(super) const CACHE_EPHEMERAL: &str = "ephemeral";

pub(super) fn part(body: Content) -> Part {
    Part {
        body,
        signature: None,
        cache_control: None,
        citations: Vec::new(),
    }
}

pub(super) fn text(text: impl Into<String>) -> Part {
    part(Content::Text(text.into()))
}

pub(super) fn json_bytes(value: &Value) -> Json {
    Json(Bytes::from(value.to_string()))
}

pub(super) fn open_json(json: &Json, field: &str) -> Result<Value> {
    serde_json::from_slice(&json.0).map_err(|_| error(field, "invalid JSON"))
}

pub(super) fn seal(dialect: Dialect, value: String) -> Sealed {
    Sealed {
        source: Origin {
            format: dialect.as_str().into(),
            issuer: None,
        },
        model: None,
        value: value.into(),
    }
}

/// A credential is only usable by the format that issued it.
pub(super) fn unseal(sealed: Option<Sealed>, dialect: Dialect) -> Option<String> {
    let sealed = sealed.filter(|sealed| sealed.source.format == dialect.as_str())?;
    String::from_utf8(sealed.value.into()).ok()
}

pub(super) fn lose(present: bool, field: &'static str, reason: &'static str, report: &mut Report) {
    if present {
        report.loss(field, reason);
    }
}

pub(super) fn ignore(
    present: bool,
    field: &'static str,
    reason: &'static str,
    report: &mut Report,
) {
    if present {
        report.ignored(field, reason);
    }
}

pub(super) fn is_set<T>(field: &Field<T>) -> bool {
    matches!(field, Field::Value(_))
}

pub(super) fn is_true(field: &Field<bool>) -> bool {
    matches!(field, Field::Value(true))
}

/// History held by another upstream cannot be read by the target.
pub(super) fn reject_continuation(continuation: Field<Continuation>) -> Result<()> {
    let field = match value(continuation) {
        None => return Ok(()),
        Some(Continuation::PreviousResponse(_)) => "previous_response_id",
        Some(Continuation::Conversation(_)) => "conversation",
        Some(Continuation::PreviousMessage(_)) => "thread.previous_message_id",
        Some(Continuation::ContinuationToken(_)) => "continuationToken",
    };
    Err(error(
        field,
        "the referenced history is held upstream and must be expanded first",
    ))
}

/// A single answer cannot stand in for the several the client asked for.
pub(super) fn single_candidate(candidates: Field<u32>) -> Result<()> {
    match candidates {
        Field::Value(count) if count > 1 => Err(error(
            "candidates",
            "target generates one candidate per request",
        )),
        _ => Ok(()),
    }
}

/// Text output is always available. A request for only other media has no substitute.
pub(super) fn text_output(modalities: Field<Vec<Modality>>, report: &mut Report) -> Result<()> {
    let Some(modalities) = value(modalities).filter(|list| !list.is_empty()) else {
        return Ok(());
    };
    if !modalities.iter().any(|item| matches!(item, Modality::Text)) {
        return Err(error("modalities", "target can only generate text"));
    }
    lose(
        modalities.len() > 1,
        "modalities",
        "target can only generate text",
        report,
    );
    Ok(())
}

/// Chat has two historic limits. The newer one takes precedence.
pub(super) fn output_limit(sampling: &Sampling, report: &mut Report) -> Option<u64> {
    match (&sampling.max_completion_tokens, &sampling.max_output_tokens) {
        (Field::Value(new), Field::Value(old)) => {
            lose(
                new != old,
                "max_tokens",
                "max_completion_tokens takes precedence",
                report,
            );
            Some(*new)
        }
        (Field::Value(limit), _) | (_, Field::Value(limit)) => Some(*limit),
        _ => None,
    }
}

// ---- Prompt caching ---------------------------------------------------------

pub(super) fn decode_claude_cache(
    fields: &mut Fields<'_>,
    report: &mut Report,
) -> Result<Option<CacheControl>> {
    let Some(cache) = fields.take("cache_control") else {
        return Ok(None);
    };
    let at = fields.at.key("cache_control");
    let mut cache = Fields::new(cache, &at)?;
    let out = CacheControl {
        kind: cache.required("type")?,
        ttl: cache.get("ttl")?,
    };
    cache.finish(report);
    Ok(Some(out))
}

pub(super) fn decode_breakpoint(
    fields: &mut Fields<'_>,
    report: &mut Report,
) -> Result<Option<CacheControl>> {
    let Some(mark) = fields.take("prompt_cache_breakpoint") else {
        return Ok(None);
    };
    let at = fields.at.key("prompt_cache_breakpoint");
    let mut mark = Fields::new(mark, &at)?;
    // `explicit` is the only declared mode of a block mark.
    mark.take("mode");
    let ttl = mark.get("ttl")?;
    mark.finish(report);
    Ok(Some(CacheControl {
        kind: CACHE_EPHEMERAL.into(),
        ttl,
    }))
}

/// OpenAI's request-level cache options.
pub(super) fn decode_cache_options(
    fields: &mut Fields<'_>,
    report: &mut Report,
) -> Result<Field<CacheControl>> {
    let Some(options) = fields.take("prompt_cache_options") else {
        return Ok(Field::Absent);
    };
    let at = fields.at.key("prompt_cache_options");
    let mut options = Fields::new(options, &at)?;
    if options.get::<bool>("prewarm")? == Some(true) {
        return Err(at
            .key("prewarm")
            .error("cache-only requests have no counterpart in other protocols"));
    }
    options.ignored(
        &["prompt_cache_options.comparison_response_id"],
        "only affects cache diagnostics",
        report,
    );
    let mode = options.get::<String>("mode")?;
    let ttl = options.get("ttl")?;
    options.finish(report);
    Ok(Field::Value(CacheControl {
        kind: match mode.as_deref() {
            Some("explicit") => CACHE_EXPLICIT.into(),
            _ => CACHE_EPHEMERAL.into(),
        },
        ttl,
    }))
}

/// Claude and OpenAI each offer a short and a long lifetime.
pub(super) fn claude_cache(cache: &CacheControl) -> Value {
    let mut out = json!({ "type": "ephemeral" });
    if let Some(ttl) = &cache.ttl {
        out["ttl"] = match ttl.as_str() {
            "1h" | "12h" => "1h".into(),
            _ => "5m".into(),
        };
    }
    out
}

pub(super) fn breakpoint(cache: &CacheControl) -> Value {
    let mut out = json!({ "mode": "explicit" });
    if let Some(ttl) = openai_ttl(cache) {
        out["ttl"] = ttl.into();
    }
    out
}

pub(super) fn openai_ttl(cache: &CacheControl) -> Option<&'static str> {
    cache.ttl.as_deref().map(|ttl| match ttl {
        "1h" | "12h" => "12h",
        _ => "30m",
    })
}

// ---- Service tier -----------------------------------------------------------

pub(super) fn service_tier(
    tier: Field<String>,
    target: Dialect,
    report: &mut Report,
) -> Option<&'static str> {
    let tier = value(tier)?;
    // Unset and automatic selection are both the target's own default.
    let common = match tier.to_ascii_lowercase().as_str() {
        "auto" => "auto",
        "default" | "standard" | "standard_only" => "standard",
        "flex" => "flex",
        "priority" | "fast" | "ultrafast" => "priority",
        "unspecified" => return None,
        _ => {
            report.loss("service_tier", "target has no matching tier");
            return None;
        }
    };
    match (target, common) {
        (Dialect::Claude, "auto") => Some("auto"),
        (Dialect::Claude, "standard") => Some("standard_only"),
        (Dialect::Gemini, "standard" | "flex" | "priority") => Some(common),
        (Dialect::Gemini, "auto") => None,
        (Dialect::OpenAiChat | Dialect::OpenAiResponses, "standard") => Some("default"),
        (Dialect::OpenAiChat | Dialect::OpenAiResponses, _) => Some(common),
        _ => {
            report.loss("service_tier", "target has no matching tier");
            None
        }
    }
}

// ---- Reasoning --------------------------------------------------------------

/// Reads an effort level. `none` is a switch, not a level.
pub(super) fn set_effort(
    reasoning: &mut Reasoning,
    effort: Option<Value>,
    at: &Path<'_>,
) -> Result<()> {
    match effort {
        None => {}
        Some(Value::String(effort)) if effort == "none" => {
            reasoning.mode = Field::Value(ThinkingMode::Disabled);
        }
        Some(Value::String(effort)) => reasoning.effort = Field::Value(effort),
        // Codex sends custom effort as an integer.
        Some(Value::Number(effort)) => reasoning.effort = Field::Value(effort.to_string()),
        Some(_) => return Err(at.error("expected a reasoning effort")),
    }
    Ok(())
}

/// Reasoning controls with nulls resolved.
#[derive(Default)]
pub(super) struct Thinking {
    pub mode: Option<ThinkingMode>,
    pub budget: Option<ThinkingBudget>,
    pub effort: Option<String>,
    pub summary: Option<String>,
    pub show: Option<bool>,
    pub encrypted: bool,
}

impl Thinking {
    pub fn new(reasoning: Field<Reasoning>) -> Self {
        let Some(reasoning) = value(reasoning) else {
            return Self::default();
        };
        let Reasoning {
            mode,
            budget,
            effort,
            summary,
            include_thoughts,
            include_encrypted_content,
        } = reasoning;
        let summary = value(summary);
        Self {
            mode: value(mode),
            budget: value(budget),
            effort: value(effort),
            show: value(include_thoughts).or(summary.as_ref().map(|_| true)),
            summary,
            encrypted: is_true(&include_encrypted_content),
        }
    }

    /// The effort for targets without a token budget. `none` turns reasoning off.
    pub fn openai_effort(&mut self, limit: Option<u64>, report: &mut Report) -> Option<String> {
        let effort = self.effort.take();
        match self.mode {
            Some(ThinkingMode::Disabled) => {
                lose(
                    effort.is_some(),
                    "reasoning.effort",
                    "target cannot combine an effort with disabled reasoning",
                    report,
                );
                return Some("none".into());
            }
            Some(ThinkingMode::BetweenTools) => {
                report.loss(
                    "reasoning.mode",
                    "thinking only between tools is not available; reasoning is off",
                );
                return Some("none".into());
            }
            Some(ThinkingMode::Enabled | ThinkingMode::Adaptive) | None => {}
        }
        match (effort, &self.budget) {
            (Some(effort), budget) => {
                lose(
                    matches!(budget, Some(ThinkingBudget::Tokens(_))),
                    "reasoning.budget",
                    "target accepts only the effort, which the request already sets",
                    report,
                );
                Some(effort)
            }
            (None, Some(ThinkingBudget::Tokens(budget))) => {
                report.loss(
                    "reasoning.budget",
                    "token budget approximated by an effort level",
                );
                Some(effort_of(*budget, limit).into())
            }
            (None, _) => None,
        }
    }
}

/// Nearest level by share of the output limit: low 20%, medium 50%, high 80%.
/// A derived level never exceeds `high`, which every reasoning model accepts.
pub(super) fn effort_of(budget: u64, limit: Option<u64>) -> &'static str {
    match limit.filter(|limit| *limit > 0) {
        Some(limit) => match budget as f64 / limit as f64 {
            ..0.35 => "low",
            0.35..0.65 => "medium",
            _ => "high",
        },
        None => match budget {
            ..=4096 => "low",
            4097..=12000 => "medium",
            _ => "high",
        },
    }
}

/// Reverse of `effort_of`. Custom levels have no known share.
pub(super) fn budget_of(effort: &str, limit: Option<u64>) -> Option<u64> {
    let (percent, fixed) = match effort {
        "minimal" => (10, 1024),
        "low" => (20, 4096),
        "medium" => (50, 12000),
        "high" => (80, 24000),
        "xhigh" | "max" => (95, 32000),
        _ => return None,
    };
    Some(limit.map_or(fixed, |limit| limit.saturating_mul(percent) / 100))
}

pub(super) fn metadata(map: std::collections::BTreeMap<String, String>) -> Map<String, Value> {
    map.into_iter()
        .map(|(key, value)| (key, Value::String(value)))
        .collect()
}
