# gpmux

One listener serves the proxy API and management.

```sh
cargo run -p cli --bin gpmux
```

This listens on `127.0.0.1:8787` with no providers. The first start creates
`gpmux-data/` with these owner-only files:

| File | Content |
| --- | --- |
| `api.key` | Gateway key of the initial user `admin`, issued once |
| `admin.token` | Management bearer token |
| `master.key` | Encrypts stored upstream credentials. Back it up with the database |
| `gpmux.db` | SQLite database |

`logs/`, `files/` and `tokenizers/` hold private objects. Secrets are not printed.

## Providers

Create `gpmux.toml` before the first start. Each channel is `openai`, `claude`
or `gemini`; `models` maps the public name to the upstream name. `base_url` is
the upstream root without `/v1`; it may include a mount prefix.

```toml
listen = "127.0.0.1:8787"

[[providers]]
id = "openai"
channel = "openai"
base_url = "https://api.openai.com"
api_key_env = "OPENAI_API_KEY"
websocket = false
models = { "my-gpt" = "gpt-model-name" }

[[providers]]
id = "claude"
channel = "claude"
base_url = "https://api.anthropic.com"
api_key_env = "ANTHROPIC_API_KEY"
models = { "my-claude" = "claude-model-name" }

[[providers]]
id = "gemini"
channel = "gemini"
base_url = "https://generativelanguage.googleapis.com"
api_key_env = "GEMINI_API_KEY"
models = { "my-gemini" = "gemini-model-name" }
```

For an OpenAI-compatible upstream, set `openai_api = "chat"` or
`openai_api = "responses"` in `[[providers]]` or `[profiles.NAME]` when it
supports only one API. The router converts generation requests to the selected
API when possible. The default `"both"` keeps native routing for both APIs.
The `"chat"` setting also excludes Responses WebSocket and conversation
operations. Shared endpoints such as embeddings are unaffected.

```sh
export OPENAI_API_KEY=... ANTHROPIC_API_KEY=... GEMINI_API_KEY=...
cargo run -p cli --bin gpmux -- check
cargo run -p cli --bin gpmux -- init
cargo run -p cli --bin gpmux -- serve
```

```sh
curl http://127.0.0.1:8787/v1/chat/completions \
  -H "Authorization: Bearer $(cat gpmux-data/api.key)" \
  -H "Content-Type: application/json" \
  -d '{"model":"my-gpt","messages":[{"role":"user","content":"hi"}]}'
```

Management requests send `Authorization: Bearer $(cat gpmux-data/admin.token)`.

`check` validates the file, profile URLs and OAuth clients against a scratch
in-memory database. It does not open the data directory, the database or Redis,
so it cannot tell whether secrets or stored credentials are usable.

## Upstream OAuth tokens

The variable named by `api_key_env` may hold OAuth JSON instead of a key:
`access_token`, and optionally `expires_at_ms`, `refresh_token`, `client_id` and
`client_secret`. Set `token_url` (HTTPS, or HTTP on loopback) on the provider or
profile to refresh it.

Every 30 seconds, tokens expiring within a minute are refreshed. A token URL
only receives the credentials listed in the `credential_ids` of its profile, or,
without a list, the credential named like the profile. Deleted credentials and
credentials used only by disabled providers are skipped. A request can also
refresh the token it needs.

## Health

`GET /healthz` answers 200 while the process serves. `GET /readyz` answers 200
if the database replies within two seconds, otherwise 503. Neither needs a
credential or returns a body. They do not check Redis or upstreams.

## OAuth

OAuth is disabled unless `oauth_clients` lists at least one client. A listed
client is registered when it is first used; a client that was disabled stays
disabled across restarts. The scopes are `inference` and `models.read`.

```toml
[[oauth_clients]]
id = "desktop"
name = "Desktop"
redirect_uris = ["http://127.0.0.1:8123/callback"]
grant_types = ["authorization_code", "refresh_token"]
scopes = ["inference"]
```

The issuer is `public_url` plus `/v1`, so `public_url` must not have a path when
OAuth is enabled.

## What is read when

`providers` forms the initial configuration. Upstream keys are imported from
`api_key_env`, the user `admin` is created and `api.key` is issued only while the
database has no published configuration. Later starts never import, restore or
overwrite any of these, including credentials deleted through management.
Routing, models, permissions, prices, logging and retention are changed through
management and picked up without a restart.

Connection profiles are read from the file at every start, so keep the
`providers` entries, or move them to `[profiles.NAME]` (`base_url`,
`openai_api`, `websocket`, `token_url`, `credential_ids`) under the same name. A provider added through management refers to
such a profile.

Initially only `admin` may call models and manage, calls have no cost and no
charge, only exchange metadata is logged, records are kept 30 days and bodies
(if enabled) 7 days.

## Settings

The file is `--config FILE`, `GPMUX_CONFIG` or `./gpmux.toml`; a `.json` file
uses the same field names. Relative `data_dir` is resolved against the file.
Variables override the file.

| Field | Variable | Default |
| --- | --- | --- |
| `listen` | `GPMUX_LISTEN` | `127.0.0.1:8787` |
| `data_dir` | `GPMUX_DATA_DIR` | `gpmux-data` |
| `public_url` | `GPMUX_PUBLIC_URL` | the listen address; required beyond loopback |
| `database_url` | `GPMUX_DATABASE_URL` | SQLite in `data_dir`; or `postgres://...` |
| `redis_url` | `GPMUX_REDIS_URL` | in-process cache |
| | `GPMUX_MASTER_KEY` | `master.key`, 64 hex characters |
| | `GPMUX_ADMIN_TOKEN` | `admin.token`, at least 32 characters |
| | `GPMUX_LOG` | `info` |

`master.key` and `admin.token` are generated only while the database has no
published configuration. Afterwards a missing one stops the start: restore the
file or set the variable. The start also stops if the master key does not
decrypt every stored credential. The variables override the files.

Instances sharing PostgreSQL need the same master key, admin token, Redis and
`data_dir` content (logs and files are local). Initialize a new database with
one instance before starting others. The listener speaks plain HTTP;
put a TLS proxy in front before exposing it.

## Upkeep

Every minute, work not touched for five minutes and not settled is marked
unknown. Its reservation is kept and the request is not sent again. Accepted
video jobs stay pending while their usage record is retained, until a poll
reports the result.

SIGINT or SIGTERM stops accepting connections and waits up to 30 seconds.
