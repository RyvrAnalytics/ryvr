# Contributing

RYVR is in beta, so expect the code to move quickly. [How the code is organized](docs/architecture.md) explains where things belong.

## Pull requests

Code contributions are not open yet, because the contributor agreement is still being prepared. Issues are welcome: report what is broken, confusing or missing, and say how to reproduce it.

## Develop

You need Go 1.26, Node 22 and Docker.

```bash
docker run -d --name ryvr-clickhouse -p 127.0.0.1:8123:8123 \
  -e CLICKHOUSE_DB=ryvr -e CLICKHOUSE_USER=ryvr -e CLICKHOUSE_PASSWORD=dev \
  -e CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT=1 clickhouse/clickhouse-server:25.8
export CLICKHOUSE_USERNAME=ryvr CLICKHOUSE_PASSWORD=dev RYVR_URL=http://localhost:8080

(cd web && npm ci && npm run build)
go run ./cmd/ryvr demo    # example data; prints the sign-in
go run ./cmd/ryvr         # http://localhost:8080
```

`npm run dev` in `web` rebuilds the dashboard as you edit. Go embeds the build, so restart the server to see it. Commit `web/dist` with the change that made it: programs that import RYVR use it, and CI checks that it is current.

## Test

```bash
go test ./...
(cd web && npm test && npm run check)
```

Tests that need ClickHouse run when these are set. They drop and recreate databases named `ryvr_go_*`.

```bash
export RYVR_TEST_CLICKHOUSE_URL=http://127.0.0.1:8123
export RYVR_TEST_CLICKHOUSE_USER=ryvr RYVR_TEST_CLICKHOUSE_PASSWORD=dev
```

The browser tests drive a running server that was filled with `demo`:

```bash
cd web && npx playwright install chromium
APP_URL=http://localhost:8080 npx playwright test -c e2e flows
```

The expected numbers in `testdata/php.json` come from ryvr-php. `generate.php` beside each one makes it again.

## Screenshots

The README images are captured from the running app, never mocked up:

```bash
cd web && APP_URL=http://localhost:8080 npm run screenshots
```

Run the capture soon after `demo`, so the realtime screens still have visitors. `e2e/screenshots.spec.ts` captures each screen in light and dark and fails on any console error, and `e2e/frame.mjs` frames them into `.github/screenshots/`.

## Rules

- Never name other analytics products, in code, docs or commits.
- No em dashes in user-facing copy.
- Keep the tracker under 1.5 KB gzipped. `npm run build:tracker` and `npm run build:embed` rebuild `r.js` and `embed.js`.
- Plain, imperative commit messages that say what the change does, such as `Fix the period picker`.

## Security

Report vulnerabilities privately as described in [Security](SECURITY.md). Never open a public issue for a security problem.

## Code of conduct

Follow the [Code of conduct](CODE_OF_CONDUCT.md) in all project spaces.
