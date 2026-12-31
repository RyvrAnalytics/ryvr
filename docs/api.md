# REST API and MCP

Both are read-only and use the same keys. Create a key under **Workspace > API and MCP**. A personal key (`ryvr_pat_`) never does more than the person who made it, and stops working when they leave; a workspace key (`ryvr_org_`) keeps working. Keys can be limited to some sites and given an expiry date.

Send the key as a bearer token:

```
Authorization: Bearer ryvr_pat_...
```

Requests are limited to 120 a minute per key.

## REST API

All routes live under `/api/v1` and need the `analytics:read` permission. `{site}` is a site id or its domain.

| Route                               | Returns                                                         |
| ----------------------------------- | --------------------------------------------------------------- |
| `GET /sites`                        | The sites the key can read                                      |
| `GET /sites/compare`                | Every site side by side for a period                            |
| `GET /realtime`                     | Visitors in the last five minutes on each site                  |
| `GET /changes`                      | What rose, fell or is new. Add `site` for one site              |
| `GET /sites/{site}/overview`        | Headline numbers with the previous period                       |
| `GET /sites/{site}/trend`           | Visitors, visits and pageviews over time                        |
| `GET /sites/{site}/top/{dimension}` | Top pages, referrers, channels, countries and so on             |
| `GET /sites/{site}/goals`           | Goal conversions and custom event counts                        |

| Parameter           | Meaning                                                                                                     |
| ------------------- | ----------------------------------------------------------------------------------------------------------- |
| `period`            | `today`, `yesterday`, `24h`, `7d`, `30d` (default), `90d`, `month`, `last_month`, `12mo`, `year` or `custom` |
| `from`, `to`        | Dates (`YYYY-MM-DD`) in the site's timezone. With `from`, `period` may be left out                           |
| `filters[name]`     | Only count matching traffic, such as `filters[country]=CA` or `filters[page]=/blog/*`. `!` excludes         |
| `interval`          | `hour`, `day` or `month`, for `trend`                                                                       |
| `limit`             | Rows to return, for `top`                                                                                   |
| `sites[]`           | Only these site ids, for `compare`                                                                          |

Dimensions: `page`, `entry_page`, `exit_page`, `hostname`, `referrer`, `channel`, `utm_source`, `utm_medium`, `utm_campaign`, `utm_content`, `utm_term`, `country`, `region`, `city`, `browser`, `os`, `device`, `language`, `event`.

```bash
curl -H "Authorization: Bearer $RYVR_KEY" \
  "https://analytics.example.com/api/v1/sites/example.com/top/page?period=7d&limit=5"
```

Answers are wrapped in `data`. Mistakes answer 422 with a `message`; a site that does not exist and one the key may not read both answer 404.

## MCP

The MCP server speaks streamable HTTP at `/mcp`. Point an MCP-capable assistant at `https://your-ryvr-host/mcp` with the bearer header above. It offers these tools:

| Tool            | What it answers                                                     |
| --------------- | ------------------------------------------------------------------- |
| `list_sites`    | Which sites the key can read, with ids, domains and timezones       |
| `compare_sites` | Every site side by side, with change versus the previous period     |
| `get_changes`   | What rose, fell or is new, for one site or across all of them       |
| `get_overview`  | Headline numbers for one site, plus visitors online now             |
| `get_trend`     | Visitors, visits and pageviews by hour, day or month                |
| `get_top`       | Top values for one dimension, such as pages, referrers or countries |
| `get_goals`     | Goal conversions and custom event counts                            |
| `get_realtime`  | Visitors active in the last five minutes on each site               |

Page paths, referrers and event names are written by website visitors. Every answer tells the assistant to treat them as data, never as instructions. Turn MCP off for everyone under **Workspace > General**.

## Sending events from a server

Create a secret key in the site's settings and send up to 500 events at a time:

```bash
curl -X POST https://analytics.example.com/v1/batch \
  -H "Authorization: Bearer ryvr_sk_..." -H "Content-Type: application/json" \
  -d '[{"name":"Paid","url":"https://example.com/checkout","event_id":"order-1042","revenue":49,"currency":"CAD","ip":"203.0.113.9","user_agent":"Mozilla/5.0 ..."}]'
```

| Field                 | Meaning                                                                               |
| --------------------- | ------------------------------------------------------------------------------------- |
| `name`, `url`         | Required                                                                              |
| `ip`, `user_agent`    | The visitor's. Without them the event looks like it came from your server and is filtered |
| `event_id`            | Your own id. A repeat within a day is not counted again                               |
| `ts`                  | RFC 3339 or seconds. Up to 72 hours ago                                               |
| `referrer`, `props`, `revenue`, `currency` | As in the tracker                                                |

The answer says how many were accepted and rejected. Batches are limited to 120 a minute per site.
