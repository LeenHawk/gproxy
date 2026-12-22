//! Static field relationships and the corresponding per-call observations.
/// Static mapping tables and runtime reports share these rules for merges, splits, and defaults.
#[derive(Debug)]
pub struct Mapping {
    pub from: &'static [&'static str],
    pub to: &'static [&'static str],
    pub condition: &'static str,
    pub action: Action,
}

#[derive(Debug)]
pub enum Action {
    UnknownCapability(&'static str),
    Direct,
    Custom(&'static str),
    Default(&'static str),
    Lossy(&'static str),
    Ignored(&'static str),
    Unsupported(&'static str),
    Unimplemented(&'static str),
}

pub type Converted<T> = Result<Conversion<T>, ConversionError>;

#[must_use = "retain the applied mappings in the conversion report"]
pub struct Conversion<T> {
    pub value: T,
    pub applied: Vec<&'static Mapping>,
}

#[derive(Debug)]
pub struct ConversionError {
    pub field: String,
    pub rule: Option<&'static Mapping>,
    pub reason: String,
}

impl std::fmt::Display for ConversionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "conversion failed at {}: {}", self.field, self.reason)
    }
}

impl std::error::Error for ConversionError {}
