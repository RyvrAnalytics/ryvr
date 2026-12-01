// Package reporting is the domain that answers every reporting question from the event store.
package reporting

import (
	"fmt"
	"slices"
	"strings"
	"time"
)

// Dimensions maps a filter name to its event column. These are the only column names that
// user input can reach.
var Dimensions = map[string]string{
	"page": "pathname", "hostname": "hostname", "referrer": "referrer_domain", "channel": "channel",
	"utm_source": "utm_source", "utm_medium": "utm_medium", "utm_campaign": "utm_campaign",
	"utm_content": "utm_content", "utm_term": "utm_term", "country": "country", "region": "region",
	"city": "city", "browser": "browser", "os": "os", "device": "device", "language": "language", "event": "name",
}

// DimensionNames lists the dimensions in display order.
var DimensionNames = []string{"page", "hostname", "referrer", "channel", "utm_source", "utm_medium", "utm_campaign",
	"utm_content", "utm_term", "country", "region", "city", "browser", "os", "device", "language", "event"}

// SessionDimensions are computed per visit.
var SessionDimensions = []string{"entry_page", "exit_page"}

var Periods = []string{"today", "yesterday", "24h", "7d", "30d", "90d", "month", "last_month", "12mo", "year", "custom"}

const maxRangeDays = 3660

// Filter keeps traffic where the dimension has the value. "!" negates it and "*" is a
// wildcard for pages.
type Filter struct{ Dimension, Value string }

// Query is one analytics question. Sites is the access boundary: callers fill it from what
// the reader may see, never from request data.
type Query struct {
	Sites    []string
	From, To time.Time
	Zone     *time.Location
	Filters  []Filter
	Period   string
}

// NewQuery resolves a period in the reporting timezone. From and to (YYYY-MM-DD) apply to "custom".
func NewQuery(sites []string, period string, zone *time.Location, filters []Filter, from, to string, now time.Time) (Query, error) {
	for _, f := range filters {
		if Dimensions[f.Dimension] == "" {
			return Query{}, fmt.Errorf("unknown filter %q", f.Dimension)
		}
	}
	// A map gives random order; sorted filters keep cache keys and parameters stable.
	filters = slices.Clone(filters)
	slices.SortFunc(filters, func(a, b Filter) int { return strings.Compare(a.Dimension, b.Dimension) })

	now = now.In(zone)
	today := day(now)
	q := Query{Sites: sites, Zone: zone, Filters: filters, Period: period}
	switch period {
	case "today":
		q.From, q.To = today, addDays(today, 1)
	case "yesterday":
		q.From, q.To = addDays(today, -1), today
	case "24h":
		hour := now.Add(-24 * time.Hour)
		q.From, q.To = startOfHour(hour), startOfHour(now.Add(time.Hour))
	case "7d":
		q.From, q.To = addDays(today, -6), addDays(today, 1)
	case "90d":
		q.From, q.To = addDays(today, -89), addDays(today, 1)
	case "month":
		q.From, q.To = month(today, 0), addDays(today, 1)
	case "last_month":
		q.From, q.To = month(today, -1), month(today, 0)
	case "12mo":
		q.From, q.To = month(today, -11), addDays(today, 1)
	case "year":
		q.From, q.To = time.Date(today.Year(), 1, 1, 0, 0, 0, 0, zone), addDays(today, 1)
	case "custom":
		q.From, q.To = customRange(from, to, zone, today)
	default:
		q.Period = "30d"
		q.From, q.To = addDays(today, -29), addDays(today, 1)
	}
	return q, nil
}

func customRange(from, to string, zone *time.Location, today time.Time) (time.Time, time.Time) {
	parse := func(v string, def time.Time) time.Time {
		if t, err := time.ParseInLocation(time.DateOnly, v, zone); err == nil {
			return t
		}
		return def
	}
	start := parse(from, today)
	end := addDays(parse(to, parse(from, today)), 1)
	if !end.After(start) {
		end = addDays(start, 1)
	}
	if earliest := addDays(end, -maxRangeDays); start.Before(earliest) {
		start = earliest
	}
	return start, end
}

// Previous is the same length of time immediately before.
func (q Query) Previous() Query {
	q.From, q.To, q.Period = q.From.Add(-q.To.Sub(q.From)), q.From, "custom"
	return q
}

func (q Query) WithSites(sites []string) Query { q.Sites = sites; return q }

// Interval is the bucket size for trend charts.
func (q Query) Interval() string {
	switch h := q.To.Sub(q.From).Hours(); {
	case h <= 48:
		return "hour"
	case h <= 24*120:
		return "day"
	}
	return "month"
}

// Buckets lists wall-clock bucket keys in the reporting timezone.
func (q Query) Buckets(interval string) []string {
	out := []string{}
	end := q.To.In(q.Zone)
	cur := q.From.In(q.Zone)
	for n := 0; n < 2000; n++ {
		var key string
		switch interval {
		case "hour":
			cur = startOfHour(cur)
			key = cur.Format("2006-01-02 15:00")
		case "day":
			cur = day(cur)
			key = cur.Format(time.DateOnly)
		default:
			cur = month(cur, 0)
			key = cur.Format("2006-01")
		}
		if !cur.Before(end) {
			break
		}
		out = append(out, key)
		switch interval {
		case "hour":
			cur = cur.Add(time.Hour)
		case "day":
			cur = addDays(cur, 1)
		default:
			cur = month(cur, 1)
		}
	}
	return out
}

func (q Query) FromDate() string { return q.From.In(q.Zone).Format(time.DateOnly) }
func (q Query) ToDate() string   { return q.To.In(q.Zone).Add(-time.Second).Format(time.DateOnly) }

func (q Query) FilterMap() map[string]string {
	m := map[string]string{}
	for _, f := range q.Filters {
		m[f.Dimension] = f.Value
	}
	return m
}

func (q Query) key() string {
	return fmt.Sprintf("%q|%d|%d|%s|%q", q.Sites, q.From.Unix(), q.To.Unix(), q.Zone, q.Filters)
}

func day(t time.Time) time.Time {
	return time.Date(t.Year(), t.Month(), t.Day(), 0, 0, 0, 0, t.Location())
}

func addDays(t time.Time, n int) time.Time {
	return time.Date(t.Year(), t.Month(), t.Day()+n, 0, 0, 0, 0, t.Location())
}

func month(t time.Time, n int) time.Time {
	return time.Date(t.Year(), t.Month()+time.Month(n), 1, 0, 0, 0, 0, t.Location())
}

// startOfHour keeps the offset, so the repeated hour at the end of daylight time stays distinct.
func startOfHour(t time.Time) time.Time {
	return t.Add(-time.Duration(t.Minute())*time.Minute - time.Duration(t.Second())*time.Second - time.Duration(t.Nanosecond()))
}
