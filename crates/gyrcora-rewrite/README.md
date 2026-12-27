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
- `merge` adds the fields of an object to the one at the path, level by level. A null in it is stored as null. In a header it adds an entry to a list separated by commas, unless the entry is there already.
- `insert` puts a value into a list before the position that ends the path, such as `input.0`. It does nothing unless the parent is a list.
- JSON targets support dot paths, indexes and single-level wildcards. Header and query mutations accept strings. Queries are request-only. Capture and set_from target JSON. Restore supports JSON and matching text headers. Match conditions can gate edits of any target.
- To migrate an earlier paired rule, split it into named request and response rules. Use a named restore or guard the response with `changed.name`. Remove the former `stage` key and check paths against the upstream schema.

## The whole body

The target `"body"` stands for the whole body, or for one event of a stream. It has its own actions. None of them can be restored.

- `{"replace_match": {"pattern": "\\s+$", "with": ""}}` runs over the text of the body as it was sent, including names and quotes. It is skipped if the outcome is no longer valid JSON. It also works on bodies of the type `text/*`, but not on uploads that are passed on while they arrive.
- `{"json_patch": [{"op": "remove", "path": "/user"}]}` applies the steps of a JSON Patch ([RFC 6902](https://www.rfc-editor.org/rfc/rfc6902)). If one step does not fit, none is applied.
- `{"system_text": {"text": "Answer briefly.", "position": "append"}}` adds text to the system prompt. `position` is `prepend` or `append`. It finds the place for the dialect of the request: Claude, Gemini, Chat or Responses. Requests only.
- `{"cache_breakpoint": {"target": "message", "index": -1, "ttl": "1h"}}` marks the place up to which the upstream caches the prompt. `target` is `global`, `system`, `message` or `tools`. `index` counts from 1, or from the end if it is negative. Null stands for the last one. `ttl` is `5m` or `1h` for Claude and `30m` or `12h` for OpenAI. Null leaves it to the upstream. Requests to Claude, Chat and Responses only.

```json
[
  {"name":"brief","request":{"when":"request.operation == \"generate_content\"","targets":["body"],"action":{"system_text":{"text":"Answer briefly.","position":"append"}}}}
]
```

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
2. Pass each context through [prepare and normalize](../gyrcora/src/engine/upstream.rs). Pass decoded streaming events to the matching context until completion. Never process arbitrary byte chunks as JSON.
3. The executor calls `attempt.publish("left", left_context)` and `attempt.publish("right", right_context)` only after success. Drop failed, cancelled or partial exchanges. Publishing consumes the context. Duplicate step names are rejected.
4. Start each dependent call after its inputs are published. Use `changed.step.name`, `original.step.name` and `vars.step.name` in conditions. In `set_from` and `restore`, use `step.name` directly. Already running siblings never see later publications. The executor owns dependencies and scheduling.

## Conditions

Each edit accepts an optional read-only [expression](../gyrcora-expression/README.md). The engine supplies selected target metadata through `Facts`. The short `apply` method has no external facts. Both apply methods report actual mutations.

| Scope | Fields |
| --- | --- |
| Both directions | `request.model`, `request.operation`, `request.dialect`, `request.streaming`, `request.transport`, `model.id`, `caller.user`, `caller.groups.<id>`, `model.groups.<id>`, `provider.groups.<id>`, `upstream.groups.<id>`, `caller.organization`, `provider.id`, `provider.channel`, `credential.id`, `request.headers.x_client`, `request.header_lines`, `request.body.tools.0.name` |
| Response only | `response.status`, `request.changed`, `response.headers.content_type` |
| JSON and body targets only | `event.type` in both directions, `response.body.model` in responses |

An edit with a condition outside its scope does not compile. A field without a value never matches.

- `request.model` is the name of the model upstream, `model.id` the public name that was asked for.
- `request.transport` is `http` or `websocket`.
- `request.headers` are the headers of the caller. They stay the same after protocol conversion and header edits. On a WebSocket they come from the handshake. Header underscores map to hyphens. A header that was sent several times matches if one of its values does.
- `request.header_lines` holds each of these headers as `name: value`, with the name in lower case. Use it with `=~` to look for headers whose name is not fixed.
- Headers with a credential, such as `authorization` and `x-api-key`, show `sha256:` and the digest of the credential in hexadecimal. A scheme such as `Bearer` stays in front. `request.headers.x_api_key == "sha256:…"` recognizes one key without storing it. Such headers of a reply are unavailable.
- `request.body` in a request edit of a JSON or body target is the current record. Everywhere else it is the upstream request after conversion and before the first edit. Uploads and other bodies that are not JSON have no fields. On a WebSocket it is the client frame that began the turn. A handshake has no body.
- `response.headers` are those of the normalized reply before any edit. WebSocket frames have neither these nor `response.status`.
- `response.body` is the current record: the whole reply or one streamed event.
- `event.type` is the name of the streamed event, or its `type` field. It is empty if there is neither. A whole body has no `event.type`, so `!has(event.type)` selects those.

`body` is a second condition of an edit with JSON or body targets. It is a [JMESPath](https://jmespath.org) expression on the current record and has to yield `true`:

```json
[
  {"name":"many_tools","request":{"body":"length(tools) > `3`","targets":[{"json":{"path":"tool_choice"}}],"action":{"set":"auto"}}}
]
```

The host records these parts as they pass: `Rules::caller_headers` before the exchange begins, `Context::observe_request` before the first edit and `Context::observe_reply` before the reply is decoded. Only the scalar values that a condition names are kept. A JSON request is decoded for this only if a selected rule reads it and can still match.
