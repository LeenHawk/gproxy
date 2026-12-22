# Protocol types

The [native wire models](src/wire/mod.rs) retain the v4 vendor field names, enum variants, nullability and Serde behavior. The [transport](src/transport.rs) carries HTTP metadata, streaming bodies, multipart parts and duplex connections. Generation IR is a separate, evolving representation for cross-protocol conversion.

| Native module | Examples |
| --- | --- |
| [OpenAI](src/wire/openai/mod.rs) | Chat, Responses, WebSocket events, Realtime, WebRTC forms, audio, images, video, files |
| [Claude](src/wire/claude/mod.rs) | Messages, content blocks, tools, streaming events, token counting, models, files |
| [Gemini](src/wire/gemini/mod.rs) | GenerateContent, Live, Interactions, embeddings, audio, Veo, files |

The optional `schema` feature derives JSON schemas. The `exhaustive` feature enables exhaustive matching in consumers. Normal native round trips preserve unknown fields in `Rest`. Calling `DeclaredFields::into_declared` explicitly removes extension bags and must not be an automatic IR decoding step.

The migrated wire sources retain their [MIT notice](LICENSE). The companion [derive crate](../gpmux-protocol-macros/src/lib.rs) supplies builders and declared-field traversal.

## Typed operations

[Operation markers](src/operation.rs) bind the native HTTP request, response and error types. Streaming operations also specify an event type. Duplex operations declare handshake, acceptance and both message directions separately. Use the marker’s `OPERATION` constant for routing. A type declaration does not guarantee that a channel supports the operation.

The [IR](../gpmux-ir/README.md) and [mappings](../gpmux-convert/src/codec.rs) live outside this crate. A same-dialect request can use its native type directly.
