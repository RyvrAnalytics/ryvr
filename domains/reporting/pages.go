package reporting

import (
	"context"
	"encoding/csv"
	"errors"
	"fmt"
	"net/http"
	"net/url"
	"regexp"
	"slices"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/RyvrAnalytics/ryvr/domains/identity"
	"github.com/RyvrAnalytics/ryvr/domains/sites"
	"github.com/RyvrAnalytics/ryvr/platform/database"
	"github.com/RyvrAnalytics/ryvr/platform/web"
)

// panels are the breakdowns on a site's dashboard. The first tab loads with the page.
var panels = map[string][]string{
	"pages":    {"page", "entry_page", "exit_page"},
	"sources":  {"referrer", "channel", "utm_source", "utm_campaign"},
	"audience": {"country", "city", "device", "browser", "os"},
}

const exportLimit = 100_000

// Pages are the dashboard.
type Pages struct {
	analytics *Analytics
	sites     *sites.Store
	gate      *identity.Gate
	zone      func(context.Context) (*time.Location, error)
	limiter   *web.Limiter
}

// NewPages takes the timezone used when several sites are read together.
func NewPages(a *Analytics, s *sites.Store, gate *identity.Gate, zone func(context.Context) (*time.Location, error)) *Pages {
	return &Pages{a, s, gate, zone, web.NewLimiter()}
}

func (p *Pages) Routes(r web.Router) {
	site := func(want identity.Capability, h func(*web.Ctx, identity.User, sites.Site) error) web.Handler {
		return p.gate.Can(want, func(c *web.Ctx, u identity.User) error {
			s, err := p.sites.Find(c.Context(), c.PathValue("site"))
			if errors.Is(err, database.ErrNotFound) {
				return web.NotFound
			}
			if err != nil {
				return err
			}
			return h(c, u, s)
		})
	}
	r.Page("GET /sites", p.gate.Can(identity.ViewAnalytics, p.index))
	r.Page("GET /sites/{site}", site(identity.ViewAnalytics, p.show))
	r.Page("GET /sites/{site}/breakdown", site(identity.ViewAnalytics, p.breakdown))
	r.Page("GET /sites/{site}/realtime", site(identity.ViewAnalytics, p.realtime))
	r.Page("GET /sites/{site}/now", site(identity.ViewAnalytics, p.now))
	r.Page("GET /sites/{site}/export", site(identity.ExportData, p.export))
}

var datePattern = regexp.MustCompile(`^\d{4}-\d{2}-\d{2}$`)

func date(v string) string {
	if datePattern.MatchString(v) {
		return v
	}
	return ""
}

// readQuery takes the period and filters from the address. Unknown filters are ignored.
func readQuery(values url.Values, ids []string, zone *time.Location, now time.Time) (Query, error) {
	var filters []Filter
	for key, v := range values {
		d, ok := strings.CutPrefix(key, "f[")
		d, closed := strings.CutSuffix(d, "]")
		if !ok || !closed || Dimensions[d] == "" || v[0] == "" || utf8.RuneCountInString(v[0]) > 500 {
			continue
		}
		if !utf8.ValidString(v[0]) {
			return Query{}, web.Status{Code: http.StatusBadRequest, Message: "The filter contains invalid text."}
		}
		filters = append(filters, Filter{d, v[0]})
	}
	period := values.Get("period")
	if !slices.Contains(Periods, period) {
		period = "30d"
	}
	return NewQuery(ids, period, zone, filters, date(values.Get("from")), date(values.Get("to")), now)
}

func describe(q Query) web.Props {
	return web.Props{"period": q.Period, "from": q.FromDate(), "to": q.ToDate(), "filters": q.FilterMap(), "interval": q.Interval(), "timezone": q.Zone.String()}
}

func (p *Pages) index(c *web.Ctx, u identity.User) error {
	ctx := c.Context()
	list, err := p.sites.Active(ctx)
	if err != nil {
		return err
	}
	if len(list) == 0 && u.Can(identity.ManageInstall) {
		return c.Redirect("/start")
	}
	zone, err := p.zone(ctx)
	if err != nil {
		return err
	}
	ids, refs := []string{}, []SiteRef{}
	for _, s := range list {
		ids = append(ids, s.ID)
		refs = append(refs, ref(s))
	}
	q, err := readQuery(c.URL.Query(), ids, zone, time.Now())
	if err != nil {
		return err
	}
	rows, err := p.analytics.PerSite(ctx, q)
	if err != nil {
		return err
	}
	live, err := p.analytics.Realtime(ctx, ids)
	if err != nil {
		return err
	}
	type siteRow struct {
		SiteRef
		Environment string `json:"environment"`
		Live        int    `json:"live"`
		SiteRow
	}
	out := []siteRow{}
	for _, s := range list {
		out = append(out, siteRow{ref(s), s.Environment, live[s.ID], rows[s.ID]})
	}
	return c.Render("sites/Index", web.Props{
		"query": describe(q), "sites": out, "canCreate": u.Can(identity.ManageSites), "currents": PortfolioChanges(refs, rows), "days": q.Buckets(q.Interval()),
	})
}

func ref(s sites.Site) SiteRef { return SiteRef{s.ID, s.Name, s.Domain} }

type seriesPoint struct {
	Point
	Previous *Point `json:"previous"`
}

func (p *Pages) show(c *web.Ctx, u identity.User, s sites.Site) error {
	ctx, a := c.Context(), p.analytics
	q, err := readQuery(c.URL.Query(), []string{s.ID}, s.Zone(), time.Now())
	if err != nil {
		return err
	}
	has, err := a.HasData(ctx, s.ID)
	if err != nil {
		return err
	}
	if !has {
		q = q.WithSites(nil)
	}
	prev := q.Previous()
	summary, err := a.Summary(ctx, q)
	if err != nil {
		return err
	}
	before, err := a.Summary(ctx, prev)
	if err != nil {
		return err
	}
	// An empty period needs no further event reads; its dates still fill the charts.
	data, prevData := q, prev
	if !summary.HasTraffic() {
		data = q.WithSites(nil)
	}
	if !before.HasTraffic() {
		prevData = prev.WithSites(nil)
	}

	var firsts []string
	for _, tabs := range panels {
		firsts = append(firsts, tabs[0])
	}
	tops, err := a.Breakdowns(ctx, data, firsts, 10)
	if err != nil {
		return err
	}
	rows := web.Props{}
	for name, tabs := range panels {
		rows[name] = tops[tabs[0]]
	}
	current, e1 := a.Timeseries(ctx, data, q.Interval())
	past, e2 := a.Timeseries(ctx, prevData, q.Interval())
	channels, e3 := a.Channels(ctx, data, q.Interval())
	events, e4 := a.Breakdown(ctx, data, "event", 20)
	goals, e5 := p.sites.Goals(ctx, s.ID)
	drops, e6 := a.Drops(ctx, q)
	flows, e7 := a.Flows(ctx, data)
	changes, e8 := a.Changes(ctx, q)
	live, e9 := a.Realtime(ctx, q.Sites)
	if err := errors.Join(e1, e2, e3, e4, e5, e6, e7, e8, e9); err != nil {
		return err
	}
	results, err := a.Goals(ctx, q, goals)
	if err != nil {
		return err
	}
	series := []seriesPoint{}
	for i, pt := range current {
		sp := seriesPoint{Point: pt}
		if i < len(past) {
			sp.Previous = &past[i]
		}
		series = append(series, sp)
	}
	var setup any
	if !has {
		// First run: until the site records a visit, show the snippet and wait for it.
		var snippet any
		if u.Can(identity.ManageSites) {
			snippet = fmt.Sprintf(`<script defer src="%s/r.js" data-key="%s"></script>`, c.BaseURL(), s.IngestKey)
		}
		setup = web.Props{"snippet": snippet}
	}
	return c.Render("sites/Show", web.Props{
		"site": web.Props{"id": s.ID, "name": s.Name, "domain": s.Domain, "timezone": s.Timezone, "canManage": u.Can(identity.ManageSites),
			"canExport": u.Can(identity.ExportData), "canManageGoals": u.Can(identity.ManageGoals)},
		"query": describe(q), "summary": summary, "previous": before, "series": series, "channels": channels, "panels": rows, "panelTabs": panels,
		"events": events, "goals": results, "drops": drops, "currents": changes, "flows": flows, "live": live[s.ID], "setup": setup,
	})
}

// breakdown is the data for a panel tab, an expanded list or an event's properties.
func (p *Pages) breakdown(c *web.Ctx, _ identity.User, s sites.Site) error {
	ctx, v := c.Context(), c.URL.Query()
	q, err := readQuery(v, []string{s.ID}, s.Zone(), time.Now())
	if err != nil {
		return err
	}
	limit := readLimit(v.Get("limit"), 10, maxBreakdownRows)
	if event := v.Get("event"); event != "" {
		keys, err := p.analytics.PropertyKeys(ctx, q, event)
		if err != nil {
			return err
		}
		property := v.Get("property")
		if !slices.Contains(keys, property) {
			property = ""
			if len(keys) > 0 {
				property = keys[0]
			}
		}
		rows := []PropertyRow{}
		if property != "" {
			if rows, err = p.analytics.Property(ctx, q, event, property, limit); err != nil {
				return err
			}
		}
		return c.JSON(http.StatusOK, web.Props{"keys": keys, "property": property, "rows": rows})
	}
	rows, err := p.analytics.Breakdown(ctx, q, v.Get("dimension"), limit)
	if errors.Is(err, ErrDimension) {
		return web.Status{Code: http.StatusUnprocessableEntity, Message: "Unknown dimension."}
	}
	if err != nil {
		return err
	}
	return c.JSON(http.StatusOK, web.Props{"rows": rows})
}

func readLimit(v string, def, most int) int {
	n := 0
	if _, err := fmt.Sscanf(v, "%d", &n); err != nil {
		n = def
	}
	return max(1, min(n, most))
}

func (p *Pages) realtime(c *web.Ctx, _ identity.User, s sites.Site) error {
	live, e1 := p.analytics.Realtime(c.Context(), []string{s.ID})
	has, e2 := p.analytics.HasData(c.Context(), s.ID)
	if err := errors.Join(e1, e2); err != nil {
		return err
	}
	return c.JSON(http.StatusOK, web.Props{"live": live[s.ID], "hasData": has})
}

func (p *Pages) now(c *web.Ctx, _ identity.User, s sites.Site) error {
	data, err := p.analytics.Now(c.Context(), s.ID, s.Zone())
	if err != nil {
		return err
	}
	if c.WantsJSON() {
		return c.JSON(http.StatusOK, data)
	}
	return c.Render("sites/Now", web.Props{"site": web.Props{"id": s.ID, "name": s.Name, "domain": s.Domain, "timezone": s.Timezone}, "now": data})
}

func (p *Pages) export(c *web.Ctx, u identity.User, s sites.Site) error {
	if !p.limiter.Allow(fmt.Sprint(u.ID), 10) {
		return web.Status{Code: http.StatusTooManyRequests, Message: "Too many exports. Try again in a minute."}
	}
	q, err := readQuery(c.URL.Query(), []string{s.ID}, s.Zone(), time.Now())
	if err != nil {
		return err
	}
	rows, err := p.analytics.Export(c.Context(), q, exportLimit)
	if err != nil {
		return err
	}
	c.W.Header().Set("Content-Type", "text/csv; charset=utf-8")
	c.W.Header().Set("Content-Disposition", fmt.Sprintf(`attachment; filename="%s-%s-to-%s.csv"`, slug(s.Name), q.FromDate(), q.ToDate()))
	w := csv.NewWriter(c.W)
	_ = w.Write([]string{"time", "name", "hostname", "pathname", "referrer_domain", "channel", "utm_source", "utm_medium", "utm_campaign",
		"country", "region", "city", "browser", "os", "device", "language", "props", "revenue", "currency"})
	for _, r := range rows {
		line := []string{r.Time, r.Name, r.Hostname, r.Pathname, r.ReferrerDomain, r.Channel, r.UTMSource, r.UTMMedium, r.UTMCampaign,
			r.Country, r.Region, r.City, r.Browser, r.OS, r.Device, r.Language, r.Props, r.Revenue, r.Currency}
		for i, v := range line {
			line[i] = plainCell(v)
		}
		_ = w.Write(line)
	}
	w.Flush()
	return nil
}

// plainCell stops spreadsheets from running visitor-controlled text as a formula.
func plainCell(v string) string {
	if v != "" && strings.ContainsRune("=+-@\t\r", rune(v[0])) {
		return "'" + v
	}
	return v
}

func slug(v string) string {
	out := strings.Trim(regexp.MustCompile(`[^a-z0-9]+`).ReplaceAllString(strings.ToLower(v), "-"), "-")
	if out == "" {
		return "site"
	}
	return out
}
