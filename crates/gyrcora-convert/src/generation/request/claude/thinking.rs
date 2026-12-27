//! Thinking controls. Claude generations accept different forms of them, and a request
//! with the wrong form fails as a whole.
use crate::generation::{
    Report,
    request::controls::{Thinking, budget_of, effort_of, lose},
};
use gyrcora_ir::generation::{ThinkingBudget, ThinkingMode};
use serde_json::{Map, Value, json};

/// The smallest budget Claude accepts.
const MIN_BUDGET: u64 = 1024;

/// Models with a manual token budget. All later ones think adaptively.
const MANUAL: [&str; 9] = [
    "claude-3",
    "claude-opus-4-0",
    "claude-opus-4-1",
    "claude-opus-4-5",
    "claude-sonnet-4-0",
    "claude-sonnet-4-5",
    "claude-haiku-4-5",
    // Dated IDs of the first Claude 4 models: claude-opus-4-20250514.
    "claude-opus-4-2025",
    "claude-sonnet-4-2025",
];

/// Models that always think and accept no forced tool choice.
const ALWAYS: [&str; 7] = [
    "claude-opus-5-5",
    "claude-opus-5-6",
    "claude-sonnet-5-6",
    "claude-fable-5-1",
    "claude-fable-5-2",
    "claude-mythos-5-1",
    "claude-mythos-5-2",
];

/// Models that read instructions within the conversation.
const MID_SYSTEM: [&str; 7] = [
    "claude-sonnet-5-5",
    "claude-sonnet-5-6",
    "claude-haiku-5-5",
    "claude-opus-4-8",
    "claude-opus-5",
    "claude-fable-5",
    "claude-mythos-5",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    /// Takes `budget_tokens`. Compatible servers with their own models do too.
    Manual,
    Adaptive,
    Always,
}

pub(super) struct Model {
    name: String,
    claude: bool,
}

impl Model {
    pub fn new(model: Option<&str>) -> Self {
        let name = model.unwrap_or_default().to_ascii_lowercase();
        // Hosts add prefixes such as `anthropic/` or `us.anthropic.`.
        let start = name.find("claude-");
        let claude = start.is_some() || name.is_empty();
        Self {
            name: name[start.unwrap_or(0)..].replace(['.', '@'], "-"),
            claude,
        }
    }

    fn any(&self, list: &[&str]) -> bool {
        // `claude-opus-5` covers `claude-opus-5-5` but not `claude-opus-50`.
        list.iter().any(|family| {
            self.name.strip_prefix(family).is_some_and(|rest| {
                family.ends_with("2025")
                    || !rest.starts_with(|next: char| next.is_ascii_alphanumeric())
            })
        })
    }

    fn style(&self) -> Style {
        if self.any(&MANUAL) || matches!(self.name.as_str(), "claude-opus-4" | "claude-sonnet-4") {
            Style::Manual
        } else if self.any(&ALWAYS) {
            Style::Always
        } else {
            Style::Adaptive
        }
    }

    pub fn mid_system(&self) -> bool {
        self.any(&MID_SYSTEM)
    }

    pub fn output_limit(&self, requested: u64, report: &mut Report) -> u64 {
        // Claude 4.5 accepts 64,000 tokens, while Gemini clients often send 65,536.
        if requested > 64_000
            && self.any(&["claude-haiku-4-5", "claude-sonnet-4-5", "claude-opus-4-5"])
        {
            report.loss("max_tokens", "Claude 4.5 limits output to 64000 tokens");
            64_000
        } else {
            requested
        }
    }
}

/// Writes `thinking` and returns the effort for `output_config`.
pub(super) fn encode(
    mut thinking: Thinking,
    limit: u64,
    model: &Model,
    body: &mut Map<String, Value>,
    report: &mut Report,
) -> Option<&'static str> {
    let style = model.style();
    let effort = thinking
        .effort
        .take()
        .and_then(|effort| level(&effort, report));
    lose(
        thinking.summary.is_some_and(|summary| summary != "auto"),
        "reasoning.summary",
        "target has one kind of thinking summary",
        report,
    );
    let tokens = match thinking.budget {
        Some(ThinkingBudget::Tokens(tokens)) => Some(tokens),
        Some(ThinkingBudget::Dynamic) | None => None,
    };
    match thinking.mode {
        Some(ThinkingMode::Disabled) => {
            if style == Style::Always {
                report.loss("reasoning.mode", "target model always thinks");
            } else if model.any(&["claude-sonnet-5-5"]) {
                report.loss(
                    "reasoning.mode",
                    "target model thinks at least between tools",
                );
                body.insert("thinking".into(), json!({ "type": "between_tools" }));
            } else {
                body.insert("thinking".into(), json!({ "type": "disabled" }));
            }
            return None;
        }
        Some(ThinkingMode::BetweenTools) => {
            body.insert("thinking".into(), json!({ "type": "between_tools" }));
            return effort;
        }
        // Nothing asked for thinking.
        None if tokens.is_none() && thinking.budget.is_none() && effort.is_none() => return None,
        Some(ThinkingMode::Enabled | ThinkingMode::Adaptive) | None => {}
    }

    let display = thinking
        .show
        .map(|show| if show { "summarized" } else { "omitted" });
    if style == Style::Manual || (!model.claude && tokens.is_some()) {
        let budget = tokens.or_else(|| budget_of(effort.unwrap_or("medium"), Some(limit)))?;
        let fitted = budget.min(limit.saturating_sub(1)).max(MIN_BUDGET);
        if fitted >= limit {
            report.loss("reasoning", "the output limit leaves no room for thinking");
            return None;
        }
        lose(
            tokens.is_none(),
            "reasoning.effort",
            "effort approximated by a token budget",
            report,
        );
        lose(
            tokens.is_some_and(|tokens| tokens != fitted),
            "reasoning.budget",
            "budget fitted between 1024 and the output limit",
            report,
        );
        lose(
            tokens.is_some() && effort.is_some(),
            "reasoning.effort",
            "target model takes only the token budget",
            report,
        );
        body.insert(
            "thinking".into(),
            json!({ "type": "enabled", "budget_tokens": fitted }),
        );
        return None;
    }

    let mut out = json!({ "type": "adaptive" });
    if let Some(display) = display {
        out["display"] = display.into();
    }
    body.insert("thinking".into(), out);
    lose(
        tokens.is_some(),
        "reasoning.budget",
        if effort.is_some() {
            "target model takes only the effort"
        } else {
            "token budget approximated by an effort level"
        },
        report,
    );
    effort.or_else(|| tokens.map(|tokens| effort_of(tokens, Some(limit))))
}

fn level(effort: &str, report: &mut Report) -> Option<&'static str> {
    Some(match effort {
        "minimal" => {
            report.loss("reasoning.effort", "the lowest target level is low");
            "low"
        }
        "low" => "low",
        "medium" => "medium",
        "high" => "high",
        "xhigh" => "xhigh",
        "max" => "max",
        _ => {
            report.loss("reasoning.effort", "target has no matching level");
            return None;
        }
    })
}

/// Settles thinking against the rest of the request.
pub(super) fn reconcile(
    model: &Model,
    messages: &[Value],
    body: &mut Map<String, Value>,
    report: &mut Report,
) {
    let kind = body
        .get("thinking")
        .and_then(|thinking| thinking["type"].as_str());
    let active = matches!(kind, Some("enabled" | "adaptive"));
    // With a manual budget, an unfinished tool turn has to start with signed thinking.
    if kind == Some("enabled") && unsigned_tool_turn(messages) {
        body.remove("thinking");
        report.loss(
            "reasoning",
            "thinking is off because the open tool turn has no signed thinking",
        );
        return;
    }
    let choice = body
        .get("tool_choice")
        .and_then(|choice| choice["type"].as_str());
    if !matches!(choice, Some("any" | "tool")) {
        return;
    }
    if model.style() == Style::Always {
        report.loss("tool_choice", "target model accepts no forced tool choice");
        if let Some(choice) = body.get_mut("tool_choice").and_then(Value::as_object_mut) {
            choice.insert("type".into(), "auto".into());
            choice.remove("name");
        }
    } else if active {
        body.remove("thinking");
        report.loss(
            "reasoning",
            "thinking cannot be combined with a forced tool choice",
        );
    }
}

fn unsigned_tool_turn(messages: &[Value]) -> bool {
    let [.., assistant, user] = messages else {
        return false;
    };
    let first = |message: &Value| Some(message["content"].get(0)?["type"].as_str()?.to_owned());
    user["role"] == "user"
        && first(user).as_deref() == Some("tool_result")
        && !matches!(
            first(assistant).as_deref(),
            Some("thinking" | "redacted_thinking")
        )
}
