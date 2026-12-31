# Self-hosting RYVR

## What you need

- A Linux server (amd64 or arm64) with Docker and Docker Compose 2.23 or later. 2 GB of memory is enough for small sites. Building the image yourself takes more: 4 GB, or add swap.
- A hostname for RYVR (for example `analytics.example.com`) whose DNS points at the server.
- Ports 80 and 443 open. Caddy gets and renews a TLS certificate from Let's Encrypt.

## Install

Each release has the two files an install needs. Put them in a folder of their own:

```bash
mkdir ryvr && cd ryvr
curl -fsSLO https://github.com/RyvrAnalytics/ryvr/releases/latest/download/compose.yaml
curl -fsSL -o .env https://github.com/RyvrAnalytics/ryvr/releases/latest/download/env.example
```

Edit `.env`. Three settings are required:

| Setting               | What to put                                                                    |
| --------------------- | ------------------------------------------------------------------------------ |
| `RYVR_DOMAIN`         | Your RYVR hostname. Starting RYVR accepts the Let's Encrypt terms               |
| `APP_KEY`             | `echo "base64:$(openssl rand -base64 32)"`. Keep it: it seals sessions and secrets |
| `CLICKHOUSE_PASSWORD` | A long random string: `openssl rand -hex 32`                                   |

Then start it:

```bash
docker compose up -d
```

Open `https://your-hostname`. The first account becomes the owner. After that, sign-ups are closed and people join by invitation.

## Settings

| Variable                   | Default   | Meaning                                                                             |
| -------------------------- | --------- | ----------------------------------------------------------------------------------- |
| `RYVR_DOMAIN`              |           | The public hostname                                                                 |
| `APP_LOCALE`               | `en`      | The language for people who chose none and whose browser asks for none that RYVR has: `en`, `fr`, `de` or `es` |
| `APP_URL`                  | `https://` and the hostname | The public address. Other hostnames are refused. Passkeys belong to its hostname, so changing it means adding them again |
| `RYVR_TRUSTED_PROXIES`     |           | Addresses or networks of proxies in front of RYVR that may say who the visitor is, separated by commas. `compose.yaml` adds its own Caddy |
| `RYVR_TRUST_CDN_COUNTRY`   | `false`   | Use the CDN's country header when the location database has no answer               |
| `RYVR_GEOIP_DATABASE`      | `/data/city.mmdb` | Path of a city database in MaxMind format. It is read again when it changes |
| `RYVR_GEOIP_AUTO_UPDATE`   | `false`   | Download the free [DB-IP](https://db-ip.com) city database to that path every month (CC BY 4.0) |
| `RYVR_SMTP_URL`            |           | `smtp://user:password@host:587` (STARTTLS) or `smtps://` (TLS). Invitations, reset links and security notices then go by email; without it, links are shown in the app. A password is only sent over TLS |
| `RYVR_MAIL_FROM`           |           | The sender, such as `RYVR <analytics@example.com>`. Needed with `RYVR_SMTP_URL`     |
| `MAIL_MAILER`              | `log`     | `resend` or `ses` to send email through those services instead of SMTP              |
| `RYVR_REFERRER_SPAM_FILE`  |           | A file of more referrer spam domains, one a line, added to the list RYVR ships. It is read again when it changes |
| `RYVR_REFERRER_SPAM_URL`   |           | An `https://` address to download that file from every week. The old file stays if a download fails or lists no domains |
| `RYVR_RETENTION_MONTHS`    | keep all  | Delete events older than this many whole months, once a day                         |
| `RYVR_SESSION_TIMEOUT`     | `30`      | Minutes without a hit that end a visit                                              |
| `RYVR_INGEST_RATE_LIMIT`   | `300`     | Hits a minute from one network for one site                                         |
| `RYVR_INGEST_MAX_BUFFERED` | `2000000` | Queued hits after which new ones are refused and counted                            |
| `RYVR_MAX_DATA_MB`         | `4096`    | Size of the SQLite file after which new hits are refused and counted                |
| `RYVR_TRACKER_URL`         |           | Another server that serves `r.js` and takes the hits                                |
| `RYVR_COLLECTOR_ENABLED`   | `true`    | `false` refuses hits here, when another server takes them                           |
| `RYVR_INGEST_KEY_PEPPER`   |           | Mixed into stored secret ingest keys, so another server can check them              |
| `RYVR_HEALTH_TOKEN`        |           | A token that shows the details on `/health`                                         |
| `CLICKHOUSE_URL`, `CLICKHOUSE_DATABASE`, `CLICKHOUSE_USERNAME`, `CLICKHOUSE_PASSWORD` | | The event store, version 24.8 or newer |

## Behind another proxy or CDN

Put your proxy in front of Caddy, or in place of it on port 8000 of the `ryvr` container. Then set `RYVR_TRUSTED_PROXIES` in `.env` to the addresses or networks it connects from, and run `docker compose up -d`. A CDN publishes its networks; list all of them.

RYVR ignores `X-Forwarded-For` from anyone else. Without this setting every visitor seems to come from the proxy, so visitors with the same browser are counted as one, and they share one limit on hits and sign-ins.

## Commands

Run them with `docker compose run --rm ryvr <command>`.

| Command                       | What it does                                         |
| ----------------------------- | ---------------------------------------------------- |
| `ryvr:site-add <domain>`      | Add a site and print its tracking key                |
| `ryvr:reset-password <email>` | Print a link that sets a new password, for one hour  |
| `ryvr:disable-2fa <email>`    | Turn off someone's two-factor authentication         |
| `ryvr:prune`                  | Delete events past the retention period now          |
| `ryvr:geoip-update`           | Download the free location database now              |
| `ryvr:demo`                   | Fill an empty install with example sites and traffic |
| `ryvr:migrate`                | Update the ClickHouse schema (done on start as well) |
| `migrate`                     | Update the SQLite tables (done on start as well)     |

## Health

`GET /health` returns `{"status":"ok"}` with HTTP 200, or `{"status":"error"}` with HTTP 503 when a dependency fails. The queue check fails when 50,000 hits are waiting, or when nothing could be written for five minutes. To see the database, ClickHouse and queue checks one by one, set `RYVR_HEALTH_TOKEN` and send it as `Authorization: Bearer <token>`.

## Capacity

On a laptop, RYVR accepted between 1,160 and 2,050 hits a second in two runs of 30,000 and stored every one, using about 75 MB of memory. ClickHouse used about 240 MB. Your server will differ.

Accepted hits go into a queue on disk before RYVR answers, and from there to ClickHouse about once a second. If ClickHouse stops, hits wait in the queue, also across a restart of RYVR. After a sudden power loss the last moments can be missing. A batch that is retried after a crash is not counted twice. When the queue reaches `RYVR_INGEST_MAX_BUFFERED`, new hits are refused rather than old ones discarded, and each one is counted as "shed" on the dashboard.

## Upgrades

Each release's `compose.yaml` names its own version of the image. To update, make a backup, then fetch the new file and start again:

```bash
curl -fsSLO https://github.com/RyvrAnalytics/ryvr/releases/latest/download/compose.yaml
docker compose up -d
```

RYVR updates its SQLite and ClickHouse tables before it starts serving. To stay on a version or go to a particular one, set `RYVR_VERSION` in `.env` (for example `RYVR_VERSION=0.1.0`). The releases are listed on [GitHub](https://github.com/RyvrAnalytics/ryvr/releases).

To run your own changes instead of a release, build the image from a checkout:

```bash
COMPOSE_FILE=compose.yaml:compose.build.yaml docker compose up -d --build
```

## Backups

For the bundled Compose stack, keep the two data volumes from the same point in time. A separate ClickHouse server needs its own backup.

1. Keep a private copy of `.env` and the matching `compose.yaml`. Record the image versions with `docker compose images`. Without the original `APP_KEY`, two-factor and embed secrets cannot be read.
2. Stop the stack with `docker compose stop`. Schedule downtime because collection also stops.
3. Snapshot the complete `data` and `events` volumes, preserving file ownership and permissions. The first holds SQLite and queued hits, the second holds ClickHouse. Include `certificates` to retain Caddy's TLS state. Store these snapshots and the configuration together in protected storage.
4. Start the stack with `docker compose start` and check `/health`.

### Restore a stopped-stack snapshot

Test the restore on an isolated host first. Keep the original volumes until you have checked the restored reports.

1. Restore the saved `.env` and `compose.yaml` in an empty directory. Use the backed-up image versions before attempting an upgrade. Keep incoming traffic away from this stack.
2. Run `docker compose create` on a host with no existing volumes for this project. This creates the volumes without starting services. The default project name is `ryvr-server`. Run `docker compose config --volumes` to check the volume keys.
3. Restore each snapshot into its corresponding empty volume, including its ownership and permissions. Restore both databases before starting either service.
4. Run `docker compose up -d` and check `docker compose ps` and `docker compose logs ryvr clickhouse`. Confirm that `/health` returns HTTP 200, sign in, and compare a known site's historical counts with the original. Only then route traffic to the restored stack.

## Privacy

- No cookies or identifiers are set on tracked sites.
- Visitor ids are a hash of a daily random salt, the site, the IP address and the user agent. Salts are deleted after two days, so ids cannot be linked across days, and nobody, including the server operator, can recompute them.
- IP addresses are used during the request (exclusion rules, location lookup) and are not stored with events.
- Sites can ask for consent first: add `data-consent="required"` to the script and call `ryvr.consent(true)` after the visitor agrees.
- The dashboard sets one session cookie for people who sign in. Favicons are fetched by the server, so visitors' referrers are not sent to a third party.

## When events cannot be stored

If ClickHouse stops while RYVR is running, hits wait in the data file and are written when it is back. A server starting up needs ClickHouse to check the schema before it accepts traffic. The initial check retries temporary connection and gateway errors after 1, 2 and 4 seconds. If the check still fails, the process exits and Compose can restart it. Already queued hits remain on disk. If it refuses a single event, the others are still written and that one is kept for 30 days in the `rejected_events` table of the data file. If it refuses a whole batch, for example because of a view you added to `events`, nothing is dropped: the log gives ClickHouse's error code, and the batch is tried again until it works.
