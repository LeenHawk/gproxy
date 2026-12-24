# Operation coverage

Read each direction from client to upstream. The reply travels back in the client protocol. This table describes the converter and execution engine. A host still has to route the operation, register a channel and grant access to a compatible model. A model that accepts text may reject images, audio, structured output or hosted tools on the same endpoint.

## Generation and sessions

| Client | Upstream | Behavior |
| --- | --- | --- |
| Chat, Responses, Claude Messages, Gemini GenerateContent, Gemini Interactions | Any other member of this group | [Generation](src/generation) selects a request and reply codec on each side. [Interactions](src/interactions) has its own step and event formats. Whole and streamed answers can be collected or synthesized. |
| HTTP generation | [Responses WebSocket](../gpmux/src/engine/execution/responses_socket.rs) | One socket per upstream request. A Responses client retains native IDs and items. |
| Responses WebSocket | [HTTP generation](../gpmux/src/engine/execution/bridge.rs) | Each response is a separate HTTP exchange. See [continuation](continuation.md) for ordering, warm-up and replay. |
| OpenAI Realtime ↔ Gemini Live | [Duplex bridge](src/duplex) | Both directions support setup, text, voice, interruption, function calls and results. The gateway meters native upstream events. |

Native operations take precedence. A response in an unexpected framing can be translated after the upstream accepts the request. There is no separate scheduling choice to force a streaming or non-streaming variant of the same native operation.

Native Interaction IDs are scoped to the caller and credential. The engine checks ownership for continuation, retrieval, cancellation and deletion. Converted Interactions require the input history. They cannot promise storage, background execution, agent execution or a resumable continuation token. Send explicit history and omit `store` or set it to `false`.

Gemini Live can supply its model in the first setup frame. Both socket halves must be polled. Realtime settings can be combined before the first content reaches Gemini. A local `session.updated` acknowledges the requested settings, and a later setup refusal ends the session. The reverse direction uses `gpt-4o-mini-transcribe` for input transcription when requested. That helper model needs access and pricing. [Gemini setup](src/duplex/gemini/setup.rs) and [Realtime settings](src/duplex/realtime/config.rs) describe parameter losses. Session resumption, WebRTC control, OpenAI Live and Realtime Translation remain native.

## Other HTTP operations

| Family | Supported conversions | Limits |
| --- | --- | --- |
| [Model directory](src/operations/models) | List and get between OpenAI, Claude and Gemini | The gateway filters models against the caller's access. An alias or filtered page can invalidate native cursors. Missing creation dates use the epoch. |
| [Token count](src/operations/count_tokens.rs) | Responses, Claude and Gemini in all six directions | Counts the mapped input on the selected upstream. A count alone is not billable usage. |
| [Embeddings](src/operations/embeddings.rs) | OpenAI ↔ Gemini, including batches | Text inputs, float arrays and OpenAI base64. Token IDs require the original vocabulary. Calls are grouped by dimensions and split as needed. |
| [Decisions](src/operations/decisions) | OpenAI ↔ Gemini | Answers use the original question and choice identifiers. Multimedia inputs have limited support. |
| [Compaction](src/operations/compact.rs) and [memory](src/operations/memory.rs) | OpenAI → Responses, Chat, Claude or Gemini GenerateContent | Compaction returns a readable summary. Encrypted items cannot be recovered. Memory summarizes each trace independently. |
| [Search](src/operations/web_search.rs) | OpenAI standalone search → Responses, Claude or Gemini GenerateContent | Uses hosted tools. Search instructions cannot enforce provider-specific filters such as Gemini domain restrictions. |
| [Files](src/media/files) | Upload, list, retrieve and delete between all three providers. Content download to OpenAI or Claude upstreams | Gemini cannot return the contents of a general upload. Ownership filtering can end pagination early. A reference does not copy bytes across credentials. |
| [Images](src/media/images) | OpenAI create and edit → Gemini GenerateContent | Inline results, multipart edits and mask conversion. Multiple images use separate calls. No hosted result URL or stored edit history. |
| [Video](src/media/video.rs) | OpenAI create, retrieve and download → Gemini | The gateway binds the native operation name. Download first resolves the completed job. Reference images must be inline. Listing and deletion stay native. |
| [Voices](src/media/voices.rs) | Prompt-based creation between OpenAI and Gemini | Recording consent and cloning stay native. |
| [Audio](src/audio.rs) | OpenAI speech, transcription and translation → Gemini GenerateContent | Speech requests MP3, Ogg Opus, WAV or PCM. OpenAI presets fall back to Kore. A stored voice must belong to the caller. Transcription returns JSON or text. Translation uses a model instruction. No speaker labels or timestamped subtitles. |

Moderation, reranking, conversation creation and provider-specific control operations require native support. A missing conversion removes the candidate. A failure during conversion ends the request. A multistep conversion uses the same target, deadline and exchange budget throughout. The ledger records a cost per upstream dispatch and one sale per caller request.

## Gemini resumable uploads

Set `execution.upload_base_url` to the trusted public gateway base, including any mount prefix, for example `https://gateway.example/api`. Without it, start returns a relative path. SDKs requiring an absolute URL need the setting. Forward follow-up commands with their query string and the original caller identity to the same Gemini upload operation.

The [upload handler](../gpmux/src/engine/execution/upload.rs) pins the credential at start. It accepts upload, query, cancel and finalize. The complete multipart request must fit `document_limit` (32 MiB by default). Intermediate chunks are multiples of 256 KiB. The cache must accept 512 KiB parts. Sessions expire after one hour or the configured resource lifetime, whichever is shorter.

Only finalize sends the file upstream. Concurrent finalization is refused. A completed session returns the saved result on repeated finalize. If the upstream may have accepted the file but the result is unknown, start a new session after checking the provider.
