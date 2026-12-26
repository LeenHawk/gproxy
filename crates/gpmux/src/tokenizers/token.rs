//! The access token for downloads. Storage only ever holds it sealed.
use super::download::Error;
use gpmux_file::{ErrorKind, Operator};
use serde::{Deserialize, Serialize};

const KEY: &str = "access-token";

/// Encrypts with the key of the host.
pub trait Seal: Send + Sync {
    fn seal(&self, plain: &[u8]) -> Option<Vec<u8>>;
    fn open(&self, sealed: &[u8]) -> Option<Vec<u8>>;
}

/// Sent to the endpoint it was stored for and to no other.
#[derive(Serialize, Deserialize)]
pub(super) struct Token {
    pub endpoint: String,
    pub token: String,
}

pub(super) async fn read(storage: &Operator, seal: &dyn Seal) -> Result<Option<Token>, Error> {
    let sealed = match storage.read(KEY).await {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        result => result?.to_vec(),
    };
    let plain = seal
        .open(&sealed)
        .ok_or("the stored access token cannot be decrypted")?;
    serde_json::from_slice(&plain)
        .map(Some)
        .map_err(|_| "the stored access token is invalid".into())
}

pub(super) async fn write(
    storage: &Operator,
    seal: &dyn Seal,
    token: Option<Token>,
) -> Result<(), Error> {
    let Some(token) = token else {
        return Ok(storage.delete(KEY).await?);
    };
    let sealed = seal
        .seal(&serde_json::to_vec(&token)?)
        .ok_or("the access token cannot be encrypted")?;
    storage.write(KEY, sealed).await?;
    Ok(())
}
