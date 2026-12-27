//! Seals upstream credentials that a client carries between converted turns.
//!
//! Sealed data is a random nonce, the AES-256-GCM ciphertext and its tag. Every scope has
//! its own key, which also keeps random nonces far below their limit of 2^32 per key.
use super::Runtime;
use crate::{Error, billing::Identity, convert::state::Vault, engine::Target};
use aes_gcm::{Aes256Gcm, KeyInit, aead::AeadInOut};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

const NONCE: usize = 12;
const TAG: usize = 16;

pub(super) struct Scoped {
    cipher: Aes256Gcm,
    /// Authenticated with every token.
    scope: Vec<u8>,
    planned: Option<String>,
    dispatched: OnceLock<Option<String>>,
    /// Dispatched models of the tokens this request opened.
    opened: Mutex<Vec<Option<String>>>,
}

impl Runtime {
    pub(super) async fn vault(
        &self,
        owner: &Identity,
        target: &Target,
    ) -> Result<Arc<Scoped>, Error> {
        let key = self
            .sealing
            .get_or_try_init(|| self.store.sealing_key())
            .await
            .map_err(|error| {
                tracing::error!(%error, "sealing key unavailable");
                Error::Unavailable
            })?;
        Ok(Arc::new(Scoped::new(key, owner, target)))
    }
}

impl Scoped {
    fn new(key: &[u8; 32], owner: &Identity, target: &Target) -> Self {
        let owner = owner.namespace();
        let mut scope = Vec::with_capacity(256);
        for field in [
            Some(owner.as_str()),
            Some(&target.provider),
            Some(&target.credential_id),
            target.model.as_deref(),
            Some(target.operation.dialect().as_str()),
            Some(target.operation.kind().as_str()),
        ] {
            scope.push(u8::from(field.is_some()));
            let field = field.unwrap_or_default();
            scope.extend_from_slice(&(field.len() as u64).to_le_bytes());
            scope.extend_from_slice(field.as_bytes());
        }
        let key = blake3::Hasher::new_derive_key("gyrcora credential vault AES-256-GCM key v1")
            .update(key)
            .update(&scope)
            .finalize();
        Self {
            cipher: Aes256Gcm::new(key.as_bytes().into()),
            scope,
            planned: target.model.clone(),
            dispatched: OnceLock::new(),
            opened: Mutex::default(),
        }
    }

    /// Rewrite rules can still change the model after the conversion. Tokens record the
    /// model that answered, and only return to that one.
    pub fn dispatch(&self, target: &Target) -> Result<(), Error> {
        let _ = self.dispatched.set(target.model.clone());
        let opened = self.opened.lock().unwrap_or_else(PoisonError::into_inner);
        if opened.iter().any(|model| *model != target.model) {
            return Err(Error::Rewrite(
                "cannot send signed history to a different model".into(),
            ));
        }
        Ok(())
    }

    fn encrypt(&self, plain: &[u8]) -> Option<Vec<u8>> {
        let model = self.dispatched.get().unwrap_or(&self.planned);
        let name = model.as_deref().unwrap_or_default();
        let mut nonce = [0; NONCE];
        getrandom::fill(&mut nonce).ok()?;
        let mut out = Vec::with_capacity(NONCE + 5 + name.len() + plain.len() + TAG);
        out.extend_from_slice(&nonce);
        out.push(u8::from(model.is_some()));
        out.extend_from_slice(&(name.len() as u32).to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(plain);
        let data = (&mut out[NONCE..]).into();
        let tag = self
            .cipher
            .encrypt_inout_detached(&nonce.into(), &self.scope, data)
            .ok()?;
        out.extend_from_slice(&tag);
        Some(out)
    }
}

impl Vault for Scoped {
    fn seal(&self, plain: &[u8]) -> Option<Vec<u8>> {
        let sealed = self.encrypt(plain);
        if sealed.is_none() {
            tracing::error!("cannot seal an upstream credential");
        }
        sealed
    }

    fn open(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        let (nonce, data) = sealed.split_first_chunk::<NONCE>()?;
        let (data, tag) = data.split_last_chunk::<TAG>()?;
        let mut plain = data.to_vec();
        self.cipher
            .decrypt_inout_detached(
                nonce.into(),
                &self.scope,
                plain.as_mut_slice().into(),
                tag.into(),
            )
            .ok()?;
        let length = u32::from_le_bytes(plain.get(1..5)?.try_into().ok()?) as usize;
        let end = length.checked_add(5)?;
        let name = std::str::from_utf8(plain.get(5..end)?).ok()?;
        let model = (plain[0] == 1).then(|| name.to_owned());
        plain.drain(..end);
        let mut models = self.opened.lock().unwrap_or_else(PoisonError::into_inner);
        if !models.contains(&model) {
            models.push(model);
        }
        Some(plain)
    }

    fn digest(&self, data: &[u8]) -> [u8; 32] {
        blake3::derive_key("gyrcora credential vault content v1", data)
    }
}
