# gpmux-store

Durable storage for gpmux on SQLite or PostgreSQL. It holds the configuration,
encrypted upstream credentials and the state of the
[OAuth authorization server](../gpmux-oauth/README.md).

```rust
use gpmux_oauth::Issuer;
use gpmux_store::{Result, Store};

async fn open() -> Result<Store> {
    let store = Store::connect("sqlite://gpmux.db?mode=rwc").await?;
    store.migrate().await?;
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

`connect` never changes the schema. `migrate` creates or upgrades it and may run
in every instance at startup. All tables start with `gpmux_`.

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
| Add or change a client | `save_client` |
| Allow or block a client | `set_client_enabled` |
| Configure workload federation | `trust`, `distrust` |
| Revoke a grant | `gpmux_oauth::Store::revoke` |
| Delete expired state | `prune_oauth` |

Users have to be registered with `set_user_enabled(id, true)` before they can
authorize a client; unknown users are refused. Blocking a user or client, or
reducing the scopes or resources of a client, affects existing access tokens on
their next use. Blocking is reversible, revoking a grant is not.

Approval, polling, token rotation and assertion replay checks are atomic across
instances that share a database. Call `prune_oauth` periodically with the same
clock as the issuer. It keeps spent codes and refresh tokens as long as
their grant is in use, so that replays are still detected.
