# Native message rewrites

Compile the rules once with `Rules::new`. Start a context with `Rules::begin` for each request or WebSocket turn. The request and response can use different stages. Only a request edit that changes data activates its paired response edit.

| Stage | Request | Response |
| --- | --- | --- |
| `client` | Before protocol conversion | After conversion to the client dialect |
| `upstream` | After target encoding, before channel preparation | After channel normalization, before conversion |
| `wire` | After channel preparation, before final signing | Before channel normalization |

Use the same stage order on passthrough paths. Apply each stage exactly once per corresponding message. The execution layer owns signing, transport framing and content lengths. Pass decoded JSON records to the rewriter, never arbitrary stream chunks or conversion IR.

## Example

The following rule shortens an exact tool name in an upstream request and restores it in a client's tool call. The response path may differ from the request path.

```json
{
  "name": "tool-alias",
  "request": {
    "stage": "upstream",
    "when": "request.model == \"my-model\" && provider.channel == \"codex\"",
    "target": { "json": { "path": "tools.*.name" } },
    "action": { "replace": { "from": "filesystem_read", "to": "read" } }
  },
  "response": {
    "stage": "client",
    "when": "request.changed && response.status == 200",
    "target": { "json": { "path": "choices.*.message.tool_calls.*.function.name" } },
    "action": "restore"
  }
}
```

- Use `Rule::Request`, `Rule::Response` or `Rule::Paired`. Omit the unused side in JSON for a one-way edit. A paired response can also use its own set, replace or remove action.
- Replace compares the complete JSON value. Use unique aliases within a request. Restore only changes echoes equal to the replacement. A single JSON field set can also restore its captured original. An inserted field has no original value.
- A JSON target can specify an event name. Keep the same context across all related response events. Use separate contexts for concurrent turns.
- Fork the context after client edits for each retry and per upstream exchange. Carry the matching branch back with its response. Paired response edits run in reverse activation order within a stage, followed by standalone response edits in configuration order.
- Header and query edits use strings. Query edits are request-only. `apply` and `apply_with` return whether the unit changed.

## Conditions

Each edit accepts an optional boolean `when` from [gpmux-expression](../gpmux-expression/README.md). Supply host metadata via `Context::apply_with` and `Facts`. The shorter `apply` uses empty facts. An omitted condition is unconditional within its stage and target.

| Scope | Fields |
| --- | --- |
| All edits | `request.model`, `request.operation`, `request.dialect`, `request.streaming`, `caller.user`, `caller.team`, `caller.organization`, `event.type` |
| After target selection | `provider.id`, `provider.channel`, `credential.id`, `credential.tags.<tag>` |
| Response edits | `response.status`, `request.changed` |
| Paired response | `state.original` for an exact replacement or a captured single JSON field |
| Decoded data | `request.body.tools.0.name`, `response.body.model`, `request.headers.x_client`, `response.headers.content_type` |

Body paths read the current record for the active direction. On responses, request body paths use the snapshot explicitly supplied by the host. Headers are a host-approved projection with underscores mapped to hyphens. Sensitive header values are unavailable. The host should pass only metadata appropriate for the selected policy.

For a paired response, `request.changed` refers to its own request edit. For a standalone response it means any request edit changed the current branch. A paired response never runs if the request edit did not change anything, even with `when: "true"`.
