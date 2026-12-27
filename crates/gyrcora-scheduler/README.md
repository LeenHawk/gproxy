# Scheduling

Share one `Runtime` between all requests. `Runtime::decide` chooses one target from one snapshot. It is synchronous and performs no I/O.

1. The lowest `tier` with a usable candidate is chosen. Higher tiers are backups.
2. With `prefer_session`, targets marked `session_affinity` are tried first.
3. Within the tier the provider models take turns, each as often as its `weight` says, then a credential of that provider. Extra credentials do not increase the share of a provider.

Turns are counted per public model, and equal weights are plain round robin. A missing weight counts as 1 and a weight of 0 excludes the target. So does `available_slots` of 0, until a slot is free. A provider that serves the request with several native models appears once per model, each with its own tier and weight.

## Rules

`Scheduling::validate` checks every rule when configuration loads. `Scheduling::policy` gives the settings of one request: the first enabled rule whose `when` matches, on top of the settings for all requests. A rule can replace `prefer_session`, `on_capacity` and `on_failure`, lower the number of `attempts`, and replace what the settings say about `providers` and `credentials`:

- `filter` excludes targets. The lowest tier with a target left serves.
- `order` compares the targets of that tier, key by key. Weights decide between those that are still tied. Missing values come last.

A rule without a `filter` or an `order` keeps that part of the settings. The order `{ "asc": "0" }` ties all targets, which leaves the choice to the weights.

All of them are [read-only expressions](../gyrcora-expression/README.md).

| Scope | Names |
| --- | --- |
| `when` | `caller.user`, `caller.organization`, `caller.groups.<id>`, `request.model`, `request.operation`, `request.streaming`, `model.groups.<id>` |
| `providers` | also `provider.id`, `provider.groups.<id>` and the metrics of `provider` |
| `credentials` | also `credential.id`, `upstream.groups.<id>`, `session.affinity` and the metrics of `credential` |

The metrics are `weight`, `active_requests`, `available_slots`, `first_token_millis`, `remaining_quota` and `quota_reset_millis`.

```json
{
  "name": "",
  "when": "caller.groups.vip && request.streaming",
  "providers": { "filter": "provider.id == \"openai\"", "order": [{ "asc": "provider.first_token_millis" }] },
  "credentials": { "order": [{ "desc": "credential.remaining_quota" }] },
  "on_failure": "NextProvider"
}
```

## Credentials of a provider

| `credential_strategy` | Choice |
| --- | --- |
| none | The one of the session with `prefer_session`, otherwise turns by `weight` |
| `round_robin` | The least recently selected |
| `earliest_reset` | The lowest `quota_reset_millis`, then the least recently selected. Credentials without a known reset come last |
| `sticky` | A stable hash of the session and the credential ID. Without a session, the least recently selected |
| `round_robin_affinity` | The one marked `session_affinity`. Otherwise the least recently selected |

With `prefer_session`, `round_robin`, `earliest_reset` and `sticky` keep the session on its provider and native model, but not on one credential.

## After a failure

| `on_failure` | Candidates |
| --- | --- |
| `Stop` | None |
| `SameCredential` | The failed credential |
| `NextCredential` | Other credentials of the same provider and native model |
| `NextProvider` | Other providers |
| `NextCandidate` | Like `NextCredential`. If none is usable, any other candidate, from the lowest tier |

## Without a usable candidate

If a target would qualify with a free slot, `on_capacity` decides between `WaitUntil`, limited by the deadline, and `Stop`. Otherwise the decision is `Stop`.

## Engine responsibilities

- Limit the number of attempts, to `Policy::attempts` if set. The scheduler does not count them.
- Pass `failed` only after an upstream failure that is safe to replay. A conversion error ends the request without another decision.
- Remove targets of earlier attempts from the snapshot. Keep the one named by `failed`, because `SameCredential` selects it again.
- A decision reserves nothing. Acquire the permit for the selected ID, and decide again with a fresh snapshot if that fails.
- After `WaitUntil`, decide again on a capacity change or when the time is reached. Pass that time as the new `deadline` until a candidate is selected, otherwise every wake starts a full wait.
