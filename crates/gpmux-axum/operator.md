# Operator API

`gpmux_axum::operator::Operator` authenticates one administrator, the user ID
given by the host at startup.

```rust
let operator = Operator::new(manager, credentials, user_id, token)
    .with_logs(log_store); // optional, log routes return 503 without it
let management = operator.management();
```

## Security boundary

- `token` is generated outside the gateway with at least 32 random bytes, for
  example `openssl rand -base64 32`. A value shorter than 32 bytes disables
  sign-in. It stays valid until the host restarts with another one.
- Only `Authorization: Bearer` is accepted. The gateway ignores cookies and
  refuses requests with `Sec-Fetch-Site: cross-site`.
- Sessions last 8 hours, live in memory, are limited to 32 and end on restart.
  Logout revokes a session, not the bootstrap token.
- Every request checks that the user is enabled. The CLI creates the operator
  on first initialization of a new database.
- Every operator route acts for the personal account and needs its own rule in
  the management policy, on all resources or on the listed ID:

  | Route | Action |
  | --- | --- |
  | `credentials`, `upstreams` | `manage_credentials` |
  | `credentials/{id}/enabled` | `manage_credentials` and `manage_configuration` |
  | `users/{id}/enabled` | `manage_users` |
  | `logs`, `logs/{id}` | `view_logs` |
  | `logs/{id}/bodies/{direction}` | `view_logs` and `view_log_bodies` |
  | `usage` | `view_usage` |
  | `billing/pending?side=sale` | `view_billing` |
  | `billing/pending?side=cost` | `view_costs` |

- Identity comes from the token alone. `/admin/api/operator/*` ignores
  `gpmux-organization`. The account routes accept it only for organizations the
  operator belongs to.
- No response contains an upstream secret, its ciphertext or the sealing key.
- The gateway does not terminate TLS. Listen on loopback or put TLS in front.

## Requests

```sh
BASE=http://127.0.0.1:8787/admin/api/operator

# Open a session with the bootstrap token: {"token": "...", "expires_at_ms": 0}
curl -X POST "$BASE/login" -H "Authorization: Bearer $BOOTSTRAP"
AUTH="Authorization: Bearer $SESSION"
curl -X POST "$BASE/logout" -H "$AUTH"

# Upstream credentials. `secret` is an API key or OAuth JSON as text.
curl "$BASE/credentials" -H "$AUTH"
curl -X POST "$BASE/credentials" -H "$AUTH" -H "Content-Type: application/json" \
  -d '{"id":"openai-main","secret":"..."}'
curl -X PUT "$BASE/credentials/openai-main" -H "$AUTH" -H "Content-Type: application/json" \
  -d '{"secret":"...","expected_version":1}'
curl -X PUT "$BASE/credentials/openai-main/enabled" -H "$AUTH" \
  -H "Content-Type: application/json" -d '{"enabled":false}'
curl -X DELETE "$BASE/credentials/openai-main" -H "$AUTH"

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
  `credential_id`, `from_ms`, `until_ms`.
- `billing/pending`: `side` is `sale` (default) or `cost`. `state` is `open`,
  `sent` or `unknown` (default).
- Enabling or disabling a credential publishes a configuration revision.

Errors are 400, 403, 404, 409 or 503 with a JSON management error. A missing,
wrong or expired token is 401 with an empty body.
