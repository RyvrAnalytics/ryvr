<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/brand/ryvr-logo-on-dark.png">
    <img src=".github/brand/ryvr-logo.png" height="56" alt="RYVR">
  </picture>
</p>

<h1 align="center"><sup>beta</sup></h1>

<h3 align="center">Privacy-first web analytics for people who run more than one site.</h3>

<p align="center">
  <img src="https://img.shields.io/badge/status-beta-b45309" alt="Status: beta"> ·
  <a href="docs/self-hosting.md"><b>Self-hosting</b></a> ·
  <a href="docs/tracking.md"><b>Tracking</b></a> ·
  <a href="docs/api.md"><b>API and MCP</b></a> ·
  <a href="docs/embedding.md"><b>Embedding</b></a> ·
  <a href="CONTRIBUTING.md"><b>Contributing</b></a>
</p>

> [!WARNING]
> **RYVR is beta software.** Expect breaking changes to the database schema, the API and the tracker between releases, and missing features. It is not yet recommended for production-critical use. Keep backups and read the commit log before you upgrade.

<br>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/screenshots/portfolio-dark.png">
    <img src=".github/screenshots/portfolio-light.png" alt="All sites: visitors across four sites over 30 days as a stacked chart, a What changed list, and a table of every site with sparklines, visitors, change, pageviews, bounce rate and duration" width="100%">
  </picture>
</p>

## What is RYVR?

RYVR counts visits without cookies, filters out bots, AI agents and monitoring probes, and puts all of your sites side by side. Invite your team, let AI assistants read the numbers over MCP, and show charts inside your own product.

It is written in Rust with [Laravel Rust](https://laravel.com/rust), and its dashboard in Vue with Inertia. ClickHouse stores the events and SQLite stores everything else, so you host it with three small containers: RYVR, ClickHouse and a web server for TLS. The tracker is one small script tag. RYVR does not build visitor profiles, follow people across sites or days, or store IP addresses.

<table>
<tr>
<td width="50%" valign="middle">

### A clean dashboard per site

Visitors, visits and pageviews against the previous period, what changed, where each channel lands, and pages, sources and audience in one view. Click any row to filter the whole dashboard by it.

[How tracking works](docs/tracking.md)

</td>
<td width="50%">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/screenshots/site-dark.png">
  <img src=".github/screenshots/site-light.png" alt="Site dashboard with headline numbers, a trend chart against the previous period, what changed, and where each channel lands">
</picture>
</td>
</tr>
<tr>
<td width="50%">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/screenshots/now-dark.png">
  <img src=".github/screenshots/now-light.png" alt="Right now: visitors in the last five minutes, pageviews per minute for the last half hour, pages being read, where visitors arrive from and where they are">
</picture>
</td>
<td width="50%" valign="middle">

### Right now

Who is on the site in the last five minutes, which pages they are reading, where they came from and where they are. It refreshes on its own every few seconds.

</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Traffic you can trust

Crawlers, AI agents, headless browsers, uptime checks and your own exclusion rules (IP ranges, user agents, paths, hostnames, referrers, countries) never reach your numbers, and the dashboard shows how much was filtered.

[Privacy and exclusions](docs/self-hosting.md#privacy)

</td>
<td width="50%">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/screenshots/exclusions-dark.png">
  <img src=".github/screenshots/exclusions-light.png" alt="Site settings showing exclusion rules for a path, a hostname and a referrer, plus rules for every site that match an IP range and a user agent">
</picture>
</td>
</tr>
<tr>
<td width="50%">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/screenshots/api-dark.png">
  <img src=".github/screenshots/api-light.png" alt="API and MCP settings with a workspace key and a personal key, and the form to create a key with permissions, sites and expiry">
</picture>
</td>
<td width="50%" valign="middle">

### API and MCP

A read-only REST API and an MCP server, both scoped by keys that never see more than their owner. Point an AI assistant at `/mcp` and ask what changed this week.

[REST API and MCP tools](docs/api.md)

</td>
</tr>
</table>

## Features

<table>
<tr>
<td width="33%" valign="top">

**Every site at once**

- Visitors, pageviews, bounce rate and duration for all sites
- Stacked trend and sparklines per site
- What changed: sites that rose, fell or went quiet
- Visitors online now, per site

</td>
<td width="33%" valign="top">

**Site dashboard**

- Pages, entry pages and exit pages
- Referrers, channels (including AI assistants), sources and campaigns
- Countries, cities, devices, browsers and OS
- Where each channel lands, by first page

</td>
<td width="33%" valign="top">

**Events and goals**

- Custom events with properties
- Revenue and currency on events
- Goals for a page or an event, with conversion rate
- Outbound links and file downloads, recorded on their own

</td>
</tr>
<tr>
<td width="33%" valign="top">

**Periods and filters**

- Today, 24 hours, 7, 30 and 90 days, 12 months and more
- Custom date ranges
- Comparison with the previous period
- Filter by any row; CSV export

</td>
<td width="33%" valign="top">

**Traffic you can trust**

- Crawlers, AI agents, monitoring probes and automated browsers filtered
- Referrer spam and unknown hostnames dropped
- Exclusion rules for one site or all of them, with notes and pause
- A count of what was kept out, on the dashboard

</td>
<td width="33%" valign="top">

**No cookies, no personal data**

- Visitors counted with a hash that changes every day
- IP addresses are never stored
- Optional consent mode in the tracker
- `?ryvr_ignore=1` to skip your own browser

</td>
</tr>
<tr>
<td width="33%" valign="top">

**Your team**

- Owner, admin, analyst and viewer roles
- Invitations by email or by link
- Two-factor authentication and passkeys
- Sign-out everywhere when a password changes

</td>
<td width="33%" valign="top">

**API, MCP and embeds**

- Read-only REST API under `/api/v1`
- MCP server over streamable HTTP at `/mcp`
- Charts in your own product, with short-lived signed tokens
- Batches from your server with a secret key

</td>
<td width="33%" valign="top">

**Run it yourself**

- Three containers, with automatic TLS
- Survives a ClickHouse outage without losing hits
- Configurable retention and free location updates
- About 1.4 KB tracker (gzipped) that works with single-page apps

</td>
</tr>
</table>

## Built with

<p>
  <img src="https://img.shields.io/badge/Rust-000000?style=for-the-badge&logo=rust&logoColor=white" alt="Rust">
  <img src="https://img.shields.io/badge/Laravel_Rust-FF2D20?style=for-the-badge&logo=laravel&logoColor=white" alt="Laravel Rust">
  <img src="https://img.shields.io/badge/Inertia-9553E9?style=for-the-badge&logo=inertia&logoColor=white" alt="Inertia">
  <img src="https://img.shields.io/badge/Vue_3-4FC08D?style=for-the-badge&logo=vuedotjs&logoColor=white" alt="Vue 3">
  <img src="https://img.shields.io/badge/TypeScript-3178C6?style=for-the-badge&logo=typescript&logoColor=white" alt="TypeScript">
  <img src="https://img.shields.io/badge/Tailwind_CSS_4-06B6D4?style=for-the-badge&logo=tailwindcss&logoColor=white" alt="Tailwind CSS 4">
  <img src="https://img.shields.io/badge/ClickHouse-FFCC01?style=for-the-badge&logo=clickhouse&logoColor=black" alt="ClickHouse">
  <img src="https://img.shields.io/badge/SQLite-003B57?style=for-the-badge&logo=sqlite&logoColor=white" alt="SQLite">
  <img src="https://img.shields.io/badge/Docker-2496ED?style=for-the-badge&logo=docker&logoColor=white" alt="Docker">
</p>

## Quick start

Requires a Linux server with Docker and Docker Compose, and a hostname that points at it.

```bash
git clone https://github.com/RyvrAnalytics/ryvr.git && cd ryvr
cp .env.example .env   # fill in the hostname, a key and a password
docker compose up -d --build
```

Open your hostname, create the first account, add a site and paste the tracking snippet into its `<head>`:

```html
<script
    defer
    src="https://analytics.example.com/r.js"
    data-key="ryvr_ingest_..."
></script>
```

```js
ryvr.track('Signup', { plan: 'pro' });
ryvr.track('Purchase', { sku: 'A1' }, { revenue: 49, currency: 'CAD' });
```

To look around first, fill an empty install with example sites and traffic: `docker compose run --rm ryvr ryvr:demo`.

See [docs/self-hosting.md](docs/self-hosting.md) for the details, upgrades and backups. To work on RYVR itself, see [CONTRIBUTING.md](CONTRIBUTING.md).

## Earlier versions

RYVR was first written in [PHP](https://github.com/RyvrAnalytics/ryvr-php), then in Go (the [`go-final`](https://github.com/RyvrAnalytics/ryvr/tree/go-final) tag). The tracker, the API and the event tables are the same, and the tests compare this version's numbers with answers recorded from the first. To move an install across, see [Moving from ryvr-php](docs/moving-from-php.md) or [Moving from the Go version](docs/moving-from-go.md).

## Learn more

[Contributing](CONTRIBUTING.md) · [Code of conduct](CODE_OF_CONDUCT.md) · [Security](SECURITY.md) · [Accessibility](ACCESSIBILITY.md)

|                  |                                                                                                                        |
| ---------------- | ---------------------------------------------------------------------------------------------------------------------- |
| **Running**      | [Self-hosting](docs/self-hosting.md)                                                                                   |
| **Using**        | [Tracking and events](docs/tracking.md) · [REST API and MCP](docs/api.md) · [Embedding](docs/embedding.md)             |
| **Contributing** | [Develop, test and regenerate screenshots](CONTRIBUTING.md) · [How the code is organized](docs/architecture.md)        |

## Licence

The program is licensed under the [GNU AGPL v3](LICENSE). The tracker in `packages/tracker` and the embed library in `packages/embed` are MIT licensed so they can be used anywhere. Other notices are in [NOTICE](NOTICE).
