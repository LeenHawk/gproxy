# Native vendor channels

The default native build enables 38 Cargo features and registers 41 channel IDs.
`gpmux channels` prints the compiled catalog, including credential kinds, login
variants, configuration keys and channel capabilities. For the CLI configuration
and account flows see [Providers](../cli/README.md#providers) and
[Operator API](../gpmux-axum/operator.md#vendor-accounts).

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
vendor operation share one usage record. The catalog describes vendor
capabilities. Additional v4 CLI service routes, quota resets and paid usage
policies are separate host integrations.
