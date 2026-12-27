//! The [api] and [management] interfaces use independent caller sessions.
//! [engine] selects targets, [protocol] defines native operations, [convert] translates through [ir], and [channel] handles provider-specific behavior.
#![forbid(unsafe_code)]
#![feature(default_field_values)]

pub mod api;
#[cfg(not(target_arch = "wasm32"))]
pub mod config;
#[cfg(not(target_arch = "wasm32"))]
pub mod config_sync;
pub use gyrcora_billing as billing;
pub use gyrcora_cache as cache;
pub use gyrcora_channel as channel;
pub use gyrcora_client as client;
pub use gyrcora_convert as convert;
pub use gyrcora_expression as expression;
pub use gyrcora_rewrite as rewrite;
pub use gyrcora_scheduler as scheduler;
pub mod engine;
pub mod management;
#[cfg(not(target_arch = "wasm32"))]
pub mod mcp;
pub use gyrcora_file as file;
pub use gyrcora_metering as metering;
pub use gyrcora_oauth as oauth;
pub use gyrcora_observability as observability;
#[cfg(not(target_arch = "wasm32"))]
pub mod standard;
#[cfg(not(target_arch = "wasm32"))]
pub use gyrcora_store as store;
pub use gyrcora_tokenizer as tokenizer;
#[cfg(not(target_arch = "wasm32"))]
mod tokenizers;
pub use gyrcora_ir as ir;
pub use gyrcora_protocol::{self as protocol, transport, wire};
pub use gyrcora_resource as resource;
#[cfg(not(target_arch = "wasm32"))]
pub use tokenizers::{
    HubVocabulary, Seal, TokenCount, TokenizerConfig, TokenizerManager, UploadedVocabulary,
    Vocabularies, Vocabulary, VocabularyDownload, VocabularyKind, VocabularySource, reseal_token,
};

pub use api::{Call, Connect, Connection, Error, Gateway, Reply, Resource, Route, StateError};
