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
   secrets. Share the runtime in an `Arc`.
5. Call `runtime.session(entrance)` with the gateway key, verified interactive
   account or OAuth token and issuer. The OAuth callback translates the
   verified consent and actor into the operation ceiling. The host supplies
   enforced maxima for strict usage and amount budgets with `with_bounds`.
   Use the current runtime for new requests and retire obsolete sessions
   when access policies change.

## Request boundary

The [HTTP and WebSocket API](../gpmux-axum/README.md) maps public paths to
these operations for both hosts. Use `gpmux_axum::Api::configured` for gateway
keys or `Api::standard` with a host authenticator.

Transport handlers provide the operation, public product and **all** native
resource IDs in `Route`, verified against the path, headers and request.
The engine buffers bounded JSON that needs model or file checks, including
streamed request bodies. It rejects encodings it cannot inspect. Native
multipart uploads can remain one-shot streams. A channel that accepts uploads must use the selected
target for the model and must never trust credentials supplied by the caller.

HTTP and WebSocket handshakes share candidate selection. Permission,
ownership and availability precede scheduling. A selected HTTP exchange
runs request rewrites, authorizes the effective target and obtains permits
and durable reservations before network I/O. Calls keep their original
quote on fallback. Every dispatch settles its own cost. The gateway never
retries after returning a response. Conversion errors terminate execution.

Chat Completions, Responses, Claude Messages and Gemini GenerateContent are
converted into each other when a target lacks the operation of the caller.
Nothing has to be registered. The [converter](../gpmux-convert/README.md) runs
after selection, and the scheduler has no input about it. The upstream's own
usage is settled, not the converted one. A conversion that fails after the
upstream answered still settles the upstream cost.

## Local operations

`Reply.target` is `Some(target)` for an upstream dispatch and `None` for work
served entirely by the gateway. A local response does not select a provider,
reserve an upstream slot or incur a sale. The authenticated identity scopes
the record lookup, including its organization and key or OAuth grant.

A request-only allow rule can authorize local work without configured
providers. If a permission or ceiling needs target facts, one configured
provider and credential must meet all conditions together. A stored upload
or file download uses its own credential for that check. A destination for
generation is authorized separately, after checking whether the source file
is still visible to this caller.

Invalid input returns `Error::InvalidRequest`. Rewrites, resource lookups and
state conflicts have their own errors. `StateError` is exported by `gpmux`.
Only a protocol mapping failure uses `Error::Conversion` or `Error::Reply`.

## Responses continuation

A native upstream resolves its own response IDs, and a request that names one
goes back to the credential that created it. Converted responses get a gateway
ID. Their input and output are kept in the cache for `resource_ttl`, and the
next request is expanded to its full input before it is sent. Non-portable file references restrict
which targets can continue that response. Its history is written before `response.completed`
is delivered. If that fails, the caller gets `response.failed` instead.
`store: false` prevents persistent storage. Continuations of connection-only
turns stay on that socket, including when the next request omits `store`.
Provider-issued conversation and item references are scoped to their owner.

An evicted or expired record makes the ID unknown to the gateway. The caller
receives `previous_response_not_found` and has to send the whole input.
Use a cache that is shared and large enough if several hosts serve the same
callers.

A Responses WebSocket chooses an upstream for each `response.create`. It uses
HTTP calls when no target has a native socket or when the gateway holds the
previous response. Every response is scheduled and settled separately. Turns
with `store: false` can be continued on the same connection. See
[Responses WebSockets](../gpmux-convert/continuation.md#responses-websockets)
for streams, interruption, steering, injection and audio buffers.

Converted replies carry upstream signatures in sealed envelopes. The caller
returns them with its history. See
[signed content](../gpmux-convert/continuation.md#signed-content).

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
- A Responses socket without a model defers selection until a
  `response.create` arrives. Its `Connection.target` is `None`, and later
  requests can name other products. A model given in the handshake applies to
  the whole connection. Each `stream_id` can hold its own upstream connection
  and occupy a slot of its credential. Both halves need to be polled.
  Reconnect belongs to the client.
- A video completion observed on a later poll is attributed to the original
  job. Configure retrieval separately, including an explicit free plan if
  polling is free. Keep historical price versions available.
- A failed database posting after delivery must not cause a second model
  invocation. Run `engine::settlement::reconcile` from a host maintenance
  task with authoritative evidence. Use `Unknown` if consumption is unclear.
  Only proof of non-dispatch permits releasing a reservation. Unresolved
  amount windows can block further use until reconciliation.

## Live configuration

Call `Store::sync_schema` first. Register users and sealed upstream credentials
in the store. The table `gpmux_sealing_keys` holds the unencrypted key for
signature envelopes. Treat database backups as secrets, and let all instances
that serve the same callers share the database. Build `config::Host` with a
shared cache and endpoint factory. The supplied `Registry` resolves a channel
and optional profile to an endpoint.
Register profiles on every replica before referring to them in a document.
Only references go into provider settings. Keep secrets out of rewrite
constants, URLs and revision notes.

Open `config::Manager` with the host and an initial `Document`. Existing
databases ignore the initial document. The empty default allows no access.
For example, the following entry in `accounting.rules.management` lets an
existing operator administer configuration from their personal sign-in.

```json
{
  "id": "publish",
  "when": {
    "scope": "personal",
    "users": { "ids": ["operator"] },
    "resources": "all",
    "actions": ["manage_configuration", "manage_providers"]
  },
  "then": { "effect": "allow" }
}
```

Use `manager.session(entrance)` for the proxy and return
`manager.sign_in(user_id)` from the interactive authenticator passed to
`gpmux_axum::Management::configured`. Each request picks the current
revision. Already sent exchanges retain their original terms. After global
execution changes a Responses socket uses the new revision for its next
request. Other sockets have to reconnect after active turns.
Organization-only rule changes retire work in that organization alone.

| Route below /admin/api | Purpose |
| --- | --- |
| GET config | Current document and revision |
| POST config/preview | Validate a revision and replacement value without saving. Reports affected sections, organizations and provider changes |
| PUT config | Publish expected_revision, value and reason |
| GET config/status | Compare the active, stored and rejected revisions |
| GET config/history?limit=50 | Authors, reasons and timestamps. Use before for pagination |
| GET config/history/{revision} | Historical document |
| POST config/rollback | Publish source_revision as a new revision with expected_revision and reason. Restores the entire document including delegated rules |
| POST config/refresh | Retry loading the stored version on this host |
| GET account/offers | Price plans, strategies and rewrites offered by the platform |
| GET or PUT account/rules | Read or replace delegated sections for the selected organization |

Global configuration requires a personal session with `view_configuration`
or `manage_configuration`. Only the latter can publish. A stale write
returns 409. Fetch the latest document before merging changes. Rollback
does not reverse ledger entries, restore secrets or recreate memberships.

An organization owner or administrator also needs the relevant management
actions and platform delegations. Set `managed_by` to the selected organization.
Omitted sections are preserved. An empty list clears that editable section.
List available IDs in `offers` by organization. Use `before_sell`,
`before_strategy` and `before_rewrite` to place new selections before a
specific platform rule. Without an anchor new selections append. Priority
still decides permission conflicts. Use visibility and delegation conditions
for mandatory boundaries.

The database stores the current revision and its history atomically. Cache
notifications accelerate convergence. Each host polls as a fallback and
keeps its last usable configuration on a failed reload. Check status on
each replica. A deleted credential is unavailable until restored or replaced.
