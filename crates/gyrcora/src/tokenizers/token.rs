//! The access token for downloads. Storage only ever holds it sealed.
use super::download::Error;
use gyrcora_file::{ErrorKind, Operator};
use serde::{Deserialize, Serialize};

const KEY: &str = "access-token";
const SCOPE: &str = "tokenizers/access-token";

/// Encrypts with the key of the host. A value only opens under its own scope.
pub trait Seal: Send + Sync {
    fn seal(&self, scope: &str, plain: &[u8]) -> Option<Vec<u8>>;
    fn open(&self, scope: &str, sealed: &[u8]) -> Option<Vec<u8>>;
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
        .open(SCOPE, &sealed)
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
        .seal(SCOPE, &serde_json::to_vec(&token)?)
        .ok_or("the access token cannot be encrypted")?;
    storage.write(KEY, sealed).await?;
    Ok(())
}

/// Encrypt the stored token again, unless `current` opens it already.
pub async fn reseal_token(
    storage: &Operator,
    current: &dyn Seal,
    previous: &dyn Seal,
) -> Result<(), Error> {
    let sealed = match storage.read(KEY).await {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        result => result?.to_vec(),
    };
    if current.open(SCOPE, &sealed).is_some() {
        return Ok(());
    }
    let sealed = previous
        .open(SCOPE, &sealed)
        .and_then(|plain| current.seal(SCOPE, &plain))
        .ok_or("the stored access token cannot be decrypted")?;
    storage.write(KEY, sealed).await?;
    Ok(())
}
