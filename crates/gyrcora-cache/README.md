# gyrcora-cache

TTL state, atomic coordination and invalidation notifications for gyrcora. The crate knows nothing about credentials, routes or billing; callers choose keys and payloads.

| Feature | Provides |
|---|---|
| none | The `Cache` and `Subscription` traits and their types, for a host to implement |
| `memory` (default) | `MemoryCache`, shared state within one process |
| `redis` | `RedisCache`, shared state across processes. Native targets only; on wasm32 the feature adds nothing |

There is no automatic fallback between backends. When Redis fails, operations return errors.

## Single process

```rust
use gyrcora_cache::{Cache, CasOutcome, MemoryCache, Replacement};
use std::time::Duration;

let cache = MemoryCache::default();
let ttl = Duration::from_secs(3600);
let version = cache.put("route/session", b"member-a".to_vec(), ttl).await?;
let outcome = cache
    .compare_exchange(
        "route/session",
        Some(version),
        Some(Replacement { value: b"member-b".to_vec(), ttl }),
    )
    .await?;
assert!(matches!(outcome, CasOutcome::Applied(Some(_))));
```

Clones share state and notifications. Separately constructed caches are isolated, and all state is lost when the process exits.

`MemoryOptions` defaults to 100,000 keys and 256 topics. A full cache removes expired keys, then live values, then live counters, soonest to expire first. It never evicts a live permit: a cache full of permits returns `Capacity`. A counter evicted this way starts again from zero. The limits count items, not total memory. Expiry is enforced on access; `purge_expired()` reclaims keys that are no longer accessed. No background task runs.

## Redis

```rust
use gyrcora_cache::{RedisCache, RedisOptions};

let cache = RedisCache::connect("redis://127.0.0.1:6379/0", RedisOptions::new("production")).await?;
```

Clients with the same endpoint, database and namespace share state. Use a different namespace for each deployment. Keys and notification channels include the database number and the encoded namespace, because Redis Pub/Sub ignores the selected database. The key prefix is `gyrcora-cache:v1`; state written by `gproxy-cache` is not read. Clients sharing a namespace must use the same `Limits`.

A Tokio runtime with I/O and time enabled is required. Commands share one multiplexed connection; each subscription opens its own. The server must allow scripts, hashes, sorted sets, expiry, `TIME` and Pub/Sub.

- The client connects to a single endpoint. Sentinel discovery and Cluster redirection are not implemented.
- Eviction, restart or failover can lose counters and permits. Configure `noeviction` and suitable persistence. This is not a consensus lock.
- A timeout, disconnect or cancellation after dispatch leaves the result unknown. Failed mutations are not retried. Check the state before repeating an increment or decrement.

## Host KV

A host with its own shared storage depends on this crate with `default-features = false` and implements `Cache`. Report storage failures as `CacheError::Backend`, and create versions with `Version::from_bytes` from 32 random bytes.

The backend must make each operation atomic for its key. An eventually consistent KV without conditional writes, such as Cloudflare Workers KV, cannot implement `compare_exchange`, counters or permits correctly. Use a strongly consistent store, such as a Durable Object or a SQL database, for them. A backend without a notification transport should return an error from `subscribe`, and the host should poll its durable revision instead.

The trait requires `Send` futures. On wasm32, wrap JavaScript futures, for example with `send_wrapper`. `MemoryCache` in a Worker is local to one isolate and does not coordinate others.

## Operations

| Operation | Behavior |
|---|---|
| `get`, `get_many`, `put`, `delete` | Opaque bytes with a required TTL. Every `put` creates a new version |
| `compare_exchange` | Replaces or deletes if the version matches; `None` expects an absent key |
| `counter`, `increment`, `decrement` | Integers up to `i64::MAX`. `increment` checks the ceiling and adds in one step |
| `acquire_permit`, `renew_permit`, `release_permit` | Up to `limit` concurrent holders, each with its own expiry |
| `acquire_lease` | A permit with a limit of one |
| `publish`, `subscribe` | Notifications that may be lost |

Values, counters, permits and topics have separate key spaces. Nothing is atomic across keys, and `get_many` is not a snapshot.

Counters use fixed windows. The TTL is set when the counter is created and later changes do not extend it. `decrement` takes the generation returned by `increment`, so a late call cannot change a newer window. It is not idempotent; call it once per charge. Keep final billing records in durable storage.

Permits are neither renewed automatically nor released on drop. An expired holder cannot renew. All callers must use the same limit for a key. Owner tokens are random, not increasing fencing tokens, so protect durable writes with their own version check.

## Notifications

Every subscription first returns `ResyncRequired`. Load the authoritative data at that point, since changes made before the subscription were not delivered. `ResyncRequired` is returned again when a slow consumer misses messages. After `Closed`, for example on a Redis disconnect, subscribe again and reload.

Messages are not replayed or acknowledged, and publishing is not atomic with a database commit. Consumers should also check a durable revision periodically. Do not publish credentials or tokens.

## License

[MIT](LICENSE)
