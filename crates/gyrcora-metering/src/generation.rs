//! Decode only metadata and usage. Content, tools and media stay in the caller's buffer.
use crate::{Meter, Metric::*, Observe, Part, RequestFacts, tools::Item};
use gyrcora_protocol::{
    Dialect,
    claude::{generate_content as claude, stream},
    gemini::generate_content as gemini,
    openai::{
        chat,
        responses::{self, stream::StreamEvent, websocket},
    },
};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

pub(crate) fn wire_name(value: &impl Serialize) -> Option<String> {
    match serde_json::to_value(value).ok()? {
        Value::String(name) => Some(name),
        _ => None,
    }
}

impl Observe for chat::GenerateContentRequestBody {
    fn observe(&self, m: &mut Meter) {
        m.usage.request = RequestFacts {
            model: Some(self.model.clone()),
            service_tier: wire_name(&self.service_tier),
            ..Default::default()
        };
    }
}

impl Observe for responses::GenerateContentRequestBody {
    fn observe(&self, m: &mut Meter) {
        m.usage.request = RequestFacts {
            model: self.model.clone(),
            service_tier: wire_name(&self.service_tier),
            ..Default::default()
        };
    }
}

impl Observe for claude::GenerateContentRequestBody {
    fn observe(&self, m: &mut Meter) {
        m.usage.request = RequestFacts {
            model: Some(self.model.clone()),
            service_tier: wire_name(&self.service_tier),
            ..Default::default()
        };
    }
}

impl Observe for gemini::GenerateContentRequestBody {
    fn observe(&self, m: &mut Meter) {
        // Gemini selects its model in the URL.
        m.usage.request.service_tier = wire_name(&self.service_tier);
    }
}

impl Meter {
    pub(crate) fn generation<'de, D: Deserializer<'de>>(
        &mut self,
        part: Part,
        de: D,
    ) -> Result<(), D::Error> {
        match (self.operation.dialect(), part) {
            (Dialect::OpenAiResponses, Part::Event) => {
                let e = ResponseEvent::deserialize(de)?;
                match e.kind {
                    ResponseKind::Terminal => {
                        if let Some(r) = e.response {
                            r.apply(self);
                        }
                    }
                    ResponseKind::Item => {
                        if let Some(item) = e.item {
                            self.item(item);
                        }
                    }
                    ResponseKind::Other => {}
                }
            }
            (Dialect::OpenAi | Dialect::OpenAiChat | Dialect::OpenAiResponses, _) => {
                OpenAi::deserialize(de)?.apply(self)
            }
            (Dialect::Claude, Part::Event) => {
                let e = ClaudeEvent::deserialize(de)?;
                match e.kind {
                    ClaudeKind::Start => {
                        if let Some(msg) = e.message {
                            self.awaiting_stop = true;
                            msg.apply(self);
                        }
                    }
                    ClaudeKind::Block => {
                        if let Some(block) = e.content_block {
                            self.item(block);
                        }
                    }
                    ClaudeKind::Delta => {
                        if let Some(delta) = e.usage {
                            delta.observe(self);
                        }
                    }
                    ClaudeKind::Stop => self.awaiting_stop = false,
                    ClaudeKind::Error => self.incomplete(),
                    _ => {}
                }
            }
            (Dialect::Claude, _) => Claude::deserialize(de)?.apply(self),
            (Dialect::Gemini, _) => {
                let r = Gemini::deserialize(de)?;
                self.model(r.model_version.as_deref());
                for c in r.candidates.unwrap_or_default() {
                    if let Some(content) = c.content {
                        for p in content.parts.unwrap_or_default() {
                            if let Some(blob) = p.inline_data {
                                self.inline_image(&blob.mime_type, p.thought);
                            }
                        }
                    }
                }
                if let Some(usage) = r.usage_metadata {
                    usage.observe(self);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn snapshot(
        &mut self,
        input: Option<i64>,
        cached: Option<i64>,
        written: Option<i64>,
        output: Option<i64>,
    ) {
        // Gemini media parts are emitted separately from cumulative token snapshots.
        self.usage.quantities.retain(|k, _| matches!(k, Images));
        if let Some(total) = input {
            let cached = cached.unwrap_or(0);
            let written = written.unwrap_or(0);
            if cached >= 0 && written >= 0 && total >= cached && total - cached >= written {
                self.set(InputTokens, Some(total - cached - written));
            } else {
                self.incomplete();
            }
        }
        self.set(CacheReadTokens, cached);
        self.set(CacheWriteTokens, written);
        self.set(OutputTokens, output);
    }
}

#[derive(Deserialize)]
enum ResponseKind {
    #[serde(
        rename = "response.completed",
        alias = "response.failed",
        alias = "response.incomplete"
    )]
    Terminal,
    #[serde(rename = "response.output_item.done")]
    Item,
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct ResponseEvent {
    #[serde(rename = "type")]
    kind: ResponseKind,
    response: Option<OpenAi>,
    item: Option<Item>,
}

#[derive(Deserialize)]
struct OpenAi {
    model: Option<String>,
    service_tier: Option<String>,
    usage: Option<OpenAiUsage>,
    tool_usage: Option<ToolUsage>,
    output: Option<Vec<Item>>,
}

#[derive(Deserialize)]
pub(crate) struct ToolUsage {
    web_search: Option<SearchUsage>,
}

#[derive(Deserialize)]
struct SearchUsage {
    num_requests: Option<i64>,
}

impl Observe for ToolUsage {
    fn observe(&self, m: &mut Meter) {
        // Present in every answer, with zero if there was no search.
        let count = self.web_search.as_ref().and_then(|s| s.num_requests);
        m.set(WebSearches, count.filter(|n| *n != 0));
    }
}

impl OpenAi {
    fn apply(self, m: &mut Meter) {
        m.model(self.model.as_deref());
        if self.service_tier.is_some() {
            m.usage.actual_service_tier = self.service_tier;
        }
        if let Some(u) = self.usage {
            u.observe(m);
            if let Some(t) = self.tool_usage {
                t.observe(m);
            }
        }
        m.items(self.output.unwrap_or_default());
    }
}

#[derive(Deserialize)]
pub(crate) struct OpenAiUsage {
    #[serde(alias = "prompt_tokens")]
    input_tokens: Option<i64>,
    #[serde(alias = "completion_tokens")]
    output_tokens: Option<i64>,
    #[serde(alias = "prompt_tokens_details", alias = "input_token_details")]
    input_tokens_details: Option<Input>,
    #[serde(alias = "completion_tokens_details", alias = "output_token_details")]
    output_tokens_details: Option<Output>,
    server_tool_use: Option<ServerTools>,
    server_tool_use_details: Option<ServerTools>,
}

/// Counted by some vendors beside the tokens of Chat and Responses.
#[derive(Deserialize)]
struct ServerTools {
    web_search_requests: Option<i64>,
}

#[derive(Deserialize)]
struct Input {
    cached_tokens: Option<i64>,
    cache_write_tokens: Option<i64>,
    cache_write_tokens_details: Option<responses::CacheWriteTokensDetails>,
    cached_tokens_details: Option<Cached>,
    audio_tokens: Option<i64>,
    image_tokens: Option<i64>,
}

#[derive(Deserialize)]
struct Cached {
    audio_tokens: Option<i64>,
    image_tokens: Option<i64>,
}

#[derive(Deserialize)]
struct Output {
    reasoning_tokens: Option<i64>,
    audio_tokens: Option<i64>,
}

impl Observe for OpenAiUsage {
    fn observe(&self, m: &mut Meter) {
        if self.input_tokens.is_none() && self.output_tokens.is_none() {
            return;
        }
        let i = self.input_tokens_details.as_ref();
        m.snapshot(
            self.input_tokens,
            i.and_then(|d| d.cached_tokens),
            // The native Responses DTO defaults an omitted write count to zero.
            i.and_then(|d| match m.operation.dialect() {
                Dialect::OpenAiResponses => Some(d.cache_write_tokens.unwrap_or_default()),
                _ => d.cache_write_tokens,
            }),
            self.output_tokens,
        );
        if let Some(i) = i {
            m.set(AudioInputTokens, i.audio_tokens);
            m.set(ImageInputTokens, i.image_tokens);
            if let Some(cached) = &i.cached_tokens_details {
                m.set(CachedAudioInputTokens, cached.audio_tokens);
                m.set(CachedImageInputTokens, cached.image_tokens);
            }
            if let Some(t) = &i.cache_write_tokens_details {
                t.observe(m);
            }
        }
        if let Some(o) = &self.output_tokens_details {
            m.set(ReasoningTokens, o.reasoning_tokens);
            m.set(AudioOutputTokens, o.audio_tokens);
        }
        let tools = self.server_tool_use_details.as_ref();
        if let Some(tools) = tools.or(self.server_tool_use.as_ref()) {
            m.set(WebSearches, tools.web_search_requests);
        }
    }
}

impl Observe for responses::CacheWriteTokensDetails {
    fn observe(&self, m: &mut Meter) {
        m.set(CacheWrite30mTokens, Some(self.ttl_30m_tokens));
        m.set(CacheWrite12hTokens, Some(self.ttl_12h_tokens));
    }
}

impl Observe for chat::GenerateContentResponseBody {
    fn observe(&self, m: &mut Meter) {
        m.model(Some(&self.model));
        m.usage.actual_service_tier = wire_name(&self.service_tier);
        if let Some(u) = &self.usage {
            let i = u.prompt_tokens_details.as_ref();
            m.snapshot(
                Some(u.prompt_tokens),
                i.and_then(|d| d.cached_tokens),
                i.and_then(|d| d.cache_write_tokens),
                Some(u.completion_tokens),
            );
            if let Some(i) = i {
                m.set(AudioInputTokens, i.audio_tokens);
                m.set(ImageInputTokens, i.image_tokens);
            }
            if let Some(o) = &u.completion_tokens_details {
                m.set(ReasoningTokens, o.reasoning_tokens);
                m.set(AudioOutputTokens, o.audio_tokens);
            }
        }
    }
}

impl Observe for chat::ChatCompletionChunk {
    fn observe(&self, m: &mut Meter) {
        m.model(Some(&self.model));
        if self.service_tier.is_some() {
            m.usage.actual_service_tier = wire_name(&self.service_tier);
        }
        if let Some(Some(u)) = &self.usage {
            let i = u.prompt_tokens_details.as_ref().and_then(Option::as_ref);
            m.snapshot(
                Some(u.prompt_tokens),
                i.and_then(|d| d.cached_tokens.flatten()),
                i.and_then(|d| d.cache_write_tokens.flatten()),
                Some(u.completion_tokens),
            );
            if let Some(i) = i {
                m.set(AudioInputTokens, i.audio_tokens.flatten());
                m.set(ImageInputTokens, i.image_tokens.flatten());
            }
            if let Some(Some(o)) = &u.completion_tokens_details {
                m.set(ReasoningTokens, o.reasoning_tokens.flatten());
                m.set(AudioOutputTokens, o.audio_tokens.flatten());
            }
        }
    }
}

impl Observe for responses::GenerateContentResponseBody {
    fn observe(&self, m: &mut Meter) {
        m.model(Some(&self.model));
        m.usage.actual_service_tier = wire_name(&self.service_tier);
        if let Some(Some(u)) = &self.usage {
            let i = &u.input_tokens_details;
            m.snapshot(
                Some(u.input_tokens),
                Some(i.cached_tokens),
                Some(i.cache_write_tokens),
                Some(u.output_tokens),
            );
            if let Some(t) = &i.cache_write_tokens_details {
                t.observe(m);
            }
            m.set(
                ReasoningTokens,
                Some(u.output_tokens_details.reasoning_tokens),
            );
            if let Some(t) = &self.tool_usage {
                m.set(
                    WebSearches,
                    Some(t.web_search.num_requests).filter(|n| *n != 0),
                );
            }
        }
        m.items(self.output.iter().filter_map(Item::of));
    }
}

impl Observe for StreamEvent {
    fn observe(&self, m: &mut Meter) {
        match self {
            Self::Completed(e) => e.response.observe(m),
            Self::Incomplete(e) => e.response.observe(m),
            Self::Failed(e) => e.response.observe(m),
            Self::OutputItemDone(e) => {
                if let Some(item) = Item::of(&e.item) {
                    m.item(item);
                }
            }
            _ => {}
        }
    }
}

impl Observe for websocket::RequestMessage {
    fn observe(&self, m: &mut Meter) {
        if let websocket::ClientEvent::ResponseCreate(req) = &self.event {
            req.observe(m);
        }
    }
}

impl Observe for websocket::ServerMessage {
    fn observe(&self, m: &mut Meter) {
        if let websocket::ServerEvent::Response(event) = &self.event {
            event.observe(m);
        }
    }
}

#[derive(Deserialize)]
enum ClaudeKind {
    #[serde(rename = "message_start")]
    Start,
    #[serde(rename = "message_delta")]
    Delta,
    #[serde(rename = "content_block_start")]
    Block,
    #[serde(rename = "message_stop")]
    Stop,
    #[serde(rename = "error")]
    Error,
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct ClaudeEvent {
    #[serde(rename = "type")]
    kind: ClaudeKind,
    message: Option<Claude>,
    content_block: Option<Item>,
    usage: Option<stream::MessageDeltaUsage>,
}

#[derive(Deserialize)]
struct Claude {
    model: Option<String>,
    usage: Option<claude::Usage>,
    content: Option<Vec<Item>>,
}

impl Claude {
    fn apply(self, m: &mut Meter) {
        m.model(self.model.as_deref());
        if let Some(u) = self.usage {
            u.observe(m);
        }
        m.items(self.content.unwrap_or_default());
    }
}

impl Observe for claude::GenerateContentResponseBody {
    fn observe(&self, m: &mut Meter) {
        m.model(Some(&self.model));
        self.usage.observe(m);
        m.items(self.content.iter().filter_map(Item::of));
    }
}

impl Observe for claude::Usage {
    fn observe(&self, m: &mut Meter) {
        m.set(InputTokens, Some(self.input_tokens));
        m.set(OutputTokens, Some(self.output_tokens));
        m.set(CacheReadTokens, self.cache_read_input_tokens.flatten());
        m.set(CacheWriteTokens, self.cache_creation_input_tokens.flatten());
        if let Some(Some(c)) = &self.cache_creation {
            m.set(CacheWrite5mTokens, Some(c.ephemeral_5m_input_tokens));
            m.set(CacheWrite1hTokens, Some(c.ephemeral_1h_input_tokens));
        }
        if let Some(Some(d)) = &self.output_tokens_details {
            m.set(ReasoningTokens, Some(d.thinking_tokens));
        }
        if let Some(Some(t)) = &self.server_tool_use {
            t.observe(m);
        }
        m.usage.actual_service_tier = wire_name(&self.service_tier);
    }
}

impl Observe for claude::ServerToolUsage {
    fn observe(&self, m: &mut Meter) {
        m.set(WebSearches, Some(self.web_search_requests));
        m.set(WebFetches, Some(self.web_fetch_requests));
    }
}

impl Observe for stream::MessageDeltaUsage {
    fn observe(&self, m: &mut Meter) {
        m.set(InputTokens, self.input_tokens.flatten());
        m.set(OutputTokens, Some(self.output_tokens));
        m.set(CacheReadTokens, self.cache_read_input_tokens.flatten());
        m.set(CacheWriteTokens, self.cache_creation_input_tokens.flatten());
        if let Some(Some(d)) = &self.output_tokens_details {
            m.set(ReasoningTokens, Some(d.thinking_tokens));
        }
        if let Some(Some(t)) = &self.server_tool_use {
            t.observe(m);
        }
    }
}

impl Observe for stream::StreamEvent {
    fn observe(&self, m: &mut Meter) {
        match self {
            Self::MessageStart(e) => {
                m.awaiting_stop = true;
                m.model(Some(&e.message.model));
                e.message.usage.observe(m);
            }
            Self::MessageDelta(e) => e.usage.observe(m),
            Self::ContentBlockStart(e) => {
                if let Some(block) = Item::of(&e.content_block) {
                    m.item(block);
                }
            }
            Self::MessageStop(_) => m.awaiting_stop = false,
            Self::Error(_) => m.incomplete(),
            _ => {}
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Gemini {
    candidates: Option<Vec<Candidate>>,
    #[serde(alias = "model_version")]
    model_version: Option<String>,
    #[serde(alias = "usage_metadata")]
    usage_metadata: Option<gemini::UsageMetadata>,
}

#[derive(Deserialize)]
struct Candidate {
    content: Option<Content>,
}
#[derive(Deserialize)]
struct Content {
    parts: Option<Vec<MediaPart>>,
}
#[derive(Deserialize)]
struct MediaPart {
    thought: Option<bool>,
    #[serde(alias = "inlineData")]
    inline_data: Option<Blob>,
}
#[derive(Deserialize)]
struct Blob {
    #[serde(alias = "mimeType")]
    mime_type: String,
}

impl Meter {
    fn inline_image(&mut self, mime: &str, thought: Option<bool>) {
        if thought != Some(true) && mime.starts_with("image/") {
            *self.usage.quantities.entry(Images).or_default() += 1;
        }
    }
}

impl Observe for gemini::GenerateContentResponseBody {
    fn observe(&self, m: &mut Meter) {
        m.model(self.model_version.as_deref());
        for c in self.candidates.as_deref().unwrap_or_default() {
            if let Some(parts) = c.content.as_ref().and_then(|c| c.parts.as_ref()) {
                for p in parts {
                    if let Some(blob) = &p.inline_data {
                        m.inline_image(&blob.mime_type, p.thought);
                    }
                }
            }
        }
        if let Some(u) = &self.usage_metadata {
            u.observe(m);
        }
    }
}

impl Observe for gemini::UsageMetadata {
    fn observe(&self, m: &mut Meter) {
        let output = match (self.candidates_token_count, self.thoughts_token_count) {
            (None, None) => None,
            (a, b) => {
                let (a, b) = (a.unwrap_or(0), b.unwrap_or(0));
                if a < 0 || b < 0 || a.checked_add(b).is_none() {
                    m.incomplete();
                    None
                } else {
                    Some(a + b)
                }
            }
        };
        if self.prompt_token_count.is_none()
            && output.is_none()
            && self.thoughts_token_count.is_none()
            && self.prompt_tokens_details.is_none()
            && self.candidates_tokens_details.is_none()
        {
            return;
        }
        m.snapshot(
            self.prompt_token_count,
            self.cached_content_token_count,
            None,
            output,
        );
        m.set(ReasoningTokens, self.thoughts_token_count);
        m.set(ToolInputTokens, self.tool_use_prompt_token_count);
        m.modalities(self.prompt_tokens_details.as_deref(), true);
        m.cached_media(self.cache_tokens_details.as_deref());
        m.modalities(self.candidates_tokens_details.as_deref(), false);
        m.usage.actual_service_tier = wire_name(&self.service_tier);
    }
}
