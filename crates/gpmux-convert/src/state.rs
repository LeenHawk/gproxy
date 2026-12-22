//! State access is bound to an authenticated caller and one attempt by the engine.
use std::{future::Future, time::SystemTime};

/// Keys select their value type. The engine supplies the actual scope identifiers.
pub trait Key: Send + Sync {
    type Value: Send;
    const SCOPE: Scope;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Request,
    Attempt,
    Turn,
    Connection,
    /// Portable state owned by the caller, such as declared conversation history.
    Caller,
    Provider,
    Credential,
}

/// A lookup miss differs from a storage failure. The stage decides whether a miss is fatal.
pub enum Lookup<T> {
    Found(T),
    Missing,
    Expired,
}

#[derive(Debug)]
pub enum StateError {
    Unavailable,
    ScopeMismatch,
    Conflict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Commit {
    /// Record an externally confirmed effect even if this attempt later fails.
    UpstreamConfirmed,
    /// Make a reference resolvable before exposing it to the caller.
    BeforeDelivery,
    /// Discard this change on cancellation, failure or target switch.
    Completed,
}

pub struct Effect<K: Key> {
    pub key: K,
    pub value: K::Value,
    pub commit: Commit,
    pub expires_at: Option<SystemTime>,
}

pub trait State<K: Key> {
    fn read(&self, key: &K) -> impl Future<Output = Result<Lookup<K::Value>, StateError>> + Send;
    /// The engine owns commit timing and must surface failed writes.
    fn stage(&self, effect: Effect<K>) -> impl Future<Output = Result<(), StateError>> + Send;
}

/// A gateway-owned history reference. The engine supplies the caller's namespace.
pub struct HistoryKey(pub String);

pub struct History {
    pub input: Vec<gpmux_protocol::generation::Item>,
    /// Preserve candidate boundaries until the continuation selects a branch.
    pub output: Vec<gpmux_protocol::generation::Candidate>,
}

impl Key for HistoryKey {
    type Value = History;
    const SCOPE: Scope = Scope::Caller;
}
