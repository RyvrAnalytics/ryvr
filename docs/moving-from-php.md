# Moving from ryvr-php

`ryvr:import-php` copies one organization from ryvr-php into an empty install: its name and settings, members, sites, goals, exclusion rules, API keys, secret ingest keys and embed keys. It only reads the old database, in one snapshot. Events stay in ClickHouse, because the ids of the sites and of the organization do not change.

## What comes along

| Moves                                                               | Does not move                                                    |
| ------------------------------------------------------------------- | ---------------------------------------------------------------- |
| Passwords, two-factor secrets and recovery codes                    | Passkeys: add them again                                         |
| Owners, admins, analysts and viewers who see every site             | Members limited to some sites, and the billing role              |
| Sites with their tracking keys, so snippets keep working            | Site groups, pending invitations, the audit log, quotas          |
| Goals, exclusion rules, API keys, secret ingest keys and embed keys | Rules this version cannot read: they move, but paused            |
|                                                                     | Embed keys limited to short periods, and lower embed rate limits |

In this version every member sees every site. That is why members with limited access are left out rather than given more than they had. Embed keys that could only show short periods are left out for the same reason. The command lists everyone and everything it left out.

## Steps

1. Back up the old install. Stop the containers that take requests (`docker compose stop web app scheduler queue`), wait a minute for the writer to empty its buffer, then stop `writer`. Keep `postgres` and `clickhouse` running.
2. Install this version in another folder, as [Self-hosting](self-hosting.md) describes, but do not start it yet. Its three containers are `caddy`, `ryvr` and `clickhouse`. Let it use the old ClickHouse: both projects have a service called `clickhouse`, so name the old containers (`docker ps` shows them; usually `ryvr-clickhouse-1` and `ryvr-postgres-1`). Add this to the new `.env`, with the old values:

```bash
CLICKHOUSE_URL=http://ryvr-clickhouse-1:8123
CLICKHOUSE_DATABASE=ryvr
CLICKHOUSE_USERNAME=ryvr
CLICKHOUSE_PASSWORD=...
```

and create `compose.override.yaml` beside `compose.yaml`, so that the new `ryvr` container can reach them:

```yaml
services:
    ryvr:
        networks: [default, old]
networks:
    old:
        external: true
        name: ryvr_default
```

3. Run the import, before you create an account. `APP_KEY` and the PostgreSQL password are in the old `.env`.

```bash
docker compose run --rm \
  -e RYVR_IMPORT_DATABASE='postgres://ryvr:password@ryvr-postgres-1:5432/ryvr' \
  -e RYVR_IMPORT_APP_KEY='base64:...' \
  ryvr ryvr:import-php
```

With more than one organization, add its slug. Import each one into its own install. If the import fails, nothing was written and you can run it again.

4. Start the new install with `docker compose up -d` and sign in with your old password. The empty ClickHouse of the new project also starts; it is not used.

Keep the old `clickhouse` container: your events are in it. Do not run `docker compose down -v` in the old folder.

## Afterwards

- If you had set `RYVR_INGEST_KEY_PEPPER`, set it in the new `.env` too, or secret ingest keys stop working.
- Embed tokens that you revoked in the old install, and that have not expired, work again until they do: at most an hour. Wait that long before you start the new install if it matters.
- Old API keys and secret ingest keys keep working because the old app key is kept, sealed, in the new data file. Once you have replaced them, stop RYVR and delete the `legacy_tokens` row of the `settings` table in the data file.
