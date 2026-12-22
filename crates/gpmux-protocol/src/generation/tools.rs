//! Tool declarations, invocations and results have independent identities and lifetimes.
use super::{CacheControl, Extension, Field, ImageConfig, Json, Part};
use bytes::Bytes;
use std::collections::BTreeMap;

pub struct Tool {
    pub name: String,
    pub description: Option<String>,
    pub kind: ToolKind,
    pub execution: Execution,
    pub cache_control: Option<CacheControl>,
    pub defer_loading: Option<bool>,
    pub extensions: Vec<Extension>,
}

pub enum Execution {
    Client,
    Server,
    Unspecified,
}

pub enum ToolKind {
    Function {
        parameters: Field<Json>,
        strict: Field<bool>,
        response_schema: Option<Json>,
        examples: Vec<Json>,
    },
    Custom {
        grammar: Option<Grammar>,
    },
    Namespace(Vec<Tool>),
    WebSearch {
        allowed_domains: Vec<String>,
        blocked_domains: Vec<String>,
        context_size: Option<String>,
        max_uses: Option<u32>,
    },
    WebFetch {
        max_uses: Option<u32>,
        allowed_domains: Vec<String>,
    },
    FileSearch {
        stores: Vec<String>,
        max_results: Option<u32>,
        filter: Option<Json>,
    },
    CodeExecution {
        container: Option<String>,
        files: Vec<String>,
    },
    ImageGeneration(Box<ImageConfig>),
    Computer {
        width: Option<u32>,
        height: Option<u32>,
        environment: Option<String>,
    },
    Shell,
    TextEditor,
    ApplyPatch,
    Memory,
    ToolSearch,
    Mcp {
        server: String,
        allowed_tools: Option<Vec<String>>,
        approval: Option<Approval>,
    },
    Extension(Extension),
}

pub struct Grammar {
    pub syntax: String,
    pub definition: String,
}

pub enum Approval {
    Always,
    Never,
    ForTools(Vec<String>),
}

pub enum ToolChoice {
    Auto,
    None,
    Required,
    Named(ToolName),
    Allowed {
        required: bool,
        tools: Vec<ToolName>,
    },
}

pub struct ToolName {
    pub namespace: Option<String>,
    pub name: String,
}

pub struct ToolCall {
    /// Some protocols omit the call ID or provide it only in a later event.
    pub call_id: Option<String>,
    pub tool: ToolName,
    pub execution: Execution,
    pub input: ToolInput,
    pub extensions: Vec<Extension>,
}

pub enum ToolInput {
    /// Keep JSON text exactly as supplied, including invalid model-produced arguments.
    Arguments(Bytes),
    Object(Json),
    Text(String),
    Code {
        language: Option<String>,
        source: String,
    },
    Shell {
        commands: Vec<String>,
        environment: BTreeMap<String, String>,
    },
    Search {
        queries: Vec<String>,
    },
    Approval {
        request_id: String,
        approved: bool,
        reason: Option<String>,
    },
    Extension(Extension),
}

pub struct ToolResult {
    pub call_id: Option<String>,
    pub tool: Option<ToolName>,
    pub is_error: Option<bool>,
    pub output: ToolOutput,
    pub extensions: Vec<Extension>,
}

pub enum ToolOutput {
    Text(String),
    Json(Json),
    Parts(Vec<Part>),
    Error {
        code: Option<String>,
        message: String,
    },
    ApprovalRequired {
        request_id: String,
    },
    Extension(Extension),
}
