package reporting

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"reflect"
	"strings"
	"testing"
	"time"
	_ "time/tzdata"

	"github.com/RyvrAnalytics/ryvr/domains/sites"
	"github.com/RyvrAnalytics/ryvr/platform/clickhouse"
)

// The expected answers come from ryvr-php on the same data.
func TestParityWithPHP(t *testing.T) {
	base := os.Getenv("RYVR_TEST_CLICKHOUSE_URL")
	if base == "" {
		t.Skip("RYVR_TEST_CLICKHOUSE_URL is not set")
	}
	ctx := context.Background()
	user, pass := os.Getenv("RYVR_TEST_CLICKHOUSE_USER"), os.Getenv("RYVR_TEST_CLICKHOUSE_PASSWORD")
	admin := clickhouse.New(base, "default", user, pass)
	for _, sql := range []string{"DROP DATABASE IF EXISTS ryvr_go_analytics_test", "CREATE DATABASE ryvr_go_analytics_test"} {
		if _, err := admin.Exec(ctx, sql, nil); err != nil {
			t.Fatal(err)
		}
	}
	ch := clickhouse.New(base, "ryvr_go_analytics_test", user, pass)
	if _, err := ch.Migrate(ctx); err != nil {
		t.Fatal(err)
	}
	seed, err := os.ReadFile("testdata/seed.sql")
	if err != nil {
		t.Fatal(err)
	}
	for _, sql := range strings.Split(string(seed), ";") {
		if strings.TrimSpace(sql) == "" {
			continue
		}
		if _, err := ch.Exec(ctx, sql, nil); err != nil {
			t.Fatal(err)
		}
	}
	raw, err := os.ReadFile("testdata/php.json")
	if err != nil {
		t.Fatal(err)
	}
	var cases []map[string]json.RawMessage
	if err := json.Unmarshal(raw, &cases); err != nil || len(cases) < 8 {
		t.Fatalf("%d cases, %v", len(cases), err)
	}
	a := New(ch)
	for i, c := range cases {
		var ids []string
		var zone, from, to string
		filters := map[string]string{}
		for key, into := range map[string]any{"sites": &ids, "zone": &zone, "from": &from, "to": &to} {
			if err := json.Unmarshal(c[key], into); err != nil {
				t.Fatal(err)
			}
		}
		_ = json.Unmarshal(c["filters"], &filters) // PHP writes an empty map as [].
		loc, err := time.LoadLocation(zone)
		if err != nil {
			t.Fatal(err)
		}
		var fs []Filter
		for d, v := range filters {
			fs = append(fs, Filter{d, v})
		}
		q, err := NewQuery(ids, "custom", loc, fs, from, to, time.Now())
		if err != nil {
			t.Fatal(err)
		}
		check := func(name string, got any, err error) {
			t.Helper()
			if err != nil {
				t.Errorf("case %d %s: %v", i, name, err)
				return
			}
			b, _ := json.Marshal(got)
			var g, w any
			_ = json.Unmarshal(b, &g)
			_ = json.Unmarshal(c[name], &w)
			if !reflect.DeepEqual(normal(g), normal(w)) {
				t.Errorf("case %d %s\n got %.900s\nwant %.900s", i, name, b, c[name])
			}
		}
		check("interval", q.Interval(), nil)
		check("buckets", q.Buckets(q.Interval()), nil)
		s0, err := a.Summary(ctx, q)
		check("summary", s0, err)
		prev, err := a.Summary(ctx, q.Previous())
		check("previous", prev, err)
		series, err := a.Timeseries(ctx, q, q.Interval())
		check("series", series, err)
		chs, err := a.Channels(ctx, q, q.Interval())
		names := []Node{}
		for _, c := range chs {
			names = append(names, Node{c.Name, sum(c.Visits)})
		}
		check("channels", names, err)
		bds := map[string][]Row{}
		for _, d := range []string{"page", "channel", "referrer", "country", "city", "event", "utm_campaign", "browser", "entry_page", "exit_page"} {
			if bds[d], err = a.Breakdown(ctx, q, d, 20); err != nil {
				t.Fatal(err)
			}
		}
		check("breakdowns", bds, nil)
		batched, err := a.Breakdowns(ctx, q, []string{"page", "event", "utm_campaign", "channel"}, 20)
		check("batched", batched, err)
		per, err := a.PerSite(ctx, q)
		check("per_site", per, err)
		drops, err := a.Drops(ctx, q)
		check("drops", drops, err)
		one := "01960000-0000-7000-8000-000000000001"
		results, err := a.Goals(ctx, q, []sites.Goal{
			{ID: "g0", Site: one, Name: "g0", Type: "pageview", Value: "/blog/*"}, {ID: "g1", Site: one, Name: "g1", Type: "event", Value: "Signup"},
			{ID: "g2", Site: one, Name: "g2", Type: "pageview", Value: "/pricing"},
		})
		check("goals", results, err)
		flows, err := a.Flows(ctx, q)
		total := 0
		for _, l := range flows.Links {
			total += l.Visits
		}
		check("flow_total", total, err)
		check("flow_sources", flows.Nodes.Sources, nil)
		keys, err := a.PropertyKeys(ctx, q, "Signup")
		check("keys", keys, err)
		plan, err := a.Property(ctx, q, "Signup", "plan", 20)
		check("plan", plan, err)
		changes, err := a.Changes(ctx, q)
		check("changes", changes, err)
		rows, err := a.Export(ctx, q, 100000)
		// ryvr-php returns no rows here, so this one is checked against a visit count instead.
		events := 0
		for _, p := range bds["event"] {
			events += p.Events
		}
		if pages := s0.Pageviews; err != nil || len(rows) != pages+events {
			t.Errorf("case %d export: %d rows, want %d+%d (%v)", i, len(rows), pages, events, err)
		}
	}
	everyFilter(t, a)
}

// Every filter must work in every query; an alias that shadows a column breaks one quietly.
func everyFilter(t *testing.T, a *Analytics) {
	ctx := context.Background()
	for _, d := range DimensionNames {
		for _, v := range []string{"x", "!x", "/a*", "it's 100%"} {
			q, err := NewQuery([]string{"01960000-0000-7000-8000-000000000001"}, "custom", time.UTC, []Filter{{d, v}}, "2026-03-31", "2026-04-29", time.Now())
			if err != nil {
				t.Fatal(err)
			}
			_, e1 := a.Summary(ctx, q)
			_, e2 := a.Timeseries(ctx, q, "day")
			_, e3 := a.Channels(ctx, q, "day")
			_, e4 := a.Breakdowns(ctx, q, DimensionNames, 5)
			_, e5 := a.Flows(ctx, q)
			_, e6 := a.PerSite(ctx, q)
			_, e7 := a.Changes(ctx, q)
			_, e8 := a.Export(ctx, q, 10)
			errs := []error{e1, e2, e3, e4, e5, e6, e7, e8}
			for _, b := range append([]string{"entry_page", "exit_page"}, DimensionNames...) {
				_, err := a.Breakdown(ctx, q, b, 5)
				errs = append(errs, err)
			}
			if err := errors.Join(errs...); err != nil {
				t.Errorf("filter %s=%s: %v", d, v, err)
			}
		}
	}
}

// normal ignores fields PHP leaves out: zero events on visit breakdowns, and empty maps written as [].
func normal(v any) any {
	switch t := v.(type) {
	case map[string]any:
		out := map[string]any{}
		for k, x := range t {
			if k == "events" && x == float64(0) {
				continue
			}
			if x = normal(x); x != nil {
				out[k] = x
			}
		}
		if len(out) == 0 {
			return nil
		}
		return out
	case []any:
		if len(t) == 0 {
			return nil
		}
		out := make([]any, len(t))
		for i, x := range t {
			out[i] = normal(x)
		}
		return out
	}
	return v
}

func TestPeriods(t *testing.T) {
	zone, err := time.LoadLocation("America/Edmonton")
	if err != nil {
		t.Fatal(err)
	}
	now := time.Date(2026, 3, 31, 15, 20, 0, 0, zone)
	for period, want := range map[string]string{
		"today": "2026-03-31 2026-03-31 hour", "yesterday": "2026-03-30 2026-03-30 hour", "7d": "2026-03-25 2026-03-31 day",
		"30d": "2026-03-02 2026-03-31 day", "90d": "2026-01-01 2026-03-31 day", "month": "2026-03-01 2026-03-31 day",
		"last_month": "2026-02-01 2026-02-28 day", "12mo": "2025-04-01 2026-03-31 month", "year": "2026-01-01 2026-03-31 day",
		"nonsense": "2026-03-02 2026-03-31 day",
	} {
		q, err := NewQuery(nil, period, zone, nil, "", "", now)
		if got := q.FromDate() + " " + q.ToDate() + " " + q.Interval(); err != nil || got != want {
			t.Errorf("%s: got %s want %s (%v)", period, got, want, err)
		}
	}
	// The day the clocks change still has every local hour once.
	q, _ := NewQuery(nil, "custom", zone, nil, "2026-03-08", "2026-03-08", now)
	if n := len(q.Buckets("hour")); n != 23 {
		t.Errorf("spring forward has %d hours", n)
	}
	if _, err := NewQuery(nil, "7d", zone, []Filter{{"visitor_id", "1"}}, "", "", now); err == nil {
		t.Error("an unknown filter was accepted")
	}
}
