# gpmux-tokenizer

[English](README.md)

同步计算文本的 token 数，不依赖网络、文件存储或异步运行时。

```rust
use gpmux_tokenizer::Tokenizer;

let tokenizer = Tokenizer::for_model("gpt-5")?;
let tokens = tokenizer.count("hello world")?;
```

默认的 `local` 特性包含 tiktoken 和内置 DeepSeek V4 Pro 词表。GPT 系列优先使用 tiktoken，无法识别编码时使用 o200k。其余模型默认使用 DeepSeek V4 Pro。精简构建没有适用后端时，按每两个 Unicode 标量估算一个 token，向上取整。

`tokenizer.source().is_fallback()` 标明是否使用回退估算。文本计数不含聊天模板、填充、截断和额外特殊 token。计量时仍以上游实际报告为准。

内置词表在进程内共享。需要手动加载时，可以通过 `Vocabulary::from_bytes` 解析一次，再调用 `Tokenizer::from_vocabulary`。可选的自动下载和缓存由[网关词表管理器](../gpmux/src/tokenizers/README.md)负责。

DeepSeek 词表归属与许可证见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) 和 [LICENSE](assets/tokenizers/LICENSE)。
