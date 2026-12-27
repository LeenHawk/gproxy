# gyrcora-oauth

Embedded OAuth authorization server and OpenID Provider for public and confidential clients. Use
the crate directly or through `gyrcora::oauth`. The host supplies authenticated
users, consent UI, HTTP routes, trusted Unix time in milliseconds and a store
per issuer.

```rust
use gyrcora_oauth::{Client, GrantType, Issuer, MemoryStore};

let clients = [Client {
    id: "editor".into(),
    name: "Editor".into(),
    redirect_uris: vec!["http://127.0.0.1/callback".into()],
    grant_types: vec![GrantType::AuthorizationCode, GrantType::RefreshToken],
    scopes: vec!["generate".into()],
    ..Client::default()
}];
let issuer = Issuer::new(
    "https://gateway.example/v1",
    "https://gateway.example/console/device",
    MemoryStore::new(clients)?,
)?;
let metadata = issuer.metadata();
# Ok::<(), Box<dyn std::error::Error>>(())
```

Keep one issuer for the application lifetime. Configure the public URLs
independently of request headers. The base path is included in every OAuth
endpoint. The device approval page can live at a separate path.

| Host entry point | Issuer call |
| --- | --- |
| OAuth authorization server metadata | `metadata` |
| OpenID Connect discovery | `openid_configuration` |
| OpenID Connect key set | `jwks` |
| OpenID Connect UserInfo | `userinfo` |
| Browser consent | `authorize_details` then `authorize` |
| Device start | `device_code` |
| Device consent or cancellation | `device_details`, `device_decision`, `device_cancel` |
| All token endpoint grants | `token` |
| Token revocation | `revoke` |
| Token introspection | `introspect` |
| Dynamic client registration | `register` |
| Protected request | `authenticate` |

Validate clients at registration. Redirects match exactly except for HTTP
loopback ports on IP literals. A code exchange must use the exact redirect
chosen at authorization. PKCE requires S256. Bind the consent screen to the
authenticated user and original request, protect consent submissions against
CSRF, and rate-limit user-code attempts, device polling and client
authentication. Decode queries and form bodies with `decode_form`, which
rejects duplicate parameters other than `resource`. Use `IssuerError::status_code` and
`IssuerError::body` for protocol errors, and add `WWW-Authenticate: Basic` to
401 responses from endpoints that authenticate clients. Return token responses with
`Cache-Control: no-store` and keep plaintext credentials out of logs. Log
`IssuerError::source` for server errors; it is not part of the response.

`authorize_details` returns `AuthorizeError::Redirect` once the client and
redirect URI are verified: redirect to its `location`. Show
`AuthorizeError::Page` to the user and do not redirect. `authorize` reports
redirectable errors as `AuthorizeOutcome::Denied`.

The returned `Grant` identifies the user, client, scopes, resources and a stable
authorization ID across refreshes. Use that ID to bind application permissions,
quota or internal keys. A successful lookup alone grants no management rights.

## Clients

A client may only use the grant types, scopes and resources it is registered
for. It receives refresh tokens if `refresh_token` is among its grant types.

`Client::issue_secret` makes a client confidential. It returns the plaintext
once and keeps its SHA-256 digest. Do not store digests of passwords or other
guessable secrets in `Client::secret`. Pass the `Authorization` header to
`token`, `device_code`, `revoke` and `introspect`. Use the registered method.
`issue_secret()` selects `client_secret_basic`. For credentials in the form
body call `issue_secret_with(SecretMethod::ClientSecretPost)`. Both methods
require PKCE for authorization codes.

`client_credentials` needs a confidential client. The resulting `Grant` has no
`user_id` and there is no refresh token. If the request omits `scope`, the token
gets all scopes registered for the client.

## Device polling

The first poll may run immediately. Start with the five-second interval in
the device code response. An early retry returns `slow_down` and adds five
seconds to the interval for that code, measured from the latest poll.
Approval keeps this deadline. A persistent store must commit the updated
`Polling` state even when it returns `slow_down`.

## Resources

`resource` values must match a URI in `Client::resources`. Without the parameter
the grant covers all of them. The code or device exchange and each refresh can
narrow the access token further; the refresh token keeps the original grant.

Name the resource being served when calling `authenticate`. Tokens bound to
other resources, and tokens bound to none, are rejected. With `None` only
unbound tokens are accepted.

## Introspection

Set `Client::introspection` to the resources that a resource server serves, or
to an empty list for unbound tokens. The caller must authenticate with its
secret. Unknown, expired or revoked tokens, refresh tokens and tokens for other
resources all return only `{"active": false}`.

## OpenID Connect

OpenID Connect is off by default. Pass a signing key to enable it:

```rust
use gyrcora_oauth::{Algorithm, ConfigError, EncodingKey, Issuer, OidcSigner, Store};

fn enable<S: Store>(issuer: Issuer<S>, rsa_der: &[u8]) -> Result<Issuer<S>, ConfigError> {
    let key = EncodingKey::from_rsa_der(rsa_der);
    Ok(issuer.with_oidc(OidcSigner::new(Algorithm::RS256, key)?))
}
```

RSA keys are PKCS#1 DER; EC and Ed25519 keys are PKCS#8 DER. PEM is not
supported. Use RS256 unless all clients support another algorithm, since the
specification requires it. HMAC keys are rejected.

Serve these documents with GET. The paths follow the issuer URL, including its
base path, which must use HTTPS in production:

| Path | Issuer call |
| --- | --- |
| `/.well-known/openid-configuration` | `openid_configuration` |
| `/oauth/jwks` | `jwks` |
| `/oauth/userinfo` (GET and POST) | `userinfo` |

`openid_configuration` and `jwks` return `None` while OpenID Connect is
disabled; respond with 404. The key set contains only public keys.

Register the `openid` scope for clients that sign users in. An ID token is
returned by the code, device and refresh grants if the granted scopes include
`openid`. It is valid as long as an access token. Its `sub` is the user ID,
which must be at most 255 ASCII characters and must never be reassigned. The
`nonce` of the authorization request appears in the ID token of the code
exchange, not in later ones. ID tokens are not accepted as access tokens.

Pass the bearer token of the request to `userinfo`. It needs a user and the
`openid` scope, and may be bound to any resource. A resource server that
receives a token with `openid` can therefore read UserInfo too. The result
contains `sub`; add other claims to `UserInfo::claims` according to
`UserInfo::scopes`. Errors with status 401 or 403 need
`WWW-Authenticate: Bearer error="..."`.

The host applies `AuthorizeQuery::prompt`. For `prompt=none`, call
`authorize_details` first, then redirect with an `AuthorizationDenied` carrying
`LoginRequired` or `ConsentRequired` instead of showing a page. For `max_age`, use `authorize_session` with a trusted
`Login`. Its `authenticated_at_ms` is the original login timestamp. Set
`reauthenticated` only for a fresh login for this request, as required by
`max_age=0`. Missing or stale login information results in `login_required`.
The ID token includes `auth_time` in seconds when a login time is supplied.

To rotate keys, publish the new public key with `OidcSigner::with_public_key`
before signing with it, and keep the old one published until its last ID token
expires. Changing keys requires a new `Issuer`, so keep grants in a durable
store.

## Token exchange

The `urn:ietf:params:oauth:grant-type:token-exchange` grant of RFC 8693 turns an
access token of this issuer into another access token with the same or fewer
permissions. The client must be confidential and registered for the grant. It
can exchange:

- its own access tokens
- tokens of other clients that it could introspect, meaning tokens for a
  resource in its `Client::introspection`

For local tokens set `subject_token_type` to `ACCESS_TOKEN_TYPE`. External
workload assertions use `JWT_TOKEN_TYPE` and require the same client to be
registered for both token exchange and the JWT bearer grant. The workload
mapping sets the maximum scopes and resources. Both paths share replay
protection for external assertions. Only access tokens can be issued.
Refresh tokens, local ID tokens, `actor_token` and `audience` are unsupported.
Select the target with `resource`.

The request can narrow `scope` and `resource`, never extend them. Omitting a
parameter keeps all values of the subject token, except for the `openid` scope,
which is always removed. Both the original client and the exchanging client must
be allowed the result by `Store::allowed`.

The new token never outlives the subject token and comes without a refresh
token. For local exchanges it keeps the grant ID, user and client of the subject token, so revoking
that grant also ends the exchanged token, and revoking an exchanged token as its
original client ends the whole grant. If another client performed the exchange,
its ID is in `Grant::actor` and in the `act` claim of introspection responses.
That client cannot revoke the token.

## Dynamic registration

`register` needs a `RegistrationPolicy` for each call. Passing one authorizes
the registration, so check the initial access token or administrator session
first, and rate-limit open registration. The default policy permits nothing.
Requests for other grant types, scopes or redirect hosts are rejected. Resources
come from the policy, and introspection is never granted. Respond with status
201. Call `with_registration_endpoint` to list the endpoint in the metadata.
Client names are chosen by the registrant; show them as unverified on the
consent screen.

## Workload federation

The `urn:ietf:params:oauth:grant-type:jwt-bearer` grant exchanges a JWT from an
external identity provider for an access token. Configure a `TrustedIssuer` with
the provider's JWKS and the workloads it may act for:

```rust
use gyrcora_oauth::{JwkSet, TrustedIssuer, Workload};

fn github(jwks: JwkSet) -> TrustedIssuer {
    TrustedIssuer {
        issuer: "https://token.actions.githubusercontent.com".into(),
        jwks,
        workloads: vec![Workload {
            subject: "repo:acme/app:ref:refs/heads/main".into(),
            claims: Default::default(),
            user_id: "ci".into(),
            client_id: "github-actions".into(),
            scopes: vec!["generate".into()],
            resources: vec![],
        }],
    }
}
```

The client named by a workload must be registered for the grant, scopes and
resources. A public client may omit `client_id`; a confidential client must
authenticate. The host fetches the JWKS and calls `MemoryStore::trust` again
when keys rotate.

The signature is verified with [jsonwebtoken](https://docs.rs/jsonwebtoken). The
assertion needs `iss`, `sub`, `exp` and an `aud` containing the issuer URL or
the token endpoint URL. `exp`, `nbf` and `iat` allow 60 seconds of clock skew.
Each assertion works once, identified by `jti` or by its signed content.
Workloads must therefore request a new assertion for every exchange. No refresh
token is issued.

If another dependency enables the `aws_lc_rs` feature of jsonwebtoken, install
one of its crypto providers at startup.

## Storage

`MemoryStore` trusts the host's authenticated users. Clients can be added but
not removed. Restarting discards all grants and registered clients. Call `prune`
periodically. For durable storage implement [Store](src/store.rs). Keep approval
and redemption atomic, and record a used assertion in the same transaction as
its token. Replaying a code or refresh token revokes its entire grant, including
the winner of a concurrent exchange. A repeated device poll fails without
revoking the issued tokens. Only SHA-256 digests of client secrets, exchange
secrets and bearer tokens enter storage.
