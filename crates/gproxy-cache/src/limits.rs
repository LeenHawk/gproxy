use crate::{CacheError, Result, Version};
use std::time::Duration;

impl Version {
    pub(crate) fn fresh() -> Result<Self> {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).map_err(|e| CacheError::Entropy(e.to_string()))?;
        Ok(Self(bytes))
    }
}

#[derive(Clone, Debug)]
pub struct Limits {
    pub max_key_bytes: usize,
    pub max_value_bytes: usize,
    pub max_permits_per_key: u32,
    pub notification_capacity: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_key_bytes: 1024,
            max_value_bytes: 1024 * 1024,
            max_permits_per_key: 10_000,
            notification_capacity: 256,
        }
    }
}
impl Limits {
    pub(crate) fn validate(&self) -> Result<()> {
        if self.max_key_bytes == 0
            || self.max_value_bytes == 0
            || self.max_permits_per_key == 0
            || self.notification_capacity == 0
            || self.notification_capacity > 1_048_576
        {
            return Err(CacheError::Invalid(
                "limits must be positive; notification capacity must be <= 1048576",
            ));
        }
        Ok(())
    }
    pub(crate) fn key(&self, key: &str) -> Result<()> {
        if key.is_empty() || key.len() > self.max_key_bytes {
            return Err(CacheError::Invalid("empty or oversized key/topic"));
        }
        Ok(())
    }
    pub(crate) fn value(&self, value: &[u8]) -> Result<()> {
        if value.len() > self.max_value_bytes {
            return Err(CacheError::Invalid("oversized value/notification"));
        }
        Ok(())
    }
    pub(crate) fn permits(&self, limit: u32) -> Result<()> {
        if limit == 0 || limit > self.max_permits_per_key {
            return Err(CacheError::Invalid("invalid permit limit"));
        }
        Ok(())
    }
}

// Lua sorted-set timestamps use exact IEEE-754 integers. This bound leaves
// room for current Unix milliseconds and is far beyond practical cache TTLs.
const MAX_TTL_MS: u64 = (1_u64 << 52) - 1;
pub(crate) fn ttl_ms(ttl: Duration) -> Result<u64> {
    let ms = ttl.as_nanos().div_ceil(1_000_000);
    if ms == 0 || ms > u128::from(MAX_TTL_MS) {
        return Err(CacheError::Invalid(
            "TTL must be positive and representable in exact milliseconds",
        ));
    }
    Ok(ms as u64)
}
pub(crate) fn counter_args(amount: u64, limit: u64) -> Result<()> {
    if amount == 0 || amount > i64::MAX as u64 || limit > i64::MAX as u64 {
        return Err(CacheError::Invalid(
            "counter amounts must be positive and values <= i64::MAX",
        ));
    }
    Ok(())
}
