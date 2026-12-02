# Moving from the Go version

`ryvr:import-go` copies an install of the Go version (the `go-final` tag) into an empty install of this one. It reads the old data file and the key file beside it, which sealed its secrets, and writes nothing to them. Events stay in ClickHouse: both versions use the same tables, in the same `events` volume, and the organization id does not change.

## What comes along

| Moves                                                                          | Does not move                                            |
| ------------------------------------------------------------------------------ | -------------------------------------------------------- |
| The workspace name, time zone and MCP setting                                  | Passkeys: add them again                                 |
| Members with their roles, passwords, two-factor secrets and recovery codes     | Sign-ins: everyone signs in again                        |
| Sites, goals and exclusion rules                                               | Visits under way: one that spans the switch counts twice |
| API keys, secret ingest keys and embed keys, so integrations keep working      | Password reset links                                     |
| Revoked embed tokens, today's visitor salts, invitations that have not expired | Rules this version cannot read: they move, but paused    |

The Go version wrote the account's number into each passkey, in a form this version cannot read, so a passkey made there cannot sign in here. The command says how many it left out.

The import refuses while the old queue still holds hits, because they would be lost: they must reach ClickHouse first.

## Steps

Both versions keep their data at `/data/ryvr.db` in the same `data` volume, so the old file is moved aside before the new version starts. Its first start would otherwise add its tables to the old file.

1. Back up the `data` volume and your `.env`.
2. Stop the old server with `docker compose stop ryvr`. It writes its queue to ClickHouse as it stops.
3. Update the folder to this version with `git pull`. Compare `.env` with `.env.example`: this version also needs `APP_KEY` (`echo "base64:$(openssl rand -base64 32)"`). Keep `RYVR_INGEST_KEY_PEPPER` if you had set it. Then build: `docker compose build ryvr`.
4. Move the old files aside. The Go version wrote them as another user, so this runs once as root:

```bash
docker compose run --rm --no-deps --user root --entrypoint sh ryvr -c \
  'mkdir /data/go && mv /data/ryvr.db* /data/go/ && chown -R ryvr /data'
```

5. Run the import, before you create an account:

```bash
docker compose run --rm ryvr ryvr:import-go /data/go/ryvr.db /data/go/ryvr.db.key
```

If it fails, nothing was written and you can run it again. If it says the queue still holds entries, ClickHouse was not reachable when the old server stopped: restore the backup from step 1, start the old version until `/health` answers ok, and begin again.

6. Start RYVR with `docker compose up -d` and sign in with your old password. Caddy gets a new certificate for your hostname.

Keep `/data/go` until you are sure everything came along. This version does not read it again.
