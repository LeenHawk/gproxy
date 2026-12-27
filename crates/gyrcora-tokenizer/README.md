# gyrcora-tokenizer

[简体中文](README.zh-CN.md)

Synchronous text counting without network access, file storage or a task runtime.

```rust
# #[cfg(feature = "local")]
# {
use gyrcora_tokenizer::{Source, Tokenizer};

let gpt = Tokenizer::for_model("gpt-5")?;
assert_eq!(gpt.count("hello world")?, 2);
let other = Tokenizer::for_model("claude-sonnet-4")?;
assert_eq!(other.source(), Source::DeepSeekFallback);
# }
# Ok::<(), gyrcora_tokenizer::CountError>(())
```

The default `local` feature enables tiktoken for GPT-family names and the bundled DeepSeek V4 Pro encoder for other names. Unknown GPT encodings fall back to o200k. A slim build with no applicable encoder estimates one token per two Unicode scalars, rounded up. `source()` names the encoder and shows estimates. Counts do not include chat framing, padding, truncation or special tokens. They do not supersede provider-reported usage.

The built-in encoders are shared. To supply an already available tokenizer manually, call `Vocabulary::from_bytes` once, then `Tokenizer::from_vocabulary`. The [gateway manager](../gyrcora/src/tokenizers/README.md) handles optional downloads and caching.

See [third-party notices](THIRD_PARTY_NOTICES.md) and the [DeepSeek license](assets/tokenizers/LICENSE).
