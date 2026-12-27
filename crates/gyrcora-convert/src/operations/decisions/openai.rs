//! An OpenAI client on Gemini.
use super::Result;
use crate::{
    Applied,
    family::error,
    operations::{generate::web, unknown},
};
use gyrcora_protocol::{
    Rest,
    gemini::{decisions as g, interactions as gi},
    openai::{decisions as o, responses as r},
};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Question {
    key: String,
    name: Option<String>,
    kind: Kind,
}

enum Kind {
    Predicate,
    /// The Gemini option ID next to the client's own value.
    Choice(Vec<(String, o::DecisionChoiceValue)>),
    /// The client's labels from lowest to highest.
    Score(Vec<String>),
}

pub(super) fn request(
    body: o::CreateDecisionRequestBody,
    model: String,
    report: &Applied,
) -> Result<(g::CreateDecisionRequestBody, Vec<Question>)> {
    unknown(&body.rest, report);
    if body.prompt_cache_key.is_some() || body.prompt_cache_options.is_some() {
        report.ignored("prompt_cache_options", "the target has no prompt cache");
    }
    if body.safety_identifier.is_some() {
        report.ignored("safety_identifier", "does not affect the answers");
    }
    let mut questions = BTreeMap::new();
    let mut plan = Vec::with_capacity(body.questions.len());
    let keys = keys(&body.questions);
    for (native, key) in body.questions.into_iter().zip(keys) {
        let (name, question, kind) = question(native, report)?;
        questions.insert(key.clone(), question);
        plan.push(Question { key, name, kind });
    }
    let body = g::CreateDecisionRequestBody {
        model,
        input: input(body.input, report)?,
        questions,
        rest: Rest::new(),
    };
    Ok((body, plan))
}

fn question(
    native: o::DecisionQuestion,
    report: &Applied,
) -> Result<(Option<String>, g::DecisionQuestion, Kind)> {
    Ok(match native {
        o::DecisionQuestion::Predicate {
            name,
            instructions,
            rest,
        } => {
            unknown(&rest, report);
            let question = g::DecisionQuestion::Noul {
                instructions: instruction(instructions)?,
                criteria: None,
                rest: Rest::new(),
            };
            (name, question, Kind::Predicate)
        }
        o::DecisionQuestion::Choice {
            name,
            instructions,
            choices,
            rest,
        } => {
            unknown(&rest, report);
            let mut criteria = BTreeMap::new();
            let mut options = Vec::with_capacity(choices.len());
            for choice in choices {
                unknown(&choice.rest, report);
                let id = match &choice.value {
                    o::DecisionChoiceValue::String(value) => value.clone(),
                    o::DecisionChoiceValue::Boolean(value) => value.to_string(),
                };
                let description = choice.description.unwrap_or_default();
                if id.trim().is_empty() || criteria.insert(id.clone(), description).is_some() {
                    return Err(error(
                        "questions.choices.value",
                        "the target needs a distinct text for every option",
                    ));
                }
                options.push((id, choice.value));
            }
            let question = g::DecisionQuestion::Choice {
                instructions: instruction(instructions)?,
                criteria,
                rest: Rest::new(),
            };
            (name, question, Kind::Choice(options))
        }
        o::DecisionQuestion::Score {
            name,
            instructions,
            levels,
            rest,
        } => {
            unknown(&rest, report);
            for level in &levels {
                unknown(&level.rest, report);
            }
            // A Gemini level is one text, so the label leads the description.
            let criteria = levels
                .iter()
                .map(|level| match level.description.as_deref() {
                    None | Some("") => level.label.clone(),
                    Some(description) if level.label.is_empty() => description.to_owned(),
                    Some(description) => format!("{}: {description}", level.label),
                });
            let question = g::DecisionQuestion::Score {
                instructions: instruction(instructions)?,
                criteria: criteria.collect(),
                rest: Rest::new(),
            };
            let labels = levels.into_iter().map(|level| level.label).collect();
            (name, question, Kind::Score(labels))
        }
    })
}

/// Names that are valid and unique stay. The others get a free placeholder.
fn keys(questions: &[o::DecisionQuestion]) -> Vec<String> {
    let names = questions.iter().map(|question| match question {
        o::DecisionQuestion::Predicate { name, .. }
        | o::DecisionQuestion::Choice { name, .. }
        | o::DecisionQuestion::Score { name, .. } => name.as_deref(),
    });
    let mut used = BTreeSet::new();
    let mut keys: Vec<Option<String>> = names
        .map(|name| {
            let name = name.filter(|name| {
                let mut bytes = name.bytes();
                (1..=64).contains(&name.len())
                    && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            })?;
            used.insert(name.to_owned()).then(|| name.to_owned())
        })
        .collect();
    for (index, key) in keys.iter_mut().enumerate() {
        if key.is_none() {
            let mut free = format!("q{index}");
            while !used.insert(free.clone()) {
                free.push('_');
            }
            *key = Some(free);
        }
    }
    keys.into_iter().flatten().collect()
}

fn instruction(native: o::DecisionInstructions) -> Result<g::DecisionInstructions> {
    let parts = match native {
        o::DecisionInstructions::Text(text) => return Ok(g::DecisionInstructions::Text(text)),
        o::DecisionInstructions::Parts(parts) => parts,
    };
    let mut lines = Vec::with_capacity(parts.len());
    for part in parts {
        lines.push(match part {
            o::DecisionQuestionPart::InputText { text, .. } => text,
            o::DecisionQuestionPart::InputJson { data, .. } => data.to_string(),
            o::DecisionQuestionPart::InputImage { .. } => {
                return Err(error(
                    "questions.instructions",
                    "the target takes images only in the shared input",
                ));
            }
        });
    }
    Ok(g::DecisionInstructions::Text(lines.join("\n")))
}

/// Gemini takes neither roles nor tool calls, so a conversation becomes a transcript.
fn input(native: o::DecisionInput, report: &Applied) -> Result<g::DecisionInput> {
    let items = match native {
        o::DecisionInput::Text(text) => return Ok(g::DecisionInput::Text(text)),
        o::DecisionInput::Items(items) => items,
    };
    let user = |item: &o::DecisionInputItem| {
        matches!(
            item,
            o::DecisionInputItem::Message(o::DecisionInputMessage::User { .. })
        )
    };
    let mut blocks = Blocks {
        transcript: !items.iter().all(user),
        blocks: Vec::new(),
    };
    if blocks.transcript {
        report.loss("input", "roles and tool calls are written out as text");
    }
    for item in items {
        match item {
            o::DecisionInputItem::Message(message) => blocks.message(message)?,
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
            o::DecisionInputItem::FunctionCallOutput(result) => {
                blocks.text(&format!("[function_call_output {}]", result.call_id));
                blocks.result(result.output)?;
            }
            o::DecisionInputItem::CustomToolCallOutput(result) => {
                blocks.text(&format!("[custom_tool_call_output {}]", result.call_id));
                blocks.result(result.output)?;
            }
        }
    }
    Ok(g::DecisionInput::Contents(blocks.blocks))
}

/// Gemini joins neighboring texts without a separator, so they share a block.
struct Blocks {
    transcript: bool,
    blocks: Vec<gi::InteractionContent>,
}

impl Blocks {
    fn text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some(gi::InteractionContent::Text(last)) = self.blocks.last_mut() {
            last.text.push('\n');
            last.text.push_str(text);
            return;
        }
        let text = gi::InteractionText {
            text: text.to_owned(),
            annotations: Vec::new(),
            rest: Rest::new(),
        };
        self.blocks.push(gi::InteractionContent::Text(text));
    }

    fn role(&mut self, role: &str) {
        if self.transcript {
            self.text(role);
        }
    }

    fn message(&mut self, message: o::DecisionInputMessage) -> Result<()> {
        match message {
            o::DecisionInputMessage::User { content, .. } => {
                self.role("[user]");
                match content {
                    o::DecisionContent::Text(text) => self.text(&text),
                    o::DecisionContent::Parts(parts) => {
                        for part in parts {
                            match part {
                                o::DecisionInputPart::InputText { text, .. } => self.text(&text),
                                o::DecisionInputPart::InputJson { data, .. } => {
                                    self.text(&data.to_string());
                                }
                                o::DecisionInputPart::InputImage {
                                    image_url, detail, ..
                                } => self.image(&image_url, detail.flatten())?,
                            }
                        }
                    }
                }
            }
            o::DecisionInputMessage::Developer { content, .. } => {
                self.role("[developer]");
                self.instructions(content);
            }
            o::DecisionInputMessage::System { content, .. } => {
                self.role("[system]");
                self.instructions(content);
            }
            o::DecisionInputMessage::Assistant { content, .. } => {
                self.role("[assistant]");
                match content {
                    o::DecisionAssistantContent::Text(text) => self.text(&text),
                    o::DecisionAssistantContent::Parts(parts) => {
                        for part in parts {
                            match part {
                                o::DecisionAssistantPart::OutputText { text, .. }
                                | o::DecisionAssistantPart::Refusal { refusal: text, .. } => {
                                    self.text(&text);
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn instructions(&mut self, content: o::DecisionTextContent) {
        match content {
            o::DecisionTextContent::Text(text) => self.text(&text),
            o::DecisionTextContent::Parts(parts) => {
                for o::DecisionInputTextPart::InputText { text, .. } in parts {
                    self.text(&text);
                }
            }
        }
    }

    fn result(&mut self, output: o::DecisionToolOutput) -> Result<()> {
        let parts = match output {
            o::DecisionToolOutput::Text(text) => {
                self.text(&text);
                return Ok(());
            }
            o::DecisionToolOutput::Parts(parts) => parts,
        };
        for part in parts {
            match part {
                o::DecisionToolOutputPart::InputText { text, .. } => self.text(&text),
                o::DecisionToolOutputPart::InputImage {
                    image_url, detail, ..
                } => self.image(&image_url, detail.flatten())?,
            }
        }
        Ok(())
    }

    fn image(&mut self, url: &str, detail: Option<o::DecisionImageDetail>) -> Result<()> {
        let mut image = gi::InteractionMedia {
            annotations: Vec::new(),
            ..
        };
        if let Some(inline) = url.strip_prefix("data:") {
            let (mime, data) = inline
                .split_once(";base64,")
                .ok_or_else(|| error("image_url", "only base64 data URLs are supported"))?;
            image.mime_type = Some(mime.to_owned());
            image.data = Some(data.to_owned());
        } else if web(url) {
            image.mime_type = mime(url).map(Into::into);
            image.uri = Some(url.to_owned());
        } else {
            return Err(error("image_url", "expected a public web or data URL"));
        }
        image.resolution = match detail {
            Some(o::DecisionImageDetail::Low) => Some("low".into()),
            Some(o::DecisionImageDetail::High | o::DecisionImageDetail::Original) => {
                Some("high".into())
            }
            Some(o::DecisionImageDetail::Auto) | None => None,
        };
        self.blocks.push(gi::InteractionContent::Image(image));
        Ok(())
    }
}

/// Gemini wants the type of a linked image, which often only the name shows.
fn mime(url: &str) -> Option<&'static str> {
    let path = url.split(['?', '#']).next()?;
    let (_, extension) = path.rsplit_once('.')?;
    Some(match extension.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        _ => return None,
    })
}

pub(super) fn response(
    mut body: g::CreateDecisionResponseBody,
    plan: Vec<Question>,
    model: String,
    report: &Applied,
) -> Result<o::CreateDecisionResponseBody> {
    let mut answers = Vec::with_capacity(plan.len());
    for Question { key, name, kind } in plan {
        let answer = body.answers.remove(&key);
        let answer = answer.and_then(|answer| self::answer(kind, answer, Some(name)));
        answers.push(
            answer.ok_or_else(|| error("answers", "a question has no answer of its own type"))?,
        );
    }
    if body.usage.is_none() {
        report.defaulted("usage", "the upstream did not report any, shown as zero");
    }
    let usage = body.usage.unwrap_or(gi::InteractionUsage {
        input_tokens_by_modality: Vec::new(),
        cached_tokens_by_modality: Vec::new(),
        output_tokens_by_modality: Vec::new(),
        tool_use_tokens_by_modality: Vec::new(),
        grounding_tool_count: Vec::new(),
        ..
    });
    let count = |tokens: Option<u64>| tokens.unwrap_or(0) as i64;
    let (input, output) = (
        count(usage.total_input_tokens),
        count(usage.total_output_tokens),
    );
    Ok(o::CreateDecisionResponseBody {
        model,
        answers,
        usage: r::ResponseUsage {
            input_tokens: input,
            input_tokens_details: r::ResponseInputTokensDetails {
                cache_write_tokens: 0,
                cached_tokens: count(usage.total_cached_tokens),
                ..
            },
            output_tokens: output,
            output_tokens_details: r::ResponseOutputTokensDetails {
                reasoning_tokens: count(usage.total_thought_tokens),
                rest: Rest::new(),
            },
            total_tokens: usage
                .total_tokens
                .map_or(input + output, |total| total as i64),
            rest: Rest::new(),
        },
        rest: Rest::new(),
    })
}

/// None if the answer does not belong to the question.
fn answer(
    kind: Kind,
    answer: g::DecisionAnswer,
    name: Option<Option<String>>,
) -> Option<o::DecisionAnswer> {
    Some(match (kind, answer) {
        (Kind::Predicate, g::DecisionAnswer::Noul { noul, .. }) => o::DecisionAnswer::Predicate {
            name,
            probability: noul?,
            rest: Rest::new(),
        },
        (
            Kind::Choice(options),
            g::DecisionAnswer::Choice {
                choice,
                probabilities,
                confidence,
                ..
            },
        ) => {
            let choice = choice?;
            let of = |id: &String| probabilities.get(id).copied().unwrap_or_default();
            let (_, chosen) = options.iter().find(|(id, _)| *id == choice)?;
            o::DecisionAnswer::Choice {
                name,
                choice: chosen.clone(),
                confidence: confidence.unwrap_or_else(|| of(&choice)),
                probabilities: options
                    .into_iter()
                    .map(|(id, value)| o::DecisionChoiceProbability {
                        probability: of(&id),
                        value,
                        rest: Rest::new(),
                    })
                    .collect(),
                rest: Rest::new(),
            }
        }
        (
            Kind::Score(labels),
            g::DecisionAnswer::Score {
                score,
                probabilities,
                confidence,
                ..
            },
        ) => {
            let top = probabilities.values().copied().fold(0.0, f64::max);
            let level = |(index, label): (usize, String)| o::DecisionScoreProbability {
                label,
                value: index as i64,
                probability: probabilities
                    .get(&index.to_string())
                    .copied()
                    .unwrap_or_default(),
                rest: Rest::new(),
            };
            o::DecisionAnswer::Score {
                name,
                score: score?,
                confidence: confidence.unwrap_or(top),
                probabilities: labels.into_iter().enumerate().map(level).collect(),
                rest: Rest::new(),
            }
        }
        _ => return None,
    })
}
