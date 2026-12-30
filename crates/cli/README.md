# GPROXY

One listener serves the proxy API and management.

```sh
cargo run -p cli --bin gproxy
```

This listens on `127.0.0.1:8787` with no providers. The first start creates
`data/` with these owner-only files:

| File | Content |
| --- | --- |
| `api.key` | Gateway key of the initial user `admin`, issued once |
| `admin.token` | Management bearer token |
| `master.key` | Encrypts stored credentials, gateway keys and connection settings. Back it up with the database |
| `gproxy.db` | SQLite database |

`logs/`, `files/` and `tokenizers/` hold private objects. Secrets are not printed.

## Web console

The default CLI is headless. To embed the web console in the executable, use
the package manager and Node version from `console/package.json`. From the
repository root run

```sh
pnpm --dir console install --frozen-lockfile
pnpm --dir console build
cargo build --locked --release -p cli --features console --bin gproxy
./target/release/gproxy serve
```

Open [the console](http://127.0.0.1:8787/console/), choose **Set up admin**
and use the administrator key in `data/admin.token` to set the initial
password. Sign in with username `admin` and that password. Under **Users**,
create accounts, set new passwords or suspend access. A personal API key
authorizes model calls. It does not grant administrative access.

The server serves only the embedded public assets at
`/console/`. It never reads the UI from the runtime working directory.
The API still requires authentication. See [operator routes](../gproxy-axum/operator.md)
for session and account behavior.

The web build also generates the [OpenAPI 3.1 document](http://127.0.0.1:8787/console/openapi.json)
for the management routes under `/admin/api`. It describes bearer authentication,
the optional organization header, parameters, request and response schemas,
and success status codes. The headless build does not serve web assets.

## Updating a standalone installation

`gproxy update --check` checks the build channel without installing.
`gproxy update` downloads and verifies the matching archive, then replaces the
current executable. Restart a running gateway to pick up the new version.
The headless edition stays headless. A channel override applies to this command.

```sh
gproxy update --check --channel dev
gproxy update --channel beta
```

A running gateway looks for a new version every six hours. It writes it to the log
and shows it on the **Update** page of the console, and installs nothing by itself unless `--update-automatic` is set.

See [update channels](../../distribution/README.md#update-channels).
For a container, replace the image through the container runtime.

## Service

    gproxy service install --port 8787 --data-dir /srv/gproxy
    gproxy service status
    gproxy service uninstall

This registers the gateway for the current user and starts it: a systemd user unit
on Linux, a launch agent on macOS, a scheduled task on Windows. The service gets the
configuration file, address, data directory and public URL of this command and runs in
the present directory. Put all other settings in the configuration file or in `.env`,
because flags and variables of the shell are not passed on. Installing again replaces
the service, also one of gproxy 4.

It runs while the user is signed in. On Linux, `--autostart` starts it at boot and
keeps it running after signing out. Logs are in `journalctl --user -u gproxy`, on
macOS and Windows in `service.log` of the data directory.

## Export and import

    gproxy export --out gproxy.json
    gproxy import --in gproxy.json --dry-run
    gproxy import --in gproxy.json

The file holds the published configuration with the provider connections, not
users, keys, usage or logs. `--include-secrets` adds credentials, proxy passwords
and secret channel settings in plain text. An import keeps what the file does not
contain, `--mode replace` removes it. A running instance picks the import up within 30
seconds. The console has the same under **Settings → Export and import**.

## Migration

Set `dsn` to the SQLite or PostgreSQL database of v4 and start `gproxy`. It
upgrades the database once and keeps the v4 tables. To try it first, run
`gproxy migrate --from v4.db --to new-dir --dry-run`. Review skipped records,
pricing changes and disabled providers before switching clients. See [the
migration guide](migration.md), also for a v4 configuration export.

## Console setup

For a first connection, open **Providers**, choose **Add provider** and select
the vendor. Enter its connection settings and credential, then add the public
model names. The vendor list can be fetched once an account has been stored.
Saving applies at once. **Models** lists the public
models and everything the vendors offer. **Sync upstream models** on a provider
is off by default. If enabled, the gateway asks the vendor every hour and
adds newly listed models under their own names. It never changes or
removes existing entries. An advanced editor is
available for settings unsupported by the forms.

Managed connection revisions are encrypted in the gateway database. Keep the
master key with the backup. Each provider has one channel type and owns its
credential IDs. Select a different channel by adding another provider.

## Outbound connections

Open **System → Network and clients**. **Global proxy** applies to every
provider and credential, unless their client profile has a proxy of its own.
Without a global proxy, the system proxy applies.
Client profiles and the default client are on the same page. Proxy URLs can use HTTP, HTTPS,
SOCKS5 or SOCKS5 with remote DNS. The database encrypts each URL under the
master key. The configuration contains the public address and a revision
number. Replacing the URL requires re-entering its login. Never put credentials in the fingerprint editor.

Under **Providers → Network**, choose one client profile. A credential can
override its provider, which can override the gateway default. The whole
profile is selected together, including its proxy if it has one. Unset fields use the
channel defaults. Without a selection the **Default client** applies, which can be
edited like any other profile. In the profile, choose **No proxy** for direct access or
**System proxy** to use the system settings.

The radar button next to a proxy or client selector connects through that proxy
and shows the IPv4 and IPv6 address, region and latency seen by
`icanhazip.com`, a Cloudflare service.

A client profile can set the connection timeout, idle socket
retention, decompression, safe transport retries and TLS or HTTP/2 identity.
Upstream redirects remain disabled. WebSocket upgrades use their own HTTP/1.1
client. The client cache defaults to 256 entries and ten minutes idle. Eviction
only releases the cache reference. A compiled endpoint can still hold its
client. The default socket pool keeps at most 32 idle connections per host
for 90 seconds.

## Routing and rules

Open **Providers → Routing table** to see the operations a provider can serve.
The model filter previews an upstream model, including an alternative. Changes
apply to the provider. Choose a native operation, convert to a supported
target, disable the source or restore its default. A route may differ between
HTTP, streaming HTTP and WebSocket. Configure full operation URLs on the
native destination. Save before sending production traffic.

The model list and model lookup use the visible public catalog by default.
An explicit upstream route can delegate the operation to a provider.
The upstream model import button queries the vendor. The local catalog
reports aliases from configuration. Vendor-specific metadata such as actual
creation dates and tokenizer limits may be absent or use placeholders.

Under **Models and credentials**, edit the tier, weight and alternative
upstream models of a mapping. Lower tier numbers take priority. The default
for new installations is `NextCandidate`. On a replayable failure, try
another eligible credential for the same upstream model first, then another
eligible member. The configured attempts limit still applies. Existing
installations keep their published strategy.

Under **Rewrite rules**, define rule sets. A set holds named groups of rewrites,
which run from top to bottom. One rewrite can edit several places.
**Providers → Rules** attaches sets to that provider and controls the binding
order. Use the switch on a binding to suspend only that provider's use of a
set. Editing the set itself changes every binding after publication.

In **Providers → Settings**, a credential strategy overrides the final
credential choice for this provider. It can rotate credentials, keep one
for a session, or prefer the earliest reported quota reset. Leaving the
choice unset follows the published scheduling strategy. Disabling forwarded
thinking strips reasoning from explicit history on the outgoing attempt.
It cannot change history that a vendor already holds behind a reference.

## Own credentials

Users can add credentials of their own to the enabled providers, on the overview
page. Owners and administrators of an organization do the same for it on the page
**My organization**. They choose a provider but cannot add one or change its
settings.

Only requests of the owner use such a credential. A request first uses the
credentials of its user, then those of its organization, then the shared ones.
It moves on when none of them is available or when they failed. Prices and limits
apply as they do to shared credentials. Deleting the user or the organization
deletes their credentials.

This takes the management action `manage_credentials` on `own` resources, which
the rule `personal-access` of a new installation allows. Remove the action from
the rule to turn it off. In an older configuration, add it to that rule.

## Upstream limits

Give credentials on the same channel the same upstream account ID if they
share a budget or request limit. Save the IDs with the account rule.
Changing an ID starts a new count. An account rule skips credentials with
no known account. A shared caller rule instead uses one counter across
all matching callers.

**Access and limits** has the budget, requests per minute and concurrency of
each caller and provider, and below them the rules with other conditions. Under
**Providers → Upstream limits**, add a rate, concurrency or budget rule for
one provider. Count all its credentials together, each credential separately,
or credentials sharing a known upstream account. A rule for an upstream
account requires the channel to identify it. Use a shared concurrent limit
for multiple gateway instances. Credential slots guide the local scheduler.

The credential dialog shows reported limits, paid usage where supported, and
failure cooldown. By default a streak of three transport or server failures
starts a cooldown for that credential, operation and model. Its length is
30 seconds times the streak, capped at 600 seconds. Set the step to zero to
disable this cooldown. Upstream rate and quota signals still apply.

Provider response, stream idle and attempt limits can tighten the system
settings. The response limit covers one upstream exchange or WebSocket
handshake. The overall deadline covers the entire request including retries.

## Providers

To seed providers from a file, create `gproxy.toml` before the first start. Use `gproxy channels` to list the
[41 vendor channel IDs](../gproxy-channel/README.md#channel-ids) in a default
native build. These examples use the built-in vendor channels. Their
`base_url` is the upstream root without
`/v1` and may include a mount prefix. The `models` table maps each public name
to the actual upstream model.

```toml
[[providers]]
id = "openai"
channel = "openai"
base_url = "https://api.openai.com"
api_key_env = "OPENAI_API_KEY"
websocket = false
models = { "my-gpt" = "gpt-model-name" }

[[providers]]
id = "claude"
channel = "claudeapi"
base_url = "https://api.anthropic.com"
api_key_env = "ANTHROPIC_API_KEY"
models = { "my-claude" = "claude-model-name" }

[[providers]]
id = "gemini"
channel = "aistudio"
base_url = "https://generativelanguage.googleapis.com"
api_key_env = "GEMINI_API_KEY"
models = { "my-gemini" = "gemini-model-name" }
```

An OpenAI-compatible upstream may support only one of the OpenAI APIs. Change
the routes of the other API on the routing page of the provider. Files that
still set `openai_api` in `[[providers]]` keep working: the first start turns
the setting into such routes.

```sh
export OPENAI_API_KEY=... ANTHROPIC_API_KEY=... GEMINI_API_KEY=...
cargo run -p cli --bin gproxy -- check
cargo run -p cli --bin gproxy -- init
cargo run -p cli --bin gproxy -- serve
```

```sh
curl http://127.0.0.1:8787/v1/chat/completions \
  -H "Authorization: Bearer $(cat data/api.key)" \
  -H "Content-Type: application/json" \
  -d '{"model":"my-gpt","messages":[{"role":"user","content":"hi"}]}'
```

Management requests send `Authorization: Bearer $(cat data/admin.token)`.

`check` validates the file, profile URLs and OAuth clients against a scratch
in-memory database. It does not open the data directory, the database or Redis,
so it cannot tell whether secrets or stored credentials are usable.

## Channel settings

Choose the provider's `channel` before entering its settings and credentials.
An omitted `base_url` selects
the vendor default where available. The `custom` channel needs a URL. Vendor
base URLs retain path prefixes including version segments.

```toml
[[providers]]
id = "nim"
channel = "nvidia"
api_key_env = "NVIDIA_API_KEY"
models = { "nemotron" = "nvidia/nemotron-3.5-lightning-30b-a3b" }

[[providers]]
id = "chat"
channel = "custom"
base_url = "https://example.org"
api_key_env = "CHAT_KEY"
channel_config = { dialects = ["openai_chat"], function_tools_only = true }
models = { "chat" = "vendor-chat" }
```

Use `gproxy channels` to inspect the vendor's `configKeys`. Put vendor settings
in `channel_config`, credentials in the encrypted credential store, and
`base_url` on the profile. The host supplies model routing and scheduling.
The optional `function_tools_only` setting wraps free-text tools when converting
to Chat. NVIDIA enables it automatically.

An explicit URL alone keeps the OpenAI adapter and its usage reporting.
Use the `custom` channel to choose the native dialects of a compatible server.

For [supplementary CLI routes](../gproxy-channel/README.md#cli-services),
`services = "read"` is the default. Use `"off"` to disable them. Choose
`"full"` to let callers change the shared upstream account, and use access rules
for the operation `vendor_service_change` to say who may. These routes have separate authorization from model calls.
The gateway checks exhausted balances without a reset time in the background.

On first start, `api_key_env` names a variable holding an API key or vendor
credential JSON. For a structured credential specify
`{"auth_kind":"oauth","secret":{"access_token":"..."},"metadata":{},"expires_at_ms":...}`
with the fields required by the channel. The metadata and expiry are optional.
Vendor channels use their own refresh implementation. Leave `token_url` unset.
To sign in before adding a provider, use the provider form or
the [operator login flow](../gproxy-axum/operator.md#vendor-accounts).

## Upstream OAuth tokens

On generic profiles, the variable named by `api_key_env` may hold OAuth JSON with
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

Applications that sign in with OAuth are managed in the console or through the
[operator API](../gproxy-axum/oauth.md#clients), without a restart. The OAuth
routes answer 404 until a client is enabled.

A new installation can also list clients in the host file. Each ID is imported
once. Later changes to the entry are ignored, and a client disabled or deleted
in the console stays that way. The entries can be removed after the first start.

```toml
[[oauth_clients]]
id = "desktop"
name = "Desktop"
redirect_uris = ["http://127.0.0.1:8123/callback"]
grant_types = ["authorization_code", "refresh_token"]
scopes = ["inference"]
```

The issuer is `public_base_url` plus `/v1`. With a path in `public_base_url` OAuth is
unavailable, and the gateway refuses to start if the file lists clients.

## What is read when

`providers` forms the initial configuration. Upstream keys are imported from
`api_key_env`, the user `admin` is created and `api.key` is issued only while the
database has no published configuration. Later starts never import, restore or
overwrite any of these, including credentials deleted through management.
Routing, models, permissions, prices, logging and retention are changed through
management and picked up without a restart.

After initialization the database owns provider settings. The original provider entries and seed environment variables
can be removed. Edit the provider in the console and save it.

Initially only `admin` can administer the gateway. New users can issue personal
API keys and read their own usage. Under the initial rules, calls are
free, only exchange metadata is logged, records are kept 30 days and bodies
(if enabled) 7 days.

## Settings

Every setting is a flag, such as `--public-base-url`, and a variable. Flags win over
variables, those over a `.env` file in the working directory or the file named by
`GPROXY_ENV_FILE`, and all of them over the configuration file. That is
`--config FILE`, `GPROXY_CONFIG` or `./gproxy.toml`; a `.json` file uses the same
field names. A relative `data_dir` in the file is resolved against the file. An empty
variable counts as unset. `gproxy --help` lists all flags.

| Field | Variable | Default |
| --- | --- | --- |
| `host` | `GPROXY_HOST` | `127.0.0.1`, an IP address |
| `port` | `GPROXY_PORT` | `8787` |
| `data_dir` | `GPROXY_DATA_DIR` | `data` |
| `dsn` | `GPROXY_DSN` | `gproxy.db`; a SQLite file relative to `data_dir`, or `postgres://...` |
| | `GPROXY_PERSISTENCE` | what `dsn` names; `sqlite` or `postgres` |
| `redis_url` | `GPROXY_REDIS_URL` | in-process cache |
| `public_base_url` | `GPROXY_PUBLIC_BASE_URL` | **Settings → Instance** in the console, then the listen address; without it OAuth is off beyond loopback |
| `cors_origins` | `GPROXY_CORS_ORIGINS`, `--cors-origin` | none; only for a new database, separated by commas in the variable |
| `trusted_proxies` | `GPROXY_TRUSTED_PROXIES`, `--trusted-proxy` | as above |
| `file_storage_dir` | `GPROXY_FILE_STORAGE_DIR` | `files`, relative to `data_dir` |
| `[s3]` `bucket` | `GPROXY_S3_BUCKET` | files stay in `data_dir` |
| `[s3]` `endpoint` | `GPROXY_S3_ENDPOINT` | AWS |
| `[s3]` `region` | `GPROXY_S3_REGION` | `AWS_REGION`, then `us-east-1` |
| `[s3]` `prefix` | `GPROXY_S3_PREFIX` | the root of the bucket |
| `[s3]` `access_key_id` | `GPROXY_S3_ACCESS_KEY_ID` | the usual AWS variables, files and roles |
| `[s3]` `secret_access_key` | `GPROXY_S3_SECRET_ACCESS_KEY` | as above |
| `[tls]` `names` | `GPROXY_TLS_NAMES` | **Settings → General → HTTPS** in the console; separated by commas in the variable |
| `[tls]` `cert`, `key` | `GPROXY_TLS_CERT`, `GPROXY_TLS_KEY` | requested from Let's Encrypt |
| `[tls]` `challenge` | `GPROXY_TLS_CHALLENGE` | `http`; or `tls` |
| `[tls]` `http_port` | `GPROXY_TLS_HTTP_PORT` | `80` |
| `[tls]` `cloudflare_token` | `GPROXY_TLS_CLOUDFLARE_TOKEN` | none |
| `[tls]` `dns_command` | `GPROXY_TLS_DNS_COMMAND` | none |
| `[tls]` `dns_wait_secs` | `GPROXY_TLS_DNS_WAIT` | `30` |
| `[tls]` `staging` | `GPROXY_TLS_STAGING` | `false` |
| | `GPROXY_MASTER_KEY` | `master.key`, 64 hex characters or base64 |
| | `GPROXY_MASTER_KEY_NEXT` | none; the key to change to |
| | `GPROXY_MASTER_KEY_ROTATE` | `false` |
| | `GPROXY_ADMIN_TOKEN` | `admin.token`, at least 32 characters |
| | `GPROXY_ADMIN_USER` | `admin`, the user that the next one is for |
| | `GPROXY_ADMIN_PASSWORD` | none; applied at every start |
| | `GPROXY_BOOTSTRAP_ADMIN_API_KEY`, `--admin-api-key` | generated; only for a new database |
| | `GPROXY_CONSOLE` | `true` |
| | `GPROXY_LOG_FORMAT` | `text`; or `json` |
| | `GPROXY_LOG_FILTER` | `RUST_LOG`, then `info` |
| | `GPROXY_UPDATE_CHANNEL` | the channel of the build |
| | `GPROXY_UPDATE_CHECK_INTERVAL` | `21600` seconds; `0` turns the check off |
| | `GPROXY_UPDATE_AUTOMATIC` | `false`; `true` installs what the check finds and restarts |
| | `GPROXY_UPDATE_MANIFEST_URL` | the release on GitHub; a mirror has to keep the signed manifest unchanged |
| | `GPROXY_UPDATE_RESTART` | `re-exec`; `supervisor` exits with code 42, `none` waits for a manual start |

`master.key` and `admin.token` are generated only while the database has no
published configuration. Afterwards a missing one stops the start: restore the
file or set the variable. The start also stops if the master key does not
decrypt every stored credential. The variables override the files.

To rotate the master key, use **Settings → Instance → Master key** in the console,
which restarts the gateway. If `GPROXY_MASTER_KEY` is set, put the new key in
`GPROXY_MASTER_KEY_NEXT`, set `GPROXY_MASTER_KEY_ROTATE` to `true` and restart. Then
move the new key to `GPROXY_MASTER_KEY` and remove the other two. Moving from `master.key` to
the variable needs only the new key. The start encrypts everything again in one
transaction and stops without a change if something opens with neither key. The
file with the old key is kept as `master.key.old` for older backups of the
database. Stop other instances first: they would still use the old key.

With a bucket, uploaded files, media in logged bodies and tokenizer vocabularies
are kept in S3 or a compatible service such as R2 or MinIO:

    [s3]
    bucket = "gproxy"
    endpoint = "https://ACCOUNT.r2.cloudflarestorage.com"
    access_key_id = "..."
    secret_access_key = "..."

The start writes, reads and deletes an object to check the bucket. It then uploads
what `data_dir` holds from before and renames those directories to `*.uploaded`,
which can be deleted. Going back to `data_dir` copies nothing.

Instances sharing PostgreSQL need the same master key, admin token, Redis and
bucket. Without a bucket they need the same `data_dir` content. Initialize a new database with
one instance before starting others. Serve [HTTPS](#https)
or put a TLS proxy in front before exposing them.

## HTTPS

**Settings → General → HTTPS** in the console requests a certificate of Let's Encrypt for domains
and public IP addresses, or takes one of your own. Changes take effect without a
restart, and so do renewals. Until the first certificate arrives the port still accepts
plain HTTP, so that a mistake does not lock you out. Afterwards it only accepts HTTPS.
Requesting a certificate accepts the terms of service of Let's Encrypt.

All names share one certificate, so one name that fails holds up all of them.
Certificates with an IP address are valid for six days, others for months. If no public
URL is set, the first name is used from the next start.

Let's Encrypt has to reach the gateway to validate the names:

- **Port 80** of every name has to lead to `http_port`. Other requests there are
  redirected to HTTPS.
- **Port 443** of every name has to lead to `port`. Port 80 is not used then. This does
  not work behind a proxy or CDN that terminates TLS.
- **DNS records** need no open port and allow wildcards such as `*.example.com`. IP
  addresses still need one of the ports. For Cloudflare enter an API token with the
  permissions Zone Read and DNS Edit. For other services set `dns_command` in the host
  configuration to a program. It is called with `add` or `remove`, the name of the TXT
  record and its value, and must exit with 0. Two records of the same name can be needed
  at once. Validation starts `dns_wait_secs` after the last one was added.

On Linux a user other than root needs `CAP_NET_BIND_SERVICE` for ports below 1024. After
a failure the next attempt follows after 15 minutes, later after up to 6 hours. Let's
Encrypt limits failed attempts, so try a new setup with the test environment first.

The settings, the account, the certificate and its key are encrypted in the database.
Instances sharing it use the same certificate, and one of them requests it. With several
behind one address use DNS records, because a validation over a port may reach another
instance.

The host configuration can set all of this instead. The console then shows it, but
cannot change it, and the port never accepts plain HTTP:

    host = "0.0.0.0"
    port = 443

    [tls]
    names = ["gateway.example.com", "203.0.113.7"]
    challenge = "tls"

Or with files, whose paths are relative to the configuration file:

    [tls]
    cert = "fullchain.pem"
    key = "privkey.pem"

The first one has the intermediate certificates too. Both are checked every minute and
loaded again after a change. If they do not fit together, the previous certificate stays
in use. `names` is only used for the public URL then.

HTTPS is the feature `tls` of the `cli` crate and on by default. A build with
`--no-default-features` ignores the variables and refuses `[tls]`.

## Custom console

**Settings → Instance → Custom console** takes a ZIP archive of a static build with
`index.html` at its top or in its only folder, up to 20,000 files and 256 MiB. It is
kept in `console/` of `data_dir` and served at `/console/` instead of the built-in
console. Paths without an extension return `index.html`. If it does not work, open
`/console/?console=builtin` to use the built-in console in this browser, and
`/console/?console=custom` to go back. Each instance has its own.

## Workload identity federation

A `federation` credential of the `claudeapi` channel can be stored without any
fields. The gateway generates the signing key. The page of the credential then shows
what to register in the Claude Console and takes the IDs assigned there. If the
public URL is HTTPS, Anthropic fetches the keys from
`/federation/{id}/.well-known/`, which needs no sign-in and has to be reachable from
the internet. Otherwise paste the shown keys.

## Upkeep

Every minute, work not touched for five minutes and not settled is marked
unknown. The request is not sent again. Accepted
video jobs stay pending while their usage record is retained, until a poll
reports the result.

SIGINT or SIGTERM stops accepting connections and waits up to 30 seconds.
