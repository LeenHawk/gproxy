use crate::ir::CacheTtl;
use bytes::Bytes;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Usage {
    pub input: Option<u64>,
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
    pub cache_write_by_ttl: BTreeMap<CacheTtl, u64>,
    pub output: Option<u64>,
    pub reasoning: Option<u64>,
    pub audio_input: Option<u64>,
    pub audio_output: Option<u64>,
    pub image_input: Option<u64>,
    pub image_output: Option<u64>,
    pub web_searches: Option<u64>,
    pub web_fetches: Option<u64>,
    pub by_model: Vec<ModelUsage>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelUsage {
    pub model: String,
    pub usage: Usage,
}

pub trait Meter: Send {
    fn push(&mut self, chunk: Bytes) -> Bytes;
    fn finish(&mut self) -> Bytes;
    fn usage(&self) -> Option<Usage>;
}
