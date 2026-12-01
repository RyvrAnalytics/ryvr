package reporting

import (
	"context"
	"errors"
	"fmt"
	"slices"
	"strings"
	"time"

	"github.com/RyvrAnalytics/ryvr/domains/identity"
	"github.com/RyvrAnalytics/ryvr/domains/sites"
	"github.com/google/uuid"
)

// Problem is a mistake in a request that the caller can fix.
type Problem struct {
	Message string
	Missing bool // the site does not exist, or the key may not read it
}

func (p Problem) Error() string { return p.Message }

// Reports answer the REST API and MCP. A key only ever reads the sites it covers, and a site
// that does not exist looks the same as one it may not read.
type Reports struct {
	analytics *Analytics
	sites     *sites.Store
	zone      func(context.Context) (*time.Location, error)
}

func NewReports(a *Analytics, s *sites.Store, zone func(context.Context) (*time.Location, error)) *Reports {
	return &Reports{a, s, zone}
}

// Params are what a caller may choose.
type Params struct {
	Period, From, To, Interval string
	Filters                    map[string]string
	Limit                      int
	Sites                      []string
}

func (r *Reports) readable(ctx context.Context, key identity.APIKey) ([]sites.Site, error) {
	all, err := r.sites.Active(ctx)
	return slices.DeleteFunc(all, func(s sites.Site) bool { return !key.Covers(s.ID) }), err
}

func (r *Reports) site(ctx context.Context, key identity.APIKey, idOrDomain string) (sites.Site, error) {
	list, err := r.readable(ctx, key)
	if err != nil {
		return sites.Site{}, err
	}
	for _, s := range list {
		if s.ID == strings.ToLower(idOrDomain) || uuid.Validate(idOrDomain) != nil && sites.NormalizeHost(s.Domain) == sites.NormalizeHost(idOrDomain) {
			return s, nil
		}
	}
	return sites.Site{}, Problem{"Site not found. Call list_sites (or GET /api/v1/sites) for the sites you can read.", true}
}

func (r *Reports) query(ids []string, zone *time.Location, p Params) (Query, error) {
	period := p.Period
	if period == "" {
		period = "30d"
	}
	if !slices.Contains(Periods, period) {
		return Query{}, Problem{Message: "Unknown period. Use one of: " + strings.Join(Periods, ", ") + "."}
	}
	var filters []Filter
	for d, v := range p.Filters {
		if Dimensions[d] == "" {
			return Query{}, Problem{Message: fmt.Sprintf("Unknown filter [%s]. Use one of: %s.", d, strings.Join(DimensionNames, ", "))}
		}
		if v != "" {
			if r := []rune(v); len(r) > 500 {
				v = string(r[:500])
			}
			filters = append(filters, Filter{d, v})
		}
	}
	return NewQuery(ids, period, zone, filters, date(p.From), date(p.To), time.Now())
}

func (r *Reports) one(ctx context.Context, key identity.APIKey, site string, p Params) (sites.Site, Query, error) {
	s, err := r.site(ctx, key, site)
	if err != nil {
		return s, Query{}, err
	}
	q, err := r.query([]string{s.ID}, s.Zone(), p)
	return s, q, err
}

type Object = map[string]any

func rangeOf(q Query) Object {
	return Object{"from": q.FromDate(), "to": q.ToDate(), "timezone": q.Zone.String(), "filters": q.FilterMap()}
}

func (r *Reports) Sites(ctx context.Context, key identity.APIKey) ([]Object, error) {
	list, err := r.readable(ctx, key)
	out := []Object{}
	for _, s := range list {
		out = append(out, Object{"id": s.ID, "name": s.Name, "domain": s.Domain, "timezone": s.Timezone, "environment": s.Environment})
	}
	return out, err
}

func (r *Reports) Overview(ctx context.Context, key identity.APIKey, site string, p Params) (Object, error) {
	s, q, err := r.one(ctx, key, site, p)
	if err != nil {
		return nil, err
	}
	now, e1 := r.analytics.Summary(ctx, q)
	before, e2 := r.analytics.Summary(ctx, q.Previous())
	live, e3 := r.analytics.Realtime(ctx, q.Sites)
	return Object{"site": ref(s), "range": rangeOf(q), "current": now, "previous": before, "live_visitors": live[s.ID]}, errors.Join(e1, e2, e3)
}

func (r *Reports) Trend(ctx context.Context, key identity.APIKey, site string, p Params) (Object, error) {
	s, q, err := r.one(ctx, key, site, p)
	if err != nil {
		return nil, err
	}
	interval := p.Interval
	if !slices.Contains([]string{"hour", "day", "month"}, interval) {
		interval = q.Interval()
	}
	points, err := r.analytics.Timeseries(ctx, q, interval)
	return Object{"site": ref(s), "range": rangeOf(q), "interval": interval, "points": points}, err
}

// TopDimensions are what Top can rank.
func TopDimensions() []string { return append(slices.Clone(DimensionNames), SessionDimensions...) }

func (r *Reports) Top(ctx context.Context, key identity.APIKey, site, dimension string, p Params) (Object, error) {
	s, q, err := r.one(ctx, key, site, p)
	if err != nil {
		return nil, err
	}
	limit := p.Limit
	if limit == 0 {
		limit = 10
	}
	rows, err := r.analytics.Breakdown(ctx, q, dimension, limit)
	if errors.Is(err, ErrDimension) {
		return nil, Problem{Message: "Unknown dimension. Use one of: " + strings.Join(TopDimensions(), ", ") + "."}
	}
	return Object{"site": ref(s), "range": rangeOf(q), "dimension": dimension, "rows": rows}, err
}

func (r *Reports) Goals(ctx context.Context, key identity.APIKey, site string, p Params) (Object, error) {
	s, q, err := r.one(ctx, key, site, p)
	if err != nil {
		return nil, err
	}
	goals, err := r.sites.Goals(ctx, s.ID)
	if err != nil {
		return nil, err
	}
	results, e1 := r.analytics.Goals(ctx, q, goals)
	events, e2 := r.analytics.Breakdown(ctx, q, "event", 50)
	return Object{"site": ref(s), "range": rangeOf(q), "goals": results, "events": events}, errors.Join(e1, e2)
}

func (r *Reports) Compare(ctx context.Context, key identity.APIKey, p Params) (Object, error) {
	list, err := r.readable(ctx, key)
	if err != nil {
		return nil, err
	}
	if len(p.Sites) > 0 {
		list = slices.DeleteFunc(list, func(s sites.Site) bool { return !slices.Contains(p.Sites, s.ID) })
	}
	q, rows, err := r.perSite(ctx, list, p)
	if err != nil {
		return nil, err
	}
	type row struct {
		SiteRef
		SiteRow
	}
	out := []row{}
	visitors, pageviews, previous := 0, 0, 0
	for _, s := range list {
		x := rows[s.ID]
		x.Sparkline = nil
		visitors, pageviews, previous = visitors+x.Visitors, pageviews+x.Pageviews, previous+x.PreviousVisitors
		out = append(out, row{ref(s), x})
	}
	slices.SortStableFunc(out, func(a, b row) int { return b.Visitors - a.Visitors })
	return Object{"range": rangeOf(q), "note": "Visitors are counted per site; totals are a sum of sites, not unique people.",
		"totals": Object{"visitors": visitors, "pageviews": pageviews, "previous_visitors": previous}, "sites": out}, nil
}

func (r *Reports) perSite(ctx context.Context, list []sites.Site, p Params) (Query, map[string]SiteRow, error) {
	zone, err := r.zone(ctx)
	if err != nil {
		return Query{}, nil, err
	}
	ids := []string{}
	for _, s := range list {
		ids = append(ids, s.ID)
	}
	q, err := r.query(ids, zone, p)
	if err != nil {
		return q, nil, err
	}
	rows, err := r.analytics.PerSite(ctx, q)
	return q, rows, err
}

func (r *Reports) Realtime(ctx context.Context, key identity.APIKey) (Object, error) {
	list, err := r.readable(ctx, key)
	if err != nil {
		return nil, err
	}
	ids := []string{}
	for _, s := range list {
		ids = append(ids, s.ID)
	}
	live, err := r.analytics.Realtime(ctx, ids)
	type row struct {
		SiteRef
		Visitors int `json:"visitors"`
	}
	out := []row{}
	for _, s := range list {
		out = append(out, row{ref(s), live[s.ID]})
	}
	return Object{"window": "last 5 minutes", "sites": out}, err
}

// Changes covers one site, or every readable site when site is "".
func (r *Reports) Changes(ctx context.Context, key identity.APIKey, site string, p Params) (Object, error) {
	if site != "" {
		s, q, err := r.one(ctx, key, site, p)
		if err != nil {
			return nil, err
		}
		findings, err := r.analytics.Changes(ctx, q)
		return Object{"site": ref(s), "findings": findings}, err
	}
	list, err := r.readable(ctx, key)
	if err != nil {
		return nil, err
	}
	_, rows, err := r.perSite(ctx, list, p)
	if err != nil {
		return nil, err
	}
	refs := []SiteRef{}
	for _, s := range list {
		refs = append(refs, ref(s))
	}
	return Object{"findings": PortfolioChanges(refs, rows)}, nil
}
