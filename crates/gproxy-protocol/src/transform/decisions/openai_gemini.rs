//! An OpenAI Decisions request served by Gemini Decisions.
use super::push_line;
use crate::transform::{Converted, Report, TransformError};
use crate::wire::{
    gemini::{decisions as g, interactions as gi},
    openai::{decisions as o, responses as r},
};
use std::collections::{BTreeMap, BTreeSet};

/// What the response conversion needs from the request: the model the
/// client is told answered, and each question's key, name and options.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenAiDecisionPlan {
    model: String,
    questions: Vec<Planned>,
}

#[derive(Debug, Clone, PartialEq)]
struct Planned {
    key: String,
    name: Option<String>,
    kind: Kind,
}

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Predicate,
    /// Gemini option id and the client's own value, in request order.
    Choice(Vec<(String, o::DecisionChoiceValue)>),
    /// The client's level labels, lowest first.
    Score(Vec<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PreparedOpenAiDecision {
    pub request: g::CreateDecisionRequestBody,
    pub plan: OpenAiDecisionPlan,
}

/// Map an OpenAI Decisions request onto Gemini's. Prompt-cache fields and
/// `safety_identifier` have no Gemini counterpart and are omitted.
pub fn openai_to_gemini(
    input: o::CreateDecisionRequestBody,
    model: &str,
) -> Result<Converted<PreparedOpenAiDecision>, TransformError> {
    let mut report = Report::default();
    if input.prompt_cache_key.is_some() || input.prompt_cache_options.is_some() {
        report.omitted("prompt_cache", "Gemini Decisions has no context caching");
    }
    if input.safety_identifier.is_some() {
        report.omitted("safety_identifier", "Gemini Decisions has no end-user id");
    }
    let shared = shared_input(input.input, &mut report)?;
    let keys = question_keys(&input.questions);
    let mut questions = BTreeMap::new();
    let mut planned = Vec::with_capacity(keys.len());
    for (question, key) in input.questions.into_iter().zip(keys) {
        let (name, question, kind) = match question {
            o::DecisionQuestion::Predicate {
                name, instructions, ..
            } => (
                name,
                g::DecisionQuestion::Noul {
                    instructions: question_text(instructions)?,
                    criteria: None,
                    rest: Default::default(),
                },
                Kind::Predicate,
            ),
            o::DecisionQuestion::Choice {
                name,
                instructions,
                choices,
                ..
            } => {
                let mut criteria = BTreeMap::new();
                let mut options = Vec::with_capacity(choices.len());
                for choice in choices {
                    let id = match &choice.value {
                        o::DecisionChoiceValue::String(value) => value.clone(),
                        o::DecisionChoiceValue::Boolean(value) => value.to_string(),
                    };
                    if !valid_option(&id) {
                        return Err(TransformError::unsupported(
                            "questions.choices.value",
                            format!("`{id}` cannot be a Gemini option id"),
                        ));
                    }
                    if criteria
                        .insert(id.clone(), choice.description.unwrap_or_default())
                        .is_some()
                    {
                        return Err(TransformError::unsupported(
                            "questions.choices.value",
                            format!("`{id}` names two choices once a boolean is written as text"),
                        ));
                    }
                    options.push((id, choice.value));
                }
                (
                    name,
                    g::DecisionQuestion::Choice {
                        instructions: question_text(instructions)?,
                        criteria,
                        rest: Default::default(),
                    },
                    Kind::Choice(options),
                )
            }
            o::DecisionQuestion::Score {
                name,
                instructions,
                levels,
                ..
            } => {
                let mut criteria = Vec::with_capacity(levels.len());
                let mut labels = Vec::with_capacity(levels.len());
                for level in levels {
                    // A Gemini level is one description; the label leads it.
                    let text = match level.description.filter(|text| !text.is_empty()) {
                        Some(description) if level.label.is_empty() => description,
                        Some(description) => format!("{}: {description}", level.label),
                        None => level.label.clone(),
                    };
                    if text.is_empty() {
                        return Err(TransformError::shape(
                            "questions.levels",
                            "a score level needs a label or a description",
                        ));
                    }
                    criteria.push(text);
                    labels.push(level.label);
                }
                (
                    name,
                    g::DecisionQuestion::Score {
                        instructions: question_text(instructions)?,
                        criteria,
                        rest: Default::default(),
                    },
                    Kind::Score(labels),
                )
            }
        };
        questions.insert(key.clone(), question);
        planned.push(Planned { key, name, kind });
    }
    Ok(Converted {
        value: PreparedOpenAiDecision {
            request: g::CreateDecisionRequestBody {
                model: model.to_owned(),
                input: shared,
                questions,
                rest: Default::default(),
            },
            plan: OpenAiDecisionPlan {
                model: model.to_owned(),
                questions: planned,
            },
        },
        report,
    })
}

/// Give Gemini's keyed answers back as OpenAI's ordered ones.
pub fn gemini_response_to_openai(
    mut input: g::CreateDecisionResponseBody,
    plan: OpenAiDecisionPlan,
) -> Result<Converted<o::CreateDecisionResponseBody>, TransformError> {
    let mut answers = Vec::with_capacity(plan.questions.len());
    for Planned { key, name, kind } in plan.questions {
        let answer = input.answers.remove(&key).ok_or_else(|| {
            TransformError::invalid_result("answers", format!("no answer for question `{key}`"))
        })?;
        let mismatch = || {
            TransformError::invalid_result(
                "answers",
                format!("the answer for question `{key}` is not of the question's type"),
            )
        };
        let name = Some(name);
        answers.push(match (kind, answer) {
            (
                Kind::Predicate,
                g::DecisionAnswer::Noul {
                    noul: Some(probability),
                    ..
                },
            ) => o::DecisionAnswer::Predicate {
                name,
                probability,
                rest: Default::default(),
            },
            (
                Kind::Choice(options),
                g::DecisionAnswer::Choice {
                    choice: Some(choice),
                    probabilities,
                    confidence,
                    ..
                },
            ) => {
                let chosen = options
                    .iter()
                    .find(|(id, _)| *id == choice)
                    .map(|(_, value)| value.clone())
                    .ok_or_else(mismatch)?;
                let top = probabilities.get(&choice).copied().unwrap_or_default();
                o::DecisionAnswer::Choice {
                    name,
                    choice: chosen,
                    confidence: confidence.unwrap_or(top),
                    probabilities: options
                        .into_iter()
                        .map(|(id, value)| o::DecisionChoiceProbability {
                            probability: probabilities.get(&id).copied().unwrap_or_default(),
                            value,
                            rest: Default::default(),
                        })
                        .collect(),
                    rest: Default::default(),
                }
            }
            (
                Kind::Score(labels),
                g::DecisionAnswer::Score {
                    score: Some(score),
                    probabilities,
                    confidence,
                    ..
                },
            ) => {
                let top = probabilities.values().copied().fold(0.0, f64::max);
                o::DecisionAnswer::Score {
                    name,
                    score,
                    confidence: confidence.unwrap_or(top),
                    probabilities: labels
                        .into_iter()
                        .enumerate()
                        .map(|(index, label)| o::DecisionScoreProbability {
                            label,
                            value: index as i64,
                            probability: probabilities
                                .get(&index.to_string())
                                .copied()
                                .unwrap_or_default(),
                            rest: Default::default(),
                        })
                        .collect(),
                    rest: Default::default(),
                }
            }
            _ => return Err(mismatch()),
        });
    }
    let count = |value: Option<u64>| i64::try_from(value.unwrap_or_default()).unwrap_or(i64::MAX);
    let usage = input.usage.as_ref();
    let input_tokens = count(usage.and_then(|usage| usage.total_input_tokens));
    let output_tokens = count(usage.and_then(|usage| usage.total_output_tokens));
    Ok(Converted {
        value: o::CreateDecisionResponseBody {
            model: plan.model,
            answers,
            usage: r::ResponseUsage {
                input_tokens,
                input_tokens_details: r::ResponseInputTokensDetails {
                    cache_write_tokens: 0,
                    cached_tokens: count(usage.and_then(|usage| usage.total_cached_tokens)),
                    cache_write_tokens_details: None,
                    rest: Default::default(),
                },
                output_tokens,
                output_tokens_details: r::ResponseOutputTokensDetails {
                    reasoning_tokens: 0,
                    rest: Default::default(),
                },
                total_tokens: usage
                    .and_then(|usage| usage.total_tokens)
                    .map_or(input_tokens.saturating_add(output_tokens), |total| {
                        count(Some(total))
                    }),
                rest: Default::default(),
            },
            rest: Default::default(),
        },
        report: Report::default(),
    })
}

/// A Gemini key per question. A name that is a valid, unused key is kept, so
/// the upstream request reads like the client's; an unnamed, repeated or
/// unusable name gets a placeholder that collides with no real name.
fn question_keys(questions: &[o::DecisionQuestion]) -> Vec<String> {
    let names: Vec<Option<&str>> = questions
        .iter()
        .map(|question| match question {
            o::DecisionQuestion::Predicate { name, .. }
            | o::DecisionQuestion::Choice { name, .. }
            | o::DecisionQuestion::Score { name, .. } => name.as_deref(),
        })
        .collect();
    let mut used = BTreeSet::new();
    let mut keys: Vec<Option<String>> = names
        .iter()
        .map(|name| {
            name.filter(|name| valid_key(name) && used.insert((*name).to_owned()))
                .map(str::to_owned)
        })
        .collect();
    for (index, key) in keys.iter_mut().enumerate() {
        if key.is_none() {
            let mut placeholder = format!("q{index}");
            while !used.insert(placeholder.clone()) {
                placeholder.push('_');
            }
            *key = Some(placeholder);
        }
    }
    keys.into_iter().flatten().collect()
}

/// Gemini's question key rule: `[A-Za-z0-9_-]+`, up to 64 characters.
fn valid_key(key: &str) -> bool {
    (1..=64).contains(&key.len())
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// Gemini's option key rule: 1–128 characters within 512 bytes, inner ASCII
/// spaces only, no control characters.
fn valid_option(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 512
        && id.chars().count() <= 128
        && !id.starts_with(' ')
        && !id.ends_with(' ')
        && id
            .chars()
            .all(|ch| !ch.is_control() && (ch == ' ' || !ch.is_whitespace()))
}

/// Gemini question instructions are text only: JSON parts are written out,
/// an image is refused.
fn question_text(
    instructions: o::DecisionInstructions,
) -> Result<g::DecisionInstructions, TransformError> {
    let parts = match instructions {
        o::DecisionInstructions::Text(text) => return Ok(g::DecisionInstructions::Text(text)),
        o::DecisionInstructions::Parts(parts) => parts,
    };
    let mut text = String::new();
    for part in parts {
        match part {
            o::DecisionQuestionPart::InputText { text: part, .. } => push_line(&mut text, &part),
            o::DecisionQuestionPart::InputJson { data, .. } => push_line(&mut text, &json(&data)?),
            o::DecisionQuestionPart::InputImage { .. } => {
                return Err(TransformError::unsupported(
                    "questions.instructions",
                    "Gemini question instructions take text only, not images",
                ));
            }
        }
    }
    Ok(g::DecisionInstructions::Text(text))
}

fn json(data: &serde_json::Value) -> Result<String, TransformError> {
    serde_json::to_string(data)
        .map_err(|error| TransformError::shape("input_json", error.to_string()))
}

/// Shared input as Gemini content blocks. Gemini takes no messages or tool
/// calls, so anything beyond user messages is written out as a transcript,
/// which is what its documentation asks for multi-turn context.
fn shared_input(
    input: o::DecisionInput,
    report: &mut Report,
) -> Result<g::DecisionInput, TransformError> {
    let items = match input {
        o::DecisionInput::Text(text) => return Ok(g::DecisionInput::Text(text)),
        o::DecisionInput::Items(items) => items,
    };
    let transcript = !items.iter().all(|item| {
        matches!(
            item,
            o::DecisionInputItem::Message(o::DecisionInputMessage::User { .. })
        )
    });
    if transcript {
        report.changed(
            "input",
            "conversation history is written out as text; Gemini Decisions takes no messages or tool calls",
        );
    }
    let mut blocks = Blocks::default();
    for item in items {
        match item {
            o::DecisionInputItem::Message(message) => match message {
                o::DecisionInputMessage::User { content, .. } => {
                    blocks.label(transcript, "[user]");
                    match content {
                        o::DecisionContent::Text(text) => blocks.text(&text),
                        o::DecisionContent::Parts(parts) => {
                            for part in parts {
                                match part {
                                    o::DecisionInputPart::InputText { text, .. } => {
                                        blocks.text(&text)
                                    }
                                    o::DecisionInputPart::InputImage {
                                        image_url, detail, ..
                                    } => blocks.image(&image_url, detail.flatten())?,
                                    o::DecisionInputPart::InputJson { data, .. } => {
                                        blocks.text(&json(&data)?)
                                    }
                                }
                            }
                        }
                    }
                }
                o::DecisionInputMessage::Developer { content, .. } => {
                    blocks.label(transcript, "[developer]");
                    blocks.text_content(content);
                }
                o::DecisionInputMessage::System { content, .. } => {
                    blocks.label(transcript, "[system]");
                    blocks.text_content(content);
                }
                o::DecisionInputMessage::Assistant { content, .. } => {
                    blocks.label(transcript, "[assistant]");
                    match content {
                        o::DecisionAssistantContent::Text(text) => blocks.text(&text),
                        o::DecisionAssistantContent::Parts(parts) => {
                            for part in parts {
                                match part {
                                    o::DecisionAssistantPart::OutputText { text, .. } => {
                                        blocks.text(&text)
                                    }
                                    o::DecisionAssistantPart::Refusal { refusal, .. } => {
                                        blocks.text(&refusal)
                                    }
                                }
                            }
                        }
                    }
                }
            },
            o::DecisionInputItem::FunctionCall(call) => {
                blocks.text(&format!("[function_call {} {}]", call.name, call.call_id));
                blocks.text(&call.arguments);
            }
            o::DecisionInputItem::CustomToolCall(call) => {
                blocks.text(&format!(
                    "[custom_tool_call {} {}]",
                    call.name, call.call_id
                ));
                blocks.text(&call.input);
            }
            o::DecisionInputItem::FunctionCallOutput(output) => {
                blocks.text(&format!("[function_call_output {}]", output.call_id));
                blocks.tool_output(output.output)?;
            }
            o::DecisionInputItem::CustomToolCallOutput(output) => {
                blocks.text(&format!("[custom_tool_call_output {}]", output.call_id));
                blocks.tool_output(output.output)?;
            }
        }
    }
    Ok(g::DecisionInput::Contents(blocks.0))
}

/// Gemini joins adjacent text blocks with no separator, so consecutive text
/// is kept in one block on separate lines.
#[derive(Default)]
struct Blocks(Vec<gi::InteractionContent>);

impl Blocks {
    fn label(&mut self, transcript: bool, label: &str) {
        if transcript {
            self.text(label);
        }
    }

    fn text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some(gi::InteractionContent::Text(last)) = self.0.last_mut() {
            push_line(&mut last.text, text);
        } else {
            self.0
                .push(gi::InteractionContent::Text(gi::InteractionText {
                    text: text.to_owned(),
                    annotations: Vec::new(),
                    rest: Default::default(),
                }));
        }
    }

    fn text_content(&mut self, content: o::DecisionTextContent) {
        match content {
            o::DecisionTextContent::Text(text) => self.text(&text),
            o::DecisionTextContent::Parts(parts) => {
                for o::DecisionInputTextPart::InputText { text, .. } in parts {
                    self.text(&text);
                }
            }
        }
    }

    fn tool_output(&mut self, output: o::DecisionToolOutput) -> Result<(), TransformError> {
        match output {
            o::DecisionToolOutput::Text(text) => self.text(&text),
            o::DecisionToolOutput::Parts(parts) => {
                for part in parts {
                    match part {
                        o::DecisionToolOutputPart::InputText { text, .. } => self.text(&text),
                        o::DecisionToolOutputPart::InputImage {
                            image_url, detail, ..
                        } => self.image(&image_url, detail.flatten())?,
                    }
                }
            }
        }
        Ok(())
    }

    /// A base64 data URL becomes inline bytes with its MIME type; an HTTP(S)
    /// URL is passed as a URI, typed by its extension when that is known.
    fn image(
        &mut self,
        url: &str,
        detail: Option<o::DecisionImageDetail>,
    ) -> Result<(), TransformError> {
        let (data, uri, mime_type) = match url.strip_prefix("data:") {
            Some(inline) => {
                let (mime, data) = inline
                    .split_once(',')
                    .and_then(|(meta, data)| Some((meta.strip_suffix(";base64")?, data)))
                    .ok_or_else(|| {
                        TransformError::unsupported(
                            "input_image.image_url",
                            "only base64 data URLs can be sent to Gemini inline",
                        )
                    })?;
                (Some(data.to_owned()), None, Some(mime.to_owned()))
            }
            None => (None, Some(url.to_owned()), image_mime(url)),
        };
        self.0
            .push(gi::InteractionContent::Image(gi::InteractionMedia {
                data,
                uri,
                mime_type,
                resolution: match detail {
                    Some(o::DecisionImageDetail::Low) => Some("low".into()),
                    Some(o::DecisionImageDetail::High) => Some("high".into()),
                    _ => None,
                },
                sample_rate: None,
                channels: None,
                metadata: None,
                processing: None,
                annotations: Vec::new(),
                rest: Default::default(),
            }));
        Ok(())
    }
}

/// The image MIME type a URL's extension names, among those Gemini accepts.
fn image_mime(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next()?;
    let extension = path.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(
        match extension.as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "webp" => "image/webp",
            "gif" => "image/gif",
            "heic" => "image/heic",
            "heif" => "image/heif",
            "bmp" => "image/bmp",
            "tif" | "tiff" => "image/tiff",
            _ => return None,
        }
        .to_owned(),
    )
}
