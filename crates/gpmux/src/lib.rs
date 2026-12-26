//! The [api] and [management] interfaces use independent caller sessions.
//! [engine] selects targets, [protocol] defines native operations, [convert] translates through [ir], and [channel] handles provider-specific behavior.
#![forbid(unsafe_code)]
#![feature(default_field_values)]

pub mod api;
#[cfg(not(target_arch = "wasm32"))]
pub mod config;
#[cfg(not(target_arch = "wasm32"))]
pub mod config_sync;
pub use gpmux_billing as billing;
pub use gpmux_cache as cache;
pub use gpmux_channel as channel;
pub use gpmux_client as client;
pub use gpmux_convert as convert;
pub use gpmux_expression as expression;
pub use gpmux_rewrite as rewrite;
pub use gpmux_scheduler as scheduler;
pub mod engine;
pub mod management;
#[cfg(not(target_arch = "wasm32"))]
pub mod mcp;
pub use gpmux_file as file;
pub use gpmux_metering as metering;
pub use gpmux_oauth as oauth;
pub use gpmux_observability as observability;
#[cfg(not(target_arch = "wasm32"))]
pub mod standard;
#[cfg(not(target_arch = "wasm32"))]
pub use gpmux_store as store;
pub use gpmux_tokenizer as tokenizer;
#[cfg(not(target_arch = "wasm32"))]
mod tokenizers;
pub use gpmux_ir as ir;
pub use gpmux_protocol::{self as protocol, transport, wire};
pub use gpmux_resource as resource;
#[cfg(not(target_arch = "wasm32"))]
pub use tokenizers::{
    HubVocabulary, Seal, TokenCount, TokenizerConfig, TokenizerManager, UploadedVocabulary,
    Vocabularies, Vocabulary, VocabularyDownload, VocabularyKind, VocabularySource, reseal_token,
};

pub use api::{Call, Connect, Connection, Error, Gateway, Reply, Resource, Route, StateError};
