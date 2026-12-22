use serde_json::Value;
use std::{collections::HashMap, sync::Arc};

#[derive(Debug, Default)]
pub struct Snapshot {
    pub revision: i64,
    pub callers: HashMap<[u8; 32], Arc<Caller>>,
    pub providers: HashMap<String, Arc<Provider>>,
    pub routes: HashMap<String, Vec<RouteEntry>>,
}

#[derive(Debug, Clone)]
pub struct Caller {
    pub id: String,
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
    pub tier: u32,
}
