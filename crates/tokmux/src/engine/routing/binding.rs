//! Which credential holds a native resource or served a session, per caller namespace.
use crate::{
    Error, Resource, StateError,
    billing::Identity,
    cache::{Cache, CacheError, CasOutcome, Entry, Replacement},
    resource,
};
use serde::Serialize;
use std::time::Duration;

/// Record a confirmed resource before its ID is delivered to the caller.
/// A resource whose binding has expired can no longer be reached.
pub async fn bind(
    cache: &dyn Cache,
    identity: &Identity,
    resource: &Resource,
    credential_id: &str,
    ttl: Duration,
) -> Result<(), Error> {
    let key = native_key(identity, resource)?;
    let exchange = |expected| {
        let value = Replacement {
            value: credential_id.into(),
            ttl,
        };
        cache.compare_exchange(&key, expected, Some(value))
    };
    if let CasOutcome::Applied(_) = exchange(None).await.map_err(unavailable)? {
        return Ok(());
    }
    let conflict = || Error::State(StateError::Conflict);
    let current = cache.get(&key).await.map_err(unavailable)?;
    let current = current
        .filter(|entry| entry.value == credential_id.as_bytes())
        .ok_or_else(conflict)?;
    if !matches!(resource, Resource::Response(_)) {
        return Ok(());
    }
    // A reissued response ID needs a new version, or the claim of an earlier
    // response could still release this binding.
    match exchange(Some(current.version)).await.map_err(unavailable)? {
        CasOutcome::Applied(_) => Ok(()),
        CasOutcome::Conflict => Err(conflict()),
    }
}

/// The credential holding a resource. None if this caller does not own it.
pub async fn bound(
    cache: &dyn Cache,
    identity: &Identity,
    resource: &Resource,
) -> Result<Option<String>, Error> {
    let key = native_key(identity, resource)?;
    let entry = cache.get(&key).await.map_err(unavailable)?;
    entry
        .map(|entry| String::from_utf8(entry.value))
        .transpose()
        .map_err(|_| unavailable(CacheError::Corrupt))
}

/// Refuse resources that this caller does not hold on the given credential.
pub(crate) async fn verify(
    cache: &dyn Cache,
    identity: &Identity,
    resources: &[Resource],
    credential_id: &str,
) -> Result<(), Error> {
    if resources.is_empty() {
        return Ok(());
    }
    let owner = identity.namespace();
    let keys: Vec<_> = resources
        .iter()
        .filter_map(|resource| resource_key(&owner, resource))
        .collect();
    let found = cache.get_many(&keys).await.map_err(unavailable)?;
    let held = |entry: Option<Entry>| entry.is_some_and(|e| e.value == credential_id.as_bytes());
    if found.into_iter().all(held) {
        Ok(())
    } else {
        Err(Error::Resource(resource::Error::NotFound))
    }
}

pub async fn unbind(
    cache: &dyn Cache,
    identity: &Identity,
    resource: &Resource,
) -> Result<bool, Error> {
    let key = native_key(identity, resource)?;
    cache.delete(&key).await.map_err(unavailable)
}

fn native_key(identity: &Identity, resource: &Resource) -> Result<String, Error> {
    resource_key(&identity.namespace(), resource)
        .ok_or(Error::Resource(resource::Error::Unsupported))
}

/// None for a managed resource, which any target can receive.
pub(crate) fn resource_key(owner: &str, resource: &Resource) -> Option<String> {
    let native;
    let (kind, id): (&str, &str) = match resource {
        Resource::Managed(_) => return None,
        Resource::Response(id) => ("response", id),
        Resource::Interaction(id) => ("interaction", id),
        Resource::Conversation(id) => ("conversation", id),
        Resource::Item(id) => ("item", id),
        Resource::Voice(id) => ("voice", id),
        Resource::File(id) => ("file", crate::convert::file_id(id)),
        Resource::Job(id) => {
            native = crate::convert::video_operation(id);
            ("job", native.as_deref().unwrap_or(id))
        }
        Resource::RealtimeCall(id) => ("realtime_call", id),
    };
    Some(key(&(kind, owner, id)))
}

/// Prompt caches are per model, so each product of a session has its own credential.
pub(super) fn session_key(owner: &str, model: Option<&str>, id: &str) -> String {
    key(&("session", owner, model, id))
}

/// What a session remembers. Neither part contains a NUL.
pub(super) fn preference(credential: &str, model: Option<&str>) -> Vec<u8> {
    format!("{credential}\0{}", model.unwrap_or_default()).into_bytes()
}

pub(super) fn prefers(held: &[u8], credential: &str, model: Option<&str>) -> bool {
    held.strip_prefix(credential.as_bytes())
        .and_then(|rest| rest.strip_prefix(b"\0"))
        .is_some_and(|rest| rest == model.unwrap_or_default().as_bytes())
}

/// Client-supplied IDs can exceed the key limit of a cache.
pub(crate) fn key(parts: &impl Serialize) -> String {
    let parts = serde_json::to_vec(parts).expect("strings only");
    format!("route/{}", blake3::hash(&parts).to_hex())
}

pub(crate) fn unavailable(error: CacheError) -> Error {
    tracing::warn!(%error, "routing state unavailable");
    Error::State(StateError::Unavailable)
}
