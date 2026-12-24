# Downstream OAuth

gpmux can issue its own access tokens to preregistered clients. Proxy routes
then accept `Authorization: Bearer <access token>` beside gateway keys. A bearer
starting with `sk-gpmux-` is a gateway key. Any other bearer is an access token.
The engine verifies both. Access tokens never grant management access.

## Configuration

The [CLI](../cli/README.md) loads `oauth_clients` from its host configuration.
An empty list disables OAuth. Registrations are saved on first use. Add this
public client to `gpmux.toml` to try the PKCE and device flows.

```toml
# Public client: PKCE or device code, no secret.
[[oauth_clients]]
id = "desktop"
name = "Desktop app"
redirect_uris = ["http://127.0.0.1:9000/callback"]
grant_types = [
  "authorization_code",
  "refresh_token",
  "urn:ietf:params:oauth:grant-type:device_code",
]
scopes = ["inference", "models.read"]

```

For introspection, configure a separate confidential client with
`introspection = []`, a registered redirect URI, and a `secret` table.
Use `method = "client_secret_basic"` and set `digest` to the array of 32 bytes
from SHA-256 of a random client secret. Keep the original secret with the
client. [Client registration](../gpmux-oauth/README.md) describes the API.

The issuer is the public `/v1` URL. Use HTTPS outside loopback.

| Scope | Allows |
| --- | --- |
| `inference` | Every proxy operation the account may perform |
| `models.read` | Listing and reading models only |

A token with neither scope is refused. Scopes only narrow the account's own
permissions. Resource indicators and other scopes are not supported.

## Routes

| Route | Caller |
| --- | --- |
| `GET /.well-known/oauth-authorization-server[/v1]`, `GET /v1/.well-known/oauth-authorization-server` | Anyone |
| `GET`, `POST /v1/oauth/authorize` | Administrator |
| `GET`, `POST /v1/oauth/device` | Administrator |
| `POST /v1/oauth/device/code` | Client |
| `POST /v1/oauth/token`, `/revoke`, `/introspect` | Client |

Administrator routes take the operator bearer token (see `operator.md`).

## Authorization code with PKCE

```sh
BASE=http://127.0.0.1:8787/v1
ADMIN=$(cat gpmux-data/admin.token)
VERIFIER=$(python3 -c 'import secrets; print(secrets.token_urlsafe(48))')
CHALLENGE=$(printf %s "$VERIFIER" | openssl dgst -sha256 -binary | openssl base64 -A | tr '+/' '-_' | tr -d '=')
QUERY="response_type=code&client_id=desktop&redirect_uri=http%3A%2F%2F127.0.0.1%3A9000%2Fcallback&scope=inference&state=xyz&code_challenge=$CHALLENGE&code_challenge_method=S256"

# Review the request, then approve ("deny" refuses it).
curl -H "Authorization: Bearer $ADMIN" "$BASE/oauth/authorize?$QUERY"
curl -H "Authorization: Bearer $ADMIN" -H 'Content-Type: application/json' \
  -d "{\"query\":\"$QUERY\",\"decision\":\"approve\"}" "$BASE/oauth/authorize"
```

The second call returns `redirect_to`. Take `code` from it and compare `state`.

```sh
curl "$BASE/oauth/token" -d grant_type=authorization_code -d client_id=desktop \
  -d code="$CODE" -d code_verifier="$VERIFIER" \
  --data-urlencode redirect_uri=http://127.0.0.1:9000/callback

curl "$BASE/models" -H "Authorization: Bearer $ACCESS_TOKEN"
```

The decision body also accepts `organization_id` and `key_id`, which bind the
grant to an organization or to one of the administrator's keys.

## Device code

```sh
curl "$BASE/oauth/device/code" -d client_id=desktop -d scope=inference

curl -H "Authorization: Bearer $ADMIN" "$BASE/oauth/device?user_code=$USER_CODE"
curl -H "Authorization: Bearer $ADMIN" -H 'Content-Type: application/json' \
  -d "{\"user_code\":\"$USER_CODE\",\"decision\":\"approve\"}" "$BASE/oauth/device"

# Poll at the returned interval until it stops returning authorization_pending.
curl "$BASE/oauth/token" -d client_id=desktop -d device_code="$DEVICE_CODE" \
  -d grant_type=urn:ietf:params:oauth:grant-type:device_code
```

## Refresh, revoke, introspect

```sh
curl "$BASE/oauth/token" -d grant_type=refresh_token -d client_id=desktop \
  -d refresh_token="$REFRESH_TOKEN"
curl "$BASE/oauth/revoke" -d client_id=desktop -d token="$REFRESH_TOKEN"
curl "$BASE/oauth/introspect" -u "service:$SECRET" -d token="$ACCESS_TOKEN"
```

Replace the stored refresh token after every refresh.

## Limitations

- There is no sign-in or consent page. Opening the authorization or
  verification URL in a browser returns 401. An administrator approves with the
  calls above.
- Every grant acts as the one administrator.
- No dynamic registration, OpenID Connect, client credentials, token exchange
  or JWT bearer grants.
- A client removed from the configuration can no longer obtain or use tokens,
  and its tokens introspect as inactive. Its stored registration and grants are
  retained. Adding the client back can restore unexpired tokens. Revoke them first
  if that matters.
- Registrations are written on first use. Instances sharing a database should
  run the same client configuration.
