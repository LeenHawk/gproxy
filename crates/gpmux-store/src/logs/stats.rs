use super::{LogStore, query, unsigned};
use crate::Result;

const STATS: &str = "
SELECT
    CAST(COALESCE((SELECT SUM(size) FROM gpmux_log_bodies WHERE root_id IS NOT NULL), 0)
        + COALESCE((SELECT SUM(size) FROM gpmux_log_segments WHERE root_id IS NOT NULL), 0)
        AS BIGINT) AS logical,
    CAST(COALESCE(SUM(COALESCE(raw_size, length(data))), 0) AS BIGINT) AS unique_bytes,
    CAST(COALESCE(SUM(length(data)), 0) AS BIGINT) AS inline_bytes,
    CAST(COALESCE(SUM(CASE WHEN object IS NOT NULL THEN raw_size END), 0) AS BIGINT)
        AS object_bytes,
    COUNT(object) AS objects,
    COUNT(*) - COUNT(raw_size) AS unmeasured
FROM gpmux_log_blobs";

const STORED: &str = "
SELECT CAST(COALESCE(SUM(COALESCE(length(data), raw_size)), 0) AS BIGINT) AS size
FROM gpmux_log_blobs";

/// What the bodies occupy. Metadata, indexes and free pages are not included.
/// Blobs count until [`LogStore::collect_blobs`] deletes them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct StorageStats {
    /// Observed on the wire, for all bodies that still have content.
    pub logical_bytes: u64,
    /// After deduplication, before compression. Includes media.
    pub unique_bytes: u64,
    /// Text and manifests in the database, after compression.
    pub database_bytes: u64,
    /// Media in the object store, without objects queued for deletion.
    pub object_bytes: u64,
    pub objects: u64,
    /// Blobs written before sizes were recorded. Their compressed size replaces
    /// the raw size, and their media counts as zero.
    pub unmeasured_blobs: u64,
}

impl StorageStats {
    /// Inline bytes saved by compression, relative to uncompressed inline bytes.
    pub fn compression_savings(&self) -> Option<f64> {
        let inline = self.unique_bytes.saturating_sub(self.object_bytes);
        (inline > 0 && self.unmeasured_blobs == 0)
            .then_some(1.0 - self.database_bytes as f64 / inline as f64)
    }

    /// Includes manifest overhead and decoding of inline base64.
    pub fn storage_savings(&self) -> Option<f64> {
        (self.logical_bytes > 0 && self.unmeasured_blobs == 0)
            .then(|| 1.0 - self.stored_bytes() as f64 / self.logical_bytes as f64)
    }

    /// What [`LogStore::prune_to_bytes`] limits.
    pub fn stored_bytes(&self) -> u64 {
        self.database_bytes + self.object_bytes
    }
}

impl LogStore {
    /// Measure the stored bodies. This scans all blobs without reading them.
    pub async fn storage_stats(&self) -> Result<StorageStats> {
        let rows = query(&self.store.db, STATS, Vec::new()).await?;
        let Some(row) = rows.first() else {
            return Ok(StorageStats::default());
        };
        Ok(StorageStats {
            logical_bytes: unsigned(row, "logical")?,
            unique_bytes: unsigned(row, "unique_bytes")?,
            database_bytes: unsigned(row, "inline_bytes")?,
            object_bytes: unsigned(row, "object_bytes")?,
            objects: unsigned(row, "objects")?,
            unmeasured_blobs: unsigned(row, "unmeasured")?,
        })
    }

    pub(super) async fn stored_bytes(&self) -> Result<u64> {
        let rows = query(&self.store.db, STORED, Vec::new()).await?;
        rows.first().map_or(Ok(0), |row| unsigned(row, "size"))
    }
}
