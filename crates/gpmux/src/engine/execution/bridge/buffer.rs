//! Audio that a client sends in chunks, ahead of the request that refers to
//! it. An HTTP upstream has no place for a buffer, so an accepted request
//! carries the audio inside of its input.
use super::{super::now_ms, Fields, StreamId, failure::Failure, raw};
use crate::{
    convert::media::files::{decode_base64, encode_base64},
    wire::openai::responses::media::{
        ContentPartBufferAppended, ContentPartBufferAudio, ContentPartBufferCreated,
        ContentPartBufferDeleted, ContentPartBufferEvent, InputAudioFormat, ResponseInputAudioType,
    },
};
use serde::{
    Deserialize, Serialize,
    de::{DeserializeOwned, IgnoredAny},
};
use serde_json::{Value, json, value::RawValue};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::Instant,
};

/// Buffers of a connection, over all of its streams.
const LIVE: usize = 16;
/// Accepted responses of a connection with audio from a buffer.
const RESPONSES: usize = 16;
/// Decoded audio in live buffers and accepted responses.
const AUDIO: usize = 64 << 20;
const EVENT: usize = 512 << 10;
const CHUNK: usize = 256 << 10;
const URL: usize = 50 << 20;
const LONGEST_SECS: usize = 20 * 60;
/// After the creation or the last accepted chunk.
const LIFETIME: Duration = Duration::from_secs(5 * 60);

const REFERENCE: &str = "content_part_buffer_reference";
const PCM: &str = "audio/pcm";
/// More than an `input_audio` part has around its URL.
const PART: usize = 128;

pub(super) enum Change {
    Create,
    Append,
    Delete,
}

impl Change {
    pub fn read(kind: &str) -> Option<Self> {
        Some(match kind {
            "content_part_buffer.create" => Self::Create,
            "content_part_buffer.append" => Self::Append,
            "content_part_buffer.delete" => Self::Delete,
            _ => return None,
        })
    }
}

/// The buffers of one connection. Each belongs to the stream that created it.
pub(super) struct Buffers {
    live: Vec<Buffer>,
    audio: Arc<Semaphore>,
    responses: Arc<Semaphore>,
    /// Of a request with its audio.
    limit: usize,
}

struct Buffer {
    stream: StreamId,
    id: String,
    content: ContentPartBufferAudio,
    /// Complete after every chunk.
    url: String,
    /// The bytes in the padded group at the end of the URL.
    tail: Vec<u8>,
    /// One for each byte of audio.
    permit: OwnedSemaphorePermit,
    deadline: Instant,
    expires_at: i64,
}

/// A failure and the buffer that it is about.
type Refused = (Failure, Option<String>);

impl Buffers {
    pub fn new(limit: usize) -> Self {
        Self {
            live: Vec::new(),
            audio: Arc::new(Semaphore::new(AUDIO.min(limit.saturating_mul(2)))),
            responses: Arc::new(Semaphore::new(RESPONSES)),
            limit,
        }
    }

    /// Completes once there is a buffer to remove.
    pub async fn expired(&self) {
        match self.live.iter().map(|buffer| buffer.deadline).min() {
            Some(deadline) => tokio::time::sleep_until(deadline).await,
            None => std::future::pending().await,
        }
    }

    pub fn expire(&mut self) {
        let now = Instant::now();
        self.live.retain(|buffer| buffer.deadline > now);
    }

    pub fn holds(&self, stream: &StreamId) -> bool {
        self.live.iter().any(|buffer| buffer.stream == *stream)
    }

    pub fn clear(&mut self) {
        self.live.clear();
    }

    /// Returns the event that answers the client. A refused change leaves the
    /// buffer as it was.
    pub fn change(
        &mut self,
        change: Change,
        stream: &StreamId,
        mut fields: Fields,
        size: usize,
    ) -> Value {
        self.expire();
        let Some(id) = read::<String>(&mut fields, "buffer_id") else {
            return Failure::invalid("buffer_id is required").into_event();
        };
        let changed = if size > EVENT {
            Err(too_large("the event is larger than 512 KiB"))
        } else {
            match change {
                Change::Create => self.create(stream, &id, fields),
                Change::Append => self.append(stream, &id, fields),
                Change::Delete => self.delete(stream, &id),
            }
        };
        match changed {
            Ok(event) => json!(event),
            Err(failure) => self.refusal(stream, (failure, Some(id))),
        }
    }

    fn refusal(&self, stream: &StreamId, (failure, id): Refused) -> Value {
        let mut event = failure.into_event();
        if let Some(id) = id {
            let mut details = json!({ "buffer_id": id });
            if let Ok(index) = find(&self.live, stream, &id) {
                details["expires_at"] = self.live[index].expires_at.into();
            }
            event["error"]["details"] = details;
        }
        event
    }

    fn create(
        &mut self,
        stream: &StreamId,
        id: &str,
        mut fields: Fields,
    ) -> Result<ContentPartBufferEvent, Failure> {
        if !(1..=32).contains(&id.chars().count()) {
            return Err(Failure::invalid("a buffer_id has 1 to 32 characters"));
        }
        let content = read(&mut fields, "content").filter(is_supported);
        let content = content.ok_or_else(|| {
            Failure::invalid("expected input_audio content with a supported format")
        })?;
        if find(&self.live, stream, id).is_ok() {
            let message = "the buffer already exists in this stream";
            return Err(Failure::new(409, "buffer_already_exists", message));
        }
        if self.live.len() == LIVE {
            return Err(limited("too many buffers are live on this connection"));
        }
        let none = self.audio.clone().try_acquire_many_owned(0);
        let (deadline, expires_at) = lifetime();
        self.live.push(Buffer {
            stream: stream.clone(),
            id: id.to_owned(),
            url: format!("data:{};base64,", content.format.type_),
            content: content.clone(),
            tail: Vec::new(),
            permit: none.expect("the semaphore is never closed"),
            deadline,
            expires_at,
        });
        Ok(ContentPartBufferEvent::Created(ContentPartBufferCreated {
            buffer_id: id.to_owned(),
            content,
            expires_at,
            rest: Default::default(),
        }))
    }

    fn append(
        &mut self,
        stream: &StreamId,
        id: &str,
        mut fields: Fields,
    ) -> Result<ContentPartBufferEvent, Failure> {
        let index = find(&self.live, stream, id)?;
        let buffer = &mut self.live[index];
        let data = read::<String>(&mut fields, "data");
        let data = data
            .and_then(|data| decode_base64(&data))
            .filter(|data| !data.is_empty())
            .ok_or_else(|| Failure::invalid("expected base64 audio in data"))?;
        if data.len() > CHUNK {
            return Err(too_large("the chunk is larger than 256 KiB"));
        }
        if !buffer.has_room(data.len(), self.limit.min(URL)) {
            return Err(too_large("the audio is too long for one request"));
        }
        let permit = self.audio.clone().try_acquire_many_owned(data.len() as u32);
        let permit =
            permit.map_err(|_| limited("too much audio is buffered on this connection"))?;
        buffer.permit.merge(permit);
        buffer.push(data);
        (buffer.deadline, buffer.expires_at) = lifetime();
        Ok(ContentPartBufferEvent::Appended(
            ContentPartBufferAppended {
                buffer_id: id.to_owned(),
                expires_at: buffer.expires_at,
                rest: Default::default(),
            },
        ))
    }

    fn delete(&mut self, stream: &StreamId, id: &str) -> Result<ContentPartBufferEvent, Failure> {
        let index = find(&self.live, stream, id)?;
        self.live.swap_remove(index);
        Ok(ContentPartBufferEvent::Deleted(ContentPartBufferDeleted {
            buffer_id: id.to_owned(),
            rest: Default::default(),
        }))
    }

    /// Put the audio into the input of a request that is accepted otherwise.
    /// This uses its buffers up. Their audio counts for as long as the request
    /// holds the permits. If it is refused, all buffers remain.
    pub fn expand(
        &mut self,
        stream: &StreamId,
        fields: &mut Fields,
        size: usize,
    ) -> Result<Vec<OwnedSemaphorePermit>, Value> {
        let Some(input) = fields.get("input").filter(|v| v.get().contains(REFERENCE)) else {
            return Ok(Vec::new());
        };
        self.expire();
        let mut expansion = Expansion {
            live: &self.live,
            stream,
            used: Vec::new(),
            room: self.limit.saturating_sub(size),
        };
        let expanded = match expansion.input(input) {
            Ok(Some(input)) => input,
            Ok(None) => return Ok(Vec::new()),
            Err(refused) => return Err(self.refusal(stream, refused)),
        };
        let mut used = expansion.used;
        let Ok(response) = self.responses.clone().try_acquire_owned() else {
            let failure = limited("too many responses with buffered audio are in flight");
            return Err(self.refusal(stream, (failure, None)));
        };
        fields.insert("input".into(), expanded);
        used.sort_unstable();
        let audio = used.into_iter().rev();
        let audio = audio.map(|index| self.live.swap_remove(index).permit);
        Ok(audio.chain([response]).collect())
    }
}

impl Buffer {
    fn size(&self) -> usize {
        self.permit.num_permits()
    }

    fn has_room(&self, more: usize, limit: usize) -> bool {
        let encoded = |size: usize| size.div_ceil(3) * 4;
        let size = self.size() + more;
        let url = self.url.len() - encoded(self.size()) + encoded(size);
        // Containers do not tell their duration without being decoded.
        let rate = self.content.format.sample_rate;
        url <= limit && rate.is_none_or(|rate| size <= rate as usize * 2 * LONGEST_SECS)
    }

    fn push(&mut self, mut data: Vec<u8>) {
        if !self.tail.is_empty() {
            self.url.truncate(self.url.len() - 4);
            self.tail.append(&mut data);
            data = std::mem::take(&mut self.tail);
        }
        self.url.push_str(&encode_base64(&data));
        self.tail = data.split_off(data.len() - data.len() % 3);
    }
}

fn find(live: &[Buffer], stream: &StreamId, id: &str) -> Result<usize, Failure> {
    live.iter()
        .position(|buffer| buffer.stream == *stream && buffer.id == id)
        .ok_or_else(|| {
            let message = "the buffer does not exist in this stream, was used, or has expired";
            Failure::new(404, "buffer_not_found", message)
        })
}

fn is_supported(content: &ContentPartBufferAudio) -> bool {
    match (content.format.type_.as_str(), content.format.sample_rate) {
        (PCM, Some(rate)) => (8_000..=48_000).contains(&rate),
        ("audio/wav" | "audio/mpeg" | "audio/mp4" | "audio/webm" | "audio/ogg", None) => true,
        _ => false,
    }
}

fn lifetime() -> (Instant, i64) {
    let expires_at = now_ms() / 1000 + LIFETIME.as_secs() as i64;
    (Instant::now() + LIFETIME, expires_at)
}

fn read<T: DeserializeOwned>(fields: &mut Fields, name: &str) -> Option<T> {
    serde_json::from_str(fields.remove(name)?.get()).ok()
}

fn too_large(message: &str) -> Failure {
    Failure::new(413, "request_too_large", message)
}

fn limited(message: &str) -> Failure {
    Failure::new(429, "rate_limit_exceeded", message)
}

/// Whether input that is not part of a response.create refers to a buffer.
pub(super) fn is_referenced(input: &RawValue) -> bool {
    let mut nothing = Expansion {
        live: &[],
        stream: &None,
        used: Vec::new(),
        room: 0,
    };
    input.get().contains(REFERENCE) && nothing.input(input).is_err()
}

struct Expansion<'a> {
    live: &'a [Buffer],
    stream: &'a StreamId,
    used: Vec<usize>,
    room: usize,
}

/// Input in which only the references are replaced.
#[derive(Serialize)]
#[serde(untagged)]
enum Node<'a> {
    Kept(&'a RawValue),
    Fields(BTreeMap<String, Node<'a>>),
    List(Vec<Node<'a>>),
    /// `ResponseInputAudio`, without a copy of the audio.
    Audio {
        #[serde(rename = "type")]
        type_: ResponseInputAudioType,
        audio_url: &'a str,
        format: &'a InputAudioFormat,
    },
}

impl<'a> Expansion<'a> {
    /// None if there are no references.
    fn input(&mut self, input: &'a RawValue) -> Result<Option<Box<RawValue>>, Refused> {
        let Ok(items) = serde_json::from_str::<Vec<&RawValue>>(input.get()) else {
            return Ok(None);
        };
        let items = items.into_iter().map(|item| self.item(item));
        let items = items.collect::<Result<Vec<_>, _>>()?;
        Ok((!self.used.is_empty()).then(|| raw(&items)))
    }

    fn item(&mut self, item: &'a RawValue) -> Result<Node<'a>, Refused> {
        if !item.get().contains(REFERENCE) {
            return Ok(Node::Kept(item));
        }
        if is_reference(item) {
            return Err(misplaced());
        }
        let Ok(fields) = serde_json::from_str::<BTreeMap<String, &RawValue>>(item.get()) else {
            return Ok(Node::Kept(item));
        };
        let user = fields.get("role").is_some_and(|v| v.get() == "\"user\"")
            && fields.get("type").is_none_or(|v| v.get() == "\"message\"");
        let fields = fields.into_iter().map(|(name, value)| {
            let parts = serde_json::from_str::<Vec<&RawValue>>(value.get()).unwrap_or_default();
            let value = if !parts.iter().any(|part| is_reference(part)) {
                Node::Kept(value)
            } else if user && name == "content" {
                let parts = parts.into_iter().map(|part| self.part(part));
                Node::List(parts.collect::<Result<_, _>>()?)
            } else {
                return Err(misplaced());
            };
            Ok((name, value))
        });
        Ok(Node::Fields(fields.collect::<Result<_, _>>()?))
    }

    fn part(&mut self, part: &'a RawValue) -> Result<Node<'a>, Refused> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Reference {
            #[serde(rename = "type")]
            _type: IgnoredAny,
            buffer_id: String,
        }
        if !is_reference(part) {
            return Ok(Node::Kept(part));
        }
        let Ok(Reference { buffer_id: id, .. }) = serde_json::from_str(part.get()) else {
            let message = "a buffer reference has a type and a buffer_id, and nothing else";
            return Err((Failure::invalid(message), None));
        };
        let index = match find(self.live, self.stream, &id) {
            Ok(index) => index,
            Err(failure) => return Err((failure, Some(id))),
        };
        let buffer = &self.live[index];
        let format = &buffer.content.format;
        let refused = if self.used.contains(&index) {
            Failure::invalid("a buffer can only be referenced once")
        } else if buffer.size() == 0 {
            Failure::invalid("the buffer has no audio")
        } else if format.type_ == PCM && !buffer.size().is_multiple_of(2) {
            Failure::invalid("the audio ends within a sample")
        } else if let Some(room) = self.room.checked_sub(buffer.url.len() + PART) {
            self.room = room;
            self.used.push(index);
            return Ok(Node::Audio {
                type_: buffer.content.type_,
                audio_url: &buffer.url,
                format,
            });
        } else {
            too_large("the request is too large with its audio")
        };
        Err((refused, Some(id)))
    }
}

fn is_reference(part: &RawValue) -> bool {
    #[derive(Deserialize)]
    struct Part {
        #[serde(rename = "type")]
        kind: String,
    }
    part.get().contains(REFERENCE)
        && serde_json::from_str::<Part>(part.get()).is_ok_and(|part| part.kind == REFERENCE)
}

fn misplaced() -> Refused {
    let message = "only user messages can refer to a buffer";
    (Failure::invalid(message), None)
}
