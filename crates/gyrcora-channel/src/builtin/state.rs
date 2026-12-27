//! Provider and credential scoped continuation state on the host cache.
use gproxy_protocol::capability::{
    CapabilityError, CapabilityErrorKind, CapabilityErrorStage, CapabilityFuture, CapabilityLimits,
    CasResult, StateEntry, StateWrite, Version,
};
use gproxy_upstream::UpstreamState;
use gyrcora_cache::{Cache, CasOutcome, Replacement};
use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

pub(super) struct State {
    pub cache: Arc<dyn Cache>,
    pub prefix: String,
}

pub(super) fn storage() -> CapabilityError {
    CapabilityError::new(
        CapabilityErrorKind::Storage,
        CapabilityErrorStage::Start,
        "channel storage failed",
    )
}

impl UpstreamState for State {
    fn get<'a>(
        &'a self,
        key: &'a str,
    ) -> CapabilityFuture<'a, Result<Option<StateEntry>, CapabilityError>> {
        Box::pin(async move {
            let value = self
                .cache
                .get(&format!("{}{key}", self.prefix))
                .await
                .map_err(|_| storage())?;
            Ok(value.map(|entry| StateEntry {
                payload: entry.value.into(),
                version: Version::from_bytes(entry.version.as_bytes().as_slice()),
                // The cache itself enforces expiry.
                expires_at: None,
            }))
        })
    }

    fn compare_exchange<'a>(
        &'a self,
        key: &'a str,
        expected: Option<Version>,
        replacement: Option<StateWrite>,
    ) -> CapabilityFuture<'a, Result<CasResult, CapabilityError>> {
        Box::pin(async move {
            let expected = expected
                .map(|v| {
                    v.as_bytes()
                        .try_into()
                        .map(gyrcora_cache::Version::from_bytes)
                })
                .transpose()
                .map_err(|_| storage())?;
            let replacement = replacement.and_then(|write| {
                // Entries without a vendor deadline are still evictable cache data.
                let ttl = match write.expires_at {
                    Some(end) => end.duration_since(SystemTime::now()).ok()?,
                    None => Duration::from_secs(30 * 86400),
                };
                Some(Replacement {
                    value: write.payload.to_vec(),
                    ttl,
                })
            });
            let outcome = self
                .cache
                .compare_exchange(&format!("{}{key}", self.prefix), expected, replacement)
                .await
                .map_err(|_| storage())?;
            Ok(match outcome {
                CasOutcome::Conflict => CasResult::Conflict,
                CasOutcome::Applied(v) => {
                    CasResult::Applied(v.map(|v| Version::from_bytes(v.as_bytes().as_slice())))
                }
            })
        })
    }
    fn limits(&self) -> CapabilityLimits {
        gproxy_upstream::NoState::default().limits()
    }
}
