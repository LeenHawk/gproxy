//! Tool declarations, invocations and results have independent identities and lifetimes.
use super::{CacheControl, Field, ImageConfig, Json, Part, Sealed};
use bytes::Bytes;

pub struct Tool {
    pub name: String,
    pub description: Option<String>,
    pub kind: ToolKind,
    pub execution: Execution,
    pub cache_control: Option<CacheControl>,
    pub defer_loading: Option<bool>,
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
        location: Option<Location>,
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
    /// The client searches tools that it has not declared yet, and declares what it
    /// found together with the result.
    Discovery {
        parameters: Field<Json>,
    },
    /// Refers to a tool that the same conversation has already declared.
    Reference(ToolSelector),
    Mcp {
        server: String,
        /// A public address without a credential. Unset until it is known.
        url: Option<String>,
        allowed_tools: Option<Vec<String>>,
        approval: Approval,
    },
}

pub struct Grammar {
    pub syntax: String,
    pub definition: String,
}

/// Approximate location of the user.
pub struct Location {
    pub city: Option<String>,
    pub region: Option<String>,
    pub country: Option<String>,
    pub timezone: Option<String>,
}

pub enum Approval {
    Always,
    Never,
    /// Needed for all tools but these.
    Except(Vec<String>),
}

impl ToolKind {
    pub fn class(&self) -> ToolClass {
        match self {
            Self::Function { .. } => ToolClass::Function,
            Self::Custom { .. } => ToolClass::Custom,
            Self::Namespace(_) => ToolClass::Namespace,
            _ => ToolClass::Builtin,
        }
    }
}

pub enum ToolChoice {
    Auto,
    None,
    Required,
    Named(ToolSelector),
    Allowed {
        required: bool,
        tools: Vec<ToolSelector>,
    },
}

#[derive(Clone)]
pub struct ToolName {
    pub namespace: Option<String>,
    pub name: String,
}

/// Tools of different classes can share a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolClass {
    Function,
    Custom,
    Namespace,
    /// Selected by its type, whoever runs it.
    Builtin,
}

/// The class is absent where the source protocol selects tools by name alone.
#[derive(Clone)]
pub struct ToolSelector {
    pub class: Option<ToolClass>,
    pub tool: ToolName,
}

impl From<ToolName> for ToolSelector {
    fn from(tool: ToolName) -> Self {
        Self { class: None, tool }
    }
}

/// Built-in tools with call types of their own that the client runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    Shell,
    LocalShell,
    ApplyPatch,
    ToolSearch,
}

impl Builtin {
    pub fn name(self) -> &'static str {
        match self {
            Self::Shell => "shell",
            Self::LocalShell => "local_shell",
            Self::ApplyPatch => "apply_patch",
            Self::ToolSearch => "tool_search",
        }
    }
}

pub struct ToolCall {
    /// Some protocols omit the call ID or provide it only in a later event.
    pub call_id: Option<String>,
    pub tool: ToolName,
    pub execution: Execution,
    pub input: ToolInput,
    pub signature: Option<Sealed>,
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
    /// The native action, operation or arguments of the call.
    Builtin {
        tool: Builtin,
        input: Json,
    },
    Search {
        queries: Vec<String>,
    },
    Approval {
        request_id: String,
        approved: bool,
        reason: Option<String>,
    },
}

pub struct ToolResult {
    pub call_id: Option<String>,
    pub tool: Option<ToolName>,
    pub is_error: Option<bool>,
    pub output: ToolOutput,
    pub signature: Option<Sealed>,
}

pub enum ToolOutput {
    Text(String),
    Json(Json),
    Parts(Vec<Part>),
    Error {
        code: Option<String>,
        message: String,
    },
    /// Tools found by a search. Those of the client's own search are declared from here on.
    Found(Vec<ToolSelector>),
    ApprovalRequired {
        request_id: String,
    },
}
