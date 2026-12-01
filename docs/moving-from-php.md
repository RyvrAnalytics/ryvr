# Moving from ryvr-php

`import-php` copies one organization from ryvr-php into an empty install: its name and settings, members, sites, goals, exclusion rules, API keys, secret ingest keys and embed keys. It only reads the old database. Events stay in ClickHouse, because site ids do not change.

## What comes along

| Moves                                                                       | Does not move                                                       |
| --------------------------------------------------------------------------- | ------------------------------------------------------------------- |
| Passwords, two-factor secrets and recovery codes                            | Passkeys: add them again                                            |
| Owners, admins, analysts and viewers who see every site                     | Members limited to some sites, and the billing role                 |
| Sites with their tracking keys, so snippets keep working                    | Site groups, pending invitations, the audit log, quotas             |
| Goals, exclusion rules, API keys, secret ingest keys and embed keys         | Rules whose pattern uses lookarounds: they move, but paused         |
|                                                                             | Embed keys limited to short periods, and lower embed rate limits    |

In this version every member sees every site. That is why members with limited access are left out rather than given more than they had. Embed keys that could only show short periods are left out for the same reason. The command lists everyone and everything it skipped.

## Steps

1. Back up the old install and stop its `web`, `app`, `writer`, `scheduler` and `queue` containers. Wait for the writer to empty its buffer first. Keep PostgreSQL and ClickHouse running.
2. Configure the new install to use the same ClickHouse database: set `CLICKHOUSE_URL`, `CLICKHOUSE_DATABASE`, `CLICKHOUSE_USERNAME` and `CLICKHOUSE_PASSWORD`. Do not create an account in it.
3. Run the import. `APP_KEY` is in the old `.env`.

```bash
docker compose run --rm \
  -e RYVR_IMPORT_DATABASE='postgres://ryvr:password@postgres:5432/ryvr' \
  -e RYVR_IMPORT_APP_KEY='base64:...' \
  ryvr import-php
```

With more than one organization, add its slug. Import each one into its own install.

4. Start the new install and sign in with your old password.

If you had set `RYVR_INGEST_KEY_PEPPER`, secret ingest keys have to be created again.

Old API keys keep working because the app key is kept, sealed, in the new data file. Once you have replaced them, `DELETE FROM meta WHERE key = 'setting.legacy_tokens'` forgets it.
