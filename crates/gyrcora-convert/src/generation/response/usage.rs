//! IR totals include cache reads, cache writes, reasoning and tool prompts.
//! Billing observes the native bytes before these counts are changed for the client.
use super::{Report, Result, error, fields::Fields};
use gyrcora_ir::generation::{Modality, ModalityCount, Usage};
use gyrcora_protocol::Dialect::{self, *};
use serde_json::{Value, json};

pub(crate) fn decode(
    dialect: Dialect,
    usage: Option<Value>,
    report: &mut Report,
) -> Result<Option<Usage>> {
    let Some(usage) = usage else {
        return Ok(None);
    };
    let mut raw = Fields::new(usage, "usage")?;
    let mut usage = Usage {
        input_includes_cache_read: Some(true),
        input_includes_cache_write: Some(true),
        ..Usage::default()
    };
    match dialect {
        Claude => {
            usage.cache_read = raw.count("cache_read_input_tokens")?;
            usage.cache_write = raw.count("cache_creation_input_tokens")?;
            let input = raw.count("input_tokens")?;
            usage.input = sum(input, [usage.cache_read, usage.cache_write])?;
            usage.output = raw.count("output_tokens")?;
            if let Some(mut details) =
                raw.object("output_tokens_details", "usage.output_tokens_details")?
            {
                usage.reasoning = details.count("thinking_tokens")?;
            }
            raw.ignored(
                &[
                    "cache_creation",
                    "iterations",
                    "server_tool_use",
                    "fallback_credit",
                ],
                "a breakdown the client does not have",
                report,
            );
            // The tier is read by the response decoder.
            raw.skip(&["service_tier", "inference_geo", "speed"]);
        }
        Gemini => {
            usage.tool_input = raw.count("toolUsePromptTokenCount")?;
            usage.reasoning = raw.count("thoughtsTokenCount")?;
            usage.cache_read = raw.count("cachedContentTokenCount")?;
            let input = raw.count("promptTokenCount")?;
            usage.input = sum(input, [usage.tool_input, None])?;
            // An answer without visible output only has the thought count.
            let output = raw.count("candidatesTokenCount")?;
            usage.output = sum(
                output.or(usage.reasoning.map(|_| 0)),
                [usage.reasoning, None],
            )?;
            usage.total = raw.count("totalTokenCount")?;
            usage.input_by_modality = modalities(raw.list("promptTokensDetails")?);
            usage.output_by_modality = modalities(raw.list("candidatesTokensDetails")?);
            raw.skip(&[
                "cacheTokensDetails",
                "toolUsePromptTokensDetails",
                "serviceTier",
            ]);
        }
        OpenAiChat => {
            usage.input = raw.count("prompt_tokens")?;
            usage.output = raw.count("completion_tokens")?;
            usage.total = raw.count("total_tokens")?;
            if let Some(mut details) =
                raw.object("prompt_tokens_details", "usage.prompt_tokens_details")?
            {
                usage.cache_read = details.count("cached_tokens")?;
                usage.cache_write = details.count("cache_write_tokens")?;
                usage.input_by_modality = by_name(&mut details)?;
            }
            if let Some(mut details) = raw.object(
                "completion_tokens_details",
                "usage.completion_tokens_details",
            )? {
                usage.reasoning = details.count("reasoning_tokens")?;
                usage.accepted_prediction = details.count("accepted_prediction_tokens")?;
                usage.rejected_prediction = details.count("rejected_prediction_tokens")?;
                usage.output_by_modality = by_name(&mut details)?;
            }
        }
        OpenAiResponses => {
            usage.input = raw.count("input_tokens")?;
            usage.output = raw.count("output_tokens")?;
            usage.total = raw.count("total_tokens")?;
            if let Some(mut details) =
                raw.object("input_tokens_details", "usage.input_tokens_details")?
            {
                usage.cache_read = details.count("cached_tokens")?;
                usage.cache_write = details.count("cache_write_tokens")?;
            }
            if let Some(mut details) =
                raw.object("output_tokens_details", "usage.output_tokens_details")?
            {
                usage.reasoning = details.count("reasoning_tokens")?;
            }
        }
        OpenAi => return Err(error("usage", "not a generation protocol")),
    }
    raw.finish(report);
    Ok(Some(usage))
}

/// Null when the client may go without counts and they are incomplete.
pub(crate) fn encode(dialect: Dialect, usage: Usage, report: &mut Report) -> Result<Value> {
    let input = sum(
        usage.input,
        [
            usage
                .cache_read
                .filter(|_| usage.input_includes_cache_read == Some(false)),
            usage
                .cache_write
                .filter(|_| usage.input_includes_cache_write == Some(false)),
        ],
    )?;
    let output = usage.output;
    let total = match (input, output) {
        (Some(input), Some(output)) => sum(Some(input), [Some(output), None])?,
        _ => usage.total,
    };
    match dialect {
        Claude => {
            if input.is_none() || output.is_none() {
                report.loss("usage", "counts the upstream did not report are zero");
            }
            let mut native = json!({
                "input_tokens": input.unwrap_or(0), "output_tokens": output.unwrap_or(0),
            });
            let cached = [usage.cache_read, usage.cache_write];
            if let Some(input) = input
                && let Some(rest) = without(input, &cached, report)
            {
                native["input_tokens"] = rest.into();
                put(&mut native, "cache_read_input_tokens", usage.cache_read);
                put(
                    &mut native,
                    "cache_creation_input_tokens",
                    usage.cache_write,
                );
            }
            if let Some(reasoning) = usage.reasoning {
                native["output_tokens_details"] = json!({"thinking_tokens": reasoning});
            }
            Ok(native)
        }
        Gemini => {
            if input.is_none() && output.is_none() && total.is_none() {
                return Ok(Value::Null);
            }
            let mut native = json!({});
            if let Some(input) = input {
                let prompt = without(input, &[usage.tool_input], report);
                native["promptTokenCount"] = prompt.unwrap_or(input).into();
                if prompt.is_some() {
                    put(&mut native, "toolUsePromptTokenCount", usage.tool_input);
                }
            }
            if let Some(output) = output {
                let answer = without(output, &[usage.reasoning], report);
                native["candidatesTokenCount"] = answer.unwrap_or(output).into();
                if answer.is_some() {
                    put(&mut native, "thoughtsTokenCount", usage.reasoning);
                }
            }
            put(&mut native, "cachedContentTokenCount", usage.cache_read);
            put(&mut native, "totalTokenCount", total);
            for (key, counts) in [
                ("promptTokensDetails", usage.input_by_modality),
                ("candidatesTokensDetails", usage.output_by_modality),
            ] {
                if !counts.is_empty() {
                    let native_counts = counts.iter().map(|count| {
                        let modality = modality(&count.modality).to_uppercase();
                        json!({"modality": modality, "tokenCount": count.tokens})
                    });
                    native[key] = native_counts.collect();
                }
            }
            Ok(native)
        }
        OpenAiChat => {
            let (Some(input), Some(output)) = (input, output) else {
                report.loss(
                    "usage",
                    "left out because the upstream reported only a part",
                );
                return Ok(Value::Null);
            };
            let mut prompt = json!({});
            put(&mut prompt, "cached_tokens", usage.cache_read);
            put(&mut prompt, "cache_write_tokens", usage.cache_write);
            let mut completion = json!({});
            put(&mut completion, "reasoning_tokens", usage.reasoning);
            put(
                &mut completion,
                "accepted_prediction_tokens",
                usage.accepted_prediction,
            );
            put(
                &mut completion,
                "rejected_prediction_tokens",
                usage.rejected_prediction,
            );
            for (details, counts) in [
                (&mut prompt, usage.input_by_modality),
                (&mut completion, usage.output_by_modality),
            ] {
                for count in counts {
                    if !matches!(count.modality, Modality::Video | Modality::Document) {
                        let key = format!("{}_tokens", modality(&count.modality));
                        put(details, &key, Some(count.tokens));
                    }
                }
            }
            let mut native = json!({
                "prompt_tokens": input, "completion_tokens": output, "total_tokens": total,
            });
            for (key, details) in [
                ("prompt_tokens_details", prompt),
                ("completion_tokens_details", completion),
            ] {
                if details
                    .as_object()
                    .is_some_and(|details| !details.is_empty())
                {
                    native[key] = details;
                }
            }
            Ok(native)
        }
        OpenAiResponses => {
            let (Some(input), Some(output)) = (input, output) else {
                report.loss(
                    "usage",
                    "left out because the upstream reported only a part",
                );
                return Ok(Value::Null);
            };
            if usage.cache_read.is_none() || usage.reasoning.is_none() {
                report.defaulted("usage", "details the upstream did not report are zero");
            }
            Ok(json!({
                "input_tokens": input, "output_tokens": output, "total_tokens": total,
                "input_tokens_details": {
                    "cached_tokens": usage.cache_read.unwrap_or(0),
                    "cache_write_tokens": usage.cache_write.unwrap_or(0),
                },
                "output_tokens_details": {"reasoning_tokens": usage.reasoning.unwrap_or(0)},
            }))
        }
        OpenAi => Err(error("usage", "not a generation protocol")),
    }
}

/// An unknown count stays unknown, whatever its details say.
fn sum(base: Option<u64>, details: [Option<u64>; 2]) -> Result<Option<u64>> {
    let Some(base) = base else {
        return Ok(None);
    };
    let total = details
        .into_iter()
        .flatten()
        .try_fold(base, u64::checked_add);
    total
        .map(Some)
        .ok_or_else(|| error("usage", "token count overflow"))
}

/// None when the details contradict the total, which then stands alone.
fn without(total: u64, details: &[Option<u64>], report: &mut Report) -> Option<u64> {
    let rest = details
        .iter()
        .flatten()
        .try_fold(total, |rest, detail| rest.checked_sub(*detail));
    if rest.is_none() {
        report.loss("usage", "left out details that exceed their total");
    }
    rest
}

fn put(native: &mut Value, key: &str, count: Option<u64>) {
    if let Some(count) = count {
        native[key] = count.into();
    }
}

fn modality(modality: &Modality) -> &'static str {
    match modality {
        Modality::Text => "text",
        Modality::Image => "image",
        Modality::Audio => "audio",
        Modality::Video => "video",
        Modality::Document => "document",
    }
}

fn by_name(details: &mut Fields) -> Result<Vec<ModalityCount>> {
    let mut counts = Vec::new();
    for (key, modality) in [
        ("text_tokens", Modality::Text),
        ("image_tokens", Modality::Image),
        ("audio_tokens", Modality::Audio),
    ] {
        if let Some(tokens) = details.count(key)? {
            counts.push(ModalityCount { modality, tokens });
        }
    }
    Ok(counts)
}

fn modalities(details: Vec<Value>) -> Vec<ModalityCount> {
    let counts = details.into_iter().filter_map(|detail| {
        let count = detail.get("tokenCount").or(detail.get("token_count"))?;
        Some(ModalityCount {
            modality: match detail.get("modality")?.as_str()? {
                "TEXT" => Modality::Text,
                "IMAGE" => Modality::Image,
                "AUDIO" => Modality::Audio,
                "VIDEO" => Modality::Video,
                "DOCUMENT" => Modality::Document,
                _ => return None,
            },
            tokens: count.as_u64()?,
        })
    });
    counts.collect()
}
