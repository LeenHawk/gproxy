# Operator API

`gproxy_axum::operator::Operator` authenticates database users and the bootstrap
administrator supplied by the host.

```rust
let operator = Operator::new(manager, credentials, user_id, token)
    .with_logs(log_store); // optional, log routes return 503 without it
let management = operator.management();
```

## Security boundary

- The host supplies a random administrator key of at least 32 bytes.
  Keep it private. It works as a management bearer key and authorizes initial
  password setup. Gateway API keys are separate and cannot open sessions.
- `GET /admin/api/operator/setup` reports whether initial setup is available.
  `POST /admin/api/operator/setup` accepts the administrator key as bearer
  authorization and a JSON body containing `password`. It can initialize the
  administrator only once. Passwords use salted Argon2id hashes.
- `POST /admin/api/operator/login` accepts a JSON username and password.
  The returned session token is sent as bearer authorization. Cookies are
  ignored and cross-site browser submissions are refused.
- Sessions last 30 days or until logout. The database keeps a digest of the
  token, so they survive a restart and work on every instance. A password reset
  or suspension ends all sessions of that user.
- Every request checks that the user is enabled. The CLI creates the operator
  on first initialization of a new database.
- Every operator route acts for the personal account and needs its own rule in
  the management policy, on all resources or on the listed ID:

  | Route | Action |
  | --- | --- |
  | `credentials`, `upstreams` | `manage_credentials` |
  | `credentials/{id}/enabled` | `manage_credentials` and `manage_configuration` |
  | `profiles/{name}/credentials/{id}/*` | `manage_credentials` |
  | `profiles/{name}/credentials/{id}/paid-usage` | `manage_credentials` and `manage_configuration` |
  | `routing` | `manage_credentials` |
  | `users`, `users/{id}`, `users/{id}/password`, `users/{id}/enabled` | `manage_users` |
  | `GET oauth/clients` | `view_configuration` |
  | Other `oauth/clients` requests | `manage_configuration` |
  | `logs`, `logs/{id}`, `audit` | `view_logs` |
  | `logs/delete` | `view_logs` and `manage_configuration` |
  | `logs/{id}/bodies/{direction}` | `view_logs` and `view_log_bodies` |
  | `usage` | `view_usage` |
  | `billing/pending?side=sale` | `view_billing` |
  | `billing/pending?side=cost` | `view_costs` |

- Identity comes from the token alone. `/admin/api/operator/*` ignores
  `gproxy-organization`. The account routes accept it only for organizations the
  operator belongs to.
- Every request that changes something is added to the audit log after it was
  answered: user, key, organization, client address, method and route, object
  and status. Bodies and query strings are never recorded. Failed sign-ins are
  recorded, other requests without a valid credential are not. Events are
  deleted together with request records of the same age.
- Users read their own request records with `GET /admin/api/account/requests`
  (`view_usage` on their own account) and manage the applications they
  authorized with `/admin/api/account/authorizations`.
- Users manage their own upstream credentials with
  `/admin/api/account/credentials` (`manage_credentials` on their own account).
  With `gproxy-organization` the routes act for the organization, which takes the
  owner or administrator role. The address in `token_uri` of a service account has
  to be one of Google.
- Only the routes that end in `/secret` return a stored secret, and the export if
  asked. They are `POST` requests, so the audit log has them. Users read their own
  gateway keys. Reading a key of another user takes the rights to issue one for
  them. Reading an upstream credential takes `manage_configuration` as well. No
  response contains the master key.
- Listen on loopback, [serve HTTPS](../cli/README.md#https) or put TLS in front.

## Requests

```sh
BASE=http://127.0.0.1:8787/admin/api/operator

# Supply a protected JSON file containing username and password.
curl -X POST "$BASE/login" -H "Content-Type: application/json" --data-binary @login.json
AUTH="Authorization: Bearer $SESSION"
curl "$BASE/users" -H "$AUTH"
# POST /users creates a user with username and password.
# PUT /users/{id}/password resets their password. POST /logout ends a session.

# Upstream credentials. `secret` is an API key or OAuth JSON as text.
curl "$BASE/credentials" -H "$AUTH"
curl -X POST "$BASE/credentials" -H "$AUTH" -H "Content-Type: application/json" \
  -d '{"id":"openai-main","secret":"..."}'
curl -X PUT "$BASE/credentials/openai-main" -H "$AUTH" -H "Content-Type: application/json" \
  -d '{"secret":"...","expected_version":1}'
curl -X PUT "$BASE/credentials/openai-main/enabled" -H "$AUTH" \
  -H "Content-Type: application/json" -d '{"enabled":false}'
curl -X DELETE "$BASE/credentials/openai-main" -H "$AUTH"

# Read the stored secret.
curl -X POST "$BASE/credentials/openai-main/secret" -H "$AUTH"
# Forget a rejection, failures and the limits that stop requests.
curl -X POST "$BASE/credentials/openai-main/unblock" -H "$AUTH"

# Enable or disable a registered user. The operator cannot disable itself.
curl -X PUT "$BASE/users/alice/enabled" -H "$AUTH" \
  -H "Content-Type: application/json" -d '{"enabled":false}'

# Upstream health and allowances of the configured credentials.
curl "$BASE/upstreams" -H "$AUTH"

curl "$BASE/logs?side=downstream&limit=50" -H "$AUTH"
curl "$BASE/logs/$ID" -H "$AUTH"
curl "$BASE/logs/$ID/bodies/response?turn=0" -H "$AUTH"
curl "$BASE/usage?provider=openai&from_ms=0" -H "$AUTH"
curl "$BASE/billing/pending?side=cost&state=unknown" -H "$AUTH"
```

- Lists take `limit` (default 100, at most 500). For the next page, send the
  time and ID of the last item as `before_ms` and `before_id`.
- `logs` filters: `side`, `user_id`, `key_id`, `operation`, `model`,
  `provider`, `credential_id`, `outcome`, `status`, `from_ms`, `until_ms`.
  Log lists and details carry metadata and body sizes. Content comes from the
  body route, where `direction` is `request` or `response`, `turn` defaults to
  0 and media items stay null.
- `usage` filters: `user_id`, `key_id`, `operation`, `model`, `provider`,
  `credential_id`, `tier`, `upstream_id`, `downstream_id`, `from_ms`, `until_ms`.
  Users with only personal access see their own records even if they supply
  another ID. Vendor-reported amounts require `view_costs`.
- `billing/pending`: `side` is `sale` (default) or `cost`. `state` is `open`,
  `sent` or `unknown` (default).
- Enabling or disabling a credential publishes a configuration revision.

Errors are 400, 403, 404, 409 or 503 with a JSON management error. A missing,
wrong or expired token is 401 with an empty body.

## Managed connections

The console reads `GET /admin/api/operator/channels` and uses the compiled
settings, field choices, credential forms and login modes for each channel.
A configuration reader can read this public catalog without access to accounts.

`GET /admin/api/operator/profiles` lists authorized destinations. It requires
`manage_credentials`. Each revision identifies its owning provider and channel type. A stored secret, including
a header map, is represented by its field name under `redacted`.

`POST /admin/api/operator/profiles` requires both `manage_credentials` and
`manage_configuration`. Supply `provider_id`, `channel`, credential IDs, connection options
and typed settings. The optional `advanced` section accepts nested vendor options.
Use `source` to revise a managed connection. Omitted masked settings carry over
unless named in `clear`. Omitting `token_url` or `setup_network` keeps the previous
value and sending JSON null clears it. The optional `endpoints` map replaces all
per-operation addresses. Omitting it keeps existing addresses. Each save
creates an encrypted immutable revision.
Use the returned `name` in a provider's `profile` field, preview and publish.
An earlier configuration continues to reference the exact earlier connection.
File seeds and migrated settings use the same encrypted store and editing flow.

`POST /admin/api/operator/routing` takes a provider draft and an optional
upstream `model` name, and returns how the draft serves every client operation. The profile
has to be saved, the provider does not have to be published. Nothing is sent
to the vendor. `operation_routes` of a provider maps the `key` of a row to
`"native"`, `"disabled"` or `{"convert": target}` with one of its `targets`.
Without an entry the provider uses `default_route`, and with `{}` it does so for
every operation. A conversion that another
operation chooses by default skips operations that have a `disabled` or
`convert` entry. `local` marks model lists that the gateway answers itself.
The `default_local` flag describes the behavior after reset. Publication refuses
an entry that the channel cannot serve for any model. The model selector in
the console previews capability differences. Overrides apply to the provider.

Use the same native keys in `endpoints` for full method addresses. Supported
path templates use `{model}`, `{id}` and `{item}`. The URL must use HTTPS (WSS
for sockets), or HTTP/WS on loopback. Credentials, queries and fragments are
not allowed in the URL. These addresses never replace login or token URLs.

Rule sets hold ordered `groups`, each with a name for operators and ordered names
from `rewrites`. The ordered bindings in
`provider_rule_sets` select them for a provider. Matching application rules
run first. Disabled sets and bindings contribute no edits. Vendor header
filters still apply after rewriting. A custom request header may need to be
added to the provider's allowed header list.

After storing a credential, request its model list with
`GET /admin/api/operator/profiles/{name}/credentials/{id}/models`.
When `next_cursor` is present, pass it as `cursor` for the next page.
The list is fetched on demand through that connection. Manual names are
available for vendors without a catalog.

## Vendor accounts

The account routes require an operator bearer token and `manage_credentials`.
Use a connection revision belonging to the provider and one of its bound credential IDs. This works before publication.

- `GET /admin/api/operator/channels` lists compiled descriptors.
- For a guided credential entry use `channel`, `auth_kind` and `fields`.
  The selected `credentialForms` entry supplies required fields and identifies
  secrets. The gateway stores public account metadata separately within the
  sealed envelope. The advanced import alternative accepts an optional `channel` alongside the
  existing `secret` string. Supply it when importing raw vendor credentials so
  the channel can validate and complete them. Existing credentials still need
  `expected_version` for replacement.
- `POST /admin/api/operator/profiles/{name}/credentials/{id}/quota` queries the
  channel if supported. The response contains the observation time and entries.
  An absent quantity is unknown. The limits that the channel declares for the
  account are recorded and take part in routing. Billing does not change.
- `GET .../resets` on the same path lists the reset credits of the account.
  `POST .../resets` spends one. See below.
- `PUT .../paid-usage` with `{"allowed":true}` lets the credential continue past
  an exhausted limit that the channel can extend with paid balance. The default
  is false. Only channels with `capabilities.paid_usage` accept true.

### Quota resets

List the credits first. An option has a `program`, an optional `grant_id`, the
limits it `clears` and whether it is `usable` now.

```sh
ACCOUNT="$BASE/profiles/work/credentials/work-account"
curl "$ACCOUNT/resets" -H "$AUTH"
curl -X POST "$ACCOUNT/resets" -H "$AUTH" -H "Content-Type: application/json" \
  -d '{"request_id":"a-new-uuid","program":"codex_rate_limits","grant_id":"credit-id"}'
```

The gateway never redeems a credit on its own. The request must name an option
that the vendor lists as usable at that moment, otherwise the answer is 409 and
nothing is spent. Use a new `request_id` for each intended reset. The gateway
sends an ID once and remembers its result for a day: repeating the request
returns the first result. If the vendor did not confirm the reset, the answer
is 409. List the credits again before using a new ID.

`outcome` is `reset`, `nothing_to_reset`, `no_credit`, `already_redeemed`,
`ineligible`, `unavailable` or `cooldown`. After `reset` the reopened limits
stop blocking the credential, and the gateway queries the account again.

The remembered results are in the host cache. With the in-memory cache they are
lost on restart.

### Paid usage

An exhausted limit takes its credential out of routing until it resets. With
paid usage allowed, the gateway keeps using the credential if the channel says
that paid balance extends this limit. Ceilings, budgets, rate limits and vendor
refusals still apply. The switch publishes a configuration revision that sets
`accounting.credentials.{id}.allow_paid_usage`. It does not turn on paid usage
at the vendor. An `allow_paid_usage` field in imported credential metadata is
dropped.

### Login

For login, use the same profile and credential in both requests. For example,
with the `work` profile from the CLI guide, start at
`/admin/api/operator/profiles/work/credentials/work-account/login`.

```json
{"flow":{"mode":"authorization_code"}}
```

A browser login accepts an optional `redirect_uri` under `flow`. Open the
returned `challenge.authorize_url`. POST the following to the same path ending
in `/finish`, including the entire callback URL with its original state.

```json
{"session":"<session from login>","callback_url":"<callback URL>"}
```

For device login use `{"flow":{"mode":"device_code"}}`. Show the verification
URI and user code. POST only `{"session":"<session from login>"}` to `/finish`
after the given interval. When the result is `pending`, wait `interval_secs`
before the next poll. A `ready` result gives the stored credential ID and version.

For either flow, put a vendor-specific `variant` under `flow` when needed.
Include the current `expected_version` at the top level of the start request
to replace an existing credential. Pending sessions live in the issuing process
for up to 15 minutes and require the same operator token. An invalid callback URL or state can be corrected within the session. Once
the gateway sends a code for exchange, a failure requires a new login.

## MCP servers

`mcp_servers` in the configuration lists the servers. A caller reaches the tools
of all of them at `/connect/mcp`, named `{server}__{tool}`, and those of one server
under their own names at `/connect/mcp/{server}`. `?servers=a,b` limits the first
address to certain servers. Both take a gateway key, or an OAuth token with the
scope `mcp`, and speak MCP over streamable HTTP.

Access rules treat a server as a provider of the channel `mcp`, its tools as
upstream models, and what a tool does as the operation: `mcp_read`, `mcp_write` or
`mcp_destructive`. This comes from the annotations of the server unless `tools`
corrects it. A caller uses the first credential of the server that they may see.
Calls are recorded with the client requests.

The routes below `/admin/api/operator/mcp` need `manage_credentials`.

| Route | Purpose |
| --- | --- |
| `POST /tools` | List the tools of a server, published or not |
| `GET /credentials?ids=a,b` | Kind and state of stored credentials, without secrets |
| `POST /credentials` | Store or replace a key or headers for the origin of `url` |
| `POST /sign-in` | Start an OAuth sign-in and return `authorize_url` |
| `POST /sign-in/{session}` | Finish it with the `address` on which the browser ended |

Name the returned ID under `credentials` of the server and publish. A credential is
deleted when a published configuration no longer names it.
