# Migrating from gproxy v4

v5 upgrades a v4 database in SQLite or PostgreSQL when it is started on it.
`gproxy migrate` builds a new data directory from one instead and only reads it.

v5 does not run on MySQL. Copy such a database to [a new place](#migrate-to-a-new-place).
Without access to the database, use a
[configuration export](#from-a-configuration-export). It has no accounts and no
usage.

## Start v5 on the v4 database

Start v5 as you started v4. The flags and variables have the same names, and the
database is `data/gproxy.db` by default. v5 recognizes the v4 tables, upgrades
them before it serves requests, and starts normally from then on:

    gproxy serve --dsn postgres://gproxy@db.example/gproxy

1. Stop v4 and back up its database. Any v4 release will do, see
   [Older v4 releases](#older-v4-releases).
2. Start `gproxy`, with `GPROXY_MASTER_KEY` if v4 encrypted its secrets.
3. Read `migration-report.json` in the data directory.

An administrator password of fewer than 8 characters works as in v4, with a warning in
the log. The console asks for 8 when a password is changed there. Beyond loopback OAuth is off without `--public-base-url` or the public URL in the settings. v5 has no
`--console-path`, `--instance-id`, `--audit-enabled`, `--update-source` and
`--update-verify-signature`: remove these flags, or it does not start. It ignores their
variables. It does not read the configuration file of v4 where it has `[store]`,
`[cache]` or other tables.

The updater of v4 installs v5 like any other release. A service that v4 installed goes
on with v5. Check the points above first, and turn off `--update-automatic` until
then.

The new tables are written next to those of v4, which are not changed. If the
upgrade fails or is interrupted, there are no new tables and the next start tries
again. The free space has to hold the new tables twice. In PostgreSQL the user
needs the right to create schemas in the database.

The data directory must not hold the `api.key` of another database. Tokenizer
vocabularies are read from `files` next to a SQLite database, or from `files` in the
data directory with PostgreSQL. Copy that directory from v4 first.

The commands below do the same into a new place, and can try it first.

## Migrate to a new place

1. Stop v4. A `-wal` file next to a SQLite database is read along with it.
2. Try it. This does all the work and checks, prints the counts and warnings, and
   keeps nothing:

       GPROXY_MASTER_KEY=... gproxy migrate --from v4.db --to v5-data --dry-run

3. Run it without `--dry-run`, then read `v5-data/migration-report.json`.
4. Start v5:

       gproxy serve -c v5-data/gproxy.toml

With PostgreSQL, `--from` takes the URL that v4 used. With `--database` the new
database is written to PostgreSQL too. Either side can be SQLite or PostgreSQL:

    gproxy migrate --from postgres://gproxy@db.example/gproxy \
        --database postgres://gproxy@db.example/gproxy5 --to v5-data

With MySQL, `--from` takes the URL that v4 used. Then remove `GPROXY_PERSISTENCE` and
`GPROXY_DSN` of v4 from the environment and `.env` before starting v5:

    gproxy migrate --from mysql://gproxy:PASSWORD@db.example/gproxy --to v5-data

- A password in the URL is visible to other users of the machine while the command
  runs. With PostgreSQL leave it out and set `PGPASSWORD` or use `~/.pgpass`.
- The tables of v4 are first copied to a temporary SQLite file in the directory of
  the result, without captured requests and audit events. It needs space there.
- `--database` must not contain v5 tables, and its user needs the right to create
  schemas. The result is built in a schema of its own, which a failed run removes.
  `gproxy.toml` contains the URL as it was given, so a password left out has to be
  available to `gproxy serve` as well.
- Tokenizer vocabularies are files, not rows. Pass the `files` directory of v4 with
  `--files`. With SQLite it is found next to the database.

`GPROXY_MASTER_KEY` is the v4 key and is only needed if v4 encrypted its secrets.
If it is set, v5 encrypts with the same key, writes no `master.key`, and needs the
variable at every start. It is never printed. As in v4, it is 64 hexadecimal digits
or base64.

Do not run v4 again after v5 has served requests with the same OAuth credentials.
Refresh tokens rotate, and the older copy stops working.

## The desktop application

The updater of the v4 application installs v5. On HarmonyOS, install the package over
v4. The first start of v5 builds its own
data directory from the data of v4, and leaves that as it is. The window opens when
this is done. It happens only while v5 has no data directory.

- The database, the vocabularies, the address, the port and the start at login are
  taken over. The other tray settings start with their defaults.
- If v4 kept its master key in the keychain of the system, v5 reads it there once.
  macOS asks for permission.
- A database on a server is copied to SQLite. libSQL is not supported.
- Quit v4 first if v5 was installed next to it.
- On Android and HarmonyOS v5 is an update of the v4 application, and its notification
  or window shows a failure.

If it fails on a computer, a dialog names the reason and the program ends. The next start tries
again. [The files of v5](../app/README.md#files) are in a different directory.

## Older v4 releases

A database of an older v4 release lacks some tables and columns. It is copied, and
the copy is completed the way later v4 releases did it. The original is only read.
A SQLite database is copied as a whole, so the space for it is needed once more.
Databases of v3 are not read.

## From a configuration export

Export with the latest v4 release, on any of its databases, and pass the file to
`--from`:

    gproxy export --include-secrets --out v4.json
    GPROXY_MASTER_KEY=... gproxy migrate --from v4.json --to v5-data --dry-run

Only format version 6 is read. With `--include-secrets` the file is as sensitive
as the database. If v4 did not encrypt its secrets, they are readable in it.

Settings, connection profiles, proxies, providers, credentials, models, routes,
quotas and prices are converted as from a database. Proxy URLs are readable in the
file, with their passwords, even without `--include-secrets`. An export does not
contain:

- Users, organizations, teams, members, passwords and API keys. Only the new user
  `admin` exists, and clients need new keys.
- Permissions. Only `admin` may call until you add rules.
- Rate limits of users and keys.
- Usage, and what budgets have already spent. Every budget starts at zero.
- Models that were used but never listed. Only listed models are served.
- OAuth clients and grants, allowance history, files, tokenizer vocabularies, the
  access token for vocabulary downloads, captures and audit events.

The run prints this list and writes it to the report. As a result:

- A credential that belonged to a user or an organization stays visible to that ID
  only. One that belonged to a team is visible to nobody. Change the `owner` of
  the credential or `accounting.rules.visibility` to share it.
- Budgets of users and organizations are kept and apply once the owner exists with
  the same ID. Budgets of teams and API keys are left out.
- Without `--include-secrets` no credential is stored, and providers that have
  credentials are disabled. Credential IDs, visibility and limits are kept. Store
  the secrets under the same IDs, then enable the providers.

## Output

`--to` must not exist or must be empty. The result is written to a directory next
to it and renamed at the end. A failed run removes that directory.

| File | Content |
| --- | --- |
| `gproxy.db` | Accounts, encrypted credentials, configuration, ledger, usage |
| `gproxy.toml` | Data directory, and the PostgreSQL URL with `--database`. All other settings are in the database |
| `master.key`, `admin.token`, `api.key` | Generated as by `gproxy init`. `GPROXY_MASTER_KEY` and `GPROXY_ADMIN_TOKEN` are used instead if set, and are then needed at every start |
| `logs/` | Empty log storage |
| `tokenizers/` | Tokenizer vocabularies and the encrypted access token for downloads |
| `migration-report.json` | Counts per table, reasons for skipped rows, names of users, organizations and providers, billing totals, warnings |

Every table of the source is in the report, and every row counts as migrated or
skipped. The run fails if they do not add up.

## What is carried over

| v4 | v5 |
| --- | --- |
| Providers | Providers and their encrypted channel settings. The display name becomes the name |
| Credentials | Same ID, label and content, encrypted with the v5 key. One without a label is named after its provider. Dead and disabled ones stay disabled |
| Proxies of the instance, providers and credentials | The proxy of the instance becomes the global proxy. Each proxy of a provider or credential, with its transport, becomes a client profile. The URL is encrypted |
| Connection profiles | Client profiles with the same name, selected in the same places |
| Timeouts of providers | Timeouts of the provider, in whole seconds |
| Credential owners | The same user or organization owns them and manages them in the console. Those of a team are visible to its user group |
| Provider models | Public name `provider/model`, as in v4. Variants are public names of the same upstream model, and rewrites recognize them |
| Model metadata | Kept per provider and upstream model. Model lists pass it on in the formats of OpenAI, Claude, Gemini and Codex |
| Automatic model refresh | The hourly model sync of the provider |
| Models used but never listed | Listed, because v5 only serves listed models |
| Routes | Public names, ordered tiers, weights, and alternative upstream models, including several on one provider. A scheduling rule keeps the attempt limit of a route, and that it chose a model for every request |
| Extra routes of the vendor's own client | Open for reads and changes, `services` is `full` |
| Days to keep requests and usage | `retention.records_secs` and `retention.usage_secs` |
| Operation rules | Explicit routes for the source operation, protocol, transport and streaming mode |
| Operation endpoints | Full method URLs on encrypted connection revisions |
| Instance name, public URL, footer text and footer link | `instance.name`, `instance.public_url`, `instance.footer_text` and `instance.footer_url`. A link that is not HTTP or HTTPS is left out |
| Tokenizer vocabularies | Uploaded vocabularies, named after the model that uses them, with their models and the default. v4 keeps the files outside the database: copy its `files` directory next to the database first |
| Access token for vocabulary downloads | Encrypted with the v5 key, for `https://huggingface.co` |
| Rule sets | Ordered provider bindings and rewrites. A rule becomes one rewrite, or two if it changes both requests and replies. Neighbouring rules for the same places form a group |
| Request body, stream event and WebSocket frame limits | `execution.document_limit` and `execution.event_limit` |
| Upload and upstream response limits | `execution.upload_limit` and `execution.response_limit`, at most 4 GiB |
| Trusted proxies | `clients.trusted_proxies`. The client is the last address of `X-Forwarded-For` that is not a trusted proxy, where v4 took the first |
| CORS origins | `clients.cors_origins`, for the proxy and the OAuth endpoints. The management API refuses other sites |
| Allowed request headers | `clients.forward_headers`, in addition to those of each channel |
| Redaction lists | `redaction`, in addition to the names that are always redacted. Redaction cannot be switched off |
| OAuth client allowlists | `clients.oauth_clients`. Lists of organizations and teams are entered for each present member |
| MCP servers | `mcp_servers`, with the v4 name as ID, their proxy and their corrections of what tools do. Characters other than letters, digits, `_` and `-` in a name become `-`. Credentials keep their ID, owner and sign-in |
| MCP rules of users | Access rules in which a server is a provider, a tool an upstream model and the kind of tool an operation. Users without such rules may use every server, as in v4 |
| MCP rules of API keys | Access rules for the key, narrowed by those of its user, as in v4 |
| Users | Same ID, enabled state, username and supported Argon2id password hash. Reserved or empty names are listed in the report |
| Administrators | Full management, and every model without a further grant |
| Organizations and members | Same ID and role. The owner is the new user `admin` |
| Teams | A user group. Their keys become keys of the organization |
| API keys | Same ID and secret, which can be shown again if v4 kept it. Keys for management carry the key policy `v4-management`, which allows every management action. Disabled keys are imported expired |
| OAuth clients | Same ID, name, redirect URIs and state. They may ask for MCP tools as well. Users sign in again |
| Permissions of users and API keys | Matching grants and denials in priority order, with no default grant |
| Rate limits, budgets | Limits, with the amount already spent in the present window |
| Limits of credentials and providers | Limits on each credential, for cost or requests. They start at zero |
| Price rules | One price book per set of prices, named after the first model that uses it, and the rules that select it, named after their provider and model |
| Allowance history of credentials | Periods with their cost and last reported share, also of deleted credentials |
| Usage records | Usage with its settled cost |

Amounts are billionths of a dollar in both versions and are copied as integers.
Unknown costs stay unknown. After the import the number of records and the sum are
compared with the source, and a difference fails the run.

The amount spent in a budget window is entered in the new window directly and adds
no call.

## Access after migration

A database import uses the converted model permissions. A user without a
matching grant cannot call a model. The v4 administrators and the new user
`admin` can call all of them through the rule `v4-administrators`. A JSON
export has no user permissions, so only the initial administrator can call
models until new grants are published.

For databases imported by an earlier v5 build, review the unrestricted
`gateway-access` rule under **Access and limits**. It may have been
left alongside the imported grants. Confirm who should have access before
removing it. Upgrading never rewrites a published access policy automatically.

## What changes

The report has a warning for each case it finds.

- Disabled keys are imported as expired.
- v5 does not separate streaming from buffered generation. A permission that
  allowed one of them is left out. A price for one of them is not used.
- Calls whose price v5 cannot express are free until there is a price rule. The
  report names them. Models that v4 did not price stay free.
- v4 had prices for file searches, code interpreter sessions and tool calls but never
  counted them. v5 does, so such prices now bill. Remove them if they are not wanted.
  `tool_calls` counts every tool the vendor ran, also searches and code, so do not
  price it together with those.
- A code interpreter session is a container that an answer ran code in. A container
  that several answers use counts once for each.
- When part of a prompt is cached and the vendor does not say how much of its audio
  or images, v5 bills the uncached input as media first and the rest as text. v4 could
  bill more media than there was uncached input.
- v5 uses the requested service tier if the response names none.
- A shared rate or concurrency rule keeps one counter for all matching callers.
  Model patterns in permissions, rate limits and quotas also cover models added
  later.
- Budgets of teams, and of organizations with teams, list the present keys. Add
  new keys to them.
- A budget window that was reset by hand ends with the regular period.
- Failover members use separate tiers. Check the report for prices when several
  native models serve the same public name.
- A route that cannot be translated safely is disabled and reported. Check
  per-method URLs, especially templates containing model names with slashes.
- Rewrite rules of every kind are carried over. The report names each rule that is
  left out: those that had no effect in v4, and those with a
  regular expression over part of a credential in a header, such as the start of an
  API key. v5 conditions see such a header as a SHA-256 digest, so a filter for one
  complete credential is kept without storing the credential. Write the others
  again, for example with a rule for the user or the API key.
- Single rules that were switched off go to a rule set of their own, which is off and
  not bound to a provider.
- Rewrites differ from v4 in these cases. Where a rule does not fit a message, v5
  sends the message unchanged, while v4 refused it. In replies v5 does not create an
  object that is missing around a field, or that a rule would merge into. A regular
  expression over the whole body is skipped if the outcome is not valid JSON, and it
  does not reach uploads that are passed on while they arrive.
- The OpenCode preset gains the tool names of Responses in sets bound to a Codex or
  OpenAI provider, where v4 never restored them.
- Host-side fallback chains are not recreated.
- v4 ignored a proxy with a `socks://` URL and connected directly. v5 uses it as
  SOCKS5. Remove the proxy to keep connecting directly.
- A provider is disabled and has no profile if it or one of its credentials used a
  proxy that is not HTTP, HTTPS or SOCKS, or a connection profile that v5 cannot
  build. Select a client profile with the appropriate proxy before
  enabling it again. If the global proxy or profile is the
  problem, the run fails: change it in v4 first.
- Default headers in the fingerprint of a connection profile are kept, except those
  that can carry a secret. v5 has no place to keep them encrypted.
  Redirects are no longer followed.
- Token counting that v4 did itself is done by the gateway in v5 as well. It also
  applies where the channel cannot count, which v4 answered with an error.
- An operation that v4 sent on unchanged although the channel refused it is
  converted to one that the channel has.
- A provider's timeout can only be shorter than the global one. If one was longer,
  the global timeout is raised to it and the other providers get the old value as
  their own. Set it on new providers too.
- An MCP server whose address v5 refuses, such as plain HTTP beyond loopback, is left
  out with its credentials.
- MCP clients connect to `/connect/mcp` or `/connect/mcp/SERVER`. The v4 address
  below a provider name is gone.
- A key policy that allows only certain models refuses MCP tools.
- Providers that v5 cannot reach, such as plain HTTP beyond loopback, are disabled
  and have no profile. Their credentials are stored.
- v4 downloaded vocabularies only on request. v5 can also fetch them when a model
  is counted. This stays off after the migration. If v4 did not use its
  vocabularies, they are imported but not bound to models.

## What is not carried over

Password hashes other than Argon2id, keys issued to OAuth clients, sessions,
captured requests, audit events, files other than tokenizer
vocabularies, and other instance settings.

## Duration

Usage is entered record by record through the ledger. On a disk this takes a few
milliseconds each, so allow some minutes per 100 000 records.
