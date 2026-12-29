//! Private vocabulary cache. The request path never waits for the worker.
use super::{
    Seal,
    catalog::{Remote, Target},
    token,
};
use arc_swap::ArcSwapOption;
use bytes::Bytes;
use futures_util::StreamExt;
use gproxy_file::{ErrorKind, Operator};
use gproxy_tokenizer::{Tokenizer, Vocabulary};
use http::{
    HeaderValue, StatusCode,
    header::{ETAG, IF_NONE_MATCH},
};
use std::{
    collections::BTreeMap,
    io,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};
use tokio::{runtime::Handle, sync::Semaphore};

const REFRESH: Duration = Duration::from_hours(24);
/// How soon a file missing from the storage is looked for again.
const RECHECK: Duration = Duration::from_mins(1);
pub(super) const MAX_BYTES: usize = 64 * 1024 * 1024;
pub(super) type Error = Box<dyn std::error::Error + Send + Sync>;

pub(super) struct Entry {
    pub target: Target,
    loaded: ArcSwapOption<Loaded>,
    /// Seconds since cache creation. MAX reserves this source for one worker.
    next: AtomicU64,
    retry: AtomicU64,
}

struct Loaded {
    tokenizer: Tokenizer,
    digest: blake3::Hash,
    etag: Option<HeaderValue>,
}

impl Entry {
    pub fn new(target: Target) -> Self {
        Self {
            target,
            loaded: ArcSwapOption::empty(),
            next: AtomicU64::new(0),
            retry: AtomicU64::new(60),
        }
    }

    /// Look at the stored file again on the next use.
    pub fn forget(&self) {
        self.loaded.store(None);
        self.next.store(0, Ordering::Relaxed);
    }
}

/// A download that is running, or that failed since the last success.
#[derive(Clone)]
pub(super) struct Transfer {
    pub remote: Remote,
    pub received: u64,
    pub total: Option<u64>,
    pub error: Option<String>,
}

#[derive(Clone)]
pub(super) struct Cache {
    pub storage: Operator,
    pub seal: Option<Arc<dyn Seal>>,
    transfers: Arc<Mutex<BTreeMap<String, Transfer>>>,
    client: wreq::Client,
    runtime: Handle,
    slots: Arc<Semaphore>,
    start: Instant,
}

impl Cache {
    pub fn new(storage: Operator, seal: Option<Arc<dyn Seal>>) -> io::Result<Self> {
        Ok(Self {
            storage,
            seal,
            transfers: Default::default(),
            client: wreq::Client::builder()
                .redirect(wreq::redirect::Policy::limited(10))
                .timeout(Duration::from_secs(60))
                .build()
                .map_err(io::Error::other)?,
            runtime: Handle::try_current().map_err(io::Error::other)?,
            slots: Arc::new(Semaphore::new(2)),
            start: Instant::now(),
        })
    }

    pub fn lookup(&self, entry: &Arc<Entry>, endpoint: Option<&Arc<str>>) -> Option<Tokenizer> {
        let current = entry.loaded.load().as_ref().map(|v| v.tokenizer.clone());
        let next = entry.next.load(Ordering::Relaxed);
        if next <= self.start.elapsed().as_secs()
            && entry
                .next
                .compare_exchange(next, u64::MAX, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            let cache = self.clone();
            let entry = entry.clone();
            let endpoint = endpoint.cloned();
            self.runtime.spawn(async move {
                let _permit = cache.slots.acquire().await.expect("private semaphore");
                let delay = match cache.refresh(&entry, endpoint.as_deref()).await {
                    Ok(delay) => {
                        entry.retry.store(60, Ordering::Relaxed);
                        delay.as_secs().max(1)
                    }
                    Err(error) => {
                        let delay = entry.retry.load(Ordering::Relaxed);
                        entry.retry.store((delay * 2).min(3600), Ordering::Relaxed);
                        tracing::warn!(key = %entry.target.key, %error, retry_seconds = delay, "vocabulary refresh failed");
                        delay
                    }
                };
                entry.next.store(cache.start.elapsed().as_secs() + delay, Ordering::Relaxed);
            });
        }
        current
    }

    /// Without an endpoint only the stored file is read.
    async fn refresh(&self, entry: &Entry, endpoint: Option<&str>) -> Result<Duration, Error> {
        if entry.loaded.load().is_none() {
            match self.cached(entry).await {
                Ok(Some(age)) if age < REFRESH => return Ok(REFRESH - age),
                Err(error) => {
                    tracing::warn!(key = %entry.target.key, %error, "cannot load cached vocabulary")
                }
                _ => {}
            }
        }
        match (endpoint, &entry.target.remote) {
            (Some(endpoint), Some(remote)) => {
                self.fetch(entry, remote, endpoint).await?;
                Ok(REFRESH)
            }
            _ if entry.loaded.load().is_some() => Ok(REFRESH),
            _ => Ok(RECHECK),
        }
    }

    pub async fn download(&self, entry: &Entry, endpoint: &str) -> Result<(), Error> {
        let _permit = self.slots.acquire().await.expect("private semaphore");
        match &entry.target.remote {
            Some(remote) => self.fetch(entry, remote, endpoint).await,
            None => Ok(()),
        }
    }

    async fn fetch(&self, entry: &Entry, remote: &Remote, endpoint: &str) -> Result<(), Error> {
        self.begin(&entry.target);
        let result = self.receive(entry, remote, endpoint).await;
        match &result {
            Ok(()) => drop(self.transfers().remove(&entry.target.key)),
            Err(error) => {
                if let Some(transfer) = self.transfers().get_mut(&entry.target.key) {
                    transfer.error = Some(reason(error.as_ref()));
                }
            }
        }
        result
    }

    async fn receive(&self, entry: &Entry, remote: &Remote, endpoint: &str) -> Result<(), Error> {
        let mut request = self.client.get(&remote.url);
        if let Some(seal) = &self.seal
            && let Some(token) = token::read(&self.storage, seal.as_ref()).await?
            && token.endpoint == endpoint
        {
            request = request.bearer_auth(token.token);
        }
        if let Some(loaded) = entry.loaded.load_full()
            && let Some(etag) = &loaded.etag
            && self.storage.exists(&entry.target.key).await?
        {
            request = request.header(IF_NONE_MATCH, etag);
        }
        let response = request
            .send()
            .await
            .and_then(wreq::Response::error_for_status)
            .map_err(wreq::Error::without_uri)?;
        if response.status() == StatusCode::NOT_MODIFIED {
            return Ok(());
        }
        let total = response.content_length();
        let etag = response.headers().get(ETAG).cloned();
        let mut bytes = Vec::new();
        let mut stream = std::pin::pin!(response.bytes_stream());
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(wreq::Error::without_uri)?;
            if bytes.len() + chunk.len() > MAX_BYTES {
                return Err("vocabulary exceeds size limit".into());
            }
            bytes.extend_from_slice(&chunk);
            if let Some(transfer) = self.transfers().get_mut(&entry.target.key) {
                transfer.received = bytes.len() as u64;
                transfer.total = total;
            }
        }
        let bytes = Bytes::from(bytes);
        let digest = blake3::hash(&bytes);
        let current = entry.loaded.load_full().filter(|v| v.digest == digest);
        let tokenizer = match current {
            Some(loaded) => loaded.tokenizer.clone(),
            None => parse(bytes.clone()).await?,
        };
        let origin = serde_json::to_vec(&super::HubVocabulary {
            repo: remote.repo.clone(),
            revision: Some(remote.revision.clone()),
            filename: Some(remote.filename.clone()),
        })?;
        self.storage
            .write(&origin_key(&entry.target.key), origin)
            .await?;
        self.storage.write(&entry.target.key, bytes).await?;
        entry.loaded.store(Some(Arc::new(Loaded {
            tokenizer,
            digest,
            etag,
        })));
        Ok(())
    }

    pub fn transfers(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Transfer>> {
        self.transfers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the download was not running yet.
    pub fn begin(&self, target: &Target) -> bool {
        let Some(remote) = target.remote.clone() else {
            return false;
        };
        let transfer = Transfer {
            remote,
            received: 0,
            total: None,
            error: None,
        };
        self.transfers()
            .insert(target.key.clone(), transfer)
            .is_none_or(|previous| previous.error.is_some())
    }

    async fn cached(&self, entry: &Entry) -> Result<Option<Duration>, Error> {
        let meta = match self.storage.stat(&entry.target.key).await {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            result => result?,
        };
        if meta.content_length() > MAX_BYTES as u64 {
            return Err("cached vocabulary exceeds size limit".into());
        }
        let bytes = self.storage.read(&entry.target.key).await?.to_bytes();
        let digest = blake3::hash(&bytes);
        entry.loaded.store(Some(Arc::new(Loaded {
            tokenizer: parse(bytes).await?,
            digest,
            etag: None,
        })));
        let age = meta
            .last_modified()
            .map(SystemTime::from)
            .and_then(|t| t.elapsed().ok())
            .unwrap_or(REFRESH);
        Ok(Some(age))
    }
}

/// The message of a request error only names its last step.
fn reason(error: &(dyn std::error::Error + 'static)) -> String {
    let causes = std::iter::successors(error.source(), |cause| cause.source());
    causes.fold(error.to_string(), |text, cause| format!("{text}: {cause}"))
}

/// The repository a stored download came from.
pub(super) fn origin_key(key: &str) -> String {
    format!("{}.origin", key.trim_end_matches(".json"))
}

pub(super) async fn parse(bytes: Bytes) -> Result<Tokenizer, Error> {
    Ok(tokio::task::spawn_blocking(move || {
        Vocabulary::from_bytes(bytes.as_ref()).map(|v| Tokenizer::from_vocabulary(&v))
    })
    .await??)
}
