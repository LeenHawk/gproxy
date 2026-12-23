# Local token estimates

`TokenizerManager::default()` is offline. It uses tiktoken for GPT-family models and the bundled DeepSeek V4 Pro encoder for other models. Turning off downloads also bypasses previously cached vocabulary files.

The host deserializes `TokenizerConfig` and supplies a private [file operator](../../../gpmux-file/README.md). The following is the configuration shape for an embedding host.

```toml
[tokenizer]
auto_download = true
endpoint = "https://huggingface.co"

# Optional exact model mapping. Repository path and revision come from configuration.
[tokenizer.models.my-model]
repo = "Qwen/Qwen3-32B"
revision = "main"
filename = "tokenizer.json"
```

```rust
use gpmux::{file, TokenizerManager, TokenizerConfig};

let config = TokenizerConfig { auto_download: true, ..Default::default() };
let files = file::filesystem("/srv/gpmux/files")?;
let tokenizers = TokenizerManager::new(config, Some(files))?;
let count = tokenizers.count("qwen3-32b", "hello world").await?;
```

`count` loads and encodes on Tokio's blocking threads. Run the enabled manager on a native Tokio runtime with I/O and time enabled. The root path above belongs to the host. An S3 operator with a private bucket prefix can be supplied instead with the `s3` feature. Offline use needs no file operator.

- Only [catalog entries](catalog.rs) and explicit mappings trigger downloads. Built-in GPT and DeepSeek V4 Pro selections retain priority. Unknown models stay offline. An endpoint override selects a trusted Hub-compatible mirror.
- A cold lookup returns the built-in estimate and starts a background cache lookup. An in-memory hit performs no file or network I/O. Multiple names for the same source URL share one encoder and one in-flight load per instance.
- Keys under `tokenizers/` include a digest of the full source URL, including the endpoint, revision and filename. Use a commit revision for a reproducible vocabulary. Files are parsed before replacing a valid cache entry.
- On demand, refresh after 24 hours. The ETag is stored next to the file, so an unchanged vocabulary is not downloaded again. On failure, keep the previous encoder or use the fallback and retry on a later lookup after 1, 2, 4, ... minutes, capped at one hour. Downloads are limited to 64 MiB and two concurrent workers.
- Use `count.source.is_fallback()` when reporting estimates. Existing tokenizer handles remain valid after replacement. Look up the next handle from the manager to observe updates.
