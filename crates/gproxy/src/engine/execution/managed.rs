//! Copies of uploaded files. The upstream copy stays authoritative: it is
//! created first and deleted first. The local one lets a request continue on
//! an upstream that never received the file.
mod references;

use super::{Runtime, new_id, now_ms, records::Records};
use crate::{
    Error, Resource, StateError,
    billing::Identity,
    convert::{file_id, media::files},
    engine::{Target, access::Access, routing},
    file::{self, ErrorKind, Operator},
    protocol::Operation,
    transport::{Body, ByteStream, Request, Response, StreamError},
};
use futures_util::{StreamExt, TryStreamExt, stream};
use http::{
    HeaderMap, HeaderValue, StatusCode,
    header::{CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS},
};
use references::{Inline, Reference};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};

const FILE: &str = "file";
/// Objects are grouped by the hour in which the last of them expires.
const FOLDER: &str = "managed/";
const HOUR: i64 = 3_600_000;
const LOOKUPS: usize = 8;
const RACES: usize = 8;
/// Larger files stay references. Their content rarely fits into a request.
const INLINE_LIMIT: usize = 50 * 1024 * 1024;
/// Chunks that wait for the storage.
const PENDING: usize = 16;
const PART: usize = 8 * 1024 * 1024;
/// How long a stalled storage may hold up an upload.
const STALLED: Duration = Duration::from_secs(10);

type Chunk = Result<bytes::Bytes, StreamError>;

#[derive(Clone)]
pub(super) struct Files {
    records: Records,
    storage: Operator,
}

/// A copy of an upload. Dropping it deletes what was written.
pub(super) struct Upload {
    started_at_ms: i64,
    copy: oneshot::Receiver<Written>,
}

struct Written {
    path: String,
    size: usize,
    file: files::Upload,
    /// The content is deleted unless this is used.
    claim: oneshot::Sender<()>,
}

#[derive(Serialize, Deserialize)]
enum Entry {
    Kept(Kept),
    /// Stops an upload of the same ID that began earlier from being kept.
    Deleted {
        at_ms: i64,
    },
}

#[derive(Serialize, Deserialize)]
struct Kept {
    name: Option<String>,
    mime: Option<String>,
    size: usize,
    #[serde(default)]
    provider: Option<String>,
    credential: String,
    path: String,
    started_at_ms: i64,
    expires_at_ms: i64,
}

pub(super) fn accepts(operation: Operation) -> bool {
    !references::names(operation).is_empty()
}

pub(crate) fn responses_files(bytes: &[u8], resources: &mut Vec<Resource>) -> Result<(), Error> {
    let found = references::scan_body(super::bridge::HTTP, bytes)?;
    if !found.is_empty() {
        require(resources, found.into_iter().map(|item| item.id));
    }
    Ok(())
}

impl Files {
    pub(super) fn new(rt: &Runtime, identity: &Identity) -> Self {
        Self {
            records: Records::new(rt, identity),
            storage: rt.files.clone(),
        }
    }

    /// Copy an upload to the storage while the channel consumes it. Whatever
    /// happens to the copy, the upload continues.
    pub(super) fn capture(&self, operation: Operation, request: &mut Request) -> Option<Upload> {
        let limit = self.records.limit;
        let length = match &request.body {
            Body::Complete(bytes) => Some(bytes.len()),
            Body::Stream(_) => request
                .headers
                .get(CONTENT_LENGTH)
                .and_then(|h| h.to_str().ok()?.parse().ok()),
        };
        if length.is_some_and(|length| length > limit) {
            return None;
        }
        let copied = match &mut request.body {
            Body::Complete(bytes) => stream::iter([Ok(bytes.clone())]).boxed(),
            Body::Stream(body) => {
                let (tx, rx) = mpsc::channel(PENDING);
                let source = std::mem::replace(body, Box::pin(stream::empty()));
                *body = mirror(source, tx, limit);
                let chunks = stream::unfold(rx, |mut rx| async {
                    // The form parser buffers all that is ready at once.
                    tokio::task::yield_now().await;
                    Some((rx.recv().await?, rx))
                });
                chunks.boxed()
            }
        };
        let head = Request {
            method: request.method.clone(),
            path: request.path.clone(),
            query: request.query.clone(),
            headers: request.headers.clone(),
            body: Body::Complete(Default::default()),
        };
        let reader = files::Reader::new(operation.dialect(), head, copied).ok()?;
        let started_at_ms = now_ms();
        let hour = (started_at_ms + self.records.ttl.as_millis() as i64) / HOUR;
        let path = format!("{FOLDER}{hour}/{}", new_id());
        let (tx, copy) = oneshot::channel();
        tokio::spawn(write(self.storage.clone(), path, reader, tx));
        Some(Upload {
            started_at_ms,
            copy,
        })
    }

    /// Keep an upload that the target has accepted under this ID.
    pub(super) async fn save(
        &self,
        upload: Upload,
        target: &Target,
        id: &str,
    ) -> Result<(), Error> {
        let Ok(Ok(written)) = tokio::time::timeout(STALLED, upload.copy).await else {
            return Ok(());
        };
        let ttl = match written.file.expires_in {
            Some(seconds) => Duration::from_secs(seconds.max(0) as u64).min(self.records.ttl),
            None => self.records.ttl,
        };
        if ttl.is_zero() {
            return Ok(());
        }
        let records = Records {
            ttl,
            ..self.records.clone()
        };
        let file = written.file;
        let entry = Entry::Kept(Kept {
            mime: files::media_type(file.filename.as_deref(), file.mime.as_deref()),
            name: file.filename,
            size: written.size,
            provider: Some(target.provider.clone()),
            credential: target.credential_id.clone(),
            path: written.path,
            started_at_ms: upload.started_at_ms,
            expires_at_ms: upload.started_at_ms + ttl.as_millis() as i64,
        });
        self.sweep().await;
        if let Published::Replaced(old) = publish(&records, file_id(id), &entry).await? {
            let _ = written.claim.send(());
            if let Some(old) = old {
                self.discard(&old.path).await;
            }
        }
        Ok(())
    }

    /// Check each reference independently when editing a local conversation.
    /// Files need not share a credential until a generation is dispatched.
    pub(super) async fn authorize(
        &self,
        resources: &[Resource],
        access: &crate::engine::access::Access<'_>,
        catalog: &routing::Router,
    ) -> Result<(), Error> {
        for resource in resources {
            if let Resource::File(id) = resource
                && let Some(kept) = self.find(file_id(id)).await?
            {
                access.held(catalog, kept.provider.as_deref(), &kept.credential)?;
            } else if let Some(key) = routing::resource_key(&self.records.owner, resource) {
                let entry = self
                    .records
                    .cache
                    .get(&key)
                    .await
                    .map_err(routing::unavailable)?
                    .ok_or(Error::Resource(crate::resource::Error::NotFound))?;
                let credential =
                    std::str::from_utf8(&entry.value).map_err(|_| Error::Unavailable)?;
                access.held(catalog, None, credential)?;
            }
        }
        Ok(())
    }

    /// The content of a file this caller uploaded, None if there is no copy.
    pub(super) async fn download(
        &self,
        id: &str,
        authorize: impl FnOnce(Option<&str>, &str) -> Result<(), Error>,
    ) -> Result<Option<Response>, Error> {
        let Some(kept) = self.find(file_id(id)).await? else {
            return Ok(None);
        };
        authorize(kept.provider.as_deref(), &kept.credential)?;
        let Some(body) = self.open(&kept.path, kept.size).await? else {
            return Ok(None);
        };
        let mut headers = HeaderMap::new();
        let mime = kept.mime.and_then(|mime| HeaderValue::from_str(&mime).ok());
        headers.insert(
            CONTENT_TYPE,
            mime.unwrap_or(HeaderValue::from_static("application/octet-stream")),
        );
        headers.insert(CONTENT_LENGTH, kept.size.into());
        // The type comes from the caller. A browser must not render the file.
        headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
        let mut disposition = String::from("attachment");
        if let Some(name) = &kept.name {
            let name: String = form_urlencoded::byte_serialize(name.as_bytes()).collect();
            let name = name.replace('+', "%20").replace('*', "%2A");
            disposition = format!("attachment; filename*=UTF-8''{name}");
        }
        headers.insert(
            CONTENT_DISPOSITION,
            HeaderValue::from_str(&disposition).map_err(|_| Error::Unavailable)?,
        );
        Ok(Some(Response {
            status: StatusCode::OK,
            headers,
            body,
        }))
    }

    /// Call this once the upstream has deleted the file.
    pub(super) async fn remove(&self, id: &str) -> Result<(), Error> {
        let deleted = Entry::Deleted { at_ms: now_ms() };
        if let Published::Replaced(Some(old)) =
            publish(&self.records, file_id(id), &deleted).await?
        {
            self.discard(&old.path).await;
        }
        Ok(())
    }

    /// Discover ownership constraints before choosing a provider. Do not
    /// read the file unless no eligible target can reuse its ID.
    pub(super) fn constrain(
        operation: Operation,
        request: &Request,
        resources: &mut Vec<Resource>,
    ) -> Result<(), Error> {
        if let Some((_, found)) = references::read(operation, request)? {
            require(resources, found.into_iter().map(|item| item.id));
        }
        Ok(())
    }

    /// An ID that cannot be inlined restricts the next turn to its holder.
    pub(super) async fn constrain_history<'a>(
        &self,
        items: impl Iterator<Item = &'a serde_json::value::RawValue>,
        resources: &mut Vec<Resource>,
        request_bytes: usize,
    ) -> Result<(), Error> {
        let mut room = self.records.limit.saturating_sub(request_bytes);
        let mut files = BTreeMap::<String, Vec<Reference>>::new();
        for item in items {
            room = room.saturating_sub(item.get().len() + 1);
            for r in references::saved(item)? {
                files.entry(r.id.clone()).or_default().push(r);
            }
        }
        if files.is_empty() {
            return Ok(());
        }
        let mut required = Vec::new();
        for (id, refs) in files {
            let portable = self.find(&id).await?.is_some_and(|kept| {
                let bytes = encoded_size(kept.size, refs.len());
                if kept.size > INLINE_LIMIT
                    || bytes > room
                    || !refs.iter().all(|r| r.accepts(kept.mime.as_deref()))
                {
                    return false;
                }
                room -= bytes;
                true
            });
            if !portable {
                required.push(id)
            }
        }
        require(resources, required);
        Ok(())
    }

    /// Recheck the expanded history against the actual dispatch credential.
    pub(super) async fn replay(
        &self,
        operation: Operation,
        request: &mut Request,
        access: &Access<'_>,
        credential: &str,
    ) -> Result<(), Error> {
        let identity = access.identity();
        let mut resources = Vec::new();
        Self::constrain(operation, request, &mut resources)?;
        if resources.is_empty() {
            return Ok(());
        }
        let verify = |ids| routing::verify(&*self.records.cache, identity, ids, credential);
        match verify(&resources).await {
            Err(Error::Resource(crate::resource::Error::NotFound)) => {
                self.expand(operation, request, &mut resources, access)
                    .await?;
                routing::verify(&*self.records.cache, identity, &resources, credential).await
            }
            result => result,
        }
    }

    /// Put the content of kept files into the request, so that any target can
    /// serve it. The rest still requires the upstream holding it.
    pub(super) async fn expand(
        &self,
        operation: Operation,
        request: &mut Request,
        resources: &mut Vec<Resource>,
        access: &Access<'_>,
    ) -> Result<(), Error> {
        let Some((body, found)) = references::read(operation, request)? else {
            return Ok(());
        };
        let text = std::str::from_utf8(&body).map_err(|_| Error::Unavailable)?;
        let mut places: BTreeMap<&str, Vec<&Reference>> = BTreeMap::new();
        for reference in &found {
            places.entry(&reference.id).or_default().push(reference);
        }
        let ids: Vec<&str> = places.keys().copied().collect();
        let lookups: Vec<_> = ids.iter().map(|id| self.find(id)).collect();
        let kept: Vec<_> = stream::iter(lookups)
            .buffered(LOOKUPS)
            .try_collect()
            .await?;

        let mut required = Vec::new();
        let mut movable = Vec::new();
        for ((id, places), kept) in places.into_iter().zip(kept) {
            match kept {
                Some(kept) if places.iter().all(|p| p.accepts(kept.mime.as_deref())) => {
                    movable.push((id, places, kept));
                }
                _ => required.push(id.to_owned()),
            }
        }
        resources.retain(|resource| {
            !matches!(resource, Resource::File(held)
                if movable.iter().any(|(id, ..)| *id == file_id(held)))
        });
        require(resources, required);
        // The target is fixed as soon as one resource needs its holder. That
        // holder can read its other files without a copy of them.
        let holder = self.holder(resources).await?;

        let mut room = self.records.limit.saturating_sub(body.len());
        let mut edits = Vec::new();
        let mut native = Vec::new();
        for (id, places, kept) in movable {
            let held = holder.as_ref() == Some(&kept.credential);
            let inlined = match held {
                true => None,
                false => {
                    access.visible(kept.provider.as_deref(), &kept.credential)?;
                    self.inline(text, &kept, &places, &mut room).await?
                }
            };
            match inlined {
                Some(inlined) => edits.extend(inlined),
                None => native.push(id.to_owned()),
            }
        }
        if !edits.is_empty() {
            request.body = Body::Complete(references::apply(text, edits));
            request.headers.remove(CONTENT_LENGTH);
        }
        require(resources, native);
        Ok(())
    }

    /// All places of one file, or None if it has to stay a reference.
    async fn inline(
        &self,
        body: &str,
        kept: &Kept,
        places: &[&Reference],
        room: &mut usize,
    ) -> Result<Option<Vec<references::Edit>>, Error> {
        let size = encoded_size(kept.size, places.len());
        if kept.size > INLINE_LIMIT || size > *room {
            return Ok(None);
        }
        let Some(content) = self.load(kept).await? else {
            return Ok(None);
        };
        let file = Inline {
            name: kept.name.as_deref(),
            mime: kept.mime.as_deref(),
            base64: &content,
        };
        let edits = places.iter().map(|place| place.inline(body, &file));
        let edits = edits.collect::<Result<Option<Vec<_>>, _>>()?;
        if edits.is_some() {
            *room -= size;
        }
        Ok(edits)
    }

    /// The credential that the first bound resource restricts a request to.
    async fn holder(&self, resources: &[Resource]) -> Result<Option<String>, Error> {
        let owner = &self.records.owner;
        let keys: Vec<_> = resources
            .iter()
            .filter_map(|resource| routing::resource_key(owner, resource))
            .collect();
        if keys.is_empty() {
            return Ok(None);
        }
        let found = self.records.cache.get_many(&keys).await;
        let holder = found.map_err(routing::unavailable)?.into_iter().flatten();
        Ok(holder
            .filter_map(|entry| String::from_utf8(entry.value).ok())
            .next())
    }

    async fn find(&self, id: &str) -> Result<Option<Kept>, Error> {
        let entry = self.records.get::<Entry>(FILE, id).await?;
        Ok(match entry {
            Some((Entry::Kept(kept), _)) if kept.expires_at_ms > now_ms() => Some(kept),
            _ => None,
        })
    }

    /// The content as base64. None if it was deleted in the meantime.
    async fn load(&self, kept: &Kept) -> Result<Option<String>, Error> {
        let content = match self.storage.read(&kept.path).await {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            content => content.map_err(unavailable)?.to_bytes(),
        };
        if content.len() != kept.size {
            return Err(Error::Unavailable);
        }
        Ok(Some(files::encode_base64(&content)))
    }

    async fn open(&self, path: &str, size: usize) -> Result<Option<Body>, Error> {
        let storage = &self.storage;
        let found = match storage.stat(path).await {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            found => found.map_err(unavailable)?,
        };
        if found.content_length() != size as u64 {
            return Err(Error::Unavailable);
        }
        let reader = storage.reader(path).await.map_err(unavailable)?;
        let content = reader.into_bytes_stream(..).await.map_err(unavailable)?;
        let content = content.map_err(|error| StreamError::Processing(Box::new(error)));
        Ok(Some(Body::Stream(content.boxed())))
    }

    /// Nothing refers to this content any more. What cannot be deleted now
    /// disappears when it expires.
    async fn discard(&self, path: &str) {
        delete(&self.storage, path).await;
    }

    /// Object storage has no expiry of its own. One node sweeps per hour.
    async fn sweep(&self) {
        let lease = Duration::from_millis(HOUR as u64);
        let cache = &self.records.cache;
        if !matches!(
            cache.acquire_lease("managed/sweep", lease).await,
            Ok(Some(_))
        ) {
            return;
        }
        let storage = self.storage.clone();
        tokio::spawn(async move {
            if let Err(error) = expire(&storage).await {
                tracing::warn!(%error, "cannot delete expired files");
            }
        });
    }
}

/// Passes a body on and sends the same chunks to `copy`, until it exceeds the
/// limit or the copy cannot keep up.
fn mirror(source: ByteStream, copy: mpsc::Sender<Chunk>, limit: usize) -> ByteStream {
    let state = (source, Some(copy), limit);
    Box::pin(stream::unfold(
        state,
        |(mut source, mut copy, mut room)| async move {
            let item = source.next().await?;
            if let Some(tx) = copy.take() {
                let chunk = match &item {
                    Ok(chunk) if chunk.len() <= room => {
                        room -= chunk.len();
                        Ok(chunk.clone())
                    }
                    _ => Err(StreamError::Cancelled),
                };
                let failed = chunk.is_err();
                if tx.send_timeout(chunk, STALLED).await.is_ok() && !failed {
                    copy = Some(tx);
                }
            }
            Some((item, (source, copy, room)))
        },
    ))
}

async fn write(
    storage: Operator,
    path: String,
    mut reader: files::Reader,
    done: oneshot::Sender<Written>,
) {
    let mut writer = match storage.writer_with(&path).chunk(PART).await {
        Ok(writer) => writer,
        Err(error) => return drop(unavailable(error)),
    };
    let mut size = 0;
    let complete = loop {
        match reader.next().await {
            Ok(Some(chunk)) => {
                size += chunk.len();
                if let Err(error) = writer.write(chunk).await {
                    unavailable(error);
                    break false;
                }
            }
            Ok(None) => break true,
            Err(_) => break false,
        }
    };
    let file = match complete {
        true => reader.finish().await.ok(),
        false => None,
    };
    let Some(file) = file else {
        let _ = writer.abort().await;
        return;
    };
    if let Err(error) = writer.close().await {
        unavailable(error);
        let _ = writer.abort().await;
        return;
    }
    let (claim, claimed) = oneshot::channel();
    let written = Written {
        path: path.clone(),
        size,
        file,
        claim,
    };
    let _ = done.send(written);
    if claimed.await.is_err() {
        delete(&storage, &path).await;
    }
}

async fn delete(storage: &Operator, path: &str) {
    if let Err(error) = storage.delete(path).await {
        tracing::warn!(%error, "cannot delete the content of a file before it expires");
    }
}

async fn expire(storage: &Operator) -> file::Result<()> {
    let now = now_ms() / HOUR;
    let recursive = storage.info().capability().delete_with_recursive();
    for folder in storage.list(FOLDER).await? {
        let hour = folder
            .name()
            .strip_suffix('/')
            .and_then(|s| s.parse::<i64>().ok());
        if hour.is_none_or(|hour| hour >= now) {
            continue;
        }
        if recursive {
            storage.delete_with(folder.path()).recursive(true).await?;
        } else {
            // S3 exposes prefixes. Stream their objects into the batch deleter.
            let objects = storage.lister_with(folder.path()).recursive(true).await?;
            storage.delete_try_stream(objects).await?;
        }
    }
    Ok(())
}

enum Published {
    Replaced(Option<Kept>),
    /// The ID was deleted or uploaded again after this upload had begun.
    Outdated,
}

/// Every change of an ID goes through its version, so that a deletion and an
/// upload that finish together leave the state of the later one.
async fn publish(records: &Records, id: &str, entry: &Entry) -> Result<Published, Error> {
    for _ in 0..RACES {
        let (old, stamp) = records.get::<Entry>(FILE, id).await?.unzip();
        if let Entry::Kept(new) = entry {
            match &old {
                Some(Entry::Deleted { at_ms }) if *at_ms >= new.started_at_ms => {
                    return Ok(Published::Outdated);
                }
                Some(Entry::Kept(old)) if old.expires_at_ms > now_ms() => {
                    if old.credential != new.credential {
                        return Err(Error::State(StateError::Conflict));
                    }
                    if old.started_at_ms > new.started_at_ms {
                        return Ok(Published::Outdated);
                    }
                }
                _ => {}
            }
        }
        match records.put(FILE, id, stamp.as_ref(), entry).await {
            Err(Error::State(StateError::Conflict)) => continue,
            written => written?,
        };
        return Ok(Published::Replaced(match old {
            Some(Entry::Kept(old)) => Some(old),
            _ => None,
        }));
    }
    Err(Error::State(StateError::Conflict))
}

fn encoded_size(bytes: usize, occurrences: usize) -> usize {
    bytes
        .div_ceil(3)
        .saturating_mul(4)
        .saturating_mul(occurrences)
}

fn require(resources: &mut Vec<Resource>, ids: impl IntoIterator<Item = String>) {
    let mut held: BTreeSet<String> = resources
        .iter()
        .filter_map(|resource| match resource {
            Resource::File(id) => Some(file_id(id).to_owned()),
            _ => None,
        })
        .collect();
    for id in ids {
        if held.insert(id.clone()) {
            resources.push(Resource::File(id));
        }
    }
}

fn unavailable(error: file::Error) -> Error {
    tracing::warn!(%error, "file storage unavailable");
    Error::Unavailable
}
