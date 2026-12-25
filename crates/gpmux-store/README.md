# gpmux-store

Durable storage for gpmux on SQLite or PostgreSQL. It holds the configuration,
encrypted upstream credentials, exchange logs and the state of the
[OAuth authorization server](../gpmux-oauth/README.md).

```rust
use gpmux_oauth::Issuer;
use gpmux_store::{Result, Store};

async fn open() -> Result<Store> {
    let store = Store::connect("sqlite://gpmux.db?mode=rwc").await?;
    store.sync_schema().await?;
    Ok(store)
}

fn issuer(store: &Store) -> Result<Issuer<Store>, gpmux_oauth::ConfigError> {
    Issuer::new(
        "https://gateway.example/v1",
        "https://gateway.example/console/device",
        store.clone(),
    )
}
```

Connect once and clone the `Store` to share its connection pool. Accepted
URLs are `sqlite:`, `postgres:` and `postgresql:`. SQLite uses a single
connection in WAL mode and creates a missing file only with `mode=rwc`.
`sqlite::memory:` keeps its data until the last clone is dropped.

`connect` never changes the schema. `sync_schema` adds what is missing from the
entities with SeaORM and may run in every instance at startup. It never changes
or drops existing columns. All tables start with `gpmux_`.

## Configuration

The configuration is one JSON document defined by the host. Its revision
increases by one with every save, in the same statement.

```rust
# use gpmux_store::{Error, Result, Store};
use serde_json::{Value, json};

async fn set_title(store: &Store) -> Result<i64> {
    let (revision, mut config) = match store.load_config::<Value>().await? {
        Some(snapshot) => (snapshot.revision, snapshot.value),
        None => (0, json!({})),
    };
    config["title"] = json!("Gateway");
    store.save_config(revision, &config).await
}
```

On `Error::Conflict`, load the latest document and reapply the change.
The document is stored as supplied. Keep secrets out of it or encrypt them.

Native hosts can use [ConfigSync](../gpmux/src/config_sync.rs) with the same
store and cache they use for requests. Call `save` to commit the new revision
and publish a hint. Each instance runs its own `watch(interval)` loop. Pass the
last successfully applied revision to `next`, starting at zero. Compile the
returned snapshot before replacing the local one. The watcher uses
`config_after` on subscription, notifications and timeouts, so a lost hint
only delays the update. Direct calls to `save_config` do not publish hints.

For a single process, share a MemoryCache and use SQLite or PostgreSQL.
For replicas, use the same PostgreSQL schema, Redis database and namespace,
issuer URL, signing and encryption keys, and shared media storage. Enable the
`redis` feature of `gpmux`. Configuration notifications never carry secrets.

## Upstream credentials

The host encrypts credentials before calling `insert_credential` and refers to
their IDs in configuration. Use the returned version for subsequent writes.
Deleting a credential erases the ciphertext and retains its last version.
Recreating the same ID advances that version, so a refresh already in flight
cannot overwrite the new credential.

Take a [cache lease](../gpmux-cache/README.md) per credential before refreshing,
then read the current version. Pass that version to `update_credential`. On
`Error::Conflict`, discard the stale result and reload. Credential updates do
not change the configuration revision.

## OAuth

`Store` implements `gpmux_oauth::Store`. A database belongs to one issuer; use
another database or PostgreSQL schema for a second one.

| Task | Call |
| --- | --- |
| Allow or block a user | `set_user_enabled` |
| List clients | `clients` |
| Add or change a client | `add_client`, `update_client` |
| Import clients of a host file once | `seed_clients` |
| Allow or block a client | `set_client_enabled` |
| Configure workload federation | `trust`, `distrust` |
| Revoke a grant | `gpmux_oauth::Store::revoke` |
| Revoke every grant of a client | `revoke_client`, `delete_client` |
| Delete expired state | `prune_oauth` |

Users have to be registered with `set_user_enabled(id, true)` before they can
authorize a client; unknown users are refused. Blocking a user or client, or
reducing the scopes or resources of a client, affects existing access tokens on
their next use. Blocking is reversible, revoking a grant is not.

Approval, polling, token rotation and assertion replay checks are atomic across
instances that share a database. Call `prune_oauth` periodically with the same
clock as the issuer. It keeps spent codes and refresh tokens as long as
their grant is in use, so that replays are still detected.

## Exchange logs

`LogStore` keeps the records and bodies of
[gpmux-observability](../gpmux-observability/README.md). Metadata, manifests and
text are in the database. Media is in the object store passed to
`LogStore::new`, below `logs/`. That store must not be publicly readable.

```rust
use gpmux_observability::{BodyCapture, Encoder, Record, Redactor};
use gpmux_store::{LogStore, LogWrite, Result};

async fn write(
    logs: &LogStore,
    record: &Record,
    captures: &[BodyCapture],
    redactor: Redactor,
    now_ms: i64,
) -> Result<()> {
    // CPU-bound: hosts run this part on a blocking thread.
    let encoder = Encoder::new(&record.scope(), redactor);
    let bodies: Vec<_> = captures.iter().map(|body| encoder.encode(body)).collect();
    let write = LogWrite {
        record,
        links: &[],
        bodies: &bodies,
    };
    logs.save(write, now_ms).await
}
```

Call these methods from a background task, never while forwarding. On SQLite, give
`LogStore` a `Store` from its own `connect` call, because one `Store` has a single
connection and cleanup would block requests that use it.

| Task | Call |
| --- | --- |
| Save a record, its links and bodies | `save` |
| List metadata | `records` |
| Read metadata, body states and links | `record` |
| Rebuild one body | `body` |
| Read one media item | `media` |
| Delete a record | `delete_record` |
| Drop old bodies, keep metadata | `prune_bodies` |
| Delete old records | `prune_records` |
| Delete unreferenced blobs | `collect_blobs` |
| Delete unreferenced objects | `delete_objects` |

`save` is one transaction and may be repeated. Reusing an ID with a different owner, side, connection or start time, or
writing a start after completion, returns `Error::Conflict`. A link may name a
record that is saved later or never. Time-based pruning only removes completed
exchanges. Abandoned exchanges can be removed under the optional host lifetime policy.

Reads take a `LogAccess`. Use `LogAccess::from(&identity)` for a verified caller.
`User` only covers personal activity. `Member` requires both IDs. `Key` and
`Grant` each cover their own downstream records. Upstream records and links
are for `Admin`. A record outside the access is
reported as missing. Media is addressed by record and blob ID and has to belong
to a body of that record; object names are never accepted or returned.

Deleting or pruning only removes references. Run `collect_blobs` and
`delete_objects` periodically afterwards, from any instance. A blob is deleted
when no body refers to it. `collect_blobs` changes only the database;
`delete_objects` performs the object store requests and also removes uploads
that were not committed within an hour. Use the same clock as for `save`. Do not
expire objects below `logs/` with bucket rules, because old objects may still be
in use.


## Usage, querying and retention

`Store::save_usage` persists a final `UsageRecord` and its downstream links
atomically. Use a stable ID per upstream call or WebSocket unit. Repeating the
same record returns false and may attach more downstream IDs. A conflicting
record is rejected. The usage tables have no foreign keys to exchange logs.
`Store::usage` is a trusted host API. Scope queries to the authenticated user
or key before exposing the results. Its time window uses the end time.

For asynchronous delivery, `gpmux::engine::UsageWriter` uses a separate queue.
Pass `http` to the HTTP metering adapter or `socket` to the socket adapter.
The host binds the report to its stable identity. Failed submissions and
failed saves return the original record to the supplied recovery callback.
Use the awaited store method when the caller needs confirmation of persistence.

`LogQuery` filters by time, model, provider, credential, operation, outcome,
HTTP status, duration, owner and connection. It uses start time for its window.
Each segmented body is read in sequence. A missing segment makes it partial.
When adding the filter columns to existing records, call `index_records()`
once after `sync_schema()` to backfill them.

`storage_stats` reports logical wire bytes, unique data before compression,
compressed database storage and media bytes. Manifest overhead and base64
decoding also affect these sizes. The budget excludes indexes and files waiting
for deletion. Unmeasured older objects are counted separately.

`LogStore::maintain` runs one pass with independent limits for log age,
payload age, physical payload bytes and usage age. All limits default to off.
Keep the `gpmux::engine::Maintenance::spawn` guard alive for automatic periodic
cleanup. Instances with a shared cache coordinate through a renewable lease.
Only set `abandoned_after_secs` above the maximum lifetime the host enforces for
an exchange, including the maximum delay of its final write.

## Accounts, upstream state and accounting

See [gpmux-billing](../gpmux-billing/README.md) for the configuration and
execution sequence. Use the identity module to bind a session, gateway key
or OAuth grant to one account. Supply readings are per upstream credential or
shared provider account. An account ID must be namespaced by its issuer.

Use `Store::admit` and `Store::settle` for durable work. The latter projects
only the accepted revision to the usage table. Do not also send this unit to
`UsageWriter`. The ledger retains earlier observations and manual adjustments.
Its pruning policy is independent of exchange and usage retention.

Use `LedgerAccess::from(&identity)` for the caller's sales and grant
organization or operator access only after separate authorization.
`ledger_stats` uses opening time, while `ledger_postings` uses posting time.
A group report can contain the same unit in more than one group. Query the
ungrouped total independently. Amounts are separate for each currency.
