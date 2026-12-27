# Local token estimates

`TokenizerManager::default()` is offline. It uses tiktoken for GPT-family models and the bundled DeepSeek V4 Pro encoder for other models. With file storage, an operator can also upload and download vocabularies, bind them to models and set a default.

The host deserializes `TokenizerConfig` and supplies a private [file operator](../../../gyrcora-file/README.md). The following is the configuration shape for an embedding host.

```toml
[tokenizer]
auto_download = true
endpoint = "https://huggingface.co"

# Optional exact model mapping. Repository path and revision come from configuration.
[tokenizer.models.my-model]
repo = "Qwen/Qwen3-32B"
revision = "main"
filename = "tokenizer.json"

# A vocabulary that an operator uploaded under this name.
[tokenizer.models.private-model]
upload = "private-model"

# For models without an entry, a catalog vocabulary or a built-in encoder.
[tokenizer.default]
upload = "private-model"
```

```rust
use gyrcora::{file, TokenizerManager, TokenizerConfig};

let config = TokenizerConfig { auto_download: true, ..Default::default() };
let files = file::filesystem("/srv/gyrcora/files")?;
let tokenizers = TokenizerManager::new(config, Some(files))?;
let count = tokenizers.count("qwen3-32b", "hello world").await?;
```

`count` loads and encodes on Tokio's blocking threads. Construct and run a manager with file storage on a native Tokio runtime with I/O and time enabled. The root path above belongs to the host. An S3 operator with a private bucket prefix can be supplied instead with the `s3` feature. Offline use needs no file operator.

- With `auto_download` off, a stored vocabulary is still used, and nothing is fetched on demand.
- Only [catalog entries](catalog.rs) and explicit mappings trigger downloads. Built-in GPT and DeepSeek V4 Pro selections retain priority. Unknown models stay offline. An endpoint override selects a trusted Hub-compatible mirror.
- A cold lookup returns the built-in estimate and starts a background cache lookup. An in-memory hit performs no file or network I/O. Multiple names for the same source URL share one encoder and one in-flight load per instance.
- `TokenizerManager::download` and `upload` store a vocabulary at the request of an operator. Uploads are under `uploads/` and an uploaded name is never replaced. A vocabulary bound by the configuration cannot be deleted.
- `TokenizerManager::sealed` takes a `Seal` for the access token of restricted repositories. The token is stored encrypted, sent only to the endpoint it was stored for, and never returned.
- Keys under `tokenizers/` include a digest of the full source URL, including the endpoint, revision and filename. Use a commit revision for a reproducible vocabulary. Files are parsed before replacing a valid cache entry.
- On demand, refresh after 24 hours. Within one process, an ETag check avoids downloading an unchanged vocabulary again. On failure, keep the previous encoder or use the fallback and retry on a later lookup after 1, 2, 4, ... minutes, capped at one hour. Downloads are limited to 64 MiB and two concurrent workers.
- `count.source` shows whether a count is an estimate. Existing tokenizer handles remain valid after replacement. Look up the next handle from the manager to observe updates.
