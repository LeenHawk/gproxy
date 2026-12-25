# Migrating from gproxy v4

`gpmux migrate` builds a new v5 data directory from an offline v4 SQLite
database. The v4 database is opened read-only and stays usable.

With PostgreSQL or MySQL, or without access to the database, use a
[configuration export](#from-a-configuration-export). It has no accounts and no
usage.

## Steps

1. Upgrade v4 to its latest release and start it once, so that its schema is
   current. An older schema is refused.
2. Stop v4 and copy its database. If a non-empty `-wal` file is next to it, merge
   it into the copy first:

       sqlite3 v4.db 'PRAGMA wal_checkpoint(TRUNCATE)'

3. Try it. This does all the work and checks, prints the counts and warnings, and
   keeps nothing:

       GPROXY_MASTER_KEY=... gpmux migrate --from v4.db --to gpmux-data --dry-run

4. Run it without `--dry-run`, then read `gpmux-data/migration-report.json`.
5. Start v5:

       gpmux serve -c gpmux-data/gpmux.toml

`GPROXY_MASTER_KEY` is the v4 key and is only needed if v4 encrypted its secrets.
It is read from the environment and never printed. As in v4, it is 64 hexadecimal
digits or base64.

Do not run v4 again after v5 has served requests with the same OAuth credentials.
Refresh tokens rotate, and the older copy stops working.

## From a configuration export

Export with the latest v4 release, on any of its databases, and pass the file to
`--from`:

    gproxy export --include-secrets --out v4.json
    GPROXY_MASTER_KEY=... gpmux migrate --from v4.json --to gpmux-data --dry-run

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
- OAuth clients and grants, files, captures and audit events.

The run prints this list and writes it to the report. As a result:

- A credential that belonged to a user or an organization stays visible to that ID
  only. One that belonged to a team is visible to nobody. Change
  `accounting.rules.visibility` to share it.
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
| `gpmux.db` | Accounts, encrypted credentials, configuration, ledger, usage |
| `gpmux.toml` | Data directory and public URL. Channel settings are encrypted in the database |
| `master.key`, `admin.token`, `api.key` | Generated as by `gpmux init`. `GPMUX_MASTER_KEY` and `GPMUX_ADMIN_TOKEN` are used instead if set, and are then needed at every start |
| `logs/` | Empty log storage |
| `migration-report.json` | Counts per table, reasons for skipped rows, names of users, organizations and providers, billing totals, warnings |

Every table of the source is in the report, and every row counts as migrated or
skipped. The run fails if they do not add up.

## What is carried over

| v4 | v5 |
| --- | --- |
| Providers | Providers and their encrypted channel settings |
| Credentials | Same ID and content, encrypted with the v5 key. Dead and disabled ones stay disabled |
| Proxies of the instance, providers and credentials | Same order of precedence. The URLs are encrypted, the configuration only has their address |
| Connection profiles | Client profiles with the same name, selected in the same places |
| Timeouts of providers | Timeouts of the provider, in whole seconds |
| Credential owners | Visible to the user, organization or team that owned them |
| Provider models | Public name `provider/model`, as in v4 |
| Models used but never listed | Listed, because v5 only serves listed models |
| Routes | Public name of the route on each provider, with failover between providers |
| Users | Same ID, enabled state, username and supported Argon2id password hash. Reserved or empty names are listed in the report |
| Organizations and members | Same ID and role. The owner is the new user `admin` |
| Teams | A user group. Their keys become keys of the organization |
| API keys | Same ID and secret, clients keep working |
| Permissions | Allow and deny rules in the same order |
| Rate limits, budgets | Limits, with the amount already spent in the present window |
| Limits of credentials and providers | Limits on each credential, for cost or requests. They start at zero |
| Price rules | One price book and plan each, for sale and cost |
| Usage records | Usage, and a settled cost and sale in the ledger. The v4 row is kept as evidence |

Amounts are billionths of a dollar in both versions and are copied as integers.
v4 had one amount per request, which is posted both as cost and as sale. Records
without a user have no sale. Unknown costs stay unknown. After the import the
number of records and both sums are compared with the source, and a difference
fails the run.

The amount spent in a budget window is entered as a call named `v4-quota:...` and
taken back by a correction that does not affect the window. These calls add zero
to the ledger.

## What changes

The report has a warning for each case it finds.

- v5 rules cannot name a key. A key with permissions of its own is imported as
  expired. Give it a key policy, then remove the expiry.
- Disabled keys are also imported as expired.
- v5 does not separate streaming from buffered generation. A permission that
  allowed one of them is left out. A price for one of them is not used.
- A price that v5 cannot express is replaced by a plan that counts but does not
  bill. A budget refuses such calls until there is a price. Models that v4 did
  not price stay free.
- v5 does not count search units, file searches, code interpreter sessions, tool
  calls or cached audio. Prices for them are kept but bill nothing.
- When part of a prompt is cached, v5 bills separately priced audio or image input
  at the plain input price.
- v5 uses the requested service tier if the response names none.
- A rate limit shared by all users applies to each user in full.
- Model patterns become lists of the present models. Only `*` and patterns such as
  `gpt-*` in permissions and rate limits also cover models added later.
- Budgets of teams, and of organizations with teams, list the present keys. Add
  new keys to them.
- A budget window that was reset by hand ends with the regular period.
- Tiers and weights of routes are lost, and a provider serves one model per route.
- v5 has HTTP, HTTPS and SOCKS5 proxies. A provider is disabled and has no profile if
  it or one of its credentials used another kind, such as SOCKS4, or a connection
  profile that v5 cannot build. Select a proxy or client profile for it before you
  enable it again, or it uses the global ones. If the global proxy or profile is the
  problem, the run fails: change it in v4 first.
- Default headers in the fingerprint of a connection profile are left out. Set them
  in the encrypted settings of the provider. Redirects are no longer followed.
- A provider's timeout can only be shorter than the global one. If one was longer,
  the global timeout is raised to it and the other providers get the old value as
  their own. Set it on new providers too.
- Providers that v5 cannot reach, such as plain HTTP beyond loopback, are disabled
  and have no profile. Their credentials are stored.

## What is not carried over

Password hashes other than Argon2id, administrator rights,
management keys, keys issued to OAuth clients, OAuth clients and sessions, rewrite
rules and the model variants built on them, operation rules and endpoints,
trusted proxies, captured requests, audit events, credential quota
history, MCP settings, files, tokenizer settings and other instance settings.

PostgreSQL and MySQL databases are not read, only their configuration export.

## Duration

Usage is entered record by record through the ledger. On a disk this takes a few
milliseconds each, so allow some minutes per 100 000 records.
