//! The [api] and [management] interfaces use independent caller sessions.
//! [engine] selects targets, [protocol] defines native operations, [convert] translates through [ir], and [channel] handles provider-specific behavior.
#![forbid(unsafe_code)]
#![feature(default_field_values)]

pub mod api;
#[cfg(not(target_arch = "wasm32"))]
pub mod config;
#[cfg(not(target_arch = "wasm32"))]
pub mod config_sync;
pub use gproxy_billing as billing;
pub use gproxy_cache as cache;
pub use gproxy_channel as channel;
pub use gproxy_client as client;
pub use gproxy_convert as convert;
pub use gproxy_expression as expression;
pub use gproxy_rewrite as rewrite;
pub use gproxy_scheduler as scheduler;
pub mod engine;
pub mod management;
#[cfg(not(target_arch = "wasm32"))]
pub mod mcp;
pub use gproxy_file as file;
pub use gproxy_metering as metering;
pub use gproxy_oauth as oauth;
pub use gproxy_observability as observability;
#[cfg(not(target_arch = "wasm32"))]
pub mod standard;
#[cfg(not(target_arch = "wasm32"))]
pub use gproxy_store as store;
pub use gproxy_tokenizer as tokenizer;
#[cfg(not(target_arch = "wasm32"))]
mod tokenizers;
pub use gproxy_ir as ir;
pub use gproxy_protocol::{self as protocol, transport, wire};
pub use gproxy_resource as resource;
#[cfg(not(target_arch = "wasm32"))]
pub use tokenizers::{
    HubVocabulary, Seal, TokenCount, TokenizerConfig, TokenizerManager, UploadedVocabulary,
    Vocabularies, Vocabulary, VocabularyDownload, VocabularyKind, VocabularySource, reseal_token,
};

pub use api::{Call, Connect, Connection, Error, Gateway, Reply, Resource, Route, StateError};
pub use engine::execution::Mount;
