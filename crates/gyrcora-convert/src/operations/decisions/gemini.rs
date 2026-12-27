//! A Gemini client on OpenAI.
use super::Result;
use crate::{
    Applied,
    family::error,
    operations::{generate::web, unknown},
};
use gyrcora_protocol::{
    Rest,
    gemini::{decisions as g, interactions as gi},
    openai::decisions as o,
};
use std::collections::BTreeMap;

pub(super) enum Kind {
    Noul,
    Choice,
    /// The level descriptions, which Gemini repeats in the answer.
    Score(Vec<String>),
}

pub(super) type Plan = Vec<(String, Kind)>;

pub(super) fn request(
    body: g::CreateDecisionRequestBody,
    model: String,
    report: &Applied,
) -> Result<(o::CreateDecisionRequestBody, Plan)> {
    unknown(&body.rest, report);
    let mut questions = Vec::with_capacity(body.questions.len());
    let mut plan = Vec::with_capacity(body.questions.len());
    for (key, native) in body.questions {
        let name = Some(key.clone());
        let (question, kind) = match native {
            g::DecisionQuestion::Noul {
                instructions,
                criteria,
                rest,
            } => {
                unknown(&rest, report);
                let mut text = instruction(instructions);
                let criteria = criteria.into_iter().flat_map(|criteria| {
                    unknown(&criteria.rest, report);
                    [
                        ("Answer yes when: ", criteria.true_description),
                        ("Answer no when: ", criteria.false_description),
                    ]
                });
                for (lead, description) in criteria {
                    if let Some(description) = description.filter(|text| !text.is_empty()) {
                        report.loss("questions.criteria", "appended to the instructions");
                        text.push_str("\n\n");
                        text.push_str(lead);
                        text.push_str(&description);
                    }
                }
                let question = o::DecisionQuestion::Predicate {
                    name,
                    instructions: o::DecisionInstructions::Text(text),
                    rest: Rest::new(),
                };
                (question, Kind::Noul)
            }
            g::DecisionQuestion::Choice {
                instructions,
                criteria,
                rest,
            } => {
                unknown(&rest, report);
                let choice = |(id, description): (String, String)| o::DecisionChoice {
                    value: o::DecisionChoiceValue::String(id),
                    description: Some(description).filter(|text| !text.is_empty()),
                    rest: Rest::new(),
                };
                let question = o::DecisionQuestion::Choice {
                    name,
                    instructions: o::DecisionInstructions::Text(instruction(instructions)),
                    choices: criteria.into_iter().map(choice).collect(),
                    rest: Rest::new(),
                };
                (question, Kind::Choice)
            }
            g::DecisionQuestion::Score {
                instructions,
                criteria,
                rest,
            } => {
                unknown(&rest, report);
                let level = |label: &String| o::DecisionScoreLevel {
                    label: label.clone(),
                    description: None,
                    rest: Rest::new(),
                };
                let question = o::DecisionQuestion::Score {
                    name,
                    instructions: o::DecisionInstructions::Text(instruction(instructions)),
                    levels: criteria.iter().map(level).collect(),
                    rest: Rest::new(),
                };
                (question, Kind::Score(criteria))
            }
        };
        questions.push(question);
        plan.push((key, kind));
    }
    let body = o::CreateDecisionRequestBody {
        model,
        input: input(body.input)?,
        questions,
        ..
    };
    Ok((body, plan))
}

/// Gemini reads neighboring texts as one.
fn instruction(native: g::DecisionInstructions) -> String {
    match native {
        g::DecisionInstructions::Text(text) => text,
        g::DecisionInstructions::Content(g::DecisionTextContent::Text(block)) => block.text,
        g::DecisionInstructions::Contents(blocks) => blocks
            .into_iter()
            .map(|g::DecisionTextContent::Text(block)| block.text)
            .collect(),
    }
}

fn input(native: g::DecisionInput) -> Result<o::DecisionInput> {
    let blocks = match native {
        g::DecisionInput::Text(text) => return Ok(o::DecisionInput::Text(text)),
        g::DecisionInput::Content(block) => vec![block],
        g::DecisionInput::Contents(blocks) => blocks,
    };
    let mut parts: Vec<o::DecisionInputPart> = Vec::with_capacity(blocks.len());
    for block in blocks {
        match block {
            gi::InteractionContent::Text(block) => {
                if let Some(o::DecisionInputPart::InputText { text, .. }) = parts.last_mut() {
                    text.push_str(&block.text);
                } else {
                    parts.push(o::DecisionInputPart::InputText {
                        text: block.text,
                        prompt_cache_breakpoint: None,
                        rest: Rest::new(),
                    });
                }
            }
            gi::InteractionContent::Image(image) => parts.push(self::image(image)?),
            gi::InteractionContent::Audio(_)
            | gi::InteractionContent::Video(_)
            | gi::InteractionContent::Document(_) => {
                return Err(error("input", "the target only takes text and images"));
            }
        }
    }
    let message = o::DecisionInputMessage::User {
        content: o::DecisionContent::Parts(parts),
        type_: None,
        rest: Rest::new(),
    };
    Ok(o::DecisionInput::Items(vec![
        o::DecisionInputItem::Message(message),
    ]))
}

fn image(image: gi::InteractionMedia) -> Result<o::DecisionInputPart> {
    let image_url = match (image.data, image.uri) {
        (Some(data), _) => {
            let mime = image
                .mime_type
                .ok_or_else(|| error("input.mime_type", "inline data needs a type"))?;
            format!("data:{mime};base64,{data}")
        }
        (None, Some(uri)) if web(&uri) => uri,
        _ => {
            return Err(error(
                "input.uri",
                "expected inline data or a public web URL",
            ));
        }
    };
    Ok(o::DecisionInputPart::InputImage {
        image_url,
        detail: match image.resolution.as_deref() {
            Some("low") => Some(Some(o::DecisionImageDetail::Low)),
            Some("high" | "ultra_high") => Some(Some(o::DecisionImageDetail::High)),
            _ => None,
        },
        prompt_cache_breakpoint: None,
        rest: Rest::new(),
    })
}

pub(super) fn response(
    body: o::CreateDecisionResponseBody,
    plan: Plan,
) -> Result<g::CreateDecisionResponseBody> {
    if body.answers.len() != plan.len() {
        return Err(error("answers", "expected one answer per question"));
    }
    let mut answers = BTreeMap::new();
    for ((key, kind), native) in plan.into_iter().zip(body.answers) {
        answers.insert(key, answer(kind, native)?);
    }
    let count = |tokens: i64| u64::try_from(tokens).ok();
    let usage = gi::InteractionUsage {
        total_input_tokens: count(body.usage.input_tokens),
        total_cached_tokens: count(body.usage.input_tokens_details.cached_tokens),
        total_output_tokens: count(body.usage.output_tokens),
        total_thought_tokens: count(body.usage.output_tokens_details.reasoning_tokens)
            .filter(|tokens| *tokens > 0),
        total_tokens: count(body.usage.total_tokens),
        input_tokens_by_modality: Vec::new(),
        cached_tokens_by_modality: Vec::new(),
        output_tokens_by_modality: Vec::new(),
        tool_use_tokens_by_modality: Vec::new(),
        grounding_tool_count: Vec::new(),
        ..
    };
    Ok(g::CreateDecisionResponseBody {
        answers,
        usage: Some(usage),
        ..
    })
}

fn answer(kind: Kind, native: o::DecisionAnswer) -> Result<g::DecisionAnswer> {
    Ok(match (kind, native) {
        (Kind::Noul, o::DecisionAnswer::Predicate { probability, .. }) => g::DecisionAnswer::Noul {
            noul: Some(probability),
            confidence: Some(probability.max(1.0 - probability)),
            rest: Rest::new(),
        },
        (
            Kind::Choice,
            o::DecisionAnswer::Choice {
                choice: o::DecisionChoiceValue::String(choice),
                confidence,
                probabilities,
                ..
            },
        ) => g::DecisionAnswer::Choice {
            choice: Some(choice),
            probabilities: probabilities
                .into_iter()
                .filter_map(|option| match option.value {
                    o::DecisionChoiceValue::String(id) => Some((id, option.probability)),
                    o::DecisionChoiceValue::Boolean(_) => None,
                })
                .collect(),
            confidence: Some(confidence),
            rest: Rest::new(),
        },
        (
            Kind::Score(levels),
            o::DecisionAnswer::Score {
                score,
                confidence,
                probabilities,
                ..
            },
        ) => g::DecisionAnswer::Score {
            score: Some(score),
            legend: levels
                .into_iter()
                .enumerate()
                .map(|(index, level)| (index.to_string(), level))
                .collect(),
            probabilities: probabilities
                .into_iter()
                .map(|level| (level.value.to_string(), level.probability))
                .collect(),
            confidence: Some(confidence),
            rest: Rest::new(),
        },
        (_, o::DecisionAnswer::Refusal { .. }) => {
            return Err(error(
                "answers",
                "the upstream refused to answer a question",
            ));
        }
        _ => return Err(error("answers", "an answer is not of its question's type")),
    })
}
