# Scheduling

Call `Policy::validate_expressions` before activating a snapshot, then share one `Runtime` between all requests. Each `Scheduler::decide` call evaluates one policy against one snapshot. It is synchronous and performs no I/O.

| Scope | Example |
| --- | --- |
| Rule | `caller.organization == "acme" && caller.groups.beta && request.streaming` |
| Provider filter | `provider.healthy && provider.available_slots > 0` |
| Provider order key | `provider.weight * 100 - provider.first_token_millis - provider.active_requests * 2` |
| Credential filter | `credential.healthy && credential.remaining_quota > 0` |
| Credential order key | `credential.quota_reset_millis` |

Group membership is boolean. Use `caller.groups.<id>` and `model.groups.<id>` at request scope, `provider.groups.<id>` at provider scope and `upstream.groups.<id>` at credential scope. The model is the public product. The upstream group refers to the native model. A personal request has no `caller.organization`.

Request scope also exposes `caller.user`, `request.model` and `request.operation`. Provider scope adds `provider.id`, `provider.pool` and metrics. Credential scope also exposes `credential.id`, `session.affinity` and credential metrics. The metric names are `weight`, `active_requests`, `available_slots`, `first_token_millis`, `remaining_quota` and `quota_reset_millis`.

A candidate does not say whether it needs a protocol conversion. The conversion of a request to a target is fixed in code, so a policy can neither select nor configure one.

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

Omit `order` for an unordered selection such as `{"select":"round_robin"}`. The selector only decides between targets tied for the best position on every key.

| `select` | Choice among ties |
| --- | --- |
| `first` | The earliest in the snapshot |
| `round_robin` | The least recently selected. Turns are shared by all rules and requests of the `Runtime`, and count selections rather than completed calls |
| `random` | Uniform |
| `weighted_random` | Proportional to `weight`. A missing weight counts as 1, and a weight of 0 excludes the target |

## Decision order

1. The first matching rule supplies the strategy, otherwise `default` applies.
2. The lowest `tier` with a usable candidate in any pool of the strategy is chosen. Nothing below considers another tier.
3. With `prefer_session`, candidates marked `session_affinity` are tried first, across the pools of the strategy in order. If none is usable, selection continues normally.
4. Pools are tried in order, and the first one with a usable candidate wins. An empty `pools` list treats all providers as a single pool.
5. A provider is selected among those with at least one usable credential, then a credential within that provider. Extra credentials do not increase the share of a provider.

### Credential strategy of a provider

A `Provider` with a `credential_strategy` replaces `select` for its own credentials. Tiers, pools, filters, `order`, `on_failure` and a `weight` of 0 with `weighted_random` keep their effect. Only credentials tied for the best position take part. Other weights are not used.

| Strategy | Choice among ties |
| --- | --- |
| `round_robin` | The least recently selected |
| `earliest_reset` | The lowest `quota_reset_millis`, then the least recently selected. Credentials without a known reset come last |
| `sticky` | A stable hash of `DecisionView::session` and the credential ID. Without a session, the least recently selected |
| `round_robin_affinity` | The one marked `session_affinity`, even ahead of `order`. Otherwise the least recently selected |

With `prefer_session`, the first three keep the session on its provider and native model, but not on one credential.

A provider that serves the request with several native models appears once per model, each with its own tier and weight.

A target with `available_slots` of 0 is never selected. A missing value means no known limit. Other metrics, including `healthy`, exclude a target only through a filter.

```json
{
  "rules": [],
  "default": {
    "pools": ["main", "backup"],
    "prefer_session": true,
    "providers": { "filter": "provider.healthy", "select": "weighted_random" },
    "credentials": { "filter": "credential.healthy", "select": "round_robin" },
    "on_capacity": { "WaitMillis": 2000 },
    "on_failure": "NextCredential"
  }
}
```

## Without a usable candidate

| Situation | Action |
| --- | --- |
| A candidate would qualify with free slots and no active requests | `WaitUntil` for `WaitMillis`, limited by the deadline. `Stop` if `on_capacity` is `Stop` or the deadline has passed |
| Anything else, including an empty snapshot | `Stop` |

A filter such as `provider.available_slots > 0` or `credential.active_requests < 8` therefore still permits waiting. All pools must be exhausted before a request waits.

`Trigger::Retry` limits the candidates according to `on_failure`.

| `on_failure` | Candidates after a failure |
| --- | --- |
| `Stop` | None |
| `SameCredential` | The failed credential |
| `NextCredential` | Other credentials of the same provider and native model |
| `NextProvider` | Other providers, starting again from the first pool |
| `NextCandidate` | Like `NextCredential`. If none is usable, any other candidate, including other models of the same provider, from the lowest tier |

## Engine responsibilities

- Check `attempts_left` before asking for a decision. The scheduler does not count attempts.
- Send `Retry` only after an upstream failure that is safe to replay. A conversion error ends the request without another decision.
- Remove targets of earlier attempts from the snapshot. Keep the one named by the current `Retry`, because `SameCredential` selects it again.
- A decision reserves nothing. Acquire the permit for the selected ID, and decide again with a fresh snapshot if that fails.
- After `WaitUntil`, decide again on a capacity change or when the time is reached. Pass that time as the new `deadline` until a candidate is selected, otherwise every wake starts a full wait. Use `CapacityChanged`, or repeat the same `Retry` if the wait followed a failure.
