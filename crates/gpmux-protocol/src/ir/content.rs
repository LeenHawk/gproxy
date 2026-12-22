use super::{CacheMark, Citation, Media, TokenLogprob, ToolCall, ToolResult, Update};
use crate::Vendor;

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub role: Role,
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    System,
    Developer,
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub id: Option<String>,
    pub kind: PartKind,
    pub sealed: Option<Sealed>,
    pub cache: Option<CacheMark>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PartKind {
    Text(Text),
    Refusal(String),
    Reasoning(Reasoning),
    Media(Media),
    SearchResult(SearchResult),
    ToolCall(ToolCall),
    ToolResult(ToolResult),
    Update(Update),
    Compaction(Compaction),
    CompactHere,
    Reference(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sealed {
    pub issuer: Vendor,
    pub value: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Text {
    pub text: String,
    pub citations: Vec<Citation>,
    pub logprobs: Vec<TokenLogprob>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reasoning {
    pub blocks: Vec<ReasoningBlock>,
    pub redacted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReasoningBlock {
    pub kind: ReasoningKind,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReasoningKind {
    Full,
    Summary,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub source: String,
    pub title: Option<String>,
    pub texts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compaction {
    pub summary: Option<String>,
    pub sealed: Option<Sealed>,
}
