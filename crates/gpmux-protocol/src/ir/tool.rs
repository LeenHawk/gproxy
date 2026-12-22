use super::Effort;
use super::{Audience, CacheMark, FileRef, ImageOptions, Verbosity, WebLocation};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub struct Tool {
    pub kind: ToolKind,
    pub cache: Option<CacheMark>,
    pub deferred: Option<bool>,
    pub callers: Vec<Audience>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ToolKind {
    Function(FunctionTool),
    Text(TextTool),
    Shell(ShellTool),
    ApplyPatch,
    TextEditor(TextEditorTool),
    Memory,
    Computer(ComputerTool),
    WebSearch(WebSearchTool),
    WebFetch(WebFetchTool),
    CodeExecution(CodeExecutionTool),
    FileSearch(FileSearchTool),
    ImageGeneration(ImageOptions),
    ToolSearch(ToolSearchTool),
    Mcp(McpTool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolName {
    pub namespace: Option<String>,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FunctionTool {
    pub name: ToolName,
    pub description: Option<String>,
    pub input: Option<Value>,
    pub output: Option<Value>,
    pub examples: Vec<Value>,
    pub strict: Option<bool>,
    pub background: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextTool {
    pub name: ToolName,
    pub description: Option<String>,
    pub grammar: Option<Grammar>,
    pub background: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grammar {
    pub syntax: GrammarSyntax,
    pub definition: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrammarSyntax {
    Lark,
    Regex,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Executor {
    Client,
    Upstream,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellTool {
    pub executor: Executor,
    pub container: Option<Container>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEditorTool {
    pub max_characters: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComputerTool {
    pub environment: Option<ComputerEnvironment>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComputerEnvironment {
    Browser,
    Desktop,
    Windows,
    Mac,
    Linux,
    Mobile,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct WebSearchTool {
    pub allowed_domains: Vec<String>,
    pub blocked_domains: Vec<String>,
    pub location: Option<WebLocation>,
    pub context: Option<Verbosity>,
    pub max_uses: Option<u64>,
    pub images: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct WebFetchTool {
    pub allowed_domains: Vec<String>,
    pub blocked_domains: Vec<String>,
    pub max_uses: Option<u64>,
    pub max_content_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeExecutionTool {
    pub container: Option<Container>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Container {
    Existing(String),
    New {
        files: Vec<FileRef>,
        memory_gb: Option<u32>,
        network: Option<Network>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Network {
    Disabled,
    Domains(Vec<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileSearchTool {
    pub stores: Vec<FileRef>,
    pub max_results: Option<u64>,
    pub filter: Option<FileFilter>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FileFilter {
    Compare {
        key: String,
        operator: Comparison,
        value: Value,
    },
    All(Vec<FileFilter>),
    Any(Vec<FileFilter>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comparison {
    Equal,
    NotEqual,
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
    In,
    NotIn,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolSearchTool {
    pub executor: Executor,
    pub method: Option<ToolSearchMethod>,
    pub description: Option<String>,
    pub input: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolSearchMethod {
    Regex,
    Bm25,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpTool {
    pub server: String,
    pub url: Option<String>,
    pub authorization: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub description: Option<String>,
    pub allowed: Option<Vec<String>>,
    pub approval: Option<McpApproval>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpApproval {
    Always,
    Never,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolRef {
    Named(ToolName),
    Builtin(Builtin),
    Mcp {
        server: String,
        name: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    Shell,
    ApplyPatch,
    TextEditor,
    Memory,
    Computer,
    WebSearch,
    WebFetch,
    CodeExecution,
    FileSearch,
    ImageGeneration,
    ToolSearch,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolPolicy {
    pub choice: Option<ToolChoice>,
    pub only: Option<Vec<ToolRef>>,
    pub parallel: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolChoice {
    Auto,
    None,
    Required,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Update {
    pub add: Vec<ToolListing>,
    pub remove: Vec<ToolRef>,
    pub effort: Option<Effort>,
    pub verbosity: Option<Verbosity>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ToolListing {
    Definition(Tool),
    Reference(ToolRef),
}
