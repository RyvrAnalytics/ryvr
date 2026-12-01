package reporting

import (
	"cmp"
	"context"
	"math"
	"slices"
)

const maxFindings = 6

var moverDimensions = []string{"referrer", "page", "channel", "utm_campaign", "country", "event"}

// SiteRef names a site in a finding.
type SiteRef struct {
	ID     string `json:"id"`
	Name   string `json:"name"`
	Domain string `json:"domain"`
}

// Finding is one change worth reading. It is only reported above a volume floor, so small
// sites are not flooded with big percentages from a few visits.
type Finding struct {
	Kind      string   `json:"kind"`
	Dimension *string  `json:"dimension"`
	Value     *string  `json:"value"`
	Site      *SiteRef `json:"site,omitempty"`
	Current   int      `json:"current"`
	Previous  int      `json:"previous"`
	Change    *float64 `json:"change"`
	Metric    string   `json:"metric"`
	weight    int
}

func change(now, was int) *float64 {
	if was <= 0 {
		return nil
	}
	v := round(float64(now-was)/float64(was)*100, 1)
	return &v
}

// Changes finds what moved against the previous period.
func (a *Analytics) Changes(ctx context.Context, q Query) ([]Finding, error) {
	out := []Finding{}
	if len(q.Sites) == 0 {
		return out, nil
	}
	prev := q.Previous()
	now, err := a.Summary(ctx, q)
	if err != nil {
		return nil, err
	}
	before, err := a.Summary(ctx, prev)
	if err != nil {
		return nil, err
	}
	if !now.HasTraffic() {
		q = q.WithSites(nil)
	}
	if !before.HasTraffic() {
		prev = prev.WithSites(nil)
	}
	floor := max(10, int(math.Round(float64(now.Visitors)*0.02)))
	add := func(kind, dimension, value string, current, previous int, metric string, weight int) {
		f := Finding{Kind: kind, Current: current, Previous: previous, Change: change(current, previous), Metric: metric, weight: weight}
		if dimension != "" {
			f.Dimension, f.Value = &dimension, &value
		}
		out = append(out, f)
	}

	if before.Visitors >= floor {
		pct := float64(now.Visitors-before.Visitors) / float64(before.Visitors) * 100
		if pct >= 15 {
			add("rising", "", "", now.Visitors, before.Visitors, "visitors", 1000)
		} else if pct <= -15 {
			add("falling", "", "", now.Visitors, before.Visitors, "visitors", 1000)
		}
	}

	current, err := a.Breakdowns(ctx, q, moverDimensions, 50)
	if err != nil {
		return nil, err
	}
	past, err := a.Breakdowns(ctx, prev, moverDimensions, 100)
	if err != nil {
		return nil, err
	}
	for _, d := range moverDimensions {
		metric := map[string]string{"event": "events", "page": "pageviews"}[d]
		metric = cmp.Or(metric, "visitors")
		pick := func(r Row) int {
			switch metric {
			case "events":
				return r.Events
			case "pageviews":
				return r.Pageviews
			}
			return r.Visitors
		}
		was, is := map[string]int{}, map[string]int{}
		for _, r := range past[d] {
			was[r.Value] = pick(r)
		}
		for _, r := range current[d] {
			is[r.Value] = pick(r)
		}
		for _, r := range current[d] {
			n, w := is[r.Value], was[r.Value]
			if r.Value == "" || d == "channel" && r.Value == "Direct" {
				continue
			}
			if w == 0 && n >= floor {
				add("new", d, r.Value, n, 0, metric, n)
			} else if w >= floor && float64(n) >= float64(w)*1.5 && n-w >= floor {
				add("rising", d, r.Value, n, w, metric, n-w)
			}
		}
		for _, r := range past[d] {
			n, w := is[r.Value], was[r.Value]
			if r.Value != "" && w >= floor*2 && float64(n) <= float64(w)*0.6 {
				add("falling", d, r.Value, n, w, metric, w-n)
			}
		}
	}

	// The busiest day, when it stands well clear of a typical day.
	if q.Interval() == "day" {
		series, err := a.Timeseries(ctx, q, "day")
		if err != nil {
			return nil, err
		}
		if len(series) >= 5 {
			peak := slices.MaxFunc(series, func(x, y Point) int { return x.Visitors - y.Visitors })
			sorted := slices.SortedFunc(slices.Values(series), func(x, y Point) int { return x.Visitors - y.Visitors })
			median := sorted[len(sorted)/2].Visitors
			if median >= 5 && peak.Visitors >= median*2 {
				add("spike", "day", peak.Bucket, peak.Visitors, median, "visitors", (peak.Visitors-median)*2)
			}
		}
	}
	return rank(out), nil
}

// PortfolioChanges finds the sites that moved most.
func PortfolioChanges(sites []SiteRef, rows map[string]SiteRow) []Finding {
	const floor = 20
	out := []Finding{}
	for _, s := range sites {
		r, ok := rows[s.ID]
		if !ok {
			continue
		}
		now, was := r.Visitors, r.PreviousVisitors
		f := Finding{Site: &s, Current: now, Previous: was, Change: change(now, was), Metric: "visitors"}
		switch {
		case was >= floor && now == 0:
			// A site that stopped reporting usually lost its tracking code.
			f.Kind, f.weight = "silent", was*3
		case was == 0 && now >= floor:
			f.Kind, f.weight = "new", now
		case was >= floor && math.Abs(float64(now-was)/float64(was)*100) >= 20:
			f.Kind, f.weight = "rising", now-was
			if now < was {
				f.Kind, f.weight = "falling", was-now
			}
		default:
			continue
		}
		out = append(out, f)
	}
	return rank(out)
}

func rank(f []Finding) []Finding {
	slices.SortStableFunc(f, func(x, y Finding) int { return y.weight - x.weight })
	return f[:min(len(f), maxFindings)]
}
