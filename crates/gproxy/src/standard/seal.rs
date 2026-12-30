//! Encryption with the master key, and the change to another one.
use super::{Credentials, credentials::CredentialError, credentials::make_scope};
use crate::{Seal, store::Sealed};

impl Seal for Credentials {
    fn seal(&self, scope: &str, plain: &[u8]) -> Option<Vec<u8>> {
        Credentials::seal(self, scope.as_bytes(), plain).ok()
    }

    fn open(&self, scope: &str, sealed: &[u8]) -> Option<Vec<u8>> {
        self.open_bytes(scope.as_bytes(), sealed).ok()
    }
}

pub(super) fn proxy_scope(revision: i64) -> String {
    format!("gproxy:proxy:v1:{revision}")
}

pub(super) fn profile_scope(revision: i64) -> String {
    format!("gproxy:channel-profile:v1:{revision}")
}

fn key_scope(id: &str) -> String {
    format!("gproxy:api-key:v1:{id}")
}

fn document_scope(name: &str) -> String {
    format!("gproxy:document:v1:{name}")
}

pub fn seal_key(seal: &dyn Seal, id: &str, secret: &str) -> Option<Vec<u8>> {
    seal.seal(&key_scope(id), secret.as_bytes())
}

pub(crate) fn open_key(seal: &dyn Seal, id: &str, sealed: &[u8]) -> Option<String> {
    String::from_utf8(seal.open(&key_scope(id), sealed)?).ok()
}

impl Credentials {
    /// An encrypted value that the host keeps in the database.
    pub async fn document(&self, name: &str) -> Result<Option<String>, CredentialError> {
        let Some(sealed) = self.store().document(name).await? else {
            return Ok(None);
        };
        let plain = self.open_bytes(document_scope(name).as_bytes(), &sealed)?;
        let text = String::from_utf8(plain);
        text.map(Some).map_err(|_| CredentialError::Invalid)
    }

    pub async fn save_document(&self, name: &str, text: &str) -> Result<(), CredentialError> {
        let sealed = Credentials::seal(self, document_scope(name).as_bytes(), text.as_bytes())?;
        Ok(self.store().put_document(name, sealed).await?)
    }

    /// Encrypt everything in the database that `previous` still opens with
    /// this key. Changes nothing if a value opens with neither key.
    pub async fn take_over(&self, previous: &Self) -> Result<u64, ResealError> {
        self.store()
            .reseal(|name, sealed| {
                let scope = match name {
                    Sealed::Credential(id) => make_scope(id),
                    Sealed::Profile(revision) => profile_scope(revision).into_bytes(),
                    Sealed::Proxy(revision) => proxy_scope(revision).into_bytes(),
                    Sealed::Key(id) => key_scope(id).into_bytes(),
                    Sealed::Document(name) => document_scope(name).into_bytes(),
                };
                if self.open_bytes(&scope, sealed).is_ok() {
                    return Ok(None);
                }
                previous
                    .open_bytes(&scope, sealed)
                    .and_then(|plain| self.seal(&scope, &plain))
                    .map(Some)
                    .map_err(|error| ResealError::Locked(format!("{name:?}"), error))
            })
            .await
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ResealError {
    #[error("{0} cannot be decrypted with the previous master key: {1}")]
    Locked(String, CredentialError),
    #[error(transparent)]
    Store(#[from] crate::store::Error),
}
