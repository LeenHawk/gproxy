use serde_json::Value;
use std::{collections::HashMap, sync::Arc};

/// All configuration at one revision, immutable. A call keeps the snapshot it
/// started with; a change publishes a new one. No secrets in here.
#[derive(Debug, Default)]
pub struct Snapshot {
    pub revision: i64,
    /// By key digest.
    pub callers: HashMap<[u8; 32], Arc<Caller>>,
    pub providers: HashMap<String, Arc<Provider>>,
    /// By the model name clients use.
    pub routes: HashMap<String, Vec<RouteEntry>>,
}

/// Whoever holds the API key. Users and organizations, when they return, are
/// resolved into this before the engine sees them.
#[derive(Debug, Clone)]
pub struct Caller {
    pub id: String,
    /// `None`: every model.
    pub models: Option<Vec<String>>,
}

#[derive(Debug)]
pub struct Provider {
    pub id: String,
    pub channel: String,
    pub base_url: Option<String>,
    pub config: Value,
    pub credentials: Vec<Credential>,
}

#[derive(Debug, Clone)]
pub struct Credential {
    pub id: String,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
pub struct RouteEntry {
    pub provider: String,
    pub upstream_model: String,
    /// Lower first; equal tiers share the load.
    pub tier: u32,
}
