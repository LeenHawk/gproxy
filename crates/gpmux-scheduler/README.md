# Scheduling

Use `Policy::validate_expressions` before activating a snapshot. Match requests in declaration order, filter providers and credentials separately, then sort eligible candidates with `Selection::sort`.

| Scope | Example |
| --- | --- |
| Rule | `caller.organization == "acme" && caller.groups.beta && request.streaming` |
| Provider filter | `provider.healthy && provider.available_slots > 0` |
| Provider order key | `provider.weight * 100 - provider.first_token_millis - provider.active_requests * 2` |
| Credential filter | `credential.healthy && conversion.lossless && credential.remaining_quota > 0` |
| Credential order key | `credential.quota_reset_millis` |

Group membership is boolean. Use `caller.groups.<id>` and `model.groups.<id>` at request scope, `provider.groups.<id>` at provider scope and `upstream.groups.<id>` at credential scope. The model is the public product. The upstream group refers to the native model. A personal request has no `caller.organization`.

Request scope also exposes `caller.user`, `request.model` and `request.operation`. Provider scope adds `provider.id`, `provider.pool` and metrics. Credential scope also exposes `credential.id`, `conversion.path`, `session.affinity` and credential metrics. The metric names are `weight`, `active_requests`, `available_slots`, `first_token_millis`, `remaining_quota`, `quota_reset_millis` and `estimated_calls`.

## Filter, order, select and fall back

The same [read-only expressions](../gpmux-expression/README.md) work in filters and order keys. Each order entry accepts a single field or a numeric formula. Keys are compared in declaration order. Missing values sort last for both directions. Ties continue to the next key.

This provider selection prioritizes lower latency. Only a tie lets the higher weight decide.

```json
{
  "filter": "provider.healthy && provider.available_slots > 0",
  "order": [
    { "asc": "provider.first_token_millis" },
    { "desc": "provider.weight" }
  ],
  "select": "first"
}
```

This alternative trades 50 milliseconds of latency for one fewer active request.

```json
{
  "order": [
    { "asc": "provider.first_token_millis + provider.active_requests * 50" }
  ],
  "select": "first"
}
```

Omit `order` for an unordered selection such as `{"select":"round_robin"}`. Selectors are `first`, `round_robin`, `random` and `weighted_random`. If keys are configured, select among candidates tied for the best position. The engine checks replay safety before applying the strategy's failure fallback. Conversion errors are terminal.
