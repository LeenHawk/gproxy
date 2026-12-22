# Protocol types

The [native wire models](src/wire/mod.rs) retain the v4 vendor field names, enum variants, nullability and Serde behavior. The [transport](src/transport.rs) carries HTTP metadata, streaming bodies, multipart parts and duplex connections. Generation IR is a separate, evolving representation for cross-protocol conversion.

| Native module | Examples |
| --- | --- |
| [OpenAI](src/wire/openai/mod.rs) | Chat, Responses, WebSocket events, Realtime, WebRTC forms, audio, images, video, files |
| [Claude](src/wire/claude/mod.rs) | Messages, content blocks, tools, streaming events, token counting, models, files |
| [Gemini](src/wire/gemini/mod.rs) | GenerateContent, Live, Interactions, embeddings, audio, Veo, files |

The optional `schema` feature derives JSON schemas. The `exhaustive` feature enables exhaustive matching in consumers. Normal native round trips preserve unknown fields in `Rest`. Calling `DeclaredFields::into_declared` explicitly removes extension bags and must not be an automatic IR decoding step.

The migrated wire sources retain their [MIT notice](LICENSE). The companion [derive crate](../gpmux-protocol-macros/src/lib.rs) supplies builders and declared-field traversal.

## Generation IR review guide

The IR preserves meaning across dialects. A wire codec remains responsible for the exact request, response and event syntax of its dialect. This table describes types available for mapping. It makes no claim of implemented conversions.

| Source concept | IR location | Distinction to preserve |
| --- | --- | --- |
| Responses instructions, Claude system blocks, Gemini system instruction | [Input.instructions](src/generation/request.rs) | Keep instructions separate from ordered input items |
| Responses previous response, conversation, Claude thread, Gemini continuation | [Continuation](src/generation/request.rs) | Resolve ownership only after choosing a compatible path |
| Gemini cachedContent and prompt cache hints | [Context](src/generation/request.rs) | A reference to content can change the prompt. A cache key alone cannot reconstruct it |
| Chat sampling, Gemini generationConfig | [Sampling](src/generation/request.rs) | Missing, null and explicit zero remain distinct |
| Claude thinking, Gemini thinkingBudget and thinkingLevel, Responses reasoning | [Reasoning](src/generation/request.rs) | Retain exact token budgets independently of effort and summary preferences |
| Responses text format, Chat response_format, Gemini response modalities | [OutputConfig](src/generation/request.rs) | Preserve schema constraints and requested media parameters |
| Responses ordered items and Claude content blocks | [ItemBody and Content](src/generation/content.rs) | Keep tool calls and results at their original level |
| Configuration changes, compaction, multi-agent messages | [ItemBody](src/generation/content.rs) | Preserve the exact position in history |
| Claude redacted thinking, Gemini thoughtSignature, Responses encrypted_content | [Thought, Part and Sealed](src/generation/content.rs) | Bind opaque data to its source and originating content |
| Function, custom, hosted and MCP tools | [ToolKind and ToolChoice](src/generation/tools.rs) | Declaration, execution location, invocation and result are distinct |
| Responses item ID and call ID | [Item](src/generation/content.rs), [ToolCall](src/generation/tools.rs) | Correlate stream items and tool results independently |
| Chat choices, Gemini candidates, Responses output | [Candidate](src/generation/response.rs) | Retain candidate boundaries, finish reason, safety and ordered items |
| Claude cache counters, Gemini modality counts, Chat token details | [Usage](src/generation/response.rs) | Missing counts are unknown. Avoid double-counting cached input |
| Argument fragments, reasoning, citations, partial images, usage updates | [EventBody and Delta](src/generation/event.rs) | A delta can precede an ID or complete JSON. Distinguish snapshots from increments |

### Open IR coverage

Versioned computer actions, full hosted-tool payloads, provider-specific diagnostics, fallback billing and detailed media processing still need typed definitions. Keep the exact source path and value for unmodeled fields. Any codec must report how it handled them. An extension must never be forwarded to another issuer by default.

The [conversion diagram](../gpmux-convert/ir.svg) shows where assessment, state access and conversion occur.
