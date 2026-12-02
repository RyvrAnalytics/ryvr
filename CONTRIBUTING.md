# Contributing

RYVR is in beta, so expect the code to move quickly. [How the code is organized](docs/architecture.md) explains where things belong.

## Pull requests

Code contributions are not open yet, because the contributor agreement is still being prepared. Issues are welcome: report what is broken, confusing or missing, and say how to reproduce it.

## Develop

You need Rust 1.99, Node 22 and Docker.

```bash
docker run -d --name ryvr-clickhouse -p 127.0.0.1:8123:8123 \
  -e CLICKHOUSE_DB=ryvr -e CLICKHOUSE_USER=ryvr -e CLICKHOUSE_PASSWORD=dev \
  -e CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT=1 clickhouse/clickhouse-server:25.8

cat > .env <<ENV
APP_ENV=local
APP_DEBUG=true
APP_URL=http://localhost:8000
APP_KEY=base64:$(openssl rand -base64 32)
DB_CONNECTION=sqlite
DATABASE_URL=sqlite://storage/app/ryvr.db?mode=rwc
CACHE_STORE=memory
QUEUE_CONNECTION=sync
CLICKHOUSE_USERNAME=ryvr
CLICKHOUSE_PASSWORD=dev
ENV

npm ci && npm run build
cargo run -- migrate
cargo run -- ryvr:demo    # example data; prints the sign-in
cargo run                 # http://localhost:8000
```

`npm run dev` serves the dashboard with hot reload. Laravel Rust cannot open SQLite files on Windows yet, so run and test the server on Linux, macOS or in a container there.

## Test

```bash
cargo test
cargo clippy --all-targets && cargo fmt --check
npm test && npm run check
```

Tests that need ClickHouse run when these are set. They drop and recreate databases named `ryvr_test_*`.

```bash
export RYVR_TEST_CLICKHOUSE_URL=http://127.0.0.1:8123
export RYVR_TEST_CLICKHOUSE_USER=ryvr RYVR_TEST_CLICKHOUSE_PASSWORD=dev
```

The browser tests drive a running server that was filled with `ryvr:demo`:

```bash
npx playwright install chromium
APP_URL=http://localhost:8000 npx playwright test -c e2e flows
```

The expected numbers in `tests/data` are recorded answers. A change that means to count differently updates them in the same commit.

## Screenshots

The README images are captured from the running app, never mocked up:

```bash
APP_URL=http://localhost:8000 npm run screenshots
```

Run the capture soon after `ryvr:demo`, so the realtime screens still have visitors. `e2e/screenshots.spec.ts` captures each screen in light and dark and fails on any console error, and `e2e/frame.mjs` frames them into `.github/screenshots/`.

## Rules

- Never name other analytics products, in code, docs or commits.
- No em dashes in user-facing copy.
- Keep the tracker under 1.5 KB gzipped. `npm run build:tracker` and `npm run build:embed` rebuild `r.js` and `embed.js`.
- Plain, imperative commit messages that say what the change does, such as `Fix the period picker`.

## Security

Report vulnerabilities privately as described in [Security](SECURITY.md). Never open a public issue for a security problem.

## Code of conduct

Follow the [Code of conduct](CODE_OF_CONDUCT.md) in all project spaces.
