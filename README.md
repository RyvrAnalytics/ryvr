# RYVR

Web analytics in one Go program, with ClickHouse for events and SQLite for settings. This is the next version of [ryvr-php](https://github.com/RyvrAnalytics/ryvr-php).

> **Early development.** It collects events, but has no dashboard, login or API yet. Use [ryvr-php](https://github.com/RyvrAnalytics/ryvr-php) for now.

## Try it

You need Docker. Set `CLICKHOUSE_PASSWORD` in `.env`, then:

```
docker compose up -d --build
docker compose run --rm ryvr site add example.com
```

The second command prints the site's key. Add the tracker to your pages:

```html
<script defer src="https://your-server/r.js" data-key="ryvr_ingest_..."></script>
```

## How it works

- The tracker sends hits to `/e`. RYVR drops bots, AI agents, monitoring probes and automated browsers, and counts what it dropped.
- Accepted hits go to a queue in SQLite, then to ClickHouse about once a second. Queued hits survive a restart or a ClickHouse outage.
- No cookies. Visitor ids use a salt that is deleted after two days, and IP addresses are not stored.

Not built yet: city lookup, server-side batches, retention.

## Settings

| Variable | Default | Meaning |
|---|---|---|
| `RYVR_LISTEN` | `:8080` | Address to listen on |
| `RYVR_DATA_FILE` | `ryvr.db` | SQLite file |
| `RYVR_HEALTH_TOKEN` | | Bearer token that shows the details on `/health` |
| `RYVR_CLIENT_IP_HEADER` | | Header with the visitor's address, only behind a proxy you control |
| `RYVR_TRUST_CDN_COUNTRY` | `true` | Use the CDN's country header |
| `RYVR_SESSION_TIMEOUT` | `30` | Minutes without a hit that end a session |
| `RYVR_INGEST_RATE_LIMIT` | `300` | Hits per minute for one address and site |
| `RYVR_INGEST_MAX_BUFFERED` | `2000000` | Queue size after which new hits are dropped and counted |
| `CLICKHOUSE_URL`, `CLICKHOUSE_DATABASE`, `CLICKHOUSE_USERNAME`, `CLICKHOUSE_PASSWORD` | | Event store, 24.8 or newer |

## Test

```
go test ./...
```

Set `RYVR_TEST_CLICKHOUSE_URL`, `RYVR_TEST_CLICKHOUSE_USER` and `RYVR_TEST_CLICKHOUSE_PASSWORD` to include the tests that need a server. They drop and recreate databases named `ryvr_go_*`.

Pull requests are not open yet. Licensed under AGPL-3.0-only; see [NOTICE](NOTICE) for other licences.
