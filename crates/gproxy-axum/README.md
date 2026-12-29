# Gateway HTTP and WebSocket API

Start a local instance with the [CLI](../cli/README.md). See the
[operator API](operator.md) for credentials and logs, and the [OAuth guide](oauth.md)
for delegated access.

The [route table](src/proxy/routes.rs) maps each public method and path to a
[native operation](../gproxy-protocol/src/operation.rs). Each operation names
its request, response and, where applicable, stream or socket event types.
The [gateway](../gproxy/src/api.rs) authorizes the call and selects a provider.
A registered path can still have no eligible provider.

## Mounting the API

The [CLI](../cli/src/lib.rs) and [desktop](../app/src/main.rs) share
[`cli::host::start`](../cli/src/host.rs). Both mount the API and management
router on one listener. The desktop window calls management over local IPC.
For a configured host with a `config::Manager` and an interactive sign-in
authenticator, the wiring is

```rust
use gproxy_axum::{Api, Management, Server};

let api = Api::configured(manager.clone());
let management = Management::configured(sign_in);
let server = Server::new(listener, api, management);
server.serve(shutdown).await?;
```

- `Api::configured(manager)` uses gateway keys and the current execution limits.
  The engine verifies the key against the store on dispatch.
- `Api::standard(auth)` uses the same paths with a host-supplied
  `Authenticate` returning a `Gateway` session, for example an OAuth session.
  It uses the default ingress limits. `Api::new(routes, auth)` still accepts
  custom routes.
- `Api::dispatch(request)` runs HTTP requests in process, including authentication.
  A WebSocket needs a real HTTP upgrade.

## Credentials and routing

Send one gateway credential. Use `Authorization: Bearer <key>`, `x-api-key`,
`x-goog-api-key` or `api-key`. The configured proxy also accepts the Gemini
`key` query parameter. Prefer headers because URLs can appear in access logs.
A missing, malformed or repeated credential, and one that is unknown, expired,
revoked or disabled, returns 401. A valid key without permission for the request
returns 403. Gateway credentials do not grant access to the management API.

The model is a configured public product. For a path model, encode the product
as one URL segment, including any slash as `%2F`. The optional
`x-gproxy-session-id` selects routing affinity. It grants no access to history.
Use the same caller identity to retrieve or continue stored resources.

| Interface | Method and path | Model and streaming |
| --- | --- | --- |
| OpenAI Chat | `POST /v1/chat/completions` | JSON `model`, optional `stream: true` |
| OpenAI Responses | `POST /v1/responses` | JSON `model`, optional `stream: true` |
| Responses WebSocket | `GET /v1/responses` with upgrade | Optional `?model=...` pins the connection. Otherwise set `model` on each `response.create` |
| Claude Messages | `POST /v1/messages` | JSON `model`, optional `stream: true` |
| Gemini generation | `POST /v1beta/models/{model}:generateContent` | Path model |
| Gemini streaming | `POST /v1beta/models/{model}:streamGenerateContent?alt=sse` | Path model, SSE |
| Gemini Interactions | `POST /v1beta/interactions` | JSON `model` or `agent`, or continue a previous interaction. Supports `stream` |

Gemini model methods and Interactions also accept the `/v1` prefix. On shared
`/v1/models` and `/v1/files` routes, the `anthropic-version` header selects
Claude. For the model directory, `x-goog-api-key` or `?key=` selects
Gemini. Otherwise the shared paths use OpenAI.

### Request examples

Replace `$BASE`, `$KEY` and `$MODEL` with a running host, a gateway key and
a public product. The examples use a simple product name without a slash.

```sh
curl -N "$BASE/v1/responses" \
  -H "Authorization: Bearer $KEY" -H "Content-Type: application/json" \
  -d "{\"model\":\"$MODEL\",\"input\":\"Hello\",\"stream\":true,\"store\":true}"

curl "$BASE/v1/messages" \
  -H "x-api-key: $KEY" -H "anthropic-version: 2023-06-01" \
  -H "Content-Type: application/json" \
  -d "{\"model\":\"$MODEL\",\"max_tokens\":64,\"messages\":[{\"role\":\"user\",\"content\":\"Hello\"}]}"

curl -N "$BASE/v1beta/models/$MODEL:streamGenerateContent?alt=sse" \
  -H "x-goog-api-key: $KEY" -H "Content-Type: application/json" \
  -d '{"contents":[{"role":"user","parts":[{"text":"Hello"}]}]}'
```

On a Responses socket, send each JSON object as a separate message. Replace
`example` with a public product and `resp_example` with the ID from stream
`a` while it is still running.

```jsonl
{"type":"response.create","stream_id":"a","model":"example","input":"Explain tides","store":true}
{"type":"response.create","stream_id":"b","model":"example","input":"Name a moon"}
{"type":"response.interrupt","stream_id":"a","response_id":"resp_example","mode":"discard_partial_items"}
```

Wait for the terminal event before continuing a stored turn with
`previous_response_id`. For an unsaved HTTP turn, request
`include: ["reasoning.encrypted_content"]` and return the original output items
to carry signed history. See [continuation](../gproxy-convert/continuation.md)
for storage, credentials, steering and injection.

### One provider

Put the name or ID of a provider in front of a path, such as
`/{provider}/v1/messages`, to use only that provider. Clients set
`https://<gateway>/{provider}` as their base URL. A public model
`{provider}/{model}` can be named `{model}` there, and the model list shows it
that way. Without a provider of that name the path is used as it stands.

### Compressed requests

A request body can be compressed with `gzip`, `deflate`, `br` or `zstd`, named in
`Content-Encoding`. Only one encoding can be applied. The size limits count the
decoded bytes.

### Other proxy routes

| Family | Methods and paths |
| --- | --- |
| Stored responses | `GET` or `DELETE /v1/responses/{id}`, `POST /v1/responses/{id}/cancel` |
| Conversations | `POST /v1/conversations`, `GET`, `POST` or `DELETE /v1/conversations/{id}`, `GET` or `POST .../{id}/items`, `GET` or `DELETE .../{id}/items/{item}` |
| Interactions | `GET` or `DELETE /v1beta/interactions/{id}`, `POST /v1beta/interactions/{id}/cancel` |
| Counts and compression | `POST /v1/responses/input_tokens`, `/v1/messages/count_tokens`, `/v1beta/models/{model}:countTokens`, `/v1/responses/compact`, `/v1/memories/trace_summarize` |
| Model directory | `GET /v1/models`, `/v1/models/{model}` and their `/v1beta` equivalents |
| Embeddings | `POST /v1/embeddings`, `/v1beta/models/{model}:embedContent`, `/v1beta/models/{model}:batchEmbedContents` |
| Other JSON operations | `POST /v1/moderations`, `/v1/rerank`, `/v1/decisions`, `/v1beta/decisions`, `/v1/search`, `/v1/alpha/search`, `/alpha/search` |
| Files | `GET` or `POST /v1/files`, `GET` or `DELETE /v1/files/{id}`, `GET /v1/files/{id}/content`. Gemini uses `/v1beta/files`, `GET /v1beta/files/{id}:download` and `POST /upload/v1beta/files` |
| Images and video | `POST /v1/images/generations`, `/v1/images/edits`, `GET` or `POST /v1/videos`, `GET` or `DELETE /v1/videos/{id}`, `GET /v1/videos/{id}/content` |
| Gemini video jobs | `POST /v1beta/models/{model}:predictLongRunning`, `GET /v1beta/operations/{id}` or `/v1beta/models/{model}/operations/{id}` |
| Audio and voices | `POST /v1/audio/speech`, `/v1/audio/transcriptions`, `/v1/audio/translations`, `/v1/audio/voices`. Gemini supports `GET` or `POST /v1beta/voices` and `GET` or `DELETE /v1beta/voices/{id}` |
| Realtime | Upgrade `/v1/realtime` or `/v1/realtime/translations`. `POST /v1/realtime/calls`, `/v1/realtime/calls/{id}/hangup`, `/v1/realtime/client_secrets`, `/v1/realtime/translations/client_secrets` |
| Live | `POST` or upgrade `/v1/live` or `/v1/live/sessions`. Upgrade `/v1/live/{id}` or `/v1/live/sessions/{id}/attach`. `POST /v1/live/sessions/{id}/hangup` |
| Gemini Live | Upgrade `/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent`. The first setup frame can select the model |

### Transport and errors

File uploads enter the gateway as streams. Other POST bodies are read up to
`execution.document_limit` within `execution.deadline_secs` for model selection.
The default limits are 500 MiB and 120 seconds. Multipart model fields and
WebRTC session JSON are read without rewriting the upload. HTTP response
bodies stream through the [wire adapter](src/wire.rs).

Provider replies keep their HTTP status and end-to-end headers. Gateway
failures use [protocol-specific JSON](src/proxy/errors.rs) after route selection.
Invalid requests return 400, missing resources 404, state conflicts 409,
oversized documents 413 and rate limits 429. An unavailable target returns
503. Invalid upstream replies return 502. After a WebSocket upgrade, errors
are delivered on the socket.

## Management

Mount [account routes](src/management.rs) and [configuration routes](src/management/configuration.rs)
with a separate interactive authenticator under `/admin/api`. Use
`GET /admin/api/providers` and `GET /admin/api/config/status` to inspect
the running configuration. `POST /admin/api/billing/stats`
reports costs.
The optional `gproxy-organization` header selects a management account.
See the [configuration](../gproxy/README.md) and [billing](../gproxy-billing/README.md)
guides for authorization requirements.
