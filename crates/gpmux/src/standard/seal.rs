//! Seals the access token for vocabulary downloads with the master key.
use super::Credentials;
use crate::Seal;

const SCOPE: &[u8] = b"tokenizers/access-token";

impl Seal for Credentials {
    fn seal(&self, plain: &[u8]) -> Option<Vec<u8>> {
        Credentials::seal(self, SCOPE, plain).ok()
    }

    fn open(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        self.open_bytes(SCOPE, sealed).ok()
    }
}
