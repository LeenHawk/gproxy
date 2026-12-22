//! Media ownership, authorized reuse and delivery. The host supplies storage and signing.
#![forbid(unsafe_code)]

mod delivery;
pub use delivery::{Binding, Delivery, Destination, Native, Plan, Reference, plan};

use bytes::Bytes;
pub use gpmux_ir::media::ResourceId;
use gpmux_ir::media::{Media, MediaStream};
use std::{future::Future, time::SystemTime};

/// Public metadata only. Storage paths and signed links stay with the host.
pub struct Resource {
    pub id: ResourceId,
    pub owner: String,
    pub content_type: Option<String>,
    pub filename: Option<String>,
    pub length: Option<u64>,
    pub expires_at: Option<SystemTime>,
}

/// Request-local content needs no persistent backend.
pub enum Retention {
    Request,
    Until(SystemTime),
}

/// A capability for a single object. Never include the URL in debug output or reports.
pub struct SignedUrl {
    pub url: String,
    pub expires_at: SystemTime,
}

pub enum Delivered {
    Native(Reference),
    Url(SignedUrl),
    Inline(Bytes),
    Stream(MediaStream),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    NotFound,
    Expired,
    Unsupported,
    TooLarge,
    Storage,
}

/// Bound by the engine to the authenticated owner, selected target and attempt budget.
pub trait Resources: Send + Sync {
    /// Preserve the executor's distinct upstream, storage and cancellation failures.
    type Error;

    /// Resolve an authorized source once. A transformed representation gets its own ID.
    fn resolve(
        &self,
        source: Media,
        retention: Retention,
    ) -> impl Future<Output = Result<Resource, Self::Error>> + Send;

    /// Choose a compatible form. Uploads are named exchanges subject to the same
    /// deadlines, rewrite rules and accounting as other conversion subcalls.
    /// Coalesce concurrent uploads by owner, representation, destination and native form.
    /// Record a confirmed upload immediately, even if a later generation fails.
    fn deliver(
        &self,
        step: &str,
        resource: &Resource,
        purpose: &str,
        accepted: &[Delivery],
        needed_until: SystemTime,
    ) -> impl Future<Output = Result<Delivered, Self::Error>> + Send;

    fn release(&self, id: &ResourceId) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

/// Host boundary for private storage. The host maps gateway IDs to local paths or object keys.
pub trait Storage: Send + Sync {
    fn put(
        &self,
        resource: &Resource,
        body: MediaStream,
    ) -> impl Future<Output = Result<(), Error>> + Send;
    fn open(&self, id: &ResourceId) -> impl Future<Output = Result<MediaStream, Error>> + Send;
    fn remove(&self, id: &ResourceId) -> impl Future<Output = Result<(), Error>> + Send;
}

/// Implemented by an optional S3 presigner or a host serving signed downloads.
pub trait Publisher: Send + Sync {
    /// Grant read access only. Link expiry must never exceed the resource's lifetime.
    fn sign_read(
        &self,
        resource: &Resource,
        needed_until: SystemTime,
    ) -> impl Future<Output = Result<SignedUrl, Error>> + Send;
}
