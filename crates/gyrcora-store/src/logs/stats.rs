use super::{LogStore, query, unsigned};
use crate::Result;

const STORED: &str = "
SELECT CAST(COALESCE(SUM(COALESCE(length(data), raw_size)), 0) AS BIGINT) AS size
FROM gyrcora_log_blobs";

impl LogStore {
    /// Compressed text in the database and media in the object store.
    pub(super) async fn stored_bytes(&self) -> Result<u64> {
        let rows = query(&self.store.db, STORED, Vec::new()).await?;
        rows.first().map_or(Ok(0), |row| unsigned(row, "size"))
    }
}
