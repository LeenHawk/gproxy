# Continuation and WebSocket compatibility

The gateway only controls what it stores and sends. A provider decides whether a signature or a cached response is still valid.

## Who holds the next turn

| Client reference | Owner | Continuation |
| --- | --- | --- |
| Upstream Responses ID, conversation or item | Native upstream | The engine checks caller ownership and pins the credential. An upstream item reference alone cannot reconstruct history for a different protocol. |
| Gateway Responses ID from a converted call | Caller-scoped [history](../gyrcora/src/engine/execution/history.rs) | Expand the input and the finished output in order. Reject the turn if an ancestor has expired. Replay material is separate and scoped to the original provider, credential, model and dialect. |
| Unsaved turn on the HTTP bridge | Current socket | Keep the chain in memory. A later request cannot persist an unsaved ancestor. Eviction or disconnect requires the client to supply the complete input again. |
| Gateway Interaction ID | [Interaction store](../gyrcora/src/engine/execution/interaction.rs) | Supply `previous_interaction_id` to expand a completed turn. The previous model is used when omitted. A stored turn includes its own input history. |
| Gateway Conversation ID | [Conversation store](../gyrcora/src/engine/execution/conversation.rs) | The gateway prepends saved items before routing and appends the new items when the response finishes. |
| Chat, Claude and Gemini history, or Responses input sent in full | Client | Return reasoning items, signatures and tool calls unchanged. In Chat this includes the ordered `reasoning_details`. Plain reasoning text alone does not preserve a signature. See [signed content](#signed-content). |

The Responses history lifetime is bounded by the earliest required record. Saving a new turn does not extend its parents. The engine commits successful history before releasing the terminal event. Clients should wait for that event before referencing the ID.

## Gateway storage and background execution

[Records](../gyrcora/src/engine/execution/records.rs) isolates callers in the shared cache. Expiry uses `resource_ttl`. Large records use 512 KiB parts and a versioned head. Losing cache state also loses the ability to retrieve or continue those records.

- Converted Interactions default to storage. `store: false` disables retrieval and continuation. GET can replay a stored foreground result as events. A streaming background job preserves the original event order and IDs. Deleting a turn leaves independent copies in later turns. A signature is restored only for the issuing provider, credential, operation and model. Reasoning without a portable representation cannot be reconstructed.
- If no allowed upstream supports creating a Conversation, the gateway can create one locally. Use the Conversation and item operations for retrieval, metadata updates, listing, adding and deleting items. A Responses request can specify a conversation or a previous response ID. A concurrent item edit conflicts with an in-flight turn and may leave a billable upstream cost. Explicit conversation membership saves its items even when standalone response storage is disabled.
- Converted HTTP Responses and Interactions support `background: true` with storage enabled. Use a regular GET to check status, cancel active work or delete a finished resource. [Cancellation](../gyrcora/src/engine/execution/background.rs) competes with publication of the result. A cancellation stops gateway consumption. The provider may already have incurred cost. An upstream-native background request cannot update a gateway-owned conversation.
- Native Responses and Interaction IDs remain bound to their original credentials. Gateway-managed requests use the caller's policy and ownership checks. Local reads and edits dispatch no upstream work.

## Resuming a background stream

Set both `background` and `stream` to `true` in the creation request. The first event contains the gateway ID. Save that ID and the cursor of the last event your application processed. Reconnect under the same caller identity with a GET. The cursor is exclusive. For example, a cursor of 42 resumes at event 43.

| Client | Save from each event | Example reconnect |
| --- | --- | --- |
| Responses | `sequence_number` | `GET /v1/responses/{id}?stream=true&starting_after=42` |
| Interactions | `event_id` | `GET /v1beta/interactions/{id}?stream=true&last_event_id=42` |

The gateway also accepts the SSE `Last-Event-ID` header when the query omits the cursor. With neither cursor, the reader starts at the beginning. The reader catches up and then follows live events. A completed stream can be replayed until it expires or is deleted. The provider receives no additional generation request. A Responses request originally made without streaming has no stream to resume.

The [event journal](../gyrcora/src/engine/execution/background/journal.rs) publishes short batches in the caller's cache before readers see them. The creation event is available immediately after admission. Later batches flush at 32 KiB or about 30 ms. The journal limits the accumulated size of converted event payloads to three times `document_limit`. Slow or disconnected readers do not hold the provider connection open. The original generation deadline still applies.

A running worker refreshes its heartbeat at least every five seconds under normal operation. After 15 seconds without progress or a heartbeat, a reader can mark the job failed. If the worker had already committed history, the reader uses the completed resource. Otherwise clients can replay the saved events through the failure and retrieve partial output. Events still buffered at the moment of interruption may be lost. The gateway never resubmits interrupted work. This requires a cache that survives the worker, such as shared Redis. A process-local memory cache disappears with the process.

## Signed content

The [Chat stream encoder](src/generation/stream/encode/chat.rs) sends the visible reasoning incrementally. For Claude and Gemini, a reasoning block's text fragments and final signature carry a common detail ID and index. Accumulate fragments within each choice. Preserve text exactly, including whitespace. A Gemini function-call signature instead follows the tool's call ID. It is independent of a text signature and of the ordinal position of the tool result.

For example, a Claude block with two text fragments and one signature produces three fragments of the same Chat detail. The [Chat request decoder](src/generation/request/chat/decode.rs) rejoins them by ID. If the client discards the extension or sends only a summary, there is no reliable way to recover the signed text. A format tag supplied in Chat identifies the format only. It cannot establish issuer identity or grant access to a stored record.

Converted generation replies carry upstream signatures in an [envelope](../gyrcora/src/engine/execution/vault.rs) sealed by the gateway with AES-256-GCM. It takes the place of the client protocol's own signature. Claude and Responses clients receive a separate reasoning item for a signed tool call or text. An envelope opens for the same caller, credential, upstream model and operation, and only next to the content it was issued for. A different API key or OAuth grant counts as another caller. After any such change the signature is dropped and the remaining history continues without it. If a rewrite changes the model after an envelope was opened, the request is refused. Native passthrough does not open envelopes and sends them to the provider as they are.

For stored Responses, [replay](src/generation/response/replay.rs) also keeps the signed material behind the gateway response ID. An HTTP client that sends `store: false` has to list `reasoning.encrypted_content` in `include` and return the output items in its next input. Without that value the signature is lost. The request trace records a loss whenever the client protocol has no place for a signature, for example after the final text of a Claude answer. Search results from other providers are left out for Claude because it only accepts results that it encrypted itself.

The [sealing key](../gyrcora-store/src/sealing.rs) is created on first use and stored unencrypted in the database table `gyrcora_sealing_keys`. Protect the database and its backups accordingly. Instances that share the database use the same key and can open each other's envelopes. If the row is lost, existing envelopes can no longer be opened.

## Responses WebSockets

[Each `stream_id`](../gyrcora/src/engine/execution/session/socket.rs) runs independently. Requests without one form a stream of their own. Events of one stream are handled in order while other streams progress concurrently. The number of streams and the size of waiting input are limited per connection.

A model given in the handshake applies to every stream, and a request for another model is refused. Without it each `response.create` names its model. The gateway [chooses the upstream](../gyrcora/src/engine/execution/session/socket/lane.rs) for each request, so consecutive turns can use different providers and protocols. The holder of `previous_response_id` comes first. A native Responses socket is preferred for other requests, and targets without one use the HTTP bridge. A stream has to finish its running response before it can move to another upstream.

A turn can continue a finished response from another stream if its owner still has it. Turns with `store: false` end with the client connection. On a native socket they also depend on the upstream connection of their stream. A control event that names a response only reaches the stream that runs it. A lost upstream connection ends the responses of that stream alone. Each response is admitted, metered and settled separately, including interrupted ones.

The [HTTP bridge](../gyrcora/src/engine/execution/bridge.rs) supports generation, warm-up with `generate: false`, continuation and the control events below. A warm-up cannot reference conversations or items. A turn in a conversation is continued by the conversation ID.

- `response.interrupt` cancels the running HTTP call and discards partial items. Finished items remain and the response ends as incomplete.
- `response.steer` cuts the response off in the same way and starts a successor with the new input. If finished tool calls still need results, the successor waits until the client injects them.
- `response.inject` adds input to a running response. The bridge holds the input until the current HTTP call ends and sends it in another call. The client sees one response. A tool result has to match an outstanding call of that response.
- `content_part_buffer.*` collects audio that a later `response.create` on the same stream can reference in a user message. A reference uses the buffer up. Input for steer and inject cannot reference a buffer.

Every HTTP call is scheduled, reserved and settled on its own, so one response can incur several upstream costs and sales.

An [HTTP request on a Responses socket](../gyrcora/src/engine/execution/responses_socket.rs) opens one upstream connection for one generation. The transport sends `response.create` and projects each server message into SSE. The engine meters the native events. A [Responses client](src/responses_socket.rs) receives the native events or the final response object. Other generation clients use the usual Responses decoder.

[Realtime and Live](src/duplex) use separate duplex sessions with their own audio buffers and interruption handling.

References: [WebSocket mode](https://developers.openai.com/api/docs/guides/websocket-mode), [conversation state](https://developers.openai.com/api/docs/guides/conversation-state), [steering](https://developers.openai.com/api/docs/guides/steering), [native event types](../gyrcora-protocol/src/wire/openai/responses/websocket.rs), [multi-agent injection](../gyrcora-protocol/src/wire/openai/responses/multi_agent.rs).
