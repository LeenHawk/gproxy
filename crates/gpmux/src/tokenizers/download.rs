//! Private vocabulary cache. The request path never waits for the worker.
use arc_swap::ArcSwapOption;
use bytes::Bytes;
use gpmux_file::{ErrorKind, Operator};
use gpmux_tokenizer::{Tokenizer, Vocabulary};
use http::{
    HeaderValue, StatusCode,
    header::{ETAG, IF_NONE_MATCH},
};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};
use tokio::{runtime::Handle, sync::Semaphore};

const REFRESH: Duration = Duration::from_hours(24);
const MAX_BYTES: usize = 64 * 1024 * 1024;
type Error = Box<dyn std::error::Error + Send + Sync>;

pub(super) struct Entry {
    url: String,
    key: String,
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
    pub fn new(url: &str) -> Self {
        let key = format!("tokenizers/{}.json", blake3::hash(url.as_bytes()).to_hex());
        Self {
            key,
            url: url.to_owned(),
            loaded: ArcSwapOption::empty(),
            next: AtomicU64::new(0),
            retry: AtomicU64::new(60),
        }
    }
}

#[derive(Clone)]
pub(super) struct Cache {
    storage: Operator,
    client: reqwest::Client,
    runtime: Handle,
    slots: Arc<Semaphore>,
    start: Instant,
}

impl Cache {
    pub fn new(storage: Operator) -> io::Result<Self> {
        Ok(Self {
            storage,
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(60))
                .build()
                .map_err(io::Error::other)?,
            runtime: Handle::try_current().map_err(io::Error::other)?,
            slots: Arc::new(Semaphore::new(2)),
            start: Instant::now(),
        })
    }

    pub fn lookup(&self, entry: &Arc<Entry>) -> Option<Tokenizer> {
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
            self.runtime.spawn(async move {
                let _permit = cache.slots.acquire().await.expect("private semaphore");
                let delay = match cache.refresh(&entry).await {
                    Ok(delay) => {
                        entry.retry.store(60, Ordering::Relaxed);
                        delay.as_secs().max(1)
                    }
                    Err(error) => {
                        let delay = entry.retry.load(Ordering::Relaxed);
                        entry.retry.store((delay * 2).min(3600), Ordering::Relaxed);
                        tracing::warn!(key = %entry.key, %error, retry_seconds = delay, "vocabulary refresh failed");
                        delay
                    }
                };
                entry.next.store(cache.start.elapsed().as_secs() + delay, Ordering::Relaxed);
            });
        }
        current
    }

    async fn refresh(&self, entry: &Entry) -> Result<Duration, Error> {
        if entry.loaded.load().is_none() {
            match self.cached(entry).await {
                Ok(Some(age)) if age < REFRESH => return Ok(REFRESH - age),
                Err(error) => {
                    tracing::warn!(key = %entry.key, %error, "cannot load cached vocabulary")
                }
                _ => {}
            }
        }
        let mut request = self.client.get(&entry.url);
        if let Some(loaded) = entry.loaded.load().as_ref()
            && let Some(etag) = &loaded.etag
        {
            request = request.header(IF_NONE_MATCH, etag);
        }
        let mut response = request.send().await?.error_for_status()?;
        if response.status() == StatusCode::NOT_MODIFIED {
            return Ok(REFRESH);
        }
        let etag = response.headers().get(ETAG).cloned();
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if bytes.len() + chunk.len() > MAX_BYTES {
                return Err("vocabulary exceeds size limit".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        let bytes = Bytes::from(bytes);
        let digest = blake3::hash(&bytes);
        let current = entry.loaded.load_full().filter(|v| v.digest == digest);
        let tokenizer = match current {
            Some(loaded) => loaded.tokenizer.clone(),
            None => parse(bytes.clone()).await?,
        };
        self.storage.write(&entry.key, bytes).await?;
        entry.loaded.store(Some(Arc::new(Loaded {
            tokenizer,
            digest,
            etag,
        })));
        Ok(REFRESH)
    }

    async fn cached(&self, entry: &Entry) -> Result<Option<Duration>, Error> {
        let meta = match self.storage.stat(&entry.key).await {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            result => result?,
        };
        if meta.content_length() > MAX_BYTES as u64 {
            return Err("cached vocabulary exceeds size limit".into());
        }
        let bytes = self.storage.read(&entry.key).await?.to_bytes();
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

async fn parse(bytes: Bytes) -> Result<Tokenizer, Error> {
    Ok(tokio::task::spawn_blocking(move || {
        Vocabulary::from_bytes(bytes.as_ref()).map(|v| Tokenizer::from_vocabulary(&v))
    })
    .await??)
}
