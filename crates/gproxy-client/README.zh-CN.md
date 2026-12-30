# gproxy-client

[English](README.md) | 简体中文

GPROXY 的原生出站 HTTP、流式上传和 WebSocket 共用 wreq。默认启用 `wreq`。
宿主也可注入自己的传输。握手被拒时保留状态码、响应头和流式响应体。

```rust,no_run
use gproxy_client::{Client, ClientPool, ConnectionConfig};

# async fn example() -> Result<(), Box<dyn std::error::Error>> {
let pool = ClientPool::default(); // 宿主长期保留
let client = pool.get(&ConnectionConfig::default()).await?;
if let Client::Wreq(http) = client.as_ref() {
    let response = http.get("https://example.com").send().await?;
    println!("{}", response.status());
}
# Ok(())
# }
```

`Client` 暴露 wreq 的原生流式上传与 WebSocket API。

## wasm32

wasm32 上有同样的 `Client`、`ClientPool` 与 `OutboundClient`，按 feature 而不是按平台
crate 组织：

| feature | 传输 | body | WebSocket |
|---|---|---|---|
| `fetch` | 经 web-sys 调用 JS 宿主的全局 `fetch`（Cloudflare Workers、Netlify Edge、浏览器） | 双向流式（`duplex: half`） | 需要 `workers` 或宿主 client |
| `workers`（隐含 `fetch`） | 同上，加 Cloudflare Workers 升级：带 `Upgrade: websocket` 的 `fetch`，取 `response.webSocket` 后 `accept()` 暴露为协议 socket | 流式 | 支持，且带上游鉴权头 |

profile 仍用于选择 client，但代理、TLS 指纹和连接池
是原生概念，这里忽略，由 JS 宿主决定。宿主自己有传输时（Workers 的 `Fetch` 带 service
binding 与 `cf` 选项、其他目标上的 `wasi:http`
封装）实现 `OutboundClient`，用 `ClientPool::with_client` 或按 profile 的
`ClientPool::with_factory` 注入，core 就不会碰内置传输。`wasm32-wasip2` 没有 JS `fetch`，
不在这些 feature 覆盖范围内。

feature `libsql`（任意目标）让 `Client` 充当 gproxy-seaorm 的 libSQL／Turso 连接的 HTTP
一段，数据库与其余出站共用传输。

## Multipart 与 WebSocket

wreq 开启 `multipart`／`stream`。通过缓存的句柄使用对应的 `multipart::Form`
和 `multipart::Part::stream(Body::wrap_stream(...))`，支持长度未知的流式文件上传。

RFC 6455 WS／WSS 使用 `pool.get_websocket(&config).await?` 获取句柄。保留相同的
代理、TLS／emulation 和其他策略，但强制 HTTP/1.1（包括 TLS ALPN），与普通 HTTP
分别缓存，避免 WSS 协商到 HTTP/2 后无法完成 HTTP/1.1 Upgrade 握手。

- wreq：调用 `http.websocket(url).bearer_auth(token).protocols(["protocol"]).send().await?`。

检查握手响应后，通过 `into_websocket().await?` 获得双向文本／二进制流，并支持关闭帧。
升级后的 socket 属于该 WS 会话；Client 复用不等于复用已有逻辑 WS 会话。
清理 Client 缓存不会中断已升级的 WS 流。

## 配置选择

宿主按凭证 → 供应商 → 实例设置的顺序选择第一个非空 `connection_profile_id`，
都没有时使用渠道自带的 `default_connection()`。
全部未选时使用默认 wreq／直连；引用的记录不存在时报错，不回退。
整份替换，不按字段合并，连接配置之间没有继承。

| store 字段 | client 配置 |
|---|---|
| `backend` | `Backend::Wreq` |
| `proxy_mode = direct/system` | `ProxyConfig::Direct`／`System`，`proxy_url` 必须为空 |
| `proxy_mode = explicit`、`proxy_url` | `ProxyConfig::Explicit { url }`，必须提供 URL |
| `emulation` JSON／空 | 反序列化成 `EmulationConfig`（`kind: preset`、`kind: custom` 或 `kind: cli`；旧版本的扁平预设对象仍可加载）／`None` |
| `gzip`、`brotli`、`deflate`、`zstd` | 独立自动解压开关，默认 false |
| `redirect_max_hops` | 0 不跟随；正数限制最大重定向跳数 |
| `retry` | `never`（默认）或 `default`（后端原生重试策略） |
| 三个超时／池容量字段 | 同名字段直接映射 |

继承、映射和数据库调用仍待未来宿主接线，
store 当前仅为 entity 草案。代理 URL 可能包含认证信息，序列化配置和 entity Debug
输出不应作为普通用户可见资料或日志内容。

有效配置示例：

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

`preset` 指纹使用 wreq-util 的具名 TLS／HTTP 预设。`http2` 表示应用预设的 HTTP/2
参数，设为 false 不等于禁止 HTTP/2；`headers` 控制预设请求头。profile／platform 使用
wreq-util 的 serde 名称，未知名称在构造 wreq Client 时报错。

`custom` 指纹是一份显式的 `Fingerprint`，渠道用它承载捕获到的 CLI 身份。所有字段可选，
未设置的字段保持 wreq（BoringSSL）默认：`alpn`（`http1`／`http2`／`http3`，按提供顺序）、
`min_tls`／`max_tls`（`tls10`..`tls13`）、BoringSSL 语法的 `cipher_list`、`curves_list`、
`sigalgs_list`、`preserve_tls13_cipher_list`、`grease`、`ocsp_stapling`、
`signed_cert_timestamps`、`http2`（`enable_push`、`initial_window_size`、
`initial_connection_window_size`、`max_frame_size`、`max_header_list_size`、
`header_table_size`、`max_concurrent_streams`、`pseudo_header_order`、`settings_order`、
`headers_priority`）与 `headers`（有序的 `[name, value]` 默认请求头，保留原始大小写）。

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

旧配置中的 `reqwest` 和 `reqwest_native` 均映射到 wreq。`kind: rustls` 可作为 `kind: cli` 的旧名称读取。Codex 的 HTTP 与 WebSocket 分别选用不同的 TLS 参数。`claude` 预设发送消息、模型列表和遥测时使用一种握手，登录、账号和用量请求使用另一种。WebAssembly 由宿主控制 TLS。

Linux 上的 `gemini`、`commandcode` 和 `kimi` 预设使用 wreq 的 OpenSSL 后端并启用会话恢复。`codex` 的 HTTP 和 `copilot` 的全部请求也使用该后端，但不恢复会话。构建时从源码编译 OpenSSL 3。OpenSSL 4 的 ClientHello 不同，因此固定了 `openssl-sys` 的版本，并使用一个带证书压缩的 fork，因为 Copilot CLI 声明支持证书压缩。其他原生平台沿用 BoringSSL 近似配置。已保存的自定义指纹保持原配置。如果之前把预设保存为自定义指纹，可重新选择对应 CLI 预设来启用 Linux 上的 OpenSSL 后端。

`copilot` 还会像 CLI 一样用 zstd 压缩生成请求。服务器返回 400 或 415 时，改为不压缩重发一次，成功后不再压缩。

### CLI 握手核对（2026-12-29）

在 Linux 本地 CONNECT 代理中对每种配置采集了三次首次 ClientHello。比较密码套件、扩展、支持组、签名算法、ALPN、TLS 版本和密钥共享组。均未发往模型服务。

- Antigravity 1.6.4 与参考样本的七项及顺序一致。
- 2026-12-30 重新比对了 Claude Code 2.1.358 和 Codex 0.180.0 HTTP。Claude Code 的两种握手和 Codex HTTP 的七项及顺序均一致。
- 2026-12-30 比对了 Copilot 1.0.129，握手的七项及顺序、请求头和压缩后的请求体均一致。
- 在 Linux 以外的平台，Codex HTTP、Copilot 和 Node.js 预设仍使用 BoringSSL，分别保留参考列表中的 29/30、29/30 和 29/52 个密码套件，缺少 X448、扩展 22 和部分签名算法。
- Kiro 3.7.0 和 Codex WebSocket 的原始客户端使用 SCSV 而不是重协商扩展，对应预设与之一致。WebSocket 强制 HTTP/1.1 ALPN，Codex 和 Kiro 除外，两者不发送 ALPN。Kiro 的参考流量来自登录请求。

以上结果只覆盖本地首次握手，未验证会话恢复、HTTP/2 设置或上游业务响应。

### 追加的客户端对照（2026-12-29）

在仅有回环网卡的 Linux 命名空间内运行客户端和独立的 gproxy 实例。使用虚拟凭证与本地响应。从网关下游 API 触发生成，记录出站 CONNECT 中的首个 ClientHello，比较上文七项字段。

| 参考客户端 | 默认预设 | 实测差异 |
| --- | --- | --- |
| Factory Droid 1.38.0、OpenCode Zen 和 Go 1.19.6、Google AI Plan 的 OpenCode 2.6.7 | `droid` | 七项一致 |
| Cline 3.0.51 | `cline` | 两端均观察到有、无填充扩展 21 的握手，同一形式下七项一致 |
| Devin 3000.17.20、Grok Build 1.0.45 | `devin` | 两端均用 SCSV，扩展顺序随机 |
| Command Code 1.88.2、Google AI Plan 的 OpenClaw 2026.12.1 模型适配器 | `commandcode` | 先 HTTP/1.1 后 h2 |
| Kimi Code 0.36.1 订阅 | `kimi` | 仅 HTTP/1.1 |
| WorkBuddy 4.22.16 随附的 CLI，在 Node 22 上运行 | `gemini` | 不发送 ALPN |

Grok Build 使用测试 API Key 并把地址指向本地聊天入口，Kimi CLI 通过环境变量指定订阅地址。OpenClaw 使用官方模型适配器。以上均未验证真实账号。

接入 OpenSSL 后，Linux 反代实测最后三行七项及顺序全部匹配，包括 52 个套件、8 个支持组和 26 个签名算法。Gemini CLI 路径也匹配 WorkBuddy 对应的无 ALPN 的 Node.js 参考样本。单独的回环测试确认 Command Code 预设在新 TCP 连接上能恢复 TLS 1.2 和 1.3 会话，并拒绝不受信任的证书和错误主机名。未比对恢复会话时的 Node.js 握手指纹。

普通 Kimi API Key 和 Google AI Plan 的其他客户端身份保留通用默认值。Trae 启动流量存在多种握手，OrcaTerm 的 WebView 经原生插件发请求，两者均未取得可确认的推理握手。

## 缓存与生命周期

缓存 key 包含全部有效连接参数及 WS 的 HTTP/1.1 覆盖，不含配置 ID、名称、version、目标 URL 或 API Key。
代理 URL 必须解析并归一化为 authority 形式，统一主机名、默认端口和末尾斜杠写法；解析失败返回错误。
任意一个空闲连接池参数为零时，两个参数均归零。
代理认证、完整模拟参数、解压、重定向和重试设置都参与比较。API Key 按请求设置，
默认不启用 Cookie 存储或连接绑定的账号身份。

同 key 并发未命中时只构建一次，构建工作放到 Tokio blocking pool；失败不缓存。
默认缓存 256 个 Client、空闲 10 分钟淘汰；每个 Client 每个 host 最多保留 32 条
空闲连接、90 秒回收。这些都不是请求并发限制。Moka 在访问时维护容量／过期；
宿主可定时调用 `prune()`，使完全空闲的缓存也及时释放引用。

参数变化自然命中新 key。淘汰或 `clear()` 只释放缓存持有的引用，不中断已取得的
Client／响应流。系统代理由后端构造时读取；运行期间应保持环境／系统代理稳定，
变更后清理缓存再获取 Client。

默认关闭自动重定向、重试、解压，均可通过连接配置开启。
`gzip`／`brotli`／`deflate`／`zstd` 独立控制自动解压与 Accept-Encoding 自动协商；
模拟预设或请求中已有的 Accept-Encoding 优先于自动生成。开启解压后，后端同时移除
Content-Encoding／Content-Length；关闭时保留编码 bytes／headers。wreq 先应用
emulation，再应用明确的解压开关。

`redirect_max_hops > 0` 按指定上限跟随重定向，超过上限报错。
`retry = "default"` 恢复库自带的安全协议层重试（目前最多两次），不添加 HTTP 状态码
重试规则；`never` 关闭这些重试。应用层的路由尝试次数仍是独立策略。非 2xx 保留为响应。
只设置连接超时（默认 30 秒），不设置整条响应的总超时，避免截断长时间生成流。
取消、单请求截止时间及并发限制由调用方管理。

验证命令：`cargo test -p gproxy-client --all-features`。本地回环测试覆盖 TCP 复用、
HTTP 代理认证／HTTPS CONNECT、不同 wreq 预设的 TLS ClientHello 差异、缓存 key／
并发构建、重定向跳数、独立解压开关、清理缓存后的响应读取、流式 multipart 上传，
以及直连／HTTP 代理下 WS 文本／二进制／子协议／关闭帧。ClientHello 捕获不等于
完整 TLS／浏览器指纹等价或真实供应商接入验证。
