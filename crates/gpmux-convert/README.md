# Protocol conversion

![Conversion and native traffic](ir.svg)

A [Converter](src/lib.rs) turns a request of one operation into a request of another, and the response back. The engine uses it when a target does not support the operation the client called. Native operations bypass conversion. See [operations and limits](operations.md) for the supported directions.

`Converter::select` checks native support and then picks an upstream operation. The engine calls `Converter::fallback` directly after the native check so it can exclude sockets on HTTP-only endpoints. Selection reads the operation list and transport availability without decoding the request. The [scheduler](../gpmux-scheduler/src/lib.rs) sees no conversion, path or loss.

For HTTP inputs, `Converter::convert` runs once per attempt after target selection. The engine supplies a `Context`.

- `turn()` returns the [state](src/state.rs) of this attempt, including the upstream model, size limit, replay material and the list of applied mappings.
- `exchange()` makes an additional upstream call under the same target, deadline and call budget. Each call incurs its own cost. A `Step::Part` also contributes usage to the caller’s single response. A `Step::Lookup` only supplies data for another call.

The result is the upstream request and a `Reply`. `Reply::translate` converts the response, including error bodies and streams. It owns everything it needs, so a stream outlives the call that started it.

The [request mappings](src/generation/request), [complete replies](src/generation/response) and [event streams](src/generation/stream) share the generation IR. A Claude target requires a token limit. When the input omits it the converter uses 32768.

A field without an equivalent is mapped, merged or dropped by the code of that conversion. There is no setting for it. [Applied](src/mapping.rs) records what was done, and the engine writes it to the request trace. A `ConversionError` ends the request. It never leads to another target.

## Multiple candidates

Chat `n` and Gemini `generationConfig.candidateCount` remain native when the target supports them. For a single-answer target the converter prepares one request and the engine sends it once per candidate on the selected credential. The entire count must fit the remaining `max_exchanges` budget. Native passthrough never enters this logic.

The engine reserves one sale, then [dispatches candidates concurrently](../gpmux/src/engine/execution/run/candidates.rs). The window uses the selected credential's available local `slots`, or four candidates when `slots` is unset. Shared concurrency permits still apply. A busy slot can wait within the original deadline. A rate or quota refusal ends the group.

[The aggregate](src/generation/stream/fanout.rs) assigns indices before dispatch. Streamed content is forwarded as each candidate produces it. Buffered answers are returned in index order. The client sees one response ID, distinct tool IDs and one final usage report. Each dispatch incurs its own input tokens and cost, and retains its permit while the body is read. The client sale counts one request.

Cancellation drops pending sends and active response bodies. On a failure the group stops without replaying earlier work. Already dispatched calls can incur cost even if another candidate fails.

## Continuation

See [continuation and WebSocket compatibility](continuation.md) for replay requirements and remaining limits.

The converter receives self-contained requests. The engine resolves `previous_response_id` beforehand and commits the finished turn before the client sees the final event. `state::response_id` creates the IDs that mark a response as kept by the gateway.

Upstream signatures travel with the client in a [sealed envelope](src/generation/signatures/mod.rs) that the engine encrypts through the `Vault` in [state](src/state.rs). For stored Responses they are also kept in `Replay` under the ID of the client's item. Both return only to the credential, model and operation they came from. See [signed content](continuation.md#signed-content) for the conditions.

## Streams

[codec](src/codec.rs) splits SSE and NDJSON bodies into records with a size limit. The engine uses the same reader for its own stream edits.
