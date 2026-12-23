//! Media-specific operations on the same private operator used by the host.
use crate::{Error, Publisher, Resource, SignedUrl};
use bytes::Bytes;
use futures_util::StreamExt;
use gpmux_file::{Buffer, ErrorKind, Operator};
use gpmux_ir::media::MediaStream;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

impl From<gpmux_file::Error> for Error {
    fn from(error: gpmux_file::Error) -> Self {
        match error.kind() {
            ErrorKind::NotFound => Self::NotFound,
            ErrorKind::AlreadyExists | ErrorKind::ConditionNotMatch => Self::AlreadyExists,
            ErrorKind::Unsupported => Self::Unsupported,
            _ => Self::Storage,
        }
    }
}

impl Resource {
    /// Derive the key from authorized metadata. Neither component is a path.
    pub fn object_key(&self) -> String {
        let mut key = blake3::Hasher::new();
        key.update(&(self.owner.len() as u64).to_be_bytes());
        key.update(self.owner.as_bytes());
        key.update(self.id.0.as_bytes());
        format!("media/{}", key.finalize().to_hex())
    }

    /// Commit an immutable object only after consuming the complete input.
    /// Backpressure comes from awaiting each OpenDAL write.
    pub async fn ingest(&self, files: &Operator, mut input: MediaStream) -> Result<u64, Error> {
        let mut writer = files
            .writer_with(&self.object_key())
            .if_not_exists(true)
            .await?;
        let result = async {
            let mut length = 0;
            while let Some(chunk) = input.next().await {
                let chunk = chunk.map_err(|_| Error::Storage)?;
                length += chunk.len() as u64;
                writer.write(chunk).await?;
            }
            if self.length.is_some_and(|expected| expected != length) {
                return Err(Error::LengthMismatch);
            }
            writer.close().await?;
            Ok(length)
        }
        .await;
        if result.is_err() {
            let _ = writer.abort().await;
        }
        result
    }

    /// Read without materializing the file. The caller has already checked ownership.
    pub async fn stream(&self, files: &Operator) -> Result<MediaStream, Error> {
        let reader = files.reader(&self.object_key()).await?;
        Ok(Box::pin(reader.into_bytes_stream(..).await?))
    }

    /// Read at most one byte beyond the inline budget, even without a known length.
    pub async fn inline(&self, files: &Operator, max_bytes: u64) -> Result<Bytes, Error> {
        if self.length.is_some_and(|length| length > max_bytes) {
            return Err(Error::TooLarge);
        }
        let data = match files
            .read_with(&self.object_key())
            .limit(max_bytes.saturating_add(1))
            .await
        {
            // A positive limit starting at byte zero has no valid range on an empty object.
            Err(e) if e.kind() == ErrorKind::RangeNotSatisfied => Buffer::new(),
            result => result?,
        };
        if data.len() as u64 > max_bytes {
            return Err(Error::TooLarge);
        }
        if self
            .length
            .is_some_and(|length| length != data.len() as u64)
        {
            return Err(Error::LengthMismatch);
        }
        Ok(data.to_bytes())
    }
}

impl Publisher for Operator {
    async fn sign_read(
        &self,
        resource: &Resource,
        needed_until: SystemTime,
    ) -> Result<SignedUrl, Error> {
        if !self.info().capability().presign_read() {
            return Err(Error::Unsupported);
        }
        // S3 signs whole seconds. Cover the last required second, and account
        // for credentials that might be loaded asynchronously while signing.
        let expires_at = whole_second(needed_until)?
            .checked_add(Duration::from_secs(1))
            .ok_or(Error::Expired)?;
        let ttl = expires_at
            .duration_since(whole_second(SystemTime::now())?)
            .map_err(|_| Error::Expired)?;
        if ttl.is_zero() || resource.expires_at.is_some_and(|end| expires_at > end) {
            return Err(Error::Expired);
        }
        let signed = self.presign_read(&resource.object_key(), ttl).await?;
        if let Some(end) = resource.expires_at
            && whole_second(SystemTime::now())?
                .checked_add(ttl)
                .is_none_or(|t| t > end)
        {
            return Err(Error::Expired);
        }
        // A provider fetching a bare URL cannot supply extra signed headers.
        if signed.header().keys().any(|name| name.as_str() != "host") {
            return Err(Error::Unsupported);
        }
        Ok(SignedUrl {
            url: signed.uri().to_string(),
            expires_at,
        })
    }
}

fn whole_second(time: SystemTime) -> Result<SystemTime, Error> {
    let unix = time
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Expired)?;
    Ok(UNIX_EPOCH + Duration::from_secs(unix.as_secs()))
}
