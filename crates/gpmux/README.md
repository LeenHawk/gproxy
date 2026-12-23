# gpmux execution

The native [execution runtime](src/engine/execution.rs) implements the
[Gateway](src/api.rs) interface through an authenticated session. Build one
runtime per configuration revision. Keep the client pool, store, shared cache
and log writer across revisions.

1. Open the store, sync the schema, register users and upstream credentials.
   Compile [accounting](../gpmux-billing/README.md) for this revision.
2. Build a [router](src/engine/routing.rs) from provider instances, native
   model mappings and global credential IDs. A product is available only
   through its explicit mapping. Use `Router::reload` to retain local load
   measurements when replacing a runtime.
3. Map each provider ID to an `Arc<dyn Endpoint>`. Use `http_endpoint()`
   or `endpoint()` on the corresponding pooled upstream, or the constructors
   in `execution::endpoint` for a host-supplied client. Channel preparation
   must be synchronous and free of external side effects. The channel owns
   provider-specific authentication, URL construction and multipart fields.
4. Build `execution::Config` with the default scheduling policy, named policies
   and compiled rewrite collection. Supply these to `Runtime::new`. Optional
   logging takes a writer, capture switches and a redactor with the relevant
   secrets. Register a conversion adapter if the host implements additional
   paths. Share the runtime in an `Arc`.
5. Call `runtime.session(entrance)` with the gateway key, verified interactive
   account or OAuth token and issuer. The OAuth callback translates the
   verified consent and actor into the operation ceiling. The host supplies
   enforced maxima for strict usage and amount budgets with `with_bounds`.
   Use the current runtime for new requests and retire obsolete sessions
   when access policies change.

## Request boundary

Transport handlers provide the operation, public product and **all** native
resource IDs in `Route`, verified against the path, headers and request.
Managed resources remain the host's responsibility. Pass JSON as a complete
body for model aliasing and body edits. One-shot streams stay opaque and
cannot be replayed. A channel that accepts uploads must use the selected
target for the model and must never trust credentials supplied by the caller.

HTTP and WebSocket handshakes share candidate selection. Permission,
ownership and availability precede scheduling. A selected HTTP exchange
runs request rewrites, authorizes the effective target and obtains permits
and durable reservations before network I/O. Calls keep their original
quote on fallback. Every dispatch settles its own cost. The gateway never
retries after returning a response. Conversion errors terminate execution.

For a conversion, return an assessment without consuming the source. Use
`Steps::exchange` for bounded prerequisites, then return a native request
and its reverse mapping. Only completed prerequisites publish captured
rewrite values. All steps share the attempt's destination, deadline and
physical exchange budget. A retry starts with a fresh attempt.

## Long-lived work

- The default deadline to obtain a response is 120 seconds. Each subsequent
  stream read has a separate 120-second idle timeout. Default limits are
  three attempts, sixteen physical exchanges, 4 MiB per event and 32 MiB per
  document. These are configurable. Oversized meter input can produce
  incomplete evidence. Oversized documents required for edits or ownership
  fail the request.
- Resource bindings are scoped to the user, current organization and entrance.
  They live in the cache for a configurable duration (one day by default).
  Eviction or expiry makes that reference unavailable. Filtered resource
  lists describe the upstream page and omit provider-wide cursors and totals.
- A Responses socket without a model defers selection until the first
  `response.create`. Its initial `Connection.target` is `None`. The first
  frame fixes the product and credential. Use a new connection to switch
  products. Both halves need to be polled. Reconnect belongs to the client.
- A video completion observed on a later poll is attributed to the original
  job. Configure retrieval separately, including an explicit free plan if
  polling is free. Keep historical price versions available.
- A failed database posting after delivery must not cause a second model
  invocation. Run `engine::settlement::reconcile` from a host maintenance
  task with authoritative evidence. Use `Unknown` if consumption is unclear.
  Only proof of non-dispatch permits releasing a reservation. Unresolved
  amount windows can block further use until reconciliation.
