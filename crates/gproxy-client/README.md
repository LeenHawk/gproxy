# gproxy-client

English | [简体中文](README.zh-CN.md)

Outbound HTTP and WebSocket transports for gproxy. The crate builds clients from
effective connection parameters, reuses them through a pool, and sends requests
expressed in the [gproxy-protocol](../gproxy-protocol/README.md) transport types.
It does not select credentials, route requests or read configuration.

```rust,no_run
use gproxy_client::{ClientPool, ConnectionConfig, OutboundClient};
use gproxy_protocol::transport::{Body, Request};

# async fn example() -> Result<(), Box<dyn std::error::Error>> {
let pool = ClientPool::default(); // keep one pool for the host lifetime
let client = pool.get(&ConnectionConfig::default()).await?;
let response = client
    .send(
        "https://example.com",
        Request {
            method: http::Method::GET,
            path: "/v1/models".into(),
            query: None,
            headers: http::HeaderMap::new(),
            body: Body::Complete(Default::default()),
        },
    )
    .await?;
println!("{}", response.status);
# Ok(())
# }
```

## Features

| Feature | Target | Transport |
|---|---|---|
| `wreq` (default) | native | wreq over BoringSSL, with TLS and HTTP/2 emulation |
| `fetch` | wasm32 | the JS host's global `fetch` |
| `workers` | wasm32 | `fetch` plus Cloudflare Workers WebSocket upgrades |

Features can be combined. A feature has no effect on the other target. Without a
transport for the target, building a client returns `Error::Unavailable`.

On Linux and Android, `wreq` prefixes BoringSSL's symbols, which needs `go`, `nm`
and `objcopy` at build time. On Linux it also builds OpenSSL from source, for the
Node.js profiles, which needs `perl` and `make`.

## Requests

`OutboundClient::send` appends the request's path and query to `endpoint` (scheme,
authority and an optional base path) without re-encoding them. Non-2xx responses are
returned as responses. `Error::Transport` covers failures before a response head
arrives. Later failures appear on the body as `StreamError::Upstream`.

`OutboundClient::connect` performs a WebSocket handshake and returns
`Connection::Connected` or `Connection::Rejected`. The upgrade layer generates the
handshake headers, so `Upgrade`, `Connection` and `Sec-WebSocket-Key`, `-Version` and
`-Extensions` from the caller are dropped, and `Sec-WebSocket-Protocol` becomes the
list of offered subprotocols. The transport handles ping and pong; they do not appear
as frames.

Obtain the client for a WebSocket with `pool.get_websocket(&config)`. It keeps the
configuration but forces HTTP/1.1, including in ALPN, and is cached separately.

The variants of `Client` expose the wreq handle, for example for multipart forms. `wreq`
and `wreq_util` are re-exported.

## Configuration

`ConnectionConfig` deserializes from JSON. Missing fields take their defaults, and
unknown fields are errors.

```json
{
  "proxy": { "mode": "explicit", "url": "socks5h://127.0.0.1:1080" },
  "emulation": {
    "kind": "preset",
    "profile": "chrome_133",
    "platform": "linux",
    "http2": true,
    "headers": false
  },
  "gzip": true,
  "brotli": true,
  "deflate": true,
  "zstd": true,
  "redirect_max_hops": 5,
  "retry": "default",
  "connect_timeout_ms": 30000,
  "pool_idle_timeout_ms": 90000,
  "pool_max_idle_per_host": 32
}
```

- `proxy.mode`: `direct` (default), `system` or `explicit`. Proxy URLs may contain
  credentials. `Debug` output redacts them; serialized configurations do not.
- `gzip`, `brotli`, `deflate`, `zstd`: automatic decompression, off by default.
- `redirect_max_hops`: 0 (default) returns redirects as responses.
- `retry`: `never` (default), or `default` for wreq's own protocol-level retries.
  Neither retries on HTTP status codes.
- `connect_timeout_ms`: 30 seconds by default. There is no total response timeout.

A `preset` emulation names a wreq-util profile and platform.
`http2` and `headers` select whether the
preset's HTTP/2 settings and headers are applied.

A `custom` emulation is a `Fingerprint`. Unset fields keep wreq's defaults, and request
headers replace fingerprint headers of the same name.

A `cli` emulation names a CLI whose handshake depends on the request, or whose TLS
library a `Fingerprint` cannot describe: `claude`, `codex`, `kiro`, `copilot`,
`devin_grok`, `gemini`, `command_code` or `kimi_code`. `claude` sends messages, models and
telemetry with one handshake, and sign-in, account and usage requests with another. The
last three are Node.js clients. On Linux, they, Copilot and Codex HTTP requests use
OpenSSL 3; elsewhere BoringSSL approximates them. `openssl-sys` is pinned because OpenSSL 4
sends a different ClientHello, and comes from a fork that builds in the certificate
compression Copilot CLI advertises.

`copilot` also compresses generation requests with zstd, as the CLI does. When the server
answers 400 or 415, it sends the request again uncompressed, and stops compressing once
that succeeds.

## Pool

Clients are cached by their normalized configuration and the HTTP/1.1 override.
Concurrent requests for the same missing client share one build. The default pool holds
256 clients and drops those idle for 10 minutes. `clear()` and eviction do not interrupt
clients, bodies or sockets already in use. The system proxy is read when a client is
built, so call `clear()` after it changes. Call `prune()` periodically to release expired
clients while the pool is not being accessed.

`ClientPool::with_client` serves every configuration from a transport supplied by the host.

## wasm32

Request and response bodies stream through `fetch`. Proxy, TLS, decompression, retry,
timeout and socket pool settings do not apply. Fingerprint headers are sent where the
JS host accepts them. A positive `redirect_max_hops` enables following, and the host
decides the limit.

WebSocket needs `workers` or a host transport. `ClientPool::with_factory` builds a
transport for each configuration. Protocol types are `Send` on every target, so a host
transport that holds JS handles must wrap them, for example with `send_wrapper`.

## libSQL

The v4 `libsql` feature implemented a gproxy-seaorm trait so that database traffic used
this client. gproxy v5 has no equivalent of that crate, so the adapter was not migrated.

## License

[MIT](LICENSE)
