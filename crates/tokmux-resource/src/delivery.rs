//! Planning inspects metadata only. No stream reads, uploads or signatures.
use crate::{Error, Resource, ResourceId};
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Native {
    FileId,
    FileUri,
}

/// A provider file URI is not necessarily an externally fetchable HTTPS URL.
pub struct Reference {
    pub kind: Native,
    pub value: String,
}

/// Use stable identities, never credential material. Purpose includes the upload namespace.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Destination {
    pub provider: String,
    pub credential_id: String,
    pub purpose: String,
}

/// Persist on confirmed upload, independently of the subsequent generation result.
pub struct Binding {
    pub owner: String,
    pub resource: ResourceId,
    pub destination: Destination,
    pub reference: Reference,
    pub expires_at: Option<SystemTime>,
}

/// Accepted representations in preference order after trying reusable references.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Native(Native),
    Url,
    Inline { max_bytes: u64 },
    Stream,
}

pub enum Plan<'a> {
    Reuse(&'a Reference),
    Upload(Native),
    SignUrl,
    Inline { max_bytes: u64 },
    Stream,
}

/// The caller supplies an authorized resource and bindings for that resource.
/// The required lifetime includes time for asynchronous upstream fetches.
/// Set `can_publish` only when a reachable link can cover that lifetime.
/// Unknown inline lengths require a bounded read at delivery time.
pub fn plan<'a>(
    resource: &Resource,
    destination: &Destination,
    bindings: &'a [Binding],
    accepted: &[Delivery],
    can_publish: bool,
    needed_until: SystemTime,
) -> Result<Plan<'a>, Error> {
    if resource.expires_at.is_some_and(|end| end <= needed_until) {
        return Err(Error::Expired);
    }
    for binding in bindings {
        if binding.resource == resource.id
            && binding.owner == resource.owner
            && binding.destination == *destination
            && binding.expires_at.is_none_or(|end| end > needed_until)
            && accepted.contains(&Delivery::Native(binding.reference.kind))
        {
            return Ok(Plan::Reuse(&binding.reference));
        }
    }
    let mut error = Error::Unsupported;
    for form in accepted {
        match *form {
            Delivery::Native(kind) => return Ok(Plan::Upload(kind)),
            Delivery::Url if can_publish => return Ok(Plan::SignUrl),
            Delivery::Url => continue,
            Delivery::Stream => return Ok(Plan::Stream),
            Delivery::Inline { max_bytes } => match resource.length {
                Some(size) if size > max_bytes => error = Error::TooLarge,
                _ => return Ok(Plan::Inline { max_bytes }),
            },
        }
    }
    Err(error)
}
