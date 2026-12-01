# RYVR

Web analytics in one Go program, with ClickHouse for events. This is the rewrite of [ryvr-php](https://github.com/RyvrAnalytics/ryvr-php), which is still the version to run.

## Status

Early. So far: `ryvr serve` (health endpoint only) and `ryvr migrate` (the ClickHouse schema, compatible with ryvr-php).

## Run it

Set `CLICKHOUSE_PASSWORD` in `.env`, then:

```
docker compose up -d --build
```

Requires ClickHouse 24.8 or newer.

## Test

```
go test ./...
```

Set `RYVR_TEST_CLICKHOUSE_URL`, `RYVR_TEST_CLICKHOUSE_USER` and `RYVR_TEST_CLICKHOUSE_PASSWORD` to include the tests that need a server. They drop and recreate the database `ryvr_go_test`.

Licensed under AGPL-3.0-only.
