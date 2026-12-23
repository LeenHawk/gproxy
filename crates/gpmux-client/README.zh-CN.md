# gpmux-client

[English](README.md) | 简体中文

gpmux 的出站 HTTP 与 WebSocket 传输。本 crate 按生效的连接参数构造客户端，通过连接池
复用，并收发 [gpmux-protocol](../gpmux-protocol/README.md) 传输类型表示的请求和响应。
它不选择凭证，不做路由，也不读取配置。

```rust,no_run
use gpmux_client::{ClientPool, ConnectionConfig, OutboundClient};
use gpmux_protocol::transport::{Body, Request};

# async fn example() -> Result<(), Box<dyn std::error::Error>> {
let pool = ClientPool::default(); // 宿主运行期间保留同一个池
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

## 特性

| 特性 | 目标 | 传输 |
|---|---|---|
| `reqwest`（默认） | 原生 | reqwest 0.13，使用 rustls |
| `wreq` | 原生 | wreq，使用 BoringSSL，可模拟 TLS 与 HTTP/2 指纹 |
| `reqwest-native` | 原生 | reqwest 0.12，使用平台 TLS 库，与 Codex CLI 相同；隐含 `reqwest` |
| `fetch` | wasm32 | JS 宿主的全局 `fetch` |
| `workers` | wasm32 | `fetch`，另加 Cloudflare Workers 的 WebSocket 升级 |

特性可以同时启用，在另一类目标上不起作用。配置指定了未编译的后端时返回
`Error::BackendUnavailable`。

在 Linux 和 Android 上，`wreq` 会给 BoringSSL 符号加前缀，构建时需要 `go`、`nm` 和
`objcopy`；`reqwest-native` 从源码构建 OpenSSL，需要 `perl` 和 `make`。

## 请求

`OutboundClient::send` 把请求的 path 和 query 原样接在 `endpoint`（协议、主机和可选的基础
路径）之后，不重新编码。非 2xx 响应照常返回。收到响应头之前的失败是 `Error::Transport`，
之后的失败以 `StreamError::Upstream` 出现在响应体中。

`OutboundClient::connect` 执行 WebSocket 握手，返回 `Connection::Connected` 或
`Connection::Rejected`。握手头由升级层生成，调用方传入的 `Upgrade`、`Connection` 以及
`Sec-WebSocket-Key`、`-Version`、`-Extensions` 会被丢弃，`Sec-WebSocket-Protocol` 转为
子协议列表。ping 和 pong 由传输层处理，不会作为帧出现。使用 wreq 时，被拒绝的握手没有
响应体。

WebSocket 使用 `pool.get_websocket(&config)` 取得的客户端。它沿用同一配置，但强制
HTTP/1.1（包括 ALPN），并单独缓存。`reqwest-native` 在这里返回 rustls 的 reqwest 客户端。

`Client` 的各个变体公开后端句柄，可用于 multipart 表单等场景，后端 crate 也一并重导出。
`Client::pinned` 构造一个不进缓存的 reqwest 客户端，只把指定主机名连接到给定地址。

## 配置

`ConnectionConfig` 可从 JSON 反序列化。缺少的字段取默认值，未知字段报错。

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

- `backend`：`reqwest`（默认）、`wreq` 或 `reqwest_native`。
- `proxy.mode`：`direct`（默认）、`system` 或 `explicit`。代理 URL 可能含有认证信息，
  `Debug` 输出会隐去，序列化结果不会。
- `gzip`、`brotli`、`deflate`、`zstd`：自动解压，默认关闭。
- `redirect_max_hops`：默认为 0，重定向作为响应返回。
- `retry`：`never`（默认），或 `default`，即后端自带的协议层重试。两者都不按 HTTP 状态码
  重试。
- `connect_timeout_ms`：默认 30 秒。没有整个响应的总超时。

`preset` 指纹指定 wreq-util 的 profile 和 platform，仅对 wreq 生效，可用的 profile 名称由
`emulation_profiles()` 列出。`http2` 和 `headers` 决定是否应用预设的 HTTP/2 参数和请求头。

`custom` 指纹是一份 `Fingerprint`。未设置的字段保持后端默认值，同名的请求头会替换指纹中的
请求头。wreq 应用全部字段。reqwest 的两个后端应用请求头、TLS 版本、仅 HTTP/1 或仅 HTTP/2
的 ALPN、HTTP/2 窗口大小、最大帧和最大头列表，其余跳过。`reqwest_native` 还会跳过 TLS 1.3
的版本上下限、解压和 `retry`。

## 连接池

客户端按归一化后的配置和是否强制 HTTP/1.1 缓存。同时请求同一个尚未缓存的客户端时只构建
一次。默认最多缓存 256 个客户端，空闲 10 分钟后淘汰。`clear()` 和淘汰不会中断正在使用的
客户端、响应体或 WebSocket。系统代理在构造客户端时读取，变更后需调用 `clear()`。没有访问
时可定期调用 `prune()`，释放已过期的客户端。

`ClientPool::with_client` 让所有配置都使用宿主提供的传输。

## wasm32

请求体和响应体都经 `fetch` 流式传输。代理、TLS、解压、重试、超时和连接池参数不生效。
指纹请求头在 JS 宿主允许时发送。`redirect_max_hops` 大于 0 时跟随重定向，上限由宿主决定。

WebSocket 需要 `workers` 或宿主自己的传输。`ClientPool::with_factory` 可按配置构造传输。
协议类型在所有目标上都要求 `Send`，因此持有 JS 句柄的宿主传输需要自行包装，例如使用
`send_wrapper`。

## libSQL

v4 的 `libsql` 特性实现了 gproxy-seaorm 的 trait，使数据库流量也经过本客户端。gpmux v5
没有对应的 crate，因此没有迁移这个适配。

## 许可证

[MIT](LICENSE)
