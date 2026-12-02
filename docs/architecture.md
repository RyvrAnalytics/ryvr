# How the code is organized

RYVR is domain-oriented: code that changes together lives together. Each domain owns its rules, its tables, its pages and its tests.

```
src/
  app.rs            assembles the domains
  shell.rs          what surrounds every page: shared data, security headers
  domains/
    sites           websites and goals; settings pages; favicons
    exclusions      rules that keep traffic out of the numbers
    ingestion       the tracker endpoint, batches, filtering, the queue and the writer
    reporting       queries, dashboard pages, REST API, MCP
    identity        accounts, roles, sign-in, two-factor, passkeys, members, API keys
    embedding       embed keys, signed tokens, widget endpoints
    installation    this install's settings and first run
  platform/         plumbing that knows nothing about any domain
    clickhouse      the event store: queries, inserts, schema
    health
    mail            email over SMTP
    lang            translations: the active language and its texts
  console/          commands, and the example data
database/migrations the SQLite tables
lang/               the texts in each language (docs/translations.md)
resources/js/       the dashboard, in Vue
  domains/          the same domains, with their pages and components
  shared/           layout and interface parts
packages/           the tracker and the embed library (MIT)
tests/              one file for each domain; tests/data holds recorded answers
```

## Rules

- A domain uses other domains in one direction only: `sites` knows nothing about `reporting`, and `reporting` may read `sites`.
- `platform` never uses a domain.
- What a domain needs from one that comes later is a trait that `app.rs` fills in. The API's keys and the site settings' secret keys work like that.
- A migration that was released is never edited. Add another.
- The framework is a beta, so its version is pinned. Moving to another one is a change of its own.

## Following a hit

1. `r.js` sends a hit to `POST /e` (`src/domains/ingestion`).
2. The site is found by its key. The hostname, the user agent, known referrer spam (`ingestion/referrer-spam.txt` and the install's own file) and the exclusion rules decide whether the hit counts. A dropped hit becomes a counter.
3. The hit is enriched: source and channel, browser and device, place, the daily visitor id and the visit.
4. It is queued in SQLite and the answer is 202, whether it was counted or not, so bots learn nothing.
5. The writer sends batches to ClickHouse every second, with a token, so a retry is not counted twice.

## Reading numbers

`src/domains/reporting/analytics.rs` holds every query. The sites of a query are the access boundary and are filled from what the reader may see, never from the request. Column names come from one fixed list, and every value is a bound parameter.

`tests/data` holds recorded expected answers for a fixed set of events. The tests compare every query with them, so a change in how something is counted is always deliberate.

## Pages

A handler renders a page as a component name and its data. `resources/js/app.ts` finds the component: `sites/Show` is `domains/reporting/pages/sites/Show.vue`. Forms are ordinary requests that answer with a redirect; errors come back with the next page.
