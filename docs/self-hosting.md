# Self-hosting RYVR

## What you need

- A Linux server with Docker and Docker Compose. 2 GB of memory is a sensible start for small sites.
- A hostname for RYVR (for example `analytics.example.com`) whose DNS points at the server.
- Ports 80 and 443 open. RYVR gets and renews its own TLS certificate from Let's Encrypt.

## Install

```bash
git clone https://github.com/RyvrAnalytics/ryvr.git && cd ryvr
cp .env.example .env
```

Edit `.env`. Two settings are required:

| Setting               | What to put                                                   |
| --------------------- | ------------------------------------------------------------- |
| `RYVR_TLS_DOMAIN`     | Your RYVR hostname. Starting RYVR accepts the Let's Encrypt terms |
| `CLICKHOUSE_PASSWORD` | A long random string: `openssl rand -hex 32`                  |

Then start it:

```bash
docker compose up -d --build
```

Open `https://your-hostname`. The first account becomes the owner. After that, sign-ups are closed and people join by invitation.

## Settings

| Variable                   | Default   | Meaning                                                                             |
| -------------------------- | --------- | ----------------------------------------------------------------------------------- |
| `RYVR_TLS_DOMAIN`          |           | Hostnames to get certificates for, separated by commas                              |
| `RYVR_ACME_DIRECTORY`      |           | Another certificate authority, or the Let's Encrypt staging one                     |
| `RYVR_URL`                 |           | The public address, when a reverse proxy handles TLS                                |
| `RYVR_LISTEN`              | `:8080`   | Where to listen without `RYVR_TLS_DOMAIN` (`:80` in the compose file)               |
| `RYVR_CLIENT_IP_HEADER`    |           | The header that holds the visitor's address, behind a proxy you control             |
| `RYVR_TRUST_CDN_COUNTRY`   | `false`   | Use the CDN's country header when the location database has no answer               |
| `RYVR_GEOIP_AUTO_UPDATE`   | `false`   | Download the free [DB-IP](https://db-ip.com) city database every month (CC BY 4.0)   |
| `RYVR_SMTP_URL`            |           | `smtp://user:password@host:587`. Without it, invitation links are shown in the app  |
| `RYVR_MAIL_FROM`           |           | The sender, such as `RYVR <analytics@example.com>`                                  |
| `RYVR_RETENTION_MONTHS`    | keep all  | Delete events older than this many months                                           |
| `RYVR_SESSION_TIMEOUT`     | `30`      | Minutes without a hit that end a visit                                              |
| `RYVR_INGEST_RATE_LIMIT`   | `300`     | Hits a minute from one address for one site                                         |
| `RYVR_INGEST_MAX_BUFFERED` | `2000000` | Queued hits after which new ones are refused and counted                            |
| `CLICKHOUSE_READ_USERNAME` |           | A ClickHouse user that may only read, for the reports; with `CLICKHOUSE_READ_PASSWORD` |
| `RYVR_TRACKER_URL`         |           | Another server that serves `r.js` and takes the hits                                |
| `RYVR_COLLECTOR_ENABLED`   | `true`    | `false` refuses hits here, when another server takes them                           |
| `RYVR_INGEST_KEY_PEPPER`   |           | Mixed into stored secret ingest keys, so another server can check them              |
| `RYVR_MAX_DATA_MB`         | `4096`    | Size of the SQLite file after which new hits are refused and counted                |
| `RYVR_HEALTH_TOKEN`        |           | A token that shows the details on `/health`                                         |
| `RYVR_DATA_FILE`           | `ryvr.db` | The SQLite file. Its key and the certificates are kept beside it                    |
| `CLICKHOUSE_URL`, `CLICKHOUSE_DATABASE`, `CLICKHOUSE_USERNAME`, `CLICKHOUSE_PASSWORD` | | The event store, version 24.8 or newer |

## Behind a reverse proxy or CDN

Leave `RYVR_TLS_DOMAIN` empty, set `RYVR_URL` to the public `https://` address, and point the proxy at the container's port 80. Set `RYVR_CLIENT_IP_HEADER` to the header your proxy fills in, for example `X-Forwarded-For`, or `CF-Connecting-IP` behind Cloudflare. RYVR reads the last address in it, which is the one your proxy saw.

Only do this when the proxy is the only way to reach RYVR. Otherwise the header can be forged.

## Commands

Run them with `docker compose run --rm ryvr <command>`.

| Command                       | What it does                                           |
| ----------------------------- | ------------------------------------------------------ |
| `import-php [organization]`   | Move an organization from ryvr-php ([how](moving-from-php.md)) |
| `demo`                        | Fill an empty install with example sites and traffic   |
| `site add <domain>`           | Add a site and print its tracking key                  |
| `user reset-password <email>` | Print a link that sets a new password, for one hour    |
| `user disable-2fa <email>`    | Turn off someone's two-factor authentication           |
| `geoip update`                | Download the location database now                     |
| `prune`                       | Delete events past the retention period now            |
| `migrate`                     | Update the ClickHouse schema (done on start as well)   |

## Health

`GET /health` returns `{"status":"ok"}` with HTTP 200, or `{"status":"error"}` with HTTP 503 when a dependency fails. Requests from the machine itself also receive the database, ClickHouse and queue checks. To see them from elsewhere, set `RYVR_HEALTH_TOKEN` and send it as `Authorization: Bearer <token>`.

## Capacity

On a laptop running the compose stack, RYVR accepted between 1,170 and 2,050 hits a second in four runs of 60,000 (p95 between 56 and 256 ms) and stored every one, using about 50 MB of memory (about 130 MB with the location database loaded). ClickHouse used about 240 MB. Your server will differ.

Accepted hits go into a queue on disk before RYVR answers, and from there to ClickHouse about once a second. If ClickHouse stops, hits wait in the queue, also across a restart of RYVR. After a sudden power loss the last moments can be missing. A batch that is retried after a crash is not counted twice. When the queue reaches `RYVR_INGEST_MAX_BUFFERED`, new hits are refused rather than old ones discarded, and each one is counted as "shed" on the dashboard.

## Upgrades

```bash
git pull
docker compose up -d --build
```

RYVR updates its SQLite and ClickHouse tables before it starts serving. Make a backup first.

## Backups

Back up three things:

1. The `data` volume: the SQLite file, its `.key` file and the certificates. Without the key file, two-factor and embed secrets cannot be read. Stop RYVR while you copy it: `docker compose stop ryvr`.
2. ClickHouse: `docker compose exec clickhouse clickhouse-client --query "BACKUP DATABASE ryvr TO File('backup.zip')"` (needs a `backups` disk), or snapshot the `events` volume while the stack is stopped.
3. Your `.env` file.

## Privacy

- No cookies or identifiers are set on tracked sites.
- Visitor ids are a hash of a daily random salt, the site, the IP address and the user agent. Salts are deleted after two days, so ids cannot be linked across days, and nobody, including the server operator, can recompute them.
- IP addresses are used during the request (exclusion rules, location lookup) and are not stored with events.
- Sites can ask for consent first: add `data-consent="required"` to the script and call `ryvr.consent(true)` after the visitor agrees.
- The dashboard sets one session cookie for people who sign in. Favicons are fetched by the server, so visitors' referrers are not sent to a third party.

## When events cannot be stored

While ClickHouse is down, hits wait in the data file and are written when it is back. If it refuses a single event, the others are still written and that one is kept for 30 days in the `rejected_events` table of the data file. If it refuses a whole batch, for example because of a view you added to `events`, nothing is dropped: the log says why, and the batch is tried again until it works.
