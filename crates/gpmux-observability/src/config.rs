use crate::Side;
use serde::{Deserialize, Serialize};

/// What to record on each side. The four switches are independent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptureConfig {
    pub downstream: SideCapture,
    pub upstream: SideCapture,
}

impl CaptureConfig {
    pub fn side(&self, side: Side) -> SideCapture {
        match side {
            Side::Downstream => self.downstream,
            Side::Upstream => self.upstream,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SideCapture {
    pub metadata: bool,
    /// Without `metadata`, bodies are attached to a record reduced by
    /// [`Record::without_metadata`](crate::Record::without_metadata).
    pub body: bool,
}

impl SideCapture {
    pub fn enabled(self) -> bool {
        self.metadata || self.body
    }
}
