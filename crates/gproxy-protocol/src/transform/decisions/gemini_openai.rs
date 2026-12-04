//! A Gemini Decisions request served by OpenAI Decisions.
use crate::transform::{Converted, Report, TransformError};
use crate::wire::{
    gemini::{decisions as g, interactions as gi},
    openai::decisions as o,
};
use std::collections::BTreeMap;

/// OpenAI's limits where they are tighter than Gemini's.
const MAX_QUESTIONS: usize = 400;
const MAX_LEVELS: usize = 10;

/// Each question's key and what its answer is rebuilt from, in the order the
/// questions were sent upstream.
#[derive(Debug, Clone, PartialEq)]
pub struct GeminiDecisionPlan {
    questions: Vec<(String, Kind)>,
}

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Noul,
    Choice,
    /// The level descriptions, which Gemini returns as the answer's legend.
    Score(Vec<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PreparedGeminiDecision {
    pub request: o::CreateDecisionRequestBody,
    pub plan: GeminiDecisionPlan,
}

/// Map a Gemini Decisions request onto OpenAI's. Questions go in key order,
/// which is also the order Gemini evaluates choice options in.
pub fn gemini_to_openai(
    input: g::CreateDecisionRequestBody,
    model: &str,
) -> Result<Converted<PreparedGeminiDecision>, TransformError> {
    let mut report = Report::default();
    if input.questions.len() > MAX_QUESTIONS {
        return Err(TransformError::unsupported(
            "questions",
            format!("OpenAI Decisions takes at most {MAX_QUESTIONS} questions per request"),
        ));
    }
    let mut questions = Vec::with_capacity(input.questions.len());
    let mut planned = Vec::with_capacity(input.questions.len());
    for (key, question) in input.questions {
        let name = Some(key.clone());
        let (question, kind) = match question {
            g::DecisionQuestion::Noul {
                instructions,
                criteria,
                ..
            } => {
                let mut text = question_text(instructions);
                // OpenAI has no criteria on a predicate; they join the question.
                let criteria = criteria.into_iter().flat_map(|criteria| {
                    [
                        ("Answer yes when: ", criteria.true_description),
                        ("Answer no when: ", criteria.false_description),
                    ]
                });
                let mut first = true;
                for (lead, description) in criteria {
                    let Some(description) = description.filter(|text| !text.is_empty()) else {
                        continue;
                    };
                    text.push_str(if first { "\n\n" } else { "\n" });
                    text.push_str(lead);
                    text.push_str(&description);
                    first = false;
                }
                if !first {
                    report.changed(
                        format!("questions.{key}.criteria"),
                        "yes/no criteria are appended to the instructions",
                    );
                }
                (
                    o::DecisionQuestion::Predicate {
                        name,
                        instructions: o::DecisionInstructions::Text(text),
                        rest: Default::default(),
                    },
                    Kind::Noul,
                )
            }
            g::DecisionQuestion::Choice {
                instructions,
                criteria,
                ..
            } => (
                o::DecisionQuestion::Choice {
                    name,
                    instructions: o::DecisionInstructions::Text(question_text(instructions)),
                    choices: criteria
                        .into_iter()
                        .map(|(id, description)| o::DecisionChoice {
                            value: o::DecisionChoiceValue::String(id),
                            description: Some(description).filter(|text| !text.is_empty()),
                            rest: Default::default(),
                        })
                        .collect(),
                    rest: Default::default(),
                },
                Kind::Choice,
            ),
            g::DecisionQuestion::Score {
                instructions,
                criteria,
                ..
            } => {
                if criteria.len() > MAX_LEVELS {
                    return Err(TransformError::unsupported(
                        format!("questions.{key}.criteria"),
                        format!("OpenAI Decisions takes at most {MAX_LEVELS} score levels"),
                    ));
                }
                (
                    o::DecisionQuestion::Score {
                        name,
                        instructions: o::DecisionInstructions::Text(question_text(instructions)),
                        levels: criteria
                            .iter()
                            .map(|level| o::DecisionScoreLevel {
                                label: level.clone(),
                                description: None,
                                rest: Default::default(),
                            })
                            .collect(),
                        rest: Default::default(),
                    },
                    Kind::Score(criteria),
                )
            }
        };
        questions.push(question);
        planned.push((key, kind));
    }
    Ok(Converted {
        value: PreparedGeminiDecision {
            request: o::CreateDecisionRequestBody {
                model: model.to_owned(),
                input: shared_input(input.input)?,
                questions,
                prompt_cache_key: None,
                prompt_cache_options: None,
                safety_identifier: None,
                rest: Default::default(),
            },
            plan: GeminiDecisionPlan { questions: planned },
        },
        report,
    })
}

/// Give OpenAI's ordered answers back under Gemini's question keys. Gemini
/// has no refusal answer, so one refused question fails the whole request.
pub fn openai_response_to_gemini(
    input: o::CreateDecisionResponseBody,
    plan: GeminiDecisionPlan,
) -> Result<Converted<g::CreateDecisionResponseBody>, TransformError> {
    if input.answers.len() != plan.questions.len() {
        return Err(TransformError::invalid_result(
            "answers",
            format!(
                "{} answers for {} questions",
                input.answers.len(),
                plan.questions.len()
            ),
        ));
    }
    let mut answers = BTreeMap::new();
    for ((key, kind), answer) in plan.questions.into_iter().zip(input.answers) {
        let answer = match (kind, answer) {
            (Kind::Noul, o::DecisionAnswer::Predicate { probability, .. }) => {
                g::DecisionAnswer::Noul {
                    noul: Some(probability),
                    confidence: Some(probability.max(1.0 - probability)),
                    rest: Default::default(),
                }
            }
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
                    .filter_map(|entry| match entry.value {
                        o::DecisionChoiceValue::String(id) => Some((id, entry.probability)),
                        o::DecisionChoiceValue::Boolean(_) => None,
                    })
                    .collect(),
                confidence: Some(confidence),
                rest: Default::default(),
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
                    .map(|entry| (entry.value.to_string(), entry.probability))
                    .collect(),
                confidence: Some(confidence),
                rest: Default::default(),
            },
            (_, o::DecisionAnswer::Refusal { .. }) => {
                return Err(TransformError::unsupported(
                    "answers",
                    format!(
                        "the upstream refused to answer question `{key}`; a Gemini decision has no refusal answer"
                    ),
                ));
            }
            _ => {
                return Err(TransformError::invalid_result(
                    "answers",
                    format!("the answer for question `{key}` is not of the question's type"),
                ));
            }
        };
        answers.insert(key, answer);
    }
    let count = |value: i64| u64::try_from(value).unwrap_or_default();
    let cached = count(input.usage.input_tokens_details.cached_tokens);
    Ok(Converted {
        value: g::CreateDecisionResponseBody {
            answers,
            usage: Some(gi::InteractionUsage {
                total_input_tokens: Some(count(input.usage.input_tokens)),
                initial_input_tokens: None,
                total_cached_tokens: (cached > 0).then_some(cached),
                total_output_tokens: Some(count(input.usage.output_tokens)),
                total_tool_use_tokens: None,
                total_thought_tokens: None,
                total_tokens: Some(count(input.usage.total_tokens)),
                input_tokens_by_modality: Vec::new(),
                cached_tokens_by_modality: Vec::new(),
                output_tokens_by_modality: Vec::new(),
                tool_use_tokens_by_modality: Vec::new(),
                grounding_tool_count: Vec::new(),
                rest: Default::default(),
            }),
            prompt_feedback: None,
            rest: Default::default(),
        },
        report: Report::default(),
    })
}

/// Gemini joins instruction blocks with no separator.
fn question_text(instructions: g::DecisionInstructions) -> String {
    match instructions {
        g::DecisionInstructions::Text(text) => text,
        g::DecisionInstructions::Content(g::DecisionTextContent::Text(block)) => block.text,
        g::DecisionInstructions::Contents(blocks) => blocks
            .into_iter()
            .map(|g::DecisionTextContent::Text(block)| block.text)
            .collect(),
    }
}

/// Shared input as one OpenAI user message. Adjacent text blocks are joined
/// with no separator, as Gemini reads them; OpenAI Decisions takes text and
/// images, so audio, video and documents are refused.
fn shared_input(input: g::DecisionInput) -> Result<o::DecisionInput, TransformError> {
    let blocks = match input {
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
                        rest: Default::default(),
                    });
                }
            }
            gi::InteractionContent::Image(media) => {
                let image_url = match (media.data, media.uri) {
                    (Some(data), _) => {
                        let mime = media.mime_type.ok_or_else(|| {
                            TransformError::shape(
                                "input.mime_type",
                                "inline image data needs a MIME type",
                            )
                        })?;
                        format!("data:{mime};base64,{data}")
                    }
                    (None, Some(uri))
                        if uri.starts_with("http://") || uri.starts_with("https://") =>
                    {
                        uri
                    }
                    (None, Some(_)) => {
                        return Err(TransformError::unsupported(
                            "input.uri",
                            "OpenAI Decisions takes HTTP(S) image URLs or inline data only",
                        ));
                    }
                    (None, None) => {
                        return Err(TransformError::shape(
                            "input",
                            "an image block needs `data` or `uri`",
                        ));
                    }
                };
                parts.push(o::DecisionInputPart::InputImage {
                    image_url,
                    detail: match media.resolution.as_deref() {
                        Some("low") => Some(Some(o::DecisionImageDetail::Low)),
                        Some("high") => Some(Some(o::DecisionImageDetail::High)),
                        _ => None,
                    },
                    prompt_cache_breakpoint: None,
                    rest: Default::default(),
                });
            }
            gi::InteractionContent::Audio(_)
            | gi::InteractionContent::Video(_)
            | gi::InteractionContent::Document(_) => {
                return Err(TransformError::unsupported(
                    "input",
                    "OpenAI Decisions takes text and images, not audio, video or documents",
                ));
            }
        }
    }
    Ok(o::DecisionInput::Items(vec![
        o::DecisionInputItem::Message(o::DecisionInputMessage::User {
            content: o::DecisionContent::Parts(parts),
            type_: None,
            rest: Default::default(),
        }),
    ]))
}
