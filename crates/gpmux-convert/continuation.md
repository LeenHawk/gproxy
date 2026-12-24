# Continuation and WebSocket compatibility

This note separates current behavior from proposed work. The gateway only controls what it stores and sends. A provider decides whether a signature or a cached response is still valid.

## Who holds the next turn

| Client reference | Owner | Continuation |
| --- | --- | --- |
| Upstream Responses ID, conversation or item | Native upstream | The engine checks caller ownership and pins the credential. An upstream item reference alone cannot reconstruct history for a different protocol. |
| Gateway Responses ID from a converted call | Caller-scoped [history](../gpmux/src/engine/execution/history.rs) | Expand the input and the finished output in order. Reject the turn if an ancestor has expired. Replay material is separate and scoped to the original provider, credential, model and dialect. |
| Unsaved turn on the HTTP bridge | Current socket | Keep the chain in memory. A later request cannot persist an unsaved ancestor. Eviction or disconnect requires the client to supply the complete input again. |
| Gateway Interaction ID | [Interaction store](../gpmux/src/engine/execution/interaction.rs) | Supply `previous_interaction_id` to expand a completed turn. The previous model is used when omitted. A stored turn includes its own input history. |
| Gateway Conversation ID | [Conversation store](../gpmux/src/engine/execution/conversation.rs) | The gateway prepends saved items before routing and appends the new items when the response finishes. |
| Chat history | Client | Return the assistant's ordered `reasoning_details` together with the tool calls. Plain reasoning text alone does not preserve a signature. |

The Responses history lifetime is bounded by the earliest required record. Saving a new turn does not extend its parents. The engine commits successful history before releasing the terminal event. Clients should wait for that event before referencing the ID.

## Gateway storage and background execution

[Records](../gpmux/src/engine/execution/records.rs) isolates callers in the shared cache. Expiry uses `resource_ttl`. Large records use 512 KiB parts and a versioned head. Losing cache state also loses the ability to retrieve or continue those records.

- Converted Interactions default to storage. `store: false` disables retrieval and continuation. GET can replay a stored foreground result as events. A streaming background job preserves the original event order and IDs. Deleting a turn leaves independent copies in later turns. A signature is restored only for the issuing provider, credential, operation and model. Reasoning without a portable representation cannot be reconstructed.
- If no allowed upstream supports creating a Conversation, the gateway can create one locally. Use the Conversation and item operations for retrieval, metadata updates, listing, adding and deleting items. A Responses request can specify a conversation or a previous response ID. A concurrent item edit conflicts with an in-flight turn and may leave a billable upstream cost. Explicit conversation membership saves its items even when standalone response storage is disabled.
- Converted HTTP Responses and Interactions support `background: true` with storage enabled. Use a regular GET to check status, cancel active work or delete a finished resource. [Cancellation](../gpmux/src/engine/execution/background.rs) competes with publication of the result. A cancellation stops gateway consumption. The provider may already have incurred cost. An upstream-native background request cannot update a gateway-owned conversation.
- Native Responses and Interaction IDs remain bound to their original credentials. Gateway-managed requests use the caller's policy and ownership checks. Local reads and edits dispatch no upstream work.

## Resuming a background stream

Set both `background` and `stream` to `true` in the creation request. The first event contains the gateway ID. Save that ID and the cursor of the last event your application processed. Reconnect under the same caller identity with a GET. The cursor is exclusive. For example, a cursor of 42 resumes at event 43.

| Client | Save from each event | Example reconnect |
| --- | --- | --- |
| Responses | `sequence_number` | `GET /v1/responses/{id}?stream=true&starting_after=42` |
| Interactions | `event_id` | `GET /v1beta/interactions/{id}?stream=true&last_event_id=42` |

The gateway also accepts the SSE `Last-Event-ID` header when the query omits the cursor. With neither cursor, the reader starts at the beginning. The reader catches up and then follows live events. A completed stream can be replayed until it expires or is deleted. The provider receives no additional generation request. A Responses request originally made without streaming has no stream to resume.

The [event journal](../gpmux/src/engine/execution/background/journal.rs) publishes short batches in the caller's cache before readers see them. The creation event is available immediately after admission. Later batches flush at 32 KiB or about 30 ms. The journal limits the accumulated size of converted event payloads to three times `document_limit`. Slow or disconnected readers do not hold the provider connection open. The original generation deadline still applies.

A running worker refreshes its heartbeat at least every five seconds under normal operation. After 15 seconds without progress or a heartbeat, a reader can mark the job failed. If the worker had already committed history, the reader uses the completed resource. Otherwise clients can replay the saved events through the failure and retrieve partial output. Events still buffered at the moment of interruption may be lost. The gateway never resubmits interrupted work. This requires a cache that survives the worker, such as shared Redis. A process-local memory cache disappears with the process.

## Signed content

The [Chat stream encoder](src/generation/stream/encode/chat.rs) sends the visible reasoning incrementally. For Claude and Gemini, a reasoning block's text fragments and final signature carry a common detail ID and index. Accumulate fragments within each choice. Preserve text exactly, including whitespace. A Gemini function-call signature instead follows the tool's call ID. It is independent of a text signature and of the ordinal position of the tool result.

For example, a Claude block with two text fragments and one signature produces three fragments of the same Chat detail. The [Chat request decoder](src/generation/request/chat/decode.rs) rejoins them by ID. If the client discards the extension or sends only a summary, there is no reliable way to recover the signed text. A format tag supplied in Chat identifies the format only. It cannot establish issuer identity or grant access to a stored record.

For Responses, [replay](src/generation/response/replay.rs) keeps the original signed material behind the gateway response ID when allowed. Switching providers can preserve ordinary history while losing replay capability. Foreign web search results cannot supply Claude's original encrypted reference. Do not manufacture a signature or expose hidden text in an unencrypted wrapper.

## Responses WebSockets

[Connection setup](../gpmux/src/engine/execution/session.rs) prefers a native Responses socket. If model selection waits for the first `response.create`, a gateway-owned previous ID takes the HTTP bridge. If the handshake already selected a native connection, a later gateway ID cannot move the connection to a different upstream.

The [HTTP bridge](../gpmux/src/engine/execution/bridge.rs) supports generation, connection-local warm-up, continuation and interruption with partial items discarded. One HTTP exchange drives an active response. The current queue serializes all streams on the connection. It echoes `stream_id` but does not provide concurrent execution across IDs. A warm-up cannot reference native conversations or items. Unsaved turns carrying such references cannot be continued from the bridge's local history.

An [HTTP request on a Responses socket](../gpmux/src/engine/execution/responses_socket.rs) opens one upstream connection for one generation. The transport sends `response.create` and projects each server message into SSE. The engine meters the native events. A [Responses client](src/responses_socket.rs) receives the native events or the final response object. Other generation clients use the usual Responses decoder.

[Realtime and Live](src/duplex) use separate duplex sessions with their own audio buffers and interruption handling.

### Recommended next changes

1. Select the continuation owner before opening an upstream socket when the first turn can carry a gateway ID. Preserve native handshake behavior where a host requires early upstream acceptance.
2. Give each `stream_id` a FIFO queue and one active turn. Let independent streams progress concurrently. Use `previous_response_id` for lineage, including cross-stream forks. Bound total buffered bytes and active turns per socket. Bind interrupts, cancellation and settlement to the correct response.
3. Keep `response.steer`, `response.inject` and `content_part_buffer.*` native until the bridge can offer the corresponding semantics. An accepted steer may still be pending and can produce a successor response. An injection targets a waiting agent of an active response. Starting a new HTTP request cannot acknowledge either action on behalf of that response.

References: [WebSocket mode](https://developers.openai.com/api/docs/guides/websocket-mode), [conversation state](https://developers.openai.com/api/docs/guides/conversation-state), [steering](https://developers.openai.com/api/docs/guides/steering), [native event types](../gpmux-protocol/src/wire/openai/responses/websocket.rs), [multi-agent injection](../gpmux-protocol/src/wire/openai/responses/multi_agent.rs).
