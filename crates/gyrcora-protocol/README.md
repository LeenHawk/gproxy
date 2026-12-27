# Protocol types

The [native wire models](src/wire/mod.rs) retain the v4 vendor field names, enum variants, nullability and Serde behavior. The [transport](src/transport.rs) carries HTTP metadata, streaming bodies, multipart parts and duplex connections. Generation IR is a separate, evolving representation for cross-protocol conversion.

| Native module | Examples |
| --- | --- |
| [OpenAI](src/wire/openai/mod.rs) | Chat, Responses, WebSocket events, Realtime, WebRTC forms, audio, images, video, files |
| [Claude](src/wire/claude/mod.rs) | Messages, content blocks, tools, streaming events, token counting, models, files |
| [Gemini](src/wire/gemini/mod.rs) | GenerateContent, Live, Interactions, embeddings, audio, Veo, files |

The optional `schema` feature derives JSON schemas. The `exhaustive` feature enables exhaustive matching in consumers. Normal native round trips preserve unknown fields in `Rest`.

The migrated wire sources retain their [MIT notice](LICENSE). The workspace pins Rust Nightly for `default_field_values`. Enable the feature in any consuming crate that uses the trailing `..` syntax.

## Constructing native requests

```rust
#![feature(default_field_values)]
use gyrcora_protocol::claude::generate_content::GenerateContentRequestBody;

let request = GenerateContentRequestBody {
    model: "example".into(),
    messages: vec![],
    max_tokens: 128,
    stream: Some(true),
    ..
};
```

Optional fields default to `None` and flattened extension fields default to an empty `Rest` map. Required nullable fields must still be supplied explicitly, including when their value is `None`. A nested `Option<Option<T>>` preserves absent, null and present values. These Rust construction defaults do not change Serde field requirements.

`Rest` uses a const-constructible `BTreeMap`. Explicit JSON objects such as tool parameters retain the `serde_json::Map` representation through `JsonObject`. The `exhaustive` feature controls enum matching only.

## Typed operations

[Operation markers](src/operation.rs) bind the native HTTP request, response and error types. Streaming operations also specify an event type. Duplex operations declare handshake, acceptance and both message directions separately. Use the marker’s `OPERATION` constant for routing. A type declaration does not guarantee that a channel supports the operation.

The [IR](../gyrcora-ir/README.md) and [mappings](../gyrcora-convert/src/codec.rs) live outside this crate. A same-dialect request can use its native type directly.
