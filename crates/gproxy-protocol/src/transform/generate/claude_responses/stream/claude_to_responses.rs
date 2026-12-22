pub use super::context::ClaudeToResponsesContext;
use super::{
    common::{
        Budget, StreamEnd, StreamLimits, declared, id, invalid, item_id, limit, measure,
        normalize_arguments,
    },
    context::{annotations, clean_context, clone_response_context},
    response_events::ResponseEvents,
    usage::ClaudeProgress,
};
use crate::{
    transform::generate::stream::claude::{ClaudeStreamCollector, ClaudeStreamLimits},
    transform::{
        Converted, Report, TransformError,
        identity::{IdentityFlow, IdentityRole, TargetIdPolicy},
    },
    wire::{
        claude::{generate_content as c, stream as cs},
        openai::responses::{input as i, response as r, stream as s},
    },
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub(super) struct Block {
    pub output_index: Option<i64>,
    pub item: Option<r::ResponseOutputItem>,
    pub closed: bool,
    pub deferred: bool,
}

pub struct ClaudeToResponsesStream {
    source: Option<ClaudeStreamCollector>,
    pub(super) context: ClaudeToResponsesContext,
    pub(super) events: ResponseEvents,
    pub(super) flow: IdentityFlow,
    pub(super) policy: TargetIdPolicy,
    pub(super) budget: Budget,
    pub(super) limits: StreamLimits,
    pub(super) blocks: BTreeMap<i64, Block>,
    pub(super) output_items: usize,

    pub(super) argument_bytes: usize,
    pub(super) client_tools: crate::transform::generate::client_tools::Bindings,
    pub(super) deferred_block: Option<i64>,
    pub(super) deferred_bytes: usize,
    pending_events: BTreeMap<usize, (cs::StreamEvent, usize)>,
    pending_blocks: BTreeMap<i64, VecDeque<usize>>,
    next_pending: usize,
    pub(super) mcp_calls: BTreeMap<String, i64>,
    pub(super) mcp_results: BTreeSet<String>,
    usage: ClaudeProgress,
    failed: bool,
    stopped: bool,
    estimated_tokens: bool,
}

impl ClaudeToResponsesStream {
    pub fn new(
        context: impl Into<ClaudeToResponsesContext>,
        flow: IdentityFlow,
        limits: StreamLimits,
    ) -> Result<Self, TransformError> {
        Self::new_with_policy(
            context,
            flow,
            limits,
            TargetIdPolicy::new(crate::Dialect::OpenAi),
        )
    }
    pub fn new_with_policy(
        context: impl Into<ClaudeToResponsesContext>,
        flow: IdentityFlow,
        limits: StreamLimits,
        policy: TargetIdPolicy,
    ) -> Result<Self, TransformError> {
        if policy.dialect != crate::Dialect::OpenAi {
            return Err(TransformError::shape(
                "stream.policy",
                "target policy dialect mismatch",
            ));
        }

        let context = clean_context(context.into(), limits)?;
        let client_tools = crate::transform::generate::client_tools::Bindings::for_target(
            &context.response.request,
            crate::Dialect::Claude,
        )?;
        Ok(Self {
            source: Some(ClaudeStreamCollector::new(ClaudeStreamLimits {
                max_text_bytes: limits.max_bytes,
                max_json_bytes: limits.max_bytes,
            })),
            context,
            events: ResponseEvents::new(limits),
            flow,
            policy,
            budget: Budget::new(limits),
            limits,
            blocks: BTreeMap::new(),
            output_items: 0,

            argument_bytes: 0,
            client_tools,
            deferred_block: None,
            deferred_bytes: 0,
            pending_events: BTreeMap::new(),
            pending_blocks: BTreeMap::new(),
            next_pending: 0,
            mcp_calls: BTreeMap::new(),
            mcp_results: BTreeSet::new(),
            usage: Default::default(),
            failed: false,
            stopped: false,
            estimated_tokens: false,
        })
    }
    pub fn identities(&self) -> &IdentityFlow {
        &self.flow
    }
    pub fn push(
        &mut self,
        event: cs::StreamEvent,
    ) -> Result<Converted<Vec<s::StreamEvent>>, TransformError> {
        if self.failed || self.stopped {
            self.failed = true;
            return Err(invalid("event after message_stop or failure"));
        }
        let result = self.inner(declared(event));
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    fn inner(
        &mut self,
        event: cs::StreamEvent,
    ) -> Result<Converted<Vec<s::StreamEvent>>, TransformError> {
        self.budget.input(&event)?;
        self.source
            .as_mut()
            .ok_or_else(|| invalid("source consumed"))?
            .push(event.clone())?;
        let mut out = Vec::new();
        // The collector accepted a message_delta with a block still open: a
        // cut-off strict tool call. A deferred one was never sent, so it goes.
        if matches!(event, cs::StreamEvent::MessageDelta(_))
            && let Some(index) = self.deferred_block.take()
        {
            self.blocks.remove(&index);
            self.output_items -= 1;
        }
        if self.deferred_block.is_some() && block_index(&event) != self.deferred_block {
            let size = measure(
                &event,
                self.limits
                    .max_pending
                    .saturating_sub(self.argument_bytes)
                    .saturating_sub(self.deferred_bytes),
            )?;
            self.deferred_bytes += size;
            let ordinal = self.next_pending;
            self.next_pending = ordinal.checked_add(1).ok_or_else(limit)?;
            if let Some(index) = block_index(&event) {
                self.pending_blocks
                    .entry(index)
                    .or_default()
                    .push_back(ordinal);
            }
            self.pending_events.insert(ordinal, (event, size));
        } else {
            self.process(event, &mut out)?;
        }
        loop {
            let next = match self.deferred_block {
                Some(index) => self
                    .pending_blocks
                    .get(&index)
                    .and_then(|events| events.front())
                    .copied(),
                None => self.pending_events.first_key_value().map(|(key, _)| *key),
            };
            let Some(next) = next else { break };
            let (event, bytes) = self
                .pending_events
                .remove(&next)
                .expect("selected queued event");
            if let Some(index) = block_index(&event) {
                let events = self
                    .pending_blocks
                    .get_mut(&index)
                    .expect("queued block index");
                events.pop_front();
                if events.is_empty() {
                    self.pending_blocks.remove(&index);
                }
            }
            self.deferred_bytes -= bytes;
            self.process(event, &mut out)?;
        }
        Ok(Converted {
            value: out,
            report: Report::default(),
        })
    }
    fn process(
        &mut self,
        event: cs::StreamEvent,
        out: &mut Vec<s::StreamEvent>,
    ) -> Result<(), TransformError> {
        match event {
            cs::StreamEvent::MessageStart(v) => {
                self.usage.start(&v.message.usage)?;
                let id = id(
                    &mut self.flow,
                    &self.policy,
                    crate::Dialect::Claude,
                    IdentityRole::Response,
                    IdentityRole::Response,
                    Some(v.message.id),
                    0,
                )?;
                let mut base = clone_response_context(&self.context.response).into_response(
                    id,
                    self.context.response.created_at,
                    v.message.model,
                )?;
                base.status = Some(r::ResponseStatus::InProgress);
                base.usage = Some(None);
                measure(&base, self.limits.max_bytes)?;
                self.events.emit(&mut self.budget, out, |sequence_number| {
                    s::StreamEvent::Created(s::ResponseCreated {
                        sequence_number,
                        response: base,
                        rest: Default::default(),
                    })
                })?;
            }
            cs::StreamEvent::ContentBlockStart(v) => self.start_block(v, out)?,
            cs::StreamEvent::ContentBlockDelta(v) => match v.delta {
                cs::ContentBlockDelta::Text(vv) => self.payload(v.index, vv.text, out)?,
                cs::ContentBlockDelta::Thinking(vv) => {
                    self.estimated_tokens |= matches!(vv.estimated_tokens, Some(Some(_)));
                    self.payload(v.index, vv.thinking, out)?
                }
                cs::ContentBlockDelta::InputJson(vv) => {
                    self.payload(v.index, vv.partial_json, out)?
                }
                cs::ContentBlockDelta::Signature(_) | cs::ContentBlockDelta::Citations(_) => {}
                cs::ContentBlockDelta::Compaction(_) => {}
            },
            cs::StreamEvent::ContentBlockStop(v) => self.stop_block(v.index, out)?,
            cs::StreamEvent::MessageDelta(v) => self.usage.delta(&v.usage)?,
            cs::StreamEvent::MessageStop(_) => self.stopped = true,
            cs::StreamEvent::Ping(_) => {}
            cs::StreamEvent::Error(v) => {
                return Err(invalid(format!("{:?}: {}", v.error.type_, v.error.message)));
            }
        }
        Ok(())
    }
    pub fn finish(mut self) -> Result<StreamEnd<s::StreamEvent>, TransformError> {
        // A cut-off strict tool call stays open and is the last block; its
        // item was already announced, so it ends as an incomplete item.
        let cut_off = self
            .blocks
            .last_key_value()
            .and_then(|(index, block)| (!block.closed).then_some(*index));
        if self.failed
            || !self.stopped
            || !self.pending_events.is_empty()
            || self
                .blocks
                .iter()
                .any(|(index, block)| !block.closed && Some(*index) != cut_off)
        {
            return Err(invalid("failed stream or premature EOF"));
        }
        let cut_off = cut_off.and_then(|index| self.blocks.remove(&index));
        let mut source = self
            .source
            .take()
            .ok_or_else(|| invalid("source consumed"))?
            .finish()?
            .value;
        self.usage
            .finalize(&mut source.usage, self.context.response.usage)?;
        let refusal = source.stop_reason == c::StopReason::Refusal;
        let mut citation_report = Report::default();
        let citations = annotations(
            std::mem::take(&mut self.context.annotations),
            &source.content,
            &mut citation_report,
        )?;
        let converted = super::super::claude_to_responses_response(
            source,
            self.context.response,
            &mut self.flow.clone(),
            &self.policy,
        )?;
        let mut expected = converted.value;
        let mut report = converted.report;
        report
            .diagnostics
            .retain(|v| v.field != "content.citations");
        report.diagnostics.extend(citation_report.diagnostics);
        if self.estimated_tokens {
            report.omitted(
                "thinking_delta.estimated_tokens",
                "target stream has no thinking token estimate",
            );
        }
        if refusal {
            lower_refusal(&mut expected);
            report.changed("stop_reason","late Claude refusal preserves output text and maps the terminal to incomplete/content_filter");
        }
        for (source_index, block) in &self.blocks {
            let Some(index) = block.output_index else {
                continue;
            };
            let item = expected
                .output
                .get_mut(index as usize)
                .ok_or_else(|| invalid("missing canonical output item"))?;
            if item_id(item) != block.item.as_ref().and_then(item_id) {
                return Err(invalid("canonical item identity differs from emitted item"));
            }
            match (item, block.item.as_ref().unwrap()) {
                (
                    r::ResponseOutputItem::FunctionCall(target),
                    r::ResponseOutputItem::FunctionCall(actual),
                ) => target.arguments = checked_raw(&target.arguments, &actual.arguments)?,
                (
                    r::ResponseOutputItem::McpCall(target),
                    r::ResponseOutputItem::McpCall(actual),
                ) => target.arguments = checked_raw(&target.arguments, &actual.arguments)?,
                (r::ResponseOutputItem::Message(target), _) => {
                    if let Some(facts) = citations.get(&(*source_index as usize))
                        && let Some(i::OutputContent::Text(part)) = target.content.first_mut()
                    {
                        part.annotations = facts.clone();
                    }
                }
                _ => {}
            }
        }
        let cut_off = match cut_off {
            Some(Block {
                output_index: Some(index),
                item: Some(r::ResponseOutputItem::FunctionCall(mut call)),
                ..
            }) if index as usize == expected.output.len() => {
                call.status = Some(i::ItemStatus::Incomplete);
                expected
                    .output
                    .push(r::ResponseOutputItem::FunctionCall(call));
                report.changed(
                    "content.tool_use",
                    "cut-off tool call ends as an incomplete item with partial arguments",
                );
                true
            }
            // A call with no output item was never announced.
            Some(Block {
                output_index: None, ..
            })
            | None => false,
            Some(_) => return Err(invalid("open block is not a cut-off tool call")),
        };
        measure(&expected, self.limits.max_bytes)?;
        let mut out = Vec::new();
        if cut_off && let Some(item) = expected.output.last() {
            let index = expected.output.len() as i64 - 1;
            self.events
                .arguments_done(&mut self.budget, &mut out, index, item)?;
        }
        for (index, item) in expected.output.iter().cloned().enumerate() {
            self.events
                .item_done(&mut self.budget, &mut out, index as i64, item)?;
        }
        self.events
            .emit(&mut self.budget, &mut out, |sequence_number| {
                if expected.status == Some(r::ResponseStatus::Incomplete) {
                    s::StreamEvent::Incomplete(s::ResponseIncomplete {
                        sequence_number,
                        response: expected.clone(),
                        rest: Default::default(),
                    })
                } else {
                    s::StreamEvent::Completed(s::ResponseCompleted {
                        sequence_number,
                        response: expected.clone(),
                        rest: Default::default(),
                    })
                }
            })?;
        let mut actual = self.events.finish()?;
        // Partial arguments are not a JSON object; compare that item as sent.
        if cut_off && actual.output.pop() != expected.output.pop() {
            return Err(invalid(
                "native Responses output differs from canonical source conversion",
            ));
        }
        normalize_arguments(&mut actual)?;
        normalize_arguments(&mut expected)?;
        if actual != expected {
            return Err(invalid(
                "native Responses output differs from canonical source conversion",
            ));
        }
        Ok(StreamEnd {
            chunks: out,
            identities: self.flow,
            report,
        })
    }
}

fn lower_refusal(response: &mut r::GenerateContentResponseBody) {
    for item in &mut response.output {
        if let r::ResponseOutputItem::Message(message) = item {
            for part in &mut message.content {
                if let i::OutputContent::Refusal(value) = part {
                    *part = i::OutputContent::Text(super::response_events::text(
                        std::mem::take(&mut value.refusal),
                        Vec::new(),
                    ));
                }
            }
        }
    }
    response.status = Some(r::ResponseStatus::Incomplete);
    response.incomplete_details = Some(r::ResponseIncompleteDetails {
        reason: Some(r::ResponseIncompleteReason::ContentFilter),
        rest: Default::default(),
    });
}

fn block_index(event: &cs::StreamEvent) -> Option<i64> {
    match event {
        cs::StreamEvent::ContentBlockStart(v) => Some(v.index),
        cs::StreamEvent::ContentBlockDelta(v) => Some(v.index),
        cs::StreamEvent::ContentBlockStop(v) => Some(v.index),
        _ => None,
    }
}

fn checked_raw(canonical: &str, actual: &str) -> Result<String, TransformError> {
    let canonical: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(canonical).map_err(|e| invalid(e.to_string()))?;
    let parsed: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(actual).map_err(|e| invalid(e.to_string()))?;
    if canonical != parsed {
        return Err(invalid(
            "streamed arguments differ from actual native tool input",
        ));
    }
    Ok(actual.to_owned())
}
