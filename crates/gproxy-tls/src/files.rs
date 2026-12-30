//! A certificate that something else renews.
use crate::{Result, listener::Certificate};
use std::{
    convert::Infallible,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{fs, time};

const CHECK: Duration = Duration::from_secs(60);

pub struct Files {
    cert: PathBuf,
    key: PathBuf,
    /// The content seen last, even if it was of no use.
    seen: (String, String),
    certificate: Certificate,
}

async fn read(path: &Path) -> Result<String> {
    let text = fs::read_to_string(path).await;
    text.map_err(|e| format!("cannot read {}: {e}", path.display()).into())
}

impl Files {
    pub async fn open(cert: &Path, key: &Path, certificate: Certificate) -> Result<Self> {
        let mut files = Self {
            cert: cert.to_owned(),
            key: key.to_owned(),
            seen: Default::default(),
            certificate,
        };
        files.load().await?;
        Ok(files)
    }

    /// Returns whether there was something new.
    async fn load(&mut self) -> Result<bool> {
        let found = (read(&self.cert).await?, read(&self.key).await?);
        if found == self.seen {
            return Ok(false);
        }
        self.seen = found;
        let (cert, key) = &self.seen;
        self.certificate
            .replace(cert, key)
            .map_err(|e| format!("cannot use {}: {e}", self.cert.display()))?;
        Ok(true)
    }

    pub async fn run(mut self) -> Infallible {
        loop {
            time::sleep(CHECK).await;
            match self.load().await {
                Ok(true) => tracing::info!(cert = %self.cert.display(), "new certificate"),
                Ok(false) => {}
                Err(error) => tracing::error!(%error, "the previous certificate stays in use"),
            }
        }
    }
}
