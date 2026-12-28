//! Items preserve response-level ordering. Content blocks preserve message-level ordering.
use super::{
    CacheControl, Field, OutputConfig, Reasoning, Tool, ToolCall, ToolResult, ToolSelector,
};
use crate::{Origin, media::Media};
use bytes::Bytes;

pub struct Item {
    /// Protocol item identity is independent of the call ID used for tool results.
    pub id: Option<String>,
    pub status: Option<String>,
    pub body: ItemBody,
}

pub enum ItemBody {
    Message(Message),
    Reasoning(Thought),
    ToolCall(ToolCall),
    ToolResult(ToolResult),
    Reference(String),
    Compaction {
        summary: Option<String>,
        encrypted: Option<Sealed>,
    },
    CompactionTrigger,
    Configuration(Box<ConfigurationUpdate>),
    AgentMessage {
        author: String,
        recipient: String,
        content: Vec<Part>,
    },
    AgentCall {
        agent: Option<String>,
        action: AgentAction,
        call_id: String,
        arguments: Bytes,
    },
    AgentResult {
        agent: Option<String>,
        action: AgentAction,
        call_id: String,
        content: Vec<Part>,
    },
    AddTools(Vec<Tool>),
    RemoveTools(Vec<ToolSelector>),
}

/// Applies at this point in the ordered history, never retroactively.
pub struct ConfigurationUpdate {
    pub agent: Option<String>,
    pub reasoning: Field<Reasoning>,
    pub output: Field<OutputConfig>,
    pub tools: Field<Vec<Tool>>,
}

pub enum AgentAction {
    Spawn,
    Interrupt,
    List,
    SendMessage,
    FollowUp,
    Wait,
}

pub struct Message {
    pub role: Role,
    pub name: Option<String>,
    pub phase: Option<String>,
    pub content: Vec<Part>,
}

pub enum Role {
    System,
    Developer,
    User,
    Assistant,
    Tool,
    Function,
}

pub struct Part {
    pub body: Content,
    /// A signature may belong to any part, including a tool call.
    pub signature: Option<Sealed>,
    pub cache_control: Option<CacheControl>,
    pub citations: Vec<Citation>,
}

pub enum Content {
    Text(String),
    Refusal(String),
    Reasoning(Thought),
    Media(Box<Attachment>),
    ToolCall(ToolCall),
    ToolResult(ToolResult),
    ToolReference(String),
    SearchResult {
        title: String,
        source: String,
        content: Vec<Part>,
        /// The issuer only accepts the result again together with this credential.
        encrypted: Option<Sealed>,
    },
    ExecutableCode {
        language: String,
        code: String,
    },
    CodeResult {
        outcome: String,
        output: String,
    },
}

pub struct Attachment {
    pub media: Media,
    pub filename: Option<String>,
    pub title: Option<String>,
    pub detail: Option<String>,
    pub resolution: Option<String>,
    pub transcript: Option<String>,
    pub video: Option<VideoClip>,
}

pub struct VideoClip {
    pub start: Option<std::time::Duration>,
    pub end: Option<std::time::Duration>,
    pub frames_per_second: Option<f64>,
}

pub struct Thought {
    pub text: Vec<String>,
    pub summary: Vec<String>,
    pub encrypted: Option<Sealed>,
    pub redacted: Option<Sealed>,
}

/// Reuse requires a compatible issuer and unchanged signed content.
#[derive(Clone)]
pub struct Sealed {
    pub source: Origin,
    pub model: Option<String>,
    pub value: Bytes,
}

/// Several sources of the same text are several citations with the same target.
#[derive(Clone)]
pub struct Citation {
    /// The supported text within its part. Without it only the source is known.
    pub target: Option<Span>,
    pub source: CitationSource,
    /// What the source says, never the text of the answer.
    pub quoted_text: Option<String>,
    /// The issuer only accepts the citation again together with this credential.
    pub replay: Option<Sealed>,
}

#[derive(Clone, PartialEq, Eq)]
pub enum CitationSource {
    Url {
        url: String,
        title: Option<String>,
    },
    File {
        id: String,
        filename: Option<String>,
        container: Option<String>,
        page: Option<u64>,
    },
    Document {
        index: usize,
        title: Option<String>,
        file_id: Option<String>,
        span: Span,
    },
    SearchResult {
        index: usize,
        source: String,
        title: Option<String>,
        span: Option<Span>,
    },
}

/// Preserve the source coordinate system until the referenced content is available.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: u64,
    pub end: u64,
    pub unit: Unit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Utf8Byte,
    Character,
    Page,
    Block,
    Millisecond,
}
