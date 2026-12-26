use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Between the server and the tool in a name that covers several servers.
const SEPARATOR: &str = "__";
/// What model APIs accept for a function name.
const MAX_NAME: usize = 64;

fn portable(name: &str) -> bool {
    name.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

pub const MAX_SERVER_ID: usize = 32;

/// A server ID is part of tool names and of the endpoint's path.
pub fn valid_server_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_SERVER_ID && portable(id)
}

/// `{server}__{tool}`, or none if clients would refuse the name.
pub fn exposed_name(server: &str, tool: &str) -> Option<String> {
    let name = format!("{server}{SEPARATOR}{tool}");
    (name.len() <= MAX_NAME && portable(&name)).then_some(name)
}

/// The possible servers of an exposed name with the tool of each. A server ID
/// may itself contain the separator.
pub fn resolve<'a>(
    exposed: &'a str,
    servers: impl IntoIterator<Item = &'a str>,
) -> impl Iterator<Item = (&'a str, &'a str)> {
    servers.into_iter().filter_map(move |server| {
        let tool = exposed.strip_prefix(server)?.strip_prefix(SEPARATOR)?;
        (!tool.is_empty()).then_some((server, tool))
    })
}

/// What calling a tool can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "ToolNature"))]
pub enum Nature {
    Read,
    /// Only adds.
    Write,
    /// May delete or overwrite.
    Destructive,
}

impl Nature {
    pub const ALL: [Self; 3] = [Self::Read, Self::Write, Self::Destructive];

    /// The operation name that access rules use for a call.
    pub fn operation(self) -> &'static str {
        match self {
            Self::Read => "mcp_read",
            Self::Write => "mcp_write",
            Self::Destructive => "mcp_destructive",
        }
    }
}

/// A tool as its server describes it, including fields unknown to the gateway.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Tool(Value);

impl Tool {
    pub(crate) fn new(value: Value) -> Option<Self> {
        value["name"].is_string().then_some(Self(value))
    }

    fn text(&self, pointer: &str) -> Option<&str> {
        self.0.pointer(pointer).and_then(Value::as_str)
    }

    pub fn name(&self) -> &str {
        self.text("/name").unwrap_or_default()
    }

    pub fn title(&self) -> Option<&str> {
        self.text("/title")
            .or_else(|| self.text("/annotations/title"))
    }

    pub fn description(&self) -> Option<&str> {
        self.text("/description")
    }

    /// The defaults of the specification apply: a tool is destructive unless
    /// the server says otherwise.
    pub fn declared(&self) -> Nature {
        let hint = |name: &str| self.0["annotations"][name].as_bool();
        if hint("readOnlyHint") == Some(true) {
            Nature::Read
        } else if hint("destructiveHint") == Some(false) {
            Nature::Write
        } else {
            Nature::Destructive
        }
    }

    pub fn offered(mut self, name: String, nature: Nature) -> Value {
        self.0["name"] = name.into();
        let annotations = &mut self.0["annotations"];
        if !annotations.is_object() {
            *annotations = Value::Object(Default::default());
        }
        annotations["readOnlyHint"] = (nature == Nature::Read).into();
        annotations["destructiveHint"] = (nature == Nature::Destructive).into();
        self.0
    }
}
