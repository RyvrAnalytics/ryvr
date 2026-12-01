# How the code is organized

RYVR is domain-oriented: code that changes together lives together. Each domain owns its rules, its tables, its pages and its tests.

```
cmd/ryvr            the program and its commands
server              assembles the domains
domains/
  sites             websites and goals; settings pages; favicons
  exclusions        rules that keep traffic out of the numbers
  ingestion         the tracker endpoint, batches, filtering, the queue and the writer
  reporting         queries, dashboard pages, REST API, MCP
  identity          accounts, roles, sign-in, passkeys, members, API keys
  embedding         embed keys, signed tokens, widget endpoints
  installation      this install's settings and first run
platform/           plumbing that knows nothing about any domain
  clickhouse        the event store: queries, inserts, schema
  database          SQLite: opening, migrating, sealing secrets
  web               pages, sessions, forms, security headers
  config, health, mail
web/                the dashboard, in Vue
  src/domains/      the same domains, with their pages and components
  src/shared/       layout and interface parts
  dist/             the build that Go embeds
importphp           moves an organization from ryvr-php
packages/           the tracker and the embed library (MIT)
```

## Rules

- A domain imports other domains in one direction only: `sites` knows nothing about `reporting`, and `reporting` may read `sites`. Go refuses import cycles, so a wrong turn does not compile.
- `platform` never imports a domain.
- What a domain needs from elsewhere comes in through its constructor, often as one function. `server` does the wiring.
- A domain's tables are in its `Schema`. Each step runs once, so add a step and never edit one that was released.

Inside a domain, the model has no database or HTTP in it, the store holds the SQL, and the pages and endpoints turn requests into calls.

## Following a hit

1. `r.js` sends a hit to `POST /e` (`domains/ingestion/collector.go`).
2. The site is found by its key. The hostname, the user agent, known spam and the exclusion rules decide whether the hit counts. A dropped hit becomes a counter.
3. The hit is enriched: source and channel, browser and device, place, the daily visitor id and the visit.
4. It is queued in SQLite and the answer is 202, whether it was counted or not, so bots learn nothing.
5. The writer (`writer.go`) sends batches to ClickHouse with a token, so a retry is not counted twice.

## Reading numbers

`domains/reporting/analytics.go` holds every query. `Query.Sites` is the access boundary and is filled from what the reader may see, never from the request. Column names come from one fixed list, and every value is a bound parameter.

`domains/reporting/testdata/php.json` and `domains/ingestion/testdata/php.json` hold answers from ryvr-php on the same data. The tests compare against them, so both versions count the same way.

## Pages

The server renders a page as a component name and its data (the Inertia protocol, in `platform/web/page.go`). `web/src/app.ts` finds the component: `sites/Show` is `domains/reporting/pages/sites/Show.vue`. Forms are ordinary requests that answer with a redirect; errors come back with the next page.

## Adding a domain from another program

`server.New` accepts extra schemas, and `Server.Add` takes anything with a `Routes` method:

```go
s, err := server.New(config.FromEnv(), reviews.Schema)
if err != nil {
    return err
}
s.Add(reviews.New(s.DB, s.Gate))
return s.Run(ctx)
```
