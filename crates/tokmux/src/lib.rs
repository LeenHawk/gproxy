//! The [api] and [management] interfaces use independent caller sessions.
//! [engine] selects targets, [protocol] defines native operations, [convert] translates through [ir], and [channel] handles provider-specific behavior.
#![forbid(unsafe_code)]
#![feature(default_field_values)]

pub mod api;
#[cfg(not(target_arch = "wasm32"))]
pub mod config;
#[cfg(not(target_arch = "wasm32"))]
pub mod config_sync;
pub use tokmux_billing as billing;
pub use tokmux_cache as cache;
pub use tokmux_channel as channel;
pub use tokmux_client as client;
pub use tokmux_convert as convert;
pub use tokmux_expression as expression;
pub use tokmux_rewrite as rewrite;
pub use tokmux_scheduler as scheduler;
pub mod engine;
pub mod management;
#[cfg(not(target_arch = "wasm32"))]
pub mod mcp;
pub use tokmux_file as file;
pub use tokmux_metering as metering;
pub use tokmux_oauth as oauth;
pub use tokmux_observability as observability;
#[cfg(not(target_arch = "wasm32"))]
pub mod standard;
#[cfg(not(target_arch = "wasm32"))]
pub use tokmux_store as store;
pub use tokmux_tokenizer as tokenizer;
#[cfg(not(target_arch = "wasm32"))]
mod tokenizers;
#[cfg(not(target_arch = "wasm32"))]
pub use tokenizers::{
    HubVocabulary, Seal, TokenCount, TokenizerConfig, TokenizerManager, UploadedVocabulary,
    Vocabularies, Vocabulary, VocabularyDownload, VocabularyKind, VocabularySource, reseal_token,
};
pub use tokmux_ir as ir;
pub use tokmux_protocol::{self as protocol, transport, wire};
pub use tokmux_resource as resource;

pub use api::{Call, Connect, Connection, Error, Gateway, Reply, Resource, Route, StateError};
