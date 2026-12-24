# Migrating from gproxy v4

`gpmux migrate` builds a new v5 data directory from an offline v4 SQLite
database. The v4 database is opened read-only and stays usable.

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
It is read from the environment and never printed.

Do not run v4 again after v5 has served requests with the same OAuth credentials.
Refresh tokens rotate, and the older copy stops working.

## Output

`--to` must not exist or must be empty. The result is written to a directory next
to it and renamed at the end. A failed run removes that directory.

| File | Content |
| --- | --- |
| `gpmux.db` | Accounts, encrypted credentials, configuration, ledger, usage |
| `gpmux.toml` | Public URL and one profile per provider. It has no credentials, but it does contain the v4 channel configuration as it was |
| `master.key`, `admin.token`, `api.key` | Generated as by `gpmux init`. `GPMUX_MASTER_KEY` and `GPMUX_ADMIN_TOKEN` are used instead if set, and are then needed at every start |
| `logs/` | Empty log storage |
| `migration-report.json` | Counts per table, reasons for skipped rows, names of users, organizations and providers, billing totals, warnings |

Every table of the source is in the report, and every row counts as migrated or
skipped. The run fails if they do not add up.

## What is carried over

| v4 | v5 |
| --- | --- |
| Providers | Providers and profiles with the same ID and name |
| Credentials | Same ID and content, encrypted with the v5 key. Dead and disabled ones stay disabled |
| Credential owners | Visible to the user, organization or team that owned them |
| Provider models | Public name `provider/model`, as in v4 |
| Models used but never listed | Listed, because v5 only serves listed models |
| Routes | Public name of the route on each provider, with failover between providers |
| Users | Same ID and enabled state |
| Organizations and members | Same ID and role. The owner is the new user `admin` |
| Teams | A user group. Their keys become keys of the organization |
| API keys | Same ID and secret, clients keep working |
| Permissions | Allow and deny rules in the same order |
| Rate limits, budgets | Limits, with the amount already spent in the present window |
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
- Providers that v5 cannot reach, such as plain HTTP beyond loopback, are disabled
  and have no profile. Their credentials are stored.

## What is not carried over

User names and passwords (names are in the report), administrator rights,
management keys, keys issued to OAuth clients, OAuth clients and sessions, rewrite
rules and the model variants built on them, operation rules and endpoints,
proxies, connection profiles, captured requests, audit events, credential quota
history, MCP settings, files, tokenizer settings and other instance settings.

PostgreSQL databases and the JSON of `gproxy export` are not read. That export has
no users, keys or usage.

## Duration

Usage is entered record by record through the ledger. On a disk this takes a few
milliseconds each, so allow some minutes per 100 000 records.
