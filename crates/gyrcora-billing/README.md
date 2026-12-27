# gyrcora-billing

Policy evaluation and pricing are pure Rust. The [store](../gyrcora-store/README.md)
owns durable identities, upstream readings and ledger transactions. The native
[accounting adapter](../gyrcora/src/engine/accounting.rs) connects these to the
request lifecycle. A host supplies the authenticated user, configured
providers and catalog of public models.

## Scope and policies

Each request acts personally or for exactly one organization. A user may
belong to several organizations. Membership by itself never selects an
account. A key or OAuth grant keeps its original account across requests.
A session can select another account after membership verification.

A group selects users, provider instances, public products or native models.
Explicit channel membership includes future providers of the same type.
A selector can include IDs and groups, then exclude either. Omission means
any, an explicit empty selection matches nothing. All selectors in a rule
must hold for the same candidate.

This example policy allows members of Acme to use generation on a particular
provider group. It selects a price book for one upstream model and counts the
cost against a shared organization limit.

```json
{
  "revision": 4,
  "groups": {
    "providers": [
      {"id":"standard","name":"Standard","members":[{"id":"p1"},{"id":"p2"}]}
    ]
  },
  "permissions": [
    {"id":"acme_text","when":{"scope":{"only":["acme"]},
      "operations":["generate_content"],"providers":{"groups":["standard"]}},
      "then":{"effect":"allow","priority":20}}
  ],
  "prices": [
    {"id":"p1_fast","when":{"providers":{"ids":["p1"]},
      "upstream_models":{"ids":[{"provider":"p1","model":"fast-1"}]}},"then":{"book":"p1_list"}}
  ],
  "limits": [
    {"id":"acme_month","when":{"scope":{"only":["acme"]}},"then":"caller"}
  ]
}
```

Use this as the `rules` field of `engine::accounting::Config`. Define the
price book in `books` and the budget in `constraints`. For a USD 100 monthly budget
the constraint entry can be written as follows.

```json
{
  "acme_month": {
    "scope":"organization",
    "kind":{"budget":{"measure":{"money":"USD"},"maximum":100000000000,
      "enforcement":"soft","window":{"calendar":{"month":"Asia/Shanghai"}}}}
  }
}
```

- Permissions use the highest matching priority. A tie favors denial and
  no match denies. Key and grant ceilings, resource ownership and credential
  visibility bound the result. A delegated rule also needs a matching platform
  delegation for that organization. Only a trusted publisher may set
  delegations, ownership or rule order.
- The first matching price and scheduling rules win independently.
  Rewrites run in declaration order. All applicable limits count once.
  A price rule never grants access. Without one the cost is unknown and money
  budgets do not count the request. `"free"` instead of a book costs nothing.
- Use integers in billionths of the currency unit, and decimal strings for
  multipliers. A cost is rounded once, to the nearest billionth. Usage is priced when it is settled, at the price in force then.
  Posted amounts do not change. Empty, free, unpriced and incomplete measurements have distinct meanings.

## Host integration

1. Compile a complete configuration before publishing it. Authenticate through
   the store and pass the caller to `Accounting::caller`. For a verified OAuth
   token the host must enforce client, actor and audience and pass the
   operation ceiling derived from consent. Refresh authorization for each turn.
2. Create `engine::access::Access` for a public product and operation. Use
   `scheduling`, `target`, `facts` and `rules` to evaluate authorized routes.
   Only list a product if `Caller::can_call` finds a visible credential.
   Resolve opaque resource owners using `Identity::namespace`. A resource
   binding can narrow the selection further.
3. Read `Store::supply` once per candidate batch. Use the returned state to
   exclude blocked targets before sorting. Use `Accounting::prepare` on the
   actual post-rewrite target, then await `Prepared::admit`. Budgets
   can overshoot under concurrency. Only an authorized dispatch
   may be sent. Do not replay an existing or previously claimed unit.
4. Keep the logical call and its flow lease through all attempts. Renew
   concurrent permits on long operations. Finish each attempt's lease before
   reselecting, use `Work::Continue` with the original call, then finish the
   caller lease once. Cancel leases only if no work was sent. A transport
   timeout alone cannot prove that a provider consumed nothing.
5. An attempt is one upstream dispatch with one cost. A retry has its own, and
   the budgets of the caller count both. A failure without reported usage costs
   nothing. Use stable IDs for attempts, socket responses and video jobs. Scope
   external claims to the provider, account and stable session or job.
   Record the dispatch with `mark_sent`. Hand off metering reports to a task
   that awaits `Accounting::settle`, including on stream drop. Keep the raw
   record ID equal to the attempt ID and use a higher version for a correction.
   A replay reuses its version.
6. Resolve interrupted units through `unfinished` and upstream evidence.
   Release only work known to be unsent. Mark irrecoverable gaps unknown.
   Evidence lost before durable handoff cannot be reconstructed from logs.

The native account API is mounted with `Management::with_accounts`.
Return `management::accounts::SignIn` only after interactive authentication.
The optional `gyrcora-organization` header selects the session account. The
routes under `/admin/api` cover account selection, organizations, members,
keys and `billing/stats`. A key replacement must include both
`policy_id` and `expires_at_ms`. Explicit null clears that restriction.
