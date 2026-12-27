# gyrcora-observability

Exchange logs for gyrcora. Downstream and upstream exchanges are separate records
that can be linked many to many. Their bodies are redacted, split along the
native protocol and deduplicated. Usage is counted by
[gyrcora-metering](../gyrcora-metering), storage is provided by
[gyrcora-store](../gyrcora-store/README.md).

| Feature | Content |
| --- | --- |
| none | Records, capture switches, redaction, capture buffers and the serializable manifest types |
| `full` | `Encoder`, `decode` and their dependencies BLAKE3, FastCDC and Zstandard |

## Records

A `Record` describes an HTTP exchange, a WebSocket connection or one turn on a
connection. `identity` names the authenticated caller on both sides, so the
upstream attempts of a request deduplicate against it. The host chooses record
IDs; an ID must be unique across both sides.

`CaptureConfig` has one switch for metadata and one for bodies on each side. All
are off by default. If only bodies are recorded, use
`Record::without_metadata`.

`BodyCapture` collects one direction of an exchange or turn. `push` clones
`Bytes` and does not parse, so it can run while forwarding. The limit bounds what
is held in memory; a longer body becomes `Partial`. Call `interrupt` if the
transfer did not reach its end. Remove content encodings such as gzip first.
Sequence numbers are shared by both directions to keep the order of WebSocket
messages.

## Engine integration

For a native instance, create one `gyrcora::engine::LogWriter` with a private
`LogStore`. Its `capture` method accepts the policy, record, opposite-side
record IDs and redactor. It returns `None` when both switches are off.

- Pass the upstream capture to `Upstream::execute_observed` or
  `Upstream::connect_observed`. This records channel traffic. Metering observes
  the standard protocol at a different point.
- For downstream HTTP, call `Capture::request` before conversion and
  `Capture::response` after conversion. For WebSocket, capture the handshake
  with `request_head` and `response_head`, then wrap the socket with `socket`.
  The host supplies the authenticated IDs, operation and start time. With
  metadata enabled, the socket observer matches response and stream IDs.
  Turn records refer to the connection. Their messages remain on the
  connection with an ordinal and the original sequence across both directions.
  Set `Capture::socket_dialect` for downstream Gemini Live so binary JSON uses
  the same redaction and turn logic as text frames. Upstream capture reads the
  dialect from the selected target.

## Timing and tracing

Metadata includes the two application payload byte counts even when bodies
are disabled. Header arrival, first response byte and the first and last
observed model output have separate timestamps. Heartbeats, role announcements
and usage updates do not start the output clock. Event parsing skips split
events over 256 KiB. An absent timestamp means unknown. Call `Capture::output`
from a protocol handler for output the generic observer cannot identify.
The generation rate uses the output tokens after the first one and the time
between first and last output, and is unavailable for a single timestamp.

Use `Record::with_trace` to opt in. `Capture::trace` evaluates its event builder
only for a traced record. Record policy decisions, retries and conversions by
name and reason, without payloads. `fail_at` takes the failure stage and kind.
Traces retain up to 256 entries and count omissions.

## Background writing

The writer batches ready records. Its frame budget is shared by open captures
and the queue. Each direction also has a per-segment limit. The forwarded data
and metering remain independent of log capacity. When the byte budget runs
out, a body becomes partial. If the record queue fills, progress writes are
deferred. Streams that actually publish progress reserve space for their end
records, together occupying at most half of the queue. Other final records may
be dropped. A failed media upload leaves the affected batch's media bodies
partial and the writer saves its other data without reuploading media.
Check `LogWriter::stats()` for queue
depth, reserved bytes, partial bodies, deferrals, drops and write failures.
Drop all senders and await the task to drain before shutdown.

WebSocket progress is persisted at completed turn boundaries when no
overlapping turn remains open. Large event streams can flush at complete
events. Replies with configured secrets or incomplete tool arguments stay
together for redaction. A final write follows EOF, failure, cancellation
or close. Capture skips encoded HTTP payloads and Realtime secret creation
bodies. A bare socket EOF or an abnormal close marks the connection failed.

## Redaction

`Redactor` replaces values by the name of their field:

- headers and URL parameters such as `Authorization`, `Cookie` or `key`
- JSON fields such as `api_key` or `client_secret`, also in tool arguments and
  other strings that contain JSON
- the secrets passed to `Redactor::new`, wherever they occur in text, names or
  percent-encoded URLs

Pass the caller's key and the upstream credential to `Redactor::new`. Secrets
that users write into prompts are not detected. Media is never searched, and
every multipart part with a file name counts as media, including text and JSONL
files. Token lists of log probabilities can hold the pieces of a secret.
`Redacted` marks text that went through a redactor.

Content that cannot be parsed cannot be redacted by field, so it is not stored:

| Content | Result |
| --- | --- |
| Invalid or incomplete JSON, multipart, or an unknown type | `BodyState::Withheld`, only the size is known |
| An event that is not JSON | `Payload::Withheld` for this event |
| Tool arguments cut off by the end of a stream | `[WITHHELD]` |
| `text/*` that does not look like JSON | Stored, with known secrets removed |

## Bodies

`Encoder::encode` turns a capture into immutable blobs and returns the ID of the
root. It is CPU-bound; run it on a blocking thread, not on the forwarding path.

- Request parameters stay in the template of the document.
- Messages, tools and output items become one blob each. Lists of items are
  grouped into pages, so a growing conversation adds only its last pages.
- Prompts and strings of 256 bytes or more are stored as text. Text is cut by
  FastCDC at 2/8/32 KiB, hashed, then compressed if that makes it smaller.
- Base64 media, multipart files and binary messages are stored as raw bytes with
  their MIME type. External URLs are kept as they are and never fetched.
- The deltas of a stream are joined per output and response. They share chunks with a later
  request that repeats the answer. The events keep their boundaries and times.

Extracted positions are null in the template and listed next to it as typed
paths. No key or value in user content is interpreted as a reference.

Blob IDs are keyed with the `Scope` of the record: the API key, else the user,
else the record itself. Equal content in two scopes has unrelated IDs. The key is
derived from the scope name, so IDs are not a secret and not an authorization.

`decode` rebuilds the body from decompressed blobs. The JSON is equivalent to the
redacted original, including unknown fields. Key order, whitespace, SSE comments
and numbers beyond 64-bit precision are not kept. If redaction changed a joined
stream, the first delta carries the whole text. `Body::media` lists all media;
it is written back into the JSON if its bytes were supplied.
