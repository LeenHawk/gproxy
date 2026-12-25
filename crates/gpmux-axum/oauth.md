# Downstream OAuth

gpmux can issue its own access tokens to preregistered clients. Proxy routes
then accept `Authorization: Bearer <access token>` beside gateway keys. A bearer
starting with `sk-gpmux-` is a gateway key. Any other bearer is an access token.
The engine verifies both. Access tokens never grant management access.

## Clients

Clients are stored in the database. Manage them in the console or through the
[operator API](operator.md). Changes apply to the next request. While no client
is enabled, the OAuth routes answer 404.

| Request below `/admin/api/operator` | Effect |
| --- | --- |
| `GET /oauth/clients` | The issuer URL and all clients, without secrets |
| `POST /oauth/clients` | Add a client |
| `PUT /oauth/clients/{id}` | Replace its settings |
| `PUT /oauth/clients/{id}/enabled` | Disable or enable it |
| `POST /oauth/clients/{id}/secret` | Replace the secret. The old one stops working |
| `POST /oauth/clients/{id}/revoke` | Revoke all its codes and tokens |
| `DELETE /oauth/clients/{id}` | Revoke all its codes and tokens and delete it |

```sh
OPERATOR=http://127.0.0.1:8787/admin/api/operator
ADMIN=$(cat gpmux-data/admin.token)
curl -X POST "$OPERATOR/oauth/clients" -H "Authorization: Bearer $ADMIN" \
  -H 'Content-Type: application/json' -d '{
    "id": "desktop",
    "auth": "none",
    "settings": {
      "name": "Desktop app",
      "redirect_uris": ["http://127.0.0.1:9000/callback"],
      "flows": ["authorization_code", "device_code", "refresh_token"],
      "scopes": ["inference", "models.read"],
      "introspection": false
    }
  }'
```

`auth` is `none` for a public client. `client_secret_basic` and
`client_secret_post` create a confidential client, which has to authenticate in
exactly that way. The response then contains `secret`. Only its digest is stored,
so it cannot be shown again. `auth` and `id` cannot be changed later. Without
`id` the gateway generates one.

A redirect URI uses HTTPS, HTTP on loopback, or the private scheme of a native
application. The port of `127.0.0.1` and `[::1]` may differ from the registered
one. `introspection` lets a confidential client look up any token of this
gateway. A client with introspection alone needs no flows, scopes or redirect
URIs.

Tokens of a disabled client are refused at once. Unexpired ones work again after
the client is enabled. Revoke them first if that matters.

The [CLI](../cli/README.md#oauth) can import clients from its host file once.
Other hosts call `OAuth::seed`, and pass
`OAuth::issuer` to `Operator::with_issuer` before building the management routes.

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

Administrator routes take the operator key or a session of the administrator
(see `operator.md`). Other console users are refused with 403.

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
