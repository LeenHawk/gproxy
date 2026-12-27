//! Responses output is an ordered list of items, each with its own ID.
use super::super::UNKEPT;
use super::{
    Options, Report, Result, cite,
    items::{
        self, abnormal, arguments_object, arguments_text, finish_of, for_client, link, output_text,
        take_result, unseal,
    },
    logprob, media, replay, single, transcript, usage,
};
use crate::generation::{hosted, signatures::code_status};
use gyrcora_ir::generation::{
    Builtin, Citation, CitationSource, Content, Finish, Item, ItemBody, Logprob, Message, Output,
    Part, Status, Thought, ToolCall, ToolInput, ToolOutput, ToolResult,
};
use gyrcora_protocol::Dialect;
use serde_json::{Value, json};

pub(in crate::generation::response) fn encode(
    mut output: Output,
    options: &Options,
    report: &mut Report,
) -> Result<Value> {
    let created = items::created(output.created_at);
    // A stream starts with a response that has no answer yet.
    let mut candidate = single(&mut output)?;
    let mut status = "completed";
    let mut incomplete = None;
    let mut failure = None;
    match output.status.take() {
        Some(Status::Failed(failed)) => {
            status = "failed";
            let code = failed.code.unwrap_or_else(|| "server_error".into());
            failure = Some(json!({"code": code, "message": failed.message}));
        }
        Some(Status::Cancelled) => status = "cancelled",
        Some(Status::Queued) => status = "queued",
        Some(Status::InProgress) => status = "in_progress",
        Some(Status::Completed | Status::Incomplete { .. }) | None => {
            if let Some(candidate) = &mut candidate {
                let refused = refuses(&candidate.items);
                let finish = finish_of(candidate)?;
                match &finish {
                    Finish::EndTurn | Finish::ToolCalls => {}
                    Finish::StopSequence(_) => {
                        report.loss("stop_sequence", "the client cannot tell that one matched");
                    }
                    Finish::Refusal if refused => {}
                    Finish::Refusal | Finish::Safety => incomplete = Some("content_filter"),
                    Finish::TokenLimit => incomplete = Some("max_output_tokens"),
                    Finish::ContextLimit => {
                        report.loss("finish", "the context limit reads as the output limit");
                        incomplete = Some("max_output_tokens");
                    }
                    Finish::SchemaFailed | Finish::InvalidToolCall | Finish::Other(_) => {
                        status = "failed";
                        let message = abnormal(&finish).reason;
                        failure = Some(json!({"code": "server_error", "message": message}));
                    }
                    Finish::PauseTurn | Finish::Compacted => return Err(abnormal(&finish)),
                }
                if incomplete.is_some() {
                    status = "incomplete";
                }
            }
        }
    }

    let mut items = Vec::new();
    if let Some(candidate) = candidate {
        if !candidate.grounding.is_empty() {
            report.loss("citations", "sources without any text to cite them");
        }
        let mut encoder = Encoder {
            out: Vec::new(),
            logprobs: candidate.logprobs.into_iter().peekable(),
            options,
            report,
        };
        let mut slots: Vec<_> = candidate.items.into_iter().map(Some).collect();
        for at in 0..slots.len() {
            if let Some(item) = slots[at].take() {
                encoder.item(item, &mut slots)?;
            }
        }
        items = encoder.out;
        if status != "completed"
            && let Some(last) = items.last_mut()
        {
            interrupt(last);
        }
    }

    let mut body = json!({
        "id": options.response_id, "object": "response", "created_at": created,
        "status": status, "error": failure,
        "incomplete_details": incomplete.map(|reason| json!({"reason": reason})),
        "instructions": null, "metadata": null, "model": options.model, "output": items,
        "parallel_tool_calls": true, "temperature": null, "tool_choice": "auto",
        "tools": [], "top_p": null, "usage": null,
    });
    if status == "completed" {
        body["completed_at"] = items::created(None).max(created).into();
    }
    match output.usage {
        Some(counts) => {
            body["usage"] = usage::encode(Dialect::OpenAiResponses, counts, report)?;
        }
        None if !options.stream => report.loss("usage", "the upstream did not report usage"),
        None => {}
    }
    if let Some(tier) = items::openai_tier(output.service_tier, report) {
        body["service_tier"] = tier.into();
    }
    Ok(body)
}

fn refuses(items: &[Item]) -> bool {
    items.iter().any(|item| {
        matches!(&item.body, ItemBody::Message(message)
            if message.content.iter().any(|part| matches!(part.body, Content::Refusal(_))))
    })
}

/// The item the model was writing when it was stopped. Calls with complete arguments
/// were finished before that.
fn interrupt(last: &mut Value) {
    let cut = match last["type"].as_str() {
        Some("message" | "custom_tool_call") => true,
        Some("function_call") => {
            let arguments = last["arguments"].as_str().unwrap_or_default();
            serde_json::from_str::<serde::de::IgnoredAny>(arguments).is_err()
        }
        _ => false,
    };
    if cut {
        last["status"] = "incomplete".into();
    }
}

/// Starts the ID of code that the provider ran.
pub(crate) const CODE: &str = "ci_";

struct Encoder<'a, I: Iterator<Item = Logprob>> {
    out: Vec<Value>,
    logprobs: std::iter::Peekable<I>,
    options: &'a Options,
    report: &'a mut Report,
}

impl<I: Iterator<Item = Logprob>> Encoder<'_, I> {
    /// Signatures the client cannot carry stay with the gateway, under the item's ID.
    fn keep(&mut self, item: &Item, id: &str) -> Result<bool> {
        replay::keep(item, id, &self.options.replay)
    }

    fn unkept(&self, lost: bool) {
        if lost {
            self.report.loss("signature", UNKEPT);
        }
    }

    fn item(&mut self, mut item: Item, rest: &mut [Option<Item>]) -> Result<()> {
        let id_of = |item: &mut Item, prefix: &str| {
            let id = item.id.take().filter(|id| !id.is_empty());
            id.unwrap_or_else(|| super::id(prefix))
        };
        match &item.body {
            ItemBody::Message(_) => {
                let id = item.id.take();
                if let ItemBody::Message(message) = item.body {
                    self.message(id, message)?;
                }
            }
            ItemBody::Reasoning(_) => {
                let id = id_of(&mut item, "rs_");
                let kept = self.keep(&item, &id)?;
                if let ItemBody::Reasoning(thought) = item.body {
                    self.reasoning(id, thought, kept);
                }
            }
            ItemBody::ToolCall(call) if for_client(call) => {
                let prefix = match call.input {
                    ToolInput::Text(_) => "ctc_",
                    ToolInput::Builtin { tool, .. } => match tool {
                        Builtin::Shell => "sh_",
                        Builtin::LocalShell => "lsh_",
                        Builtin::ApplyPatch => "apc_",
                        Builtin::ToolSearch => "tsc_",
                    },
                    _ => "fc_",
                };
                let id = id_of(&mut item, prefix);
                let kept = self.keep(&item, &id)?;
                if let ItemBody::ToolCall(call) = item.body {
                    self.unkept(call.signature.is_some() && !kept);
                    self.call(id, call)?;
                }
            }
            ItemBody::ToolCall(call) => {
                let result = take_result(rest, call.call_id.as_ref());
                if call.signature.is_some()
                    || result.as_ref().is_some_and(|r| r.signature.is_some())
                {
                    let reason = "the client cannot carry signatures of hosted tools";
                    self.report.loss("signature", reason);
                }
                let id = item.id.take();
                if let ItemBody::ToolCall(call) = item.body {
                    self.hosted(id, call, result)?;
                }
            }
            ItemBody::ToolResult(_) => {
                self.report
                    .loss("tools.hosted", "a hosted tool result apart from its call");
            }
            ItemBody::Compaction { encrypted, .. } => {
                match unseal(encrypted, Dialect::OpenAiResponses) {
                    Some(encrypted) => {
                        let id = id_of(&mut item, "cmp_");
                        self.out.push(json!({
                            "type": "compaction", "id": id, "encrypted_content": encrypted,
                        }));
                    }
                    None => self
                        .report
                        .loss("compaction", "compacted history of another protocol"),
                }
            }
            _ => self.report.loss("output", "an item without an equivalent"),
        }
        Ok(())
    }

    /// Raw reasoning is `content`. It never becomes a summary, which it is not.
    fn reasoning(&mut self, id: String, thought: Thought, kept: bool) {
        let list = |kind: &str, texts: Vec<String>| -> Vec<Value> {
            let texts = texts.into_iter().filter(|text| !text.is_empty());
            texts
                .map(|text| json!({"type": kind, "text": text}))
                .collect()
        };
        let encrypted = unseal(&thought.encrypted, Dialect::OpenAiResponses);
        let foreign = encrypted.is_none() && thought.encrypted.is_some();
        self.unkept(!kept && (foreign || thought.redacted.is_some()));
        let summary = list("summary_text", thought.summary);
        let content = list("reasoning_text", thought.text);
        // The ID alone is enough to find a kept credential.
        if summary.is_empty() && content.is_empty() && encrypted.is_none() && !kept {
            return;
        }
        let mut native = json!({"type": "reasoning", "id": id, "summary": summary});
        if !content.is_empty() {
            native["content"] = content.into();
        }
        if let Some(encrypted) = encrypted {
            native["encrypted_content"] = encrypted.into();
        }
        self.out.push(native);
    }

    fn call(&mut self, id: String, call: ToolCall) -> Result<()> {
        let call_id = call.call_id.unwrap_or_else(|| super::id("call_"));
        let mut native = match call.input {
            ToolInput::Text(input) => json!({"type": "custom_tool_call", "input": input}),
            // These types name the tool themselves.
            ToolInput::Builtin { tool, input } => {
                let input: Value = serde_json::from_slice(&input.0)
                    .map_err(|_| super::error("arguments", "invalid JSON"))?;
                let mut native = match tool {
                    Builtin::Shell => json!({
                        "type": "shell_call", "action": input, "environment": {"type": "local"},
                    }),
                    Builtin::LocalShell => json!({"type": "local_shell_call", "action": input}),
                    Builtin::ApplyPatch => {
                        json!({"type": "apply_patch_call", "operation": input})
                    }
                    Builtin::ToolSearch => json!({
                        "type": "tool_search_call", "arguments": input, "execution": "client",
                    }),
                };
                native["id"] = id.into();
                native["call_id"] = call_id.into();
                native["status"] = "completed".into();
                self.out.push(native);
                return Ok(());
            }
            input => json!({"type": "function_call", "arguments": arguments_text(input)?}),
        };
        native["id"] = id.into();
        native["call_id"] = call_id.into();
        native["name"] = call.tool.name.into();
        native["status"] = "completed".into();
        if let Some(namespace) = call.tool.namespace {
            native["namespace"] = namespace.into();
        }
        self.out.push(native);
        Ok(())
    }

    fn hosted(
        &mut self,
        id: Option<String>,
        call: ToolCall,
        result: Option<ToolResult>,
    ) -> Result<()> {
        let id_with = |prefix: &str| {
            let id = id.filter(|id| id.starts_with(prefix));
            id.unwrap_or_else(|| super::id(prefix))
        };
        if let Some(server) = call.tool.namespace {
            let failed = result.as_ref().is_some_and(|result| {
                result.is_error == Some(true) || matches!(result.output, ToolOutput::Error { .. })
            });
            let text = result.map(|result| output_text(result.output));
            let (output, error) = match failed {
                true => (None, text.map(hosted::mcp_error)),
                false => (text, None),
            };
            self.out.push(json!({
                "type": "mcp_call", "id": id_with("mcp_"), "server_label": server,
                "name": call.tool.name, "arguments": arguments_text(call.input)?,
                "output": output, "error": error,
                "status": if failed { "failed" } else { "completed" },
            }));
            return Ok(());
        }
        match (call.tool.name.as_str(), call.input) {
            ("web_search", ToolInput::Search { queries }) => {
                let mut action = json!({"type": "search", "query": queries.join("\n")});
                if queries.len() > 1 {
                    action["queries"] = queries.into();
                }
                let sources = sources(result);
                if !sources.is_empty() {
                    action["sources"] = sources.into();
                }
                self.out.push(json!({
                    "type": "web_search_call", "id": id_with("ws_"), "status": "completed",
                    "action": action,
                }));
            }
            (hosted::SEARCH, input) => {
                let found = result.and_then(|result| hosted::references(result.output));
                let tools = found.map(|found| {
                    let count = found.len();
                    let Options {
                        tools, searchable, ..
                    } = self.options;
                    let tools: Vec<_> = found
                        .into_iter()
                        .filter_map(|found| searchable.find(&tools.source(found)))
                        .collect();
                    if tools.len() < count {
                        self.report
                            .loss("tool_search", "a found tool the client did not declare");
                    }
                    tools
                });
                let arguments = arguments_object(input)?;
                let [mut call, mut output] = hosted::responses_search(arguments, tools);
                call["id"] = super::id("tsc_").into();
                output["id"] = super::id("tso_").into();
                self.out.extend([call, output]);
            }
            ("web_fetch", ToolInput::Object(input)) => {
                let input: Value = serde_json::from_slice(&input.0).unwrap_or_default();
                self.out.push(json!({
                    "type": "web_search_call", "id": id_with("ws_"), "status": "completed",
                    "action": {"type": "open_page", "url": input["url"]},
                }));
            }
            ("file_search", ToolInput::Search { queries }) => self.out.push(json!({
                "type": "file_search_call", "id": id_with("fs_"), "status": "completed",
                "queries": queries, "results": null,
            })),
            _ => self
                .report
                .loss("tools.hosted", "a hosted tool without an equivalent"),
        }
        Ok(())
    }

    /// Text and refusals share a message. Images and code are items of their own.
    fn message(&mut self, id: Option<String>, message: Message) -> Result<()> {
        let mut id = id.filter(|id| !id.is_empty());
        let phase = message.phase;
        // Every item keeps the native parts that it shows.
        let signed = replay::signed(&message.content);
        let native_of = |part: &Part| match signed {
            true => replay::part(part),
            false => None,
        };
        let mut blocks = Vec::new();
        let mut content = Vec::new();
        let mut parts = message.content.into_iter().peekable();
        while let Some(part) = parts.next() {
            let block = native_of(&part);
            match part.body {
                Content::Text(ref text) => {
                    blocks.extend(block);
                    // An empty text only matters for what is attached to it.
                    if !text.is_empty() || !part.citations.is_empty() {
                        let text = self.text(part);
                        content.push(text);
                    }
                }
                Content::Refusal(text) => {
                    blocks.extend(block);
                    content.push(json!({"type": "refusal", "refusal": text}));
                }
                Content::Media(attachment) if media::is(&attachment.media, "image") => {
                    let Some(data) = media::bytes(&attachment.media) else {
                        self.report
                            .loss("content.media", "an image without its data");
                        continue;
                    };
                    let mut native = json!({
                        "type": "image_generation_call", "status": "completed",
                        "result": media::base64(data),
                    });
                    let mime = attachment.media.content_type.as_deref().unwrap_or_default();
                    if let Some(format @ ("png" | "jpeg" | "webp")) = mime.strip_prefix("image/") {
                        native["output_format"] = format.into();
                    }
                    self.flush(&mut content, &mut blocks, &mut id, &phase);
                    let id = super::id("ig_");
                    self.keep_block(&id, replay::join(block.into_iter().collect()));
                    native["id"] = id.into();
                    self.out.push(native);
                }
                Content::Media(attachment) => {
                    if let Some(text) = transcript(*attachment, self.report) {
                        blocks.extend(block);
                        content.push(output_text_of(text));
                    }
                }
                Content::ExecutableCode { code, .. } => {
                    let next =
                        parts.next_if(|next| matches!(next.body, Content::CodeResult { .. }));
                    let block = block.into_iter().chain(next.as_ref().and_then(native_of));
                    let block = replay::join(block.collect());
                    self.flush(&mut content, &mut blocks, &mut id, &phase);
                    // A sealed signature already refers to the ID.
                    let id = id.take_if(|id| id.starts_with(CODE));
                    let id = id.unwrap_or_else(|| super::id(CODE));
                    self.keep_block(&id, block);
                    let mut native = json!({
                        "type": "code_interpreter_call", "id": id, "code": code,
                        "container_id": "", "outputs": null, "status": code_status(None),
                    });
                    self.report
                        .defaulted("container_id", "the container of the code is unknown");
                    if let Some(Content::CodeResult { outcome, output }) =
                        next.map(|next| next.body)
                    {
                        native["outputs"] = json!([{"type": "logs", "logs": output}]);
                        native["status"] = code_status(Some(&outcome)).into();
                    }
                    self.out.push(native);
                }
                Content::CodeResult { .. } => {
                    self.report.loss("code", "a result apart from its code");
                }
                _ => self.report.loss("content", "content without an equivalent"),
            }
        }
        self.flush(&mut content, &mut blocks, &mut id, &phase);
        Ok(())
    }

    fn keep_block(&mut self, id: &str, block: Option<Value>) {
        if let Some(block) = block {
            let kept = self.options.replay.keep(id, block.to_string());
            self.unkept(!kept);
        }
    }

    fn flush(
        &mut self,
        content: &mut Vec<Value>,
        blocks: &mut Vec<Value>,
        id: &mut Option<String>,
        phase: &Option<String>,
    ) {
        let block = replay::join(std::mem::take(blocks));
        if content.is_empty() {
            if block.is_none() {
                return;
            }
            // A signature without text still needs an item that refers to it.
            content.push(output_text_of(String::new()));
        }
        let id = id.take_if(|id| !id.starts_with(CODE));
        let id = id.unwrap_or_else(|| super::id("msg_"));
        self.keep_block(&id, block);
        let mut native = json!({
            "type": "message", "role": "assistant", "status": "completed",
            "id": id, "content": std::mem::take(content),
        });
        if let Some(phase) = phase {
            native["phase"] = phase.as_str().into();
        }
        self.out.push(native);
    }

    fn text(&mut self, part: Part) -> Value {
        let Content::Text(text) = part.body else {
            return Value::Null;
        };
        let citations = part.citations.iter();
        let annotations: Vec<_> = citations
            .filter_map(|citation| annotation(citation, &text, self.report))
            .collect();
        // Tokens are reported for the whole answer, in order.
        let mut logprobs = Vec::new();
        let mut covered = 0;
        while covered < text.len()
            && let Some(token) = self.logprobs.next()
        {
            covered += token.token.text.len();
            logprobs.push(logprob(&token));
        }
        let mut native = output_text_of(text);
        native["annotations"] = annotations.into();
        native["logprobs"] = logprobs.into();
        native
    }
}

fn output_text_of(text: String) -> Value {
    json!({"type": "output_text", "text": text, "annotations": [], "logprobs": []})
}

fn sources(result: Option<ToolResult>) -> Vec<Value> {
    let Some(ToolOutput::Parts(parts)) = result.map(|result| result.output) else {
        return Vec::new();
    };
    let sources = parts.into_iter().filter_map(|part| match part.body {
        Content::SearchResult { source, .. } => Some(json!({"type": "url", "url": source})),
        _ => None,
    });
    sources.collect()
}

pub(crate) fn annotation(citation: &Citation, text: &str, report: &mut Report) -> Option<Value> {
    let mut native = match &citation.source {
        source if let Some((url, title)) = link(source) => {
            json!({"type": "url_citation", "title": title, "url": url})
        }
        CitationSource::File {
            id,
            filename,
            container,
            page,
        } => {
            if page.is_some() {
                report.loss("citations.page", "the client has no page of a cited file");
            }
            file(id, filename, container)
        }
        CitationSource::Document {
            title,
            file_id: Some(id),
            ..
        } => {
            report.loss(
                "citations.document",
                "the place within the cited document is not carried",
            );
            file(id, title, &None)
        }
        _ => {
            report.loss("citations", "documents of the request cannot be cited");
            return None;
        }
    };
    cite::unquoted(citation, report);
    let (start, end) = cite::position(citation, text, report);
    if native["type"] == "file_citation" {
        native["index"] = end.into();
    } else {
        native["start_index"] = start.into();
        native["end_index"] = end.into();
    }
    Some(native)
}

fn file(id: &str, filename: &Option<String>, container: &Option<String>) -> Value {
    let filename = filename.as_deref().unwrap_or_default();
    match container {
        Some(container) => json!({
            "type": "container_file_citation", "container_id": container, "file_id": id,
            "filename": filename,
        }),
        None => json!({"type": "file_citation", "file_id": id, "filename": filename}),
    }
}
