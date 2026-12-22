use super::{Executor, FileRef, Media, Part, Sealed, ToolListing, ToolName};

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: ToolName,
    pub input: ToolInput,
    pub executor: Executor,
    pub caller: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ToolInput {
    Json(String),
    Text(String),
    Shell(ShellInput),
    Patch(Patch),
    Computer(Vec<ComputerAction>),
    WebSearch(WebSearchInput),
    WebFetch { url: String },
    Code(CodeInput),
    FileSearch { queries: Vec<String> },
    Image { prompt: Option<String> },
    ToolSearch { query: String },
    Mcp { server: String, arguments: String },
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShellInput {
    pub commands: Vec<String>,
    pub directory: Option<String>,
    pub timeout_ms: Option<u64>,
    pub max_output: Option<u64>,
    pub restart: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Patch {
    Create { path: String, diff: String },
    Update { path: String, diff: String },
    Delete { path: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebSearchInput {
    Search {
        queries: Vec<String>,
    },
    Open {
        url: Option<String>,
    },
    Find {
        url: Option<String>,
        pattern: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeInput {
    pub language: Option<String>,
    pub code: String,
    pub container: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComputerAction {
    Screenshot,
    CursorPosition,
    Move {
        to: Point,
    },
    Click {
        at: Option<Point>,
        button: Button,
        count: u8,
        keys: Vec<String>,
    },
    Press {
        at: Option<Point>,
        button: Button,
    },
    Release {
        at: Option<Point>,
        button: Button,
    },
    Drag {
        path: Vec<Point>,
        keys: Vec<String>,
    },
    Scroll {
        at: Option<Point>,
        dx: i64,
        dy: i64,
        keys: Vec<String>,
    },
    Type {
        text: String,
    },
    Key {
        keys: Vec<String>,
        hold_ms: Option<u64>,
    },
    Wait {
        ms: Option<u64>,
    },
    Zoom {
        from: Point,
        to: Point,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Point {
    pub x: i64,
    pub y: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolResult {
    pub call_id: String,
    pub name: Option<ToolName>,
    pub output: ToolOutput,
    pub state: Option<ToolState>,
    pub executor: Executor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolState {
    Running,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ToolOutput {
    Content(Vec<Part>),
    Shell(Vec<ShellOutput>),
    Computer(Media),
    WebSearch(Vec<WebHit>),
    WebFetch {
        url: String,
        document: Media,
    },
    Code(CodeOutput),
    FileSearch(Vec<FileHit>),
    Image {
        image: Media,
        revised_prompt: Option<String>,
    },
    Tools(Vec<ToolListing>),
    Error {
        code: Option<String>,
        message: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellOutput {
    pub stdout: String,
    pub stderr: String,
    pub exit: ShellExit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellExit {
    Code(i64),
    TimedOut,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebHit {
    pub url: String,
    pub title: Option<String>,
    pub age: Option<String>,
    pub text: Option<String>,
    pub sealed: Option<Sealed>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CodeOutput {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: Option<i64>,
    pub files: Vec<Media>,
    pub sealed: Option<Sealed>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileHit {
    pub file: Option<FileRef>,
    pub name: Option<String>,
    pub text: Option<String>,
    pub score: Option<f64>,
}
