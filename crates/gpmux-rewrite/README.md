# Standard upstream rewrites

Rules see the selected upstream protocol. Native Claude Messages and a Chat request converted to Messages use the same Messages rules. A request is edited after target encoding and before channel preparation. A response is edited after channel normalization and before client conversion. Client payloads, IR and private network frames have no rewrite hooks.

## Independent rules

Each rule names one request or response edit. Its action applies to every place in `targets`, which are all of one kind. The condition is evaluated once, before the first of them. Use unique names containing ASCII letters, digits and underscores. Rules run in declaration order within each direction and unit. Each edit sees previous edits. If a chain of renames needs reversing, declare the inverses in reverse order.

This example renames a tool and changes the model. Two response rules can restore the name in different representations. A third requires both request changes.

```json
[
  {
    "name": "tool",
    "request": {
      "when": "request.dialect == \"claude\" && request.operation == \"generate_content\"",
      "targets": [{ "json": { "path": "tools.*.name" } }],
      "action": { "replace": { "from": "filesystem_read", "to": "read" } }
    }
  },
  {
    "name": "alias",
    "request": {
      "targets": [{ "json": { "path": "model" } }],
      "action": { "replace": { "from": "my-model", "to": "native" } }
    }
  },
  {
    "name": "whole_tool",
    "response": {
      "targets": [{ "json": { "path": "content.*.name" } }],
      "action": { "restore": "tool" }
    }
  },
  {
    "name": "stream_tool",
    "response": {
      "targets": [{ "json": { "path": "content_block.name", "event": "content_block_start" } }],
      "action": { "restore": "tool" }
    }
  },
  {
    "name": "both",
    "response": {
      "when": "changed.tool && changed.alias && response.status == 200",
      "targets": [{ "json": { "path": "model" } }],
      "action": { "restore": "alias" }
    }
  }
]
```

- `changed.name` means that the named edit actually changed data. A skipped rule or an identical replacement never activates it. `request.changed` refers to any request edit in the current exchange.
- `original.name` reads the original scalar of the first change. `restore` compares the current value with the recorded replacement and only restores matching echoes. Use unique aliases. A wildcard set cannot identify which original belongs to an echo. Use exact replacements for reversible wildcard edits.
- `restore` cannot tell apart the originals of a `set` with several targets. An exact `replace` has the same original in all of them.
- `capture` has a single target and takes one JSON value, including an explicit null, without changing the payload. A later capture with the same name in a stream replaces the earlier value. `vars.name` reads the captured scalar in predicates. `set_from` copies the captured JSON value. A missing source skips the copy.
- `{"replace_match": {"pattern": "\\bfoo\\b", "with": "bar"}}` replaces every match of a regular expression within a text. `$1` and `${name}` stand for groups. It works on JSON texts, headers and queries, and cannot be restored.
- `insert` puts a value into a list before the position that ends the path, such as `input.0`. It does nothing unless the parent is a list.
- JSON targets support dot paths, indexes and single-level wildcards. Header and query mutations accept strings. Queries are request-only. Capture and set_from target JSON. Restore supports JSON and matching text headers. Match conditions can gate edits of any target.
- To migrate an earlier paired rule, split it into named request and response rules. Use a named restore or guard the response with `changed.name`. Remove the former `stage` key and check paths against the upstream schema.

## Multiple calls in one attempt

Compile each rule set once with `Rules::new`. Use `Rules::begin` for a standalone call. For conversions with multiple calls, create one `Attempt` per selected target attempt or WebSocket turn. Never reuse it across retries or provider changes.

For example, both uploads can use the same response rule.

```json
[
  {"name":"file_id","response":{"targets":[{"json":{"path":"id"}}],"action":"capture"}}
]
```

Two later generation calls can each read both uploads. Step names distinguish identical rule names.

```json
[
  {"name":"first","request":{"targets":[{"json":{"path":"files.0.id"}}],"action":{"set_from":"left.file_id"}}},
  {"name":"second","request":{"targets":[{"json":{"path":"files.1.id"}}],"action":{"set_from":"right.file_id"}}},
  {"name":"confirm","response":{"when":"changed.first && changed.second && vars.left.file_id != vars.right.file_id","targets":[{"json":{"path":"metadata.bound"}}],"action":{"set":true}}}
]
```

1. Call `attempt.begin(&rules)` for each upload. Each call has private writes and an immutable snapshot of previously published steps.
2. Pass each context through [prepare and normalize](../gpmux/src/engine/upstream.rs). Pass decoded streaming events to the matching context until completion. Never process arbitrary byte chunks as JSON.
3. The executor calls `attempt.publish("left", left_context)` and `attempt.publish("right", right_context)` only after success. Drop failed, cancelled or partial exchanges. Publishing consumes the context. Duplicate step names are rejected.
4. Start each dependent call after its inputs are published. Use `changed.step.name`, `original.step.name` and `vars.step.name` in conditions. In `set_from` and `restore`, use `step.name` directly. Already running siblings never see later publications. The executor owns dependencies and scheduling.

## Conditions

Each edit accepts an optional read-only [expression](../gpmux-expression/README.md). The engine supplies selected target metadata through `Facts`. The short `apply` method has no external facts. Both apply methods report actual mutations.

| Scope | Fields |
| --- | --- |
| Both directions | `request.model`, `request.operation`, `request.dialect`, `request.streaming`, `caller.user`, `caller.groups.<id>`, `model.groups.<id>`, `provider.groups.<id>`, `upstream.groups.<id>`, `caller.organization`, `provider.id`, `provider.channel`, `credential.id`, `request.headers.x_client`, `request.body.tools.0.name` |
| Response only | `response.status`, `request.changed`, `response.headers.content_type` |
| JSON targets only | `event.type` in both directions, `response.body.model` in responses |

An edit with a condition outside its scope does not compile. A field without a value never matches.

- `request.headers` are the headers of the caller, without credentials. They stay the same after protocol conversion and header edits. On a WebSocket they come from the handshake. Header underscores map to hyphens. Sensitive header values are unavailable.
- `request.body` in a request edit of a JSON target is the current record. Everywhere else it is the upstream request after conversion and before the first edit. Uploads and other bodies that are not JSON have no fields. On a WebSocket it is the client frame that began the turn. A handshake has no body.
- `response.headers` are those of the normalized reply before any edit. WebSocket frames have neither these nor `response.status`.
- `response.body` is the current record: the whole reply or one streamed event.

The host records these parts as they pass: `Rules::caller_headers` before the exchange begins, `Context::observe_request` before the first edit and `Context::observe_reply` before the reply is decoded. Only the scalar values that a condition names are kept. A JSON request is decoded for this only if a selected rule reads it and can still match.
