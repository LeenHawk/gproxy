# gproxy-client

English | [简体中文](README.zh-CN.md)

GPROXY uses wreq for native HTTP, streaming uploads and WebSockets.
The `wreq` feature is enabled by default. A host can inject its own transport.

```rust,no_run
use gproxy_client::{Client, ClientPool, ConnectionConfig};

# async fn example() -> Result<(), Box<dyn std::error::Error>> {
let pool = ClientPool::default(); // keep one pool for the host lifetime
let client = pool.get(&ConnectionConfig::default()).await?;
if let Client::Wreq(http) = client.as_ref() {
    let response = http.get("https://example.com").send().await?;
    // Native response API: inspect status/headers, consume bytes or stream chunks.
    println!("{}", response.status());
}
# Ok(())
# }
```

`Client` also implements the [`OutboundClient`] transport contract that channels and
core call: `send` takes a prepared absolute `http::Request<HttpBody>` and returns the
response with a streaming body (non-2xx included); `connect` performs the WebSocket
upgrade and returns either the duplex socket or the rejected handshake response.
The upgrade layer owns the handshake headers, so caller-supplied `Upgrade`,
`Connection`, `Sec-WebSocket-Key/Version/Extensions` are dropped and
`Sec-WebSocket-Protocol` is turned into the protocol list. Rejected handshakes retain the
HTTP status, headers and streaming body.

## wasm32

The same `Client`, `ClientPool` and `OutboundClient` exist on wasm32, organised
by feature rather than by platform crate:

| Feature | Transport | Bodies | WebSocket |
|---|---|---|---|
| `fetch` | The JS host's global `fetch` through web-sys (Cloudflare Workers, Netlify Edge, browsers) | Streams both ways (`duplex: half`) | Needs `workers` or a host client |
| `workers` (implies `fetch`) | Same, plus Cloudflare Workers upgrades: `fetch` with `Upgrade: websocket`, then `response.webSocket` is accepted and exposed as the protocol socket | Streams | Yes, with upstream authentication headers |

Profiles still select clients, but
custom fingerprint headers are applied where the host accepts them. Native
proxy, TLS and socket settings are skipped. Fetch maps zero redirect hops to
manual redirects and positive values to host-managed following; the host sets
the actual hop limit. A host with its own transport (Workers
`Fetch` with service bindings and `cf` options, or a `wasi:http` shim on other targets) implements
`OutboundClient` and installs it with `ClientPool::with_client` or a per-profile
`ClientPool::with_factory`; core then never touches the built-in transports.
`wasm32-wasip2` has no JS `fetch` and is not covered by these features.

Feature `libsql` (any target) makes `Client` the HTTP leg of gproxy-seaorm's
libSQL/Turso connection, so the database shares the outbound transport.

## Multipart and WebSocket

wreq enables `multipart` and `stream`. Use its `multipart::Form` and
`multipart::Part::stream(Body::wrap_stream(...))` APIs through the cached handle;
this supports uploads without a known content length or buffering the whole file.

For RFC 6455 WS/WSS use `pool.get_websocket(&config).await?`. It retains the same
proxy, TLS/emulation and policy settings, but forces HTTP/1.1 (including TLS ALPN)
and caches that transport separately from regular HTTP. This prevents an HTTP/2
TLS negotiation from breaking the HTTP/1.1 Upgrade handshake.

- Wreq: call `http.websocket(url).bearer_auth(token).protocols(["protocol"]).send().await?`.

Inspect the upgrade response, then call `into_websocket().await?`. The socket supports
bidirectional text/binary streams with close support. An upgraded socket belongs
to that WS session; caching Clients does not reuse an existing logical WS session.
Clearing the Client cache does not interrupt an already upgraded stream.

## Profiles and effective parameters

Store persists named `ConnectionProfile` rows. The host selects the first explicit
`connection_profile_id` from Credential → Provider → Setting. Without a profile,
the host uses the channel's `default_connection()`, falling back to
`ConnectionConfig::default()` (wreq, direct). A missing referenced row is
an error, never a reason to fall back.
No per-field merging or profile-to-profile inheritance is performed.

| Store fields | Client configuration |
|---|---|
| `backend` | `Backend::Wreq` |
| `proxy_mode = direct/system` | `ProxyConfig::Direct` / `System`; `proxy_url` must be null |
| `proxy_mode = explicit`, `proxy_url` | `ProxyConfig::Explicit { url }`; URL required |
| `emulation` JSON / null | Deserialize `EmulationConfig` (`kind: preset`, `kind: custom` or `kind: cli`; the flat preset object of earlier releases still loads) / `None` |
| `gzip`, `brotli`, `deflate`, `zstd` | Independent automatic decompression switches, default false |
| `redirect_max_hops` | 0 disables following; positive values limit redirect hops |
| `retry` | `never` (default) or `default` (native backend retry policy) |
| `connect_timeout_ms`, `pool_idle_timeout_ms`, `pool_max_idle_per_host` | Same fields |

This mapping/inheritance belongs to the future host management/execution layer;
the client crate does not query the database. Store remains an entity draft.
URLs containing proxy authentication are secret configuration. Do not expose
serialized profiles or entity Debug output to ordinary users or logs.

Example effective configuration:

```json
{
  "backend": "wreq",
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

A `preset` emulation is one of wreq-util's named TLS/HTTP presets. `http2`
selects whether to apply the preset's HTTP/2 settings; it is not an HTTP/2
protocol ban when false. `headers` controls preset headers. Profile and platform
use wreq-util serde names; invalid names fail when building a wreq client.

A `custom` emulation is an explicit `Fingerprint`, the shape channels use for a
captured CLI identity. Every field is optional and unset fields keep wreq's
(BoringSSL) defaults: `alpn` (`http1`/`http2`/`http3`, in offer order),
`min_tls`/`max_tls` (`tls10`..`tls13`), `cipher_list`, `curves_list` and
`sigalgs_list` in BoringSSL syntax, `preserve_tls13_cipher_list`, `grease`,
`ocsp_stapling`, `signed_cert_timestamps`, `http2` (`enable_push`,
`initial_window_size`, `initial_connection_window_size`, `max_frame_size`,
`max_header_list_size`, `header_table_size`, `max_concurrent_streams`,
`pseudo_header_order`, `settings_order`, `headers_priority`) and `headers`, an
ordered list of `[name, value]` default headers sent with their original casing.

```json
{
  "kind": "custom",
  "alpn": ["http1"],
  "min_tls": "tls12",
  "cipher_list": "TLS_AES_128_GCM_SHA256:ECDHE-ECDSA-AES128-GCM-SHA256",
  "grease": false,
  "http2": { "enable_push": false, "initial_window_size": 2097152 }
}
```

Legacy `reqwest` and `reqwest_native` profiles resolve to wreq. The old
`kind: rustls` name is accepted as an alias for `kind: cli`. Codex uses
distinct TLS options for HTTP and WebSocket connections. The `claude` preset
sends messages, models and telemetry with one handshake, and sign-in, account
and usage requests with another. On WebAssembly, the host controls TLS.

On Linux the `gemini`, `commandcode` and `kimi` presets use the OpenSSL
backend of wreq with session resumption enabled. `codex` uses it for HTTP, and
`copilot` for all requests, both without resumption. Linux builds compile
OpenSSL 3 from source. `openssl-sys` is pinned because OpenSSL 4 sends a
different ClientHello, and comes from a fork that builds in the certificate
compression Copilot CLI advertises. Other native targets use the existing BoringSSL
approximation. Saved custom fingerprints keep their explicit settings.
To opt into the new backend on Linux, select the corresponding CLI preset
again if a profile was saved as a custom fingerprint.

`copilot` also compresses generation requests with zstd, as the CLI does. When
the server answers 400 or 415, it sends the request again uncompressed, and
stops compressing once that succeeds.

### CLI ClientHello checks (2026-12-29)

Three initial handshakes per profile were captured with a local CONNECT
listener on Linux. Comparisons covered cipher suites, extensions, groups,
signature schemes, ALPN, TLS versions and key share groups.

- Antigravity 1.6.4 matched all seven fields in order.
- Claude Code 2.1.358 and Codex 0.180.0 HTTP were compared again on 2026-12-30.
  Both Claude Code handshakes and Codex HTTP matched all seven fields in order.
- Copilot 1.0.129 was compared on 2026-12-30. The handshake matched all seven
  fields in order. Request headers and compressed bodies matched as well.
- Outside Linux, Codex HTTP, Copilot and the Node.js presets still use BoringSSL and
  retain 29 of 30, 29 of 30 and 29 of 52 reference suites. X448, extension 22 and some
  signature schemes are absent.
- Kiro 3.7.0 and Codex WebSocket send SCSV instead of the
  renegotiation extension, and so do their profiles.
  WebSocket upgrades force HTTP/1.1 ALPN, except for Codex and Kiro, which
  send none. Kiro reference traffic came from login requests.

These checks did not cover resumption, HTTP/2 settings or upstream acceptance.

### Additional CLI captures (2026-12-29)

The reference clients and a separate Linux gateway ran in network namespaces
with only loopback, synthetic credentials and local responses. Downstream
generation requests triggered gateway ClientHellos through a CONNECT listener.

| Reference | Preset | First handshake |
| --- | --- | --- |
| Factory Droid 1.38.0, OpenCode Zen and Go 1.19.6, OpenCode 2.6.7 for Google AI Plan | `droid` | All seven fields matched |
| Cline 3.0.51 | `cline` | Both sides sent hellos with and without padding (21). All seven fields matched for the same variant |
| Devin 3000.17.20 and Grok Build 1.0.45 | `devin` | SCSV on both sides, randomized extension order |
| Command Code 1.88.2 and the OpenClaw 2026.12.1 Google AI Plan adapter | `commandcode` | HTTP/1.1 then h2 |
| Kimi Code 0.36.1 subscription | `kimi` | HTTP/1.1 only |
| CLI bundled with WorkBuddy 4.22.16, run on Node 22 | `gemini` | No ALPN |

Grok Build used a test API key and a local chat endpoint override. Kimi
used its environment model with the coding endpoint. OpenClaw used the
official model adapter. No live account was tested.

With the Linux OpenSSL backend, the last three rows matched all seven
ordered fields, including 52 cipher suites, eight groups and 26 signature
schemes. The Gemini CLI route matched the same no-ALPN Node.js reference
as WorkBuddy. Kimi platform keys and other Google AI Plan user agents keep
the generic default. In separate loopback tests the Command Code preset
resumed TLS 1.2 and 1.3 sessions on new TCP connections and rejected both an
untrusted issuer and a hostname mismatch. Resumed ClientHello fields were
not compared with Node.js.

Trae startup used multiple TLS stacks. OrcaTerm delegates to a native plugin.
Neither had a confirmed inference handshake.

## Reuse and lifetime

The cache key contains all effective connection parameters plus the WS HTTP/1.1
override, not profile ID, name,
version, destination or API key. Proxy URLs are parsed and normalized to authority
form, including host, default port and trailing slash spelling. Parse failures
return an error. If either idle pool parameter is zero, both are normalized to zero.
Proxy credentials
and all emulation, decompression, redirect and retry parameters participate in equality. Use API keys on individual
requests. Cookie stores and connection-bound account identity are not enabled.

Concurrent misses for the same key share one build, performed on Tokio's blocking
pool. Construction failures are not cached. Defaults retain up to 256 clients
with 10 minutes of cache idle time; each client retains up to 32 idle connections
per host for 90 seconds. These are cache/idle limits, not request concurrency limits.
Moka applies capacity/expiry maintenance on access; call `prune()` periodically
for prompt reclamation when the application is otherwise idle.

Editing parameters naturally selects a different key. Eviction/`clear()` drops
only cache ownership: existing handles and response streams remain usable.
System proxy discovery occurs in the backend at construction; treat environment/OS
proxy configuration as stable during pool use and clear the cache after changes.

The client defaults to no redirects, retries or automatic decompression; each
is configurable. `gzip`, `brotli`, `deflate` and `zstd` independently enable the
backend decoder and automatic Accept-Encoding negotiation. A preset or explicit
Accept-Encoding header takes precedence over automatic header generation. Decoding
also removes Content-Encoding/Content-Length as defined by the native backend;
false preserves encoded bytes/headers. With emulation, the explicit decoder flags
are applied after the preset.

`redirect_max_hops > 0` follows redirects up to that limit, then reports an error.
`retry = "default"` restores wreq's safe protocol-NACK retry policy
(currently at most two retries); it does not retry arbitrary HTTP errors or add a
status-code classifier. `never` disables these native retries. Application routing
attempts are a separate host policy. HTTP error status codes remain responses. There is a connect timeout (30 s by default) but no whole-response timeout,
so long generation streams are not cut off by a client-wide deadline. Cancellation,
per-request deadlines and concurrency limits belong to the caller.

Validation: `cargo test -p gproxy-client --all-features`. Loopback tests cover TCP
reuse, HTTP proxy authentication/HTTPS CONNECT, TLS ClientHello differences between
wreq profiles, cache identity/concurrent misses, redirect limits, independent codec switches
response survival after clearing the cache, streaming multipart uploads and WS
text/binary/subprotocol/close behavior over direct and HTTP-proxy connections. ClientHello capture is not a complete
TLS/browser-fingerprint equivalence or real-provider acceptance test.
