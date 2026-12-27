# Native vendor channels

The default native build enables 38 Cargo features and registers 41 channel IDs.
`gyrcora channels` prints the compiled catalog, including credential kinds, login
variants, configuration keys and channel capabilities. For the CLI configuration
and account flows see [Providers](../cli/README.md#providers) and
[Operator API](../gyrcora-axum/operator.md#vendor-accounts).

The adapters use the [standalone channel library](https://github.com/LeenHawk/gproxy/tree/fcd921616a10528d06a2571f1ec84ed8ee3fa746/crates/gproxy-channel)
and the transport contracts at the same pinned revision. The build needs Git,
Go, CMake, a C/C++ compiler and libclang for the native dependencies. Subsequent
offline builds use the Cargo cache. The v4 executable, database and local
archive are unnecessary.

## Channel IDs

| Feature | Channel IDs |
| --- | --- |
| `aistudio` | `aistudio` |
| `antigravity` | `antigravity` |
| `aws_bedrock` | `aws_bedrock` |
| `azure` | `azure` |
| `claudeapi` | `claudeapi` |
| `claudecode` | `claudecode` |
| `claudeweb` | `claudeweb` |
| `cline` | `cline` |
| `cloudflare_ai_gateway` | `cloudflare_ai_gateway` |
| `codex` | `codex` |
| `commandcode` | `commandcode` |
| `copilotcli` | `copilotcli` |
| `custom` | `custom` |
| `dashscope` | `dashscope` |
| `deepseek` | `deepseek` |
| `devin` | `devin` |
| `factory` | `factory` |
| `geminicli` | `geminicli` |
| `glm` | `glm`, `glmcode` |
| `google_ai_plan` | `google_ai_plan` |
| `grokbuild` | `grokbuild` |
| `kimi` | `kimi` |
| `kiro` | `kiro` |
| `minimax` | `minimax` |
| `nvidia` | `nvidia` |
| `openai` | `openai` |
| `opencode` | `opencodego`, `opencodezen` |
| `opendesign` | `opendesign` |
| `openrouter` | `openrouter` |
| `orcaterm` | `orcaterm` |
| `playground` | `playground` |
| `trae` | `trae` |
| `vercel` | `vercel` |
| `vertex` | `vertex` |
| `vertexexpress` | `vertexexpress` |
| `volcengine` | `volcengine_agent`, `volcengine_coding` |
| `workbuddy` | `workbuddy` |
| `xai` | `xai` |

## Execution

The host binds a profile to the provider and its allowed credential IDs.
It compiles supported operations per model where the channel has model-specific
routing. The gateway selects a native operation or a conversion. The channel
library handles vendor request construction and response normalization, including
channels that perform several HTTP exchanges. The adapter passes streams and
WebSocket frames through the v5 client pool. Channel continuation data uses the
host cache, scoped to channel, provider and credential. Cache entries with no
vendor expiry have a 30-day TTL.

The operation map lives in [operations.rs](src/builtin/operations.rs). A v5
operation without a corresponding channel method is excluded. The pinned
library determines the upstream dialects, with two additional generation
constraints carried into the v5 converter.

- A stream-only target can serve a non-streaming request by collecting its
  events. Metering still reads the upstream events.
- NVIDIA NIM needs functions for custom text tools. It wraps the raw text in
  the function's `input` field and restores the client tool on the response.
  Other Chat channels retain native text tools unless the profile opts in.

V5 accounts for the normalized operation. Internal exchanges of a multi-call
vendor operation share one usage record. Its `exchanges` array records HTTP
method, status, timing, response bytes and completion per call. Recognized
generation endpoints also report their own measured quantities. These details
explain the normalized usage without adding a second charge. The catalog
describes vendor capabilities.

## Quota

`Provider::quota` queries an account. `Provider::observe` reads the limits in
the headers of a response. Both return the limits that the channel declares for
the account. Other reported entries appear in the quota report only. A limit
has its models and operations, its level, its end and whether paid balance can
extend it. Channels that bill some models separately exclude them from the
limit, evaluated for the models routed to the provider.

The host records these limits as supply readings with
`Channels::with_store`. An exhausted limit blocks the credential until it
resets. A limit without a known end, such as a spent balance, is queried again
by `Channels::recheck`. Paid usage is a host policy of the credential and is
off by default. An `allow_paid_usage` flag in imported metadata is removed.

`Provider::resets` lists reset credits and `Provider::redeem` spends one that
the vendor lists as usable. Codex, Claude Code and Antigravity have them.

## CLI services

Claude Code, Codex and Volcengine declare routes that their CLIs call beside
model operations. `Provider::serve` answers them in the caller's own view:

| Route class | Answer |
| --- | --- |
| Identity, usage, settings | By the gateway, from the caller's own usage and an opaque ID |
| Resource lists | By the gateway, with the resources this caller created |
| Catalog reads | By the vendor |
| Resource reads | By the vendor, with the credential that created the resource |
| Uploads, tasks, installations | By the vendor, only with `services = "full"` and permission for `vendor_service_change` |
| Account, billing, key creation, remote control | 403 |
| Telemetry | Empty success, nothing is forwarded |
| Unknown paths | 404 |

The `services` option of a vendor profile is `read` by default. `off` disables
the routes. `full` permits calls that change the shared account. They can use
its allowance without being metered by the gateway, and an installed plugin is
shared by everyone on that account.

A caller needs a gateway key or OAuth token with permission for the provider,
the credential and the operation: `vendor_service_change` for calls that change
the account, `vendor_service` for all others. An access rule can so leave the
changes to some users or keys. Policy rules limited to other operations do not
cover these routes. Gateway credentials are removed
before a call is forwarded. Of the vendor's response headers only those that
describe the content are returned. A vendor 401 or 403 becomes a gateway error.

Bindings of created resources belong to one key, grant or session of a user.
They are kept in the host cache for 30 days, up to 1000 per kind. Without its
binding a resource is not found. With the in-memory cache bindings are lost on
restart.

Model operations of a CLI use the ordinary metered routes. The caller's quota
windows are not reported.
