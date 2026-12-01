package reporting

import (
	"cmp"
	"context"
	"errors"
	"fmt"
	"math"
	"slices"
	"strings"
	"time"

	"github.com/RyvrAnalytics/ryvr/domains/sites"
	"github.com/RyvrAnalytics/ryvr/platform/clickhouse"
)

const maxBreakdownRows = 500

// ErrDimension reports a dimension that does not exist.
var ErrDimension = errors.New("unknown dimension")

// Analytics runs the queries. Visitor ids are salted per site, so a count across sites is a
// sum of sites, never a de-duplicated count of people.
type Analytics struct {
	ch    *clickhouse.Client
	cache *cache
	now   func() time.Time
}

func New(ch *clickhouse.Client) *Analytics {
	return &Analytics{ch: ch, cache: newCache(), now: time.Now}
}

type Summary struct {
	Visitors      int     `json:"visitors"`
	Visits        int     `json:"visits"`
	Pageviews     int     `json:"pageviews"`
	BounceRate    float64 `json:"bounce_rate"`
	AvgDuration   int     `json:"avg_duration"`
	ViewsPerVisit float64 `json:"views_per_visit"`
	Events        int     `json:"events"`
}

// HasTraffic is true for any accepted traffic, including visits with only custom events.
func (s Summary) HasTraffic() bool {
	return s.Visitors > 0 || s.Visits > 0 || s.Pageviews > 0 || s.Events > 0
}

type totals struct {
	Project     string
	Visitors    int
	Visits      int
	Pageviews   int
	Bounces     int
	Avg         *float64 `json:"avg_duration"`
	Events      int
	ProjectName string `json:"-"`
}

func (t totals) bounceRate() float64 {
	if t.Visits == 0 {
		return 0
	}
	return round(float64(t.Bounces)/float64(t.Visits)*100, 1)
}

func (t totals) avg() int {
	if t.Avg == nil {
		return 0
	}
	return int(math.Round(*t.Avg))
}

const totalsSQL = "uniqIf(visitor_id, interactions > 0) AS visitors, countIf(interactions > 0) AS visits, sum(pv) AS pageviews," +
	" countIf(interactions = 1) AS bounces, avgOrNullIf(duration, interactions > 0) AS avg_duration, sum(ev) AS events"

func (a *Analytics) Summary(ctx context.Context, q Query) (Summary, error) {
	if len(q.Sites) == 0 {
		return Summary{}, nil
	}
	return remember(a, q, "summary", func() (Summary, bool, error) {
		sessions, params := sessionsSQL(q)
		rows, err := clickhouse.Select[totals](ctx, a.ch, "SELECT "+totalsSQL+" FROM ("+sessions+")", params)
		if err != nil || len(rows) == 0 {
			return Summary{}, false, err
		}
		r := rows[0]
		s := Summary{Visitors: r.Visitors, Visits: r.Visits, Pageviews: r.Pageviews, BounceRate: r.bounceRate(), AvgDuration: r.avg(), Events: r.Events}
		if r.Visits > 0 {
			s.ViewsPerVisit = round(float64(r.Pageviews)/float64(r.Visits), 2)
		}
		return s, r.Visits > 0, nil
	})
}

type Point struct {
	Bucket    string `json:"bucket"`
	Visitors  int    `json:"visitors"`
	Visits    int    `json:"visits"`
	Pageviews int    `json:"pageviews"`
}

// Timeseries has one point per bucket, with empty buckets filled in.
func (a *Analytics) Timeseries(ctx context.Context, q Query, interval string) ([]Point, error) {
	var rows []Point
	if len(q.Sites) > 0 {
		var err error
		rows, err = remember(a, q, "timeseries|"+interval, func() ([]Point, bool, error) {
			where, params := whereSQL(q)
			params["tz"] = q.Zone.String()
			rows, err := clickhouse.Select[Point](ctx, a.ch, "SELECT "+bucketSQL(interval)+" AS bucket, uniqIf(visitor_id, name != 'engagement') AS visitors,"+
				" uniqIf(session_id, name != 'engagement') AS visits, countIf(name = 'pageview') AS pageviews FROM events WHERE "+where+
				" GROUP BY bucket ORDER BY bucket", params)
			return rows, len(rows) > 0, err
		})
		if err != nil {
			return nil, err
		}
	}
	by := map[string]Point{}
	for _, r := range rows {
		by[r.Bucket] = r
	}
	out := []Point{}
	for _, key := range q.Buckets(interval) {
		p := by[key]
		p.Bucket = key
		out = append(out, p)
	}
	return out, nil
}

type ChannelSeries struct {
	Name      string `json:"name"`
	Visitors  []int  `json:"visitors"`
	Visits    []int  `json:"visits"`
	Pageviews []int  `json:"pageviews"`
}

// Channels splits the timeseries by the channel each visit arrived through, busiest first.
// A visitor who came back through two channels counts once in each.
func (a *Analytics) Channels(ctx context.Context, q Query, interval string) ([]ChannelSeries, error) {
	out := []ChannelSeries{}
	buckets := q.Buckets(interval)
	if len(q.Sites) == 0 || len(buckets) == 0 {
		return out, nil
	}
	type row struct {
		Point
		Channel string
	}
	rows, err := remember(a, q, "channels|"+interval, func() ([]row, bool, error) {
		where, params := whereSQL(q)
		params["tz"] = q.Zone.String()
		rows, err := clickhouse.Select[row](ctx, a.ch, "SELECT "+bucketSQL(interval)+" AS bucket, channel, uniqIf(visitor_id, name != 'engagement') AS visitors,"+
			" uniqIf(session_id, name != 'engagement') AS visits, countIf(name = 'pageview') AS pageviews FROM events WHERE "+where+
			" GROUP BY bucket, channel ORDER BY bucket, channel", params)
		return rows, len(rows) > 0, err
	})
	if err != nil {
		return nil, err
	}
	index := map[string]int{}
	for i, b := range buckets {
		index[b] = i
	}
	at := map[string]int{}
	for _, r := range rows {
		name := cmp.Or(r.Channel, "Direct")
		i, ok := index[r.Bucket]
		if !ok {
			continue
		}
		c, ok := at[name]
		if !ok {
			c = len(out)
			at[name] = c
			n := len(buckets)
			out = append(out, ChannelSeries{name, make([]int, n), make([]int, n), make([]int, n)})
		}
		out[c].Visitors[i] += r.Visitors
		out[c].Visits[i] += r.Visits
		out[c].Pageviews[i] += r.Pageviews
	}
	slices.SortStableFunc(out, func(x, y ChannelSeries) int { return sum(y.Visits) - sum(x.Visits) })
	return out, nil
}

type Row struct {
	Value      string   `json:"value"`
	Visitors   int      `json:"visitors"`
	Visits     int      `json:"visits"`
	Pageviews  int      `json:"pageviews"`
	Events     int      `json:"events"`
	BounceRate *float64 `json:"bounce_rate,omitempty"`
}

// Breakdown is the top values of one dimension.
func (a *Analytics) Breakdown(ctx context.Context, q Query, dimension string, limit int) ([]Row, error) {
	limit = max(1, min(limit, maxBreakdownRows))
	session := slices.Contains(SessionDimensions, dimension)
	column := Dimensions[dimension]
	if column == "" && !session {
		return nil, ErrDimension
	}
	if len(q.Sites) == 0 {
		return []Row{}, nil
	}
	return remember(a, q, fmt.Sprintf("breakdown|%s|%d", dimension, limit), func() ([]Row, bool, error) {
		var sql string
		var params map[string]any
		if session {
			var sessions string
			sessions, params = sessionsSQL(q)
			sql = "SELECT " + dimension + " AS value, uniq(visitor_id) AS visitors, count() AS visits, sum(pv) AS pageviews," +
				" round(countIf(interactions = 1) / count() * 100, 1) AS bounce_rate FROM (" + sessions + ") WHERE pv > 0 AND " + dimension + " != ''" +
				" GROUP BY value ORDER BY visits DESC, value LIMIT {limit:UInt32}"
		} else {
			var where string
			where, params = whereSQL(q)
			scope, order := "name != 'engagement'", "visitors DESC, pageviews DESC"
			switch dimension {
			case "page":
				scope, order = "name = 'pageview'", "pageviews DESC, visitors DESC"
			case "event":
				scope, order = "name NOT IN ('pageview', 'engagement')", "events DESC, visitors DESC"
			}
			if strings.HasPrefix(dimension, "utm_") {
				scope += " AND " + column + " != ''"
			}
			sql = "SELECT " + column + " AS value, uniq(visitor_id) AS visitors, uniq(session_id) AS visits," +
				" countIf(name = 'pageview') AS pageviews, countIf(name NOT IN ('pageview', 'engagement')) AS events FROM events WHERE " + where +
				" AND " + scope + " GROUP BY value ORDER BY " + order + ", value LIMIT {limit:UInt32}"
		}
		params["limit"] = limit
		rows, err := clickhouse.Select[Row](ctx, a.ch, sql, params)
		return rows, len(rows) > 0, err
	})
}

// Breakdowns reads several event dimensions in one scan.
func (a *Analytics) Breakdowns(ctx context.Context, q Query, dimensions []string, limit int) (map[string][]Row, error) {
	out := map[string][]Row{}
	labels := []string{}
	dimensions = slices.Sorted(slices.Values(dimensions))
	for _, d := range slices.Compact(dimensions) {
		if Dimensions[d] == "" {
			return nil, ErrDimension
		}
		out[d] = []Row{}
		labels = append(labels, "('"+d+"', "+Dimensions[d]+")")
	}
	if len(labels) == 0 || len(q.Sites) == 0 {
		return out, nil
	}
	type row struct {
		Dimension string
		Row
	}
	rows, err := remember(a, q, fmt.Sprintf("breakdowns|%q|%d", labels, limit), func() ([]row, bool, error) {
		where, params := whereSQL(q)
		params["limit"] = max(1, min(limit, maxBreakdownRows))
		rows, err := clickhouse.Select[row](ctx, a.ch, "SELECT item.1 AS dimension, item.2 AS value, uniq(visitor_id) AS visitors, uniq(session_id) AS visits,"+
			" countIf(name = 'pageview') AS pageviews, countIf(name NOT IN ('pageview', 'engagement')) AS events"+
			" FROM events ARRAY JOIN ["+strings.Join(labels, ", ")+"] AS item WHERE "+where+" AND name != 'engagement'"+
			" AND (item.1 != 'page' OR name = 'pageview') AND (item.1 != 'event' OR name != 'pageview')"+
			" AND (NOT startsWith(item.1, 'utm_') OR item.2 != '') GROUP BY dimension, value ORDER BY dimension,"+
			" multiIf(dimension = 'page', pageviews, dimension = 'event', events, visitors) DESC,"+
			" visitors DESC, pageviews DESC, value LIMIT {limit:UInt32} BY dimension", params)
		return rows, len(rows) > 0, err
	})
	for _, r := range rows {
		out[r.Dimension] = append(out[r.Dimension], r.Row)
	}
	return out, err
}

type PropertyRow struct {
	Value    string `json:"value"`
	Visitors int    `json:"visitors"`
	Events   int    `json:"events"`
}

// Property lists the values of one property of one custom event.
func (a *Analytics) Property(ctx context.Context, q Query, event, property string, limit int) ([]PropertyRow, error) {
	if len(q.Sites) == 0 {
		return []PropertyRow{}, nil
	}
	return remember(a, q, fmt.Sprintf("props|%q|%q|%d", event, property, limit), func() ([]PropertyRow, bool, error) {
		where, params := whereSQL(q)
		params["event"], params["prop"], params["limit"] = event, property, max(1, min(limit, maxBreakdownRows))
		rows, err := clickhouse.Select[PropertyRow](ctx, a.ch, "SELECT props[{prop:String}] AS value, uniq(visitor_id) AS visitors, count() AS events FROM events WHERE "+
			where+" AND name = {event:String} AND mapContains(props, {prop:String}) GROUP BY value ORDER BY events DESC, value LIMIT {limit:UInt32}", params)
		return rows, len(rows) > 0, err
	})
}

// PropertyKeys lists the property names seen on an event, most used first.
func (a *Analytics) PropertyKeys(ctx context.Context, q Query, event string) ([]string, error) {
	out := []string{}
	if len(q.Sites) == 0 {
		return out, nil
	}
	return remember(a, q, fmt.Sprintf("prop-keys|%q", event), func() ([]string, bool, error) {
		where, params := whereSQL(q)
		params["event"] = event
		rows, err := clickhouse.Select[struct{ Key string }](ctx, a.ch, "SELECT arrayJoin(mapKeys(props)) AS key, count() AS c FROM events WHERE "+where+
			" AND name = {event:String} GROUP BY key ORDER BY c DESC, key LIMIT 50", params)
		for _, r := range rows {
			out = append(out, r.Key)
		}
		return out, len(out) > 0, err
	})
}

type SiteRow struct {
	Visitors         int     `json:"visitors"`
	Visits           int     `json:"visits"`
	Pageviews        int     `json:"pageviews"`
	BounceRate       float64 `json:"bounce_rate"`
	AvgDuration      int     `json:"avg_duration"`
	PreviousVisitors int     `json:"previous_visitors"`
	Sparkline        []int   `json:"sparkline,omitempty"`
}

// PerSite has one row for each site in the query.
func (a *Analytics) PerSite(ctx context.Context, q Query) (map[string]SiteRow, error) {
	if len(q.Sites) == 0 {
		return map[string]SiteRow{}, nil
	}
	interval := q.Interval()
	return remember(a, q, "per-site|"+interval, func() (map[string]SiteRow, bool, error) {
		current, err := a.siteTotals(ctx, q)
		if err != nil {
			return nil, false, err
		}
		previous, err := a.siteTotals(ctx, q.Previous())
		if err != nil {
			return nil, false, err
		}
		where, params := whereSQL(q)
		params["tz"] = q.Zone.String()
		rows, err := clickhouse.Select[struct {
			Project, Bucket string
			Visitors        int
		}](ctx, a.ch, "SELECT toString(project_id) AS project, "+bucketSQL(interval)+" AS bucket, uniqIf(visitor_id, name != 'engagement') AS visitors FROM events WHERE "+
			where+" GROUP BY project, bucket", params)
		if err != nil {
			return nil, false, err
		}
		spark := map[string]int{}
		for _, r := range rows {
			spark[r.Project+r.Bucket] = r.Visitors
		}
		buckets := q.Buckets(interval)
		out := map[string]SiteRow{}
		for _, id := range q.Sites {
			t := current[id]
			line := make([]int, len(buckets))
			for i, b := range buckets {
				line[i] = spark[id+b]
			}
			out[id] = SiteRow{t.Visitors, t.Visits, t.Pageviews, t.bounceRate(), t.avg(), previous[id].Visitors, line}
		}
		return out, len(current) > 0, nil
	})
}

func (a *Analytics) siteTotals(ctx context.Context, q Query) (map[string]totals, error) {
	sessions, params := sessionsSQL(q)
	rows, err := clickhouse.Select[totals](ctx, a.ch, "SELECT toString(project_id) AS project, "+totalsSQL+" FROM ("+sessions+") GROUP BY project", params)
	out := map[string]totals{}
	for _, r := range rows {
		out[r.Project] = r
	}
	return out, err
}

type Count struct {
	Value    string `json:"value"`
	Visitors int    `json:"visitors"`
}

type Minute struct {
	Minute    string `json:"minute"`
	Visitors  int    `json:"visitors"`
	Pageviews int    `json:"pageviews"`
}

type Live struct {
	Online    int      `json:"online"`
	Minutes   []Minute `json:"minutes"`
	Pages     []Count  `json:"pages"`
	Sources   []Count  `json:"sources"`
	Countries []Count  `json:"countries"`
}

// Now is the last 30 minutes of one site.
func (a *Analytics) Now(ctx context.Context, site string, zone *time.Location) (Live, error) {
	return cached(a.cache, "now|"+site, 5*time.Second, a.now(), func() (Live, bool, error) {
		params := map[string]any{"p": site, "tz": zone.String()}
		const window = "project_id = {p:UUID} AND ts >= now64(3) - INTERVAL 30 MINUTE AND name != 'engagement'"
		const recent = "project_id = {p:UUID} AND ts >= now64(3) - INTERVAL 5 MINUTE AND name != 'engagement'"
		var l Live
		rows, err := clickhouse.Select[Minute](ctx, a.ch, "SELECT formatDateTime(toStartOfMinute(toTimeZone(ts, {tz:String})), '%H:%i') AS minute,"+
			" uniq(visitor_id) AS visitors, countIf(name = 'pageview') AS pageviews FROM events WHERE "+window+" GROUP BY minute", params)
		if err != nil {
			return l, false, err
		}
		by := map[string]Minute{}
		for _, r := range rows {
			by[r.Minute] = r
		}
		for i := 29; i >= 0; i-- {
			key := a.now().In(zone).Add(-time.Duration(i) * time.Minute).Format("15:04")
			m := by[key]
			m.Minute = key
			l.Minutes = append(l.Minutes, m)
		}
		top := func(column, scope string) (rows []Count) {
			if err == nil {
				rows, err = clickhouse.Select[Count](ctx, a.ch, "SELECT "+column+" AS value, uniq(visitor_id) AS visitors FROM events WHERE "+scope+
					" GROUP BY value ORDER BY visitors DESC, value LIMIT 10", params)
			}
			return
		}
		l.Pages = top("pathname", recent+" AND name = 'pageview'")
		l.Sources = top("if(referrer_domain = '', channel, referrer_domain)", window)
		l.Countries = top("country", window)
		if err != nil {
			return l, false, err
		}
		online, err := a.Realtime(ctx, []string{site})
		l.Online = online[site]
		return l, err == nil, err
	})
}

// HasData says whether a site ever recorded a visit. Only a yes is remembered.
func (a *Analytics) HasData(ctx context.Context, site string) (bool, error) {
	return cached(a.cache, "has-data|"+site, 24*time.Hour, a.now(), func() (bool, bool, error) {
		rows, err := clickhouse.Select[struct{}](ctx, a.ch, "SELECT 1 AS found FROM events WHERE project_id = {p:UUID} AND name != 'engagement' LIMIT 1", map[string]any{"p": site})
		return len(rows) > 0, len(rows) > 0, err
	})
}

// Realtime counts visitors active in the last five minutes, per site.
func (a *Analytics) Realtime(ctx context.Context, sites []string) (map[string]int, error) {
	if len(sites) == 0 {
		return map[string]int{}, nil
	}
	return cached(a.cache, fmt.Sprintf("rt|%q", sites), 15*time.Second, a.now(), func() (map[string]int, bool, error) {
		rows, err := clickhouse.Select[struct {
			Project  string
			Visitors int
		}](ctx, a.ch, "SELECT toString(project_id) AS project, uniq(visitor_id) AS visitors FROM events"+
			" WHERE project_id IN {projects:Array(UUID)} AND ts >= now64(3) - INTERVAL 5 MINUTE GROUP BY project", map[string]any{"projects": sites})
		out := map[string]int{}
		for _, r := range rows {
			out[r.Project] = r.Visitors
		}
		return out, err == nil, err
	})
}

// RealtimeFiltered counts visitors active in the last five minutes who match the filters.
func (a *Analytics) RealtimeFiltered(ctx context.Context, sites []string, filters []Filter) (int, error) {
	if len(sites) == 0 {
		return 0, nil
	}
	now := a.now()
	q, err := NewQuery(sites, "today", time.UTC, filters, "", "", now)
	if err != nil {
		return 0, err
	}
	return cached(a.cache, fmt.Sprintf("rtf|%q|%q", sites, q.Filters), 10*time.Second, now, func() (int, bool, error) {
		q.From, q.To = now.Add(-5*time.Minute), now.Add(5*time.Minute)
		where, params := whereSQL(q)
		rows, err := clickhouse.Select[struct{ Visitors int }](ctx, a.ch, "SELECT sum(v) AS visitors FROM (SELECT uniq(visitor_id) AS v FROM events WHERE "+where+" GROUP BY project_id)", params)
		if err != nil || len(rows) == 0 {
			return 0, false, err
		}
		return rows[0].Visitors, true, nil
	})
}

// Drops counts hits that were filtered out, by reason.
func (a *Analytics) Drops(ctx context.Context, q Query) (map[string]int, error) {
	if len(q.Sites) == 0 {
		return map[string]int{}, nil
	}
	return remember(a, q, "drops", func() (map[string]int, bool, error) {
		rows, err := clickhouse.Select[struct {
			Reason string
			Hits   int
		}](ctx, a.ch, "SELECT reason, sum(hits) AS hits FROM ingest_drops WHERE project_id IN {projects:Array(UUID)}"+
			" AND day >= toDate({from:DateTime64(3)}) AND day < toDate({to:DateTime64(3)}) + 1 GROUP BY reason",
			map[string]any{"projects": q.Sites, "from": q.From, "to": q.To})
		out := map[string]int{}
		for _, r := range rows {
			out[r.Reason] = r.Hits
		}
		return out, len(out) > 0, err
	})
}

type GoalResult struct {
	sites.Goal
	Visitors int     `json:"visitors"`
	Events   int     `json:"events"`
	Rate     float64 `json:"rate"`
}

// Goals counts the visitors who completed each goal and their share of all visitors.
func (a *Analytics) Goals(ctx context.Context, q Query, list []sites.Goal) ([]GoalResult, error) {
	out := []GoalResult{}
	list = slices.DeleteFunc(slices.Clone(list), func(g sites.Goal) bool { return !slices.Contains(q.Sites, g.Site) })
	if len(list) == 0 {
		return out, nil
	}
	row, err := remember(a, q, fmt.Sprintf("goals|%+v", list), func() (map[string]int, bool, error) {
		where, params := whereSQL(q)
		selects := []string{"uniqIf(visitor_id, name != 'engagement') AS total"}
		for i, g := range list {
			match := fmt.Sprintf("project_id = {gp%d:UUID} AND name = {g%d:String}", i, i)
			params[fmt.Sprintf("gp%d", i)], params[fmt.Sprintf("g%d", i)] = g.Site, g.Value
			if g.Type != "event" {
				match = fmt.Sprintf("project_id = {gp%d:UUID} AND name = 'pageview' AND pathname LIKE {g%d:String}", i, i)
				params[fmt.Sprintf("g%d", i)] = likePattern(g.Value)
			}
			selects = append(selects, fmt.Sprintf("uniqIf(visitor_id, %s) AS v%d, countIf(%s) AS e%d", match, i, match, i))
		}
		rows, err := clickhouse.Select[map[string]int](ctx, a.ch, "SELECT "+strings.Join(selects, ", ")+" FROM events WHERE "+where, params)
		if err != nil || len(rows) == 0 {
			return nil, false, err
		}
		return rows[0], rows[0]["total"] > 0, nil
	})
	if err != nil {
		return nil, err
	}
	for i, g := range list {
		r := GoalResult{Goal: g, Visitors: row[fmt.Sprintf("v%d", i)], Events: row[fmt.Sprintf("e%d", i)]}
		if row["total"] > 0 {
			r.Rate = round(float64(r.Visitors)/float64(row["total"])*100, 2)
		}
		out = append(out, r)
	}
	return out, nil
}

type Node struct {
	Name   string `json:"name"`
	Visits int    `json:"visits"`
}

type Link struct {
	Source string `json:"source"`
	Page   string `json:"page"`
	Visits int    `json:"visits"`
}

type Flows struct {
	Nodes struct {
		Sources []Node `json:"sources"`
		Pages   []Node `json:"pages"`
	} `json:"nodes"`
	Links []Link `json:"links"`
}

// Flows shows which page each channel lands on. Smaller channels and pages become "Other".
func (a *Analytics) Flows(ctx context.Context, q Query) (Flows, error) {
	var f Flows
	f.Nodes.Sources, f.Nodes.Pages, f.Links = []Node{}, []Node{}, []Link{}
	if len(q.Sites) == 0 {
		return f, nil
	}
	type row struct {
		Channel string
		Page    string `json:"entry_page"`
		Visits  int
	}
	rows, err := remember(a, q, "flows", func() ([]row, bool, error) {
		sessions, params := sessionsSQL(q)
		rows, err := clickhouse.Select[row](ctx, a.ch, "SELECT visit_channel AS channel, entry_page, count() AS visits FROM ("+sessions+")"+
			" WHERE pv > 0 AND entry_page != '' GROUP BY channel, entry_page ORDER BY visits DESC, channel, entry_page LIMIT 2000", params)
		return rows, len(rows) > 0, err
	})
	if err != nil {
		return f, err
	}
	channels, pages := tally{}, tally{}
	for _, r := range rows {
		channels.add(r.Channel, r.Visits)
		pages.add(r.Page, r.Visits)
	}
	keepChannels, keepPages := channels.top(5), pages.top(6)
	links, sources, landings := map[Link]int{}, tally{}, tally{}
	for _, r := range rows {
		l := Link{Source: r.Channel, Page: r.Page}
		if !slices.Contains(keepChannels, l.Source) {
			l.Source = "Other"
		}
		if !slices.Contains(keepPages, l.Page) {
			l.Page = "Other pages"
		}
		links[l] += r.Visits
		sources.add(l.Source, r.Visits)
		landings.add(l.Page, r.Visits)
	}
	for l, n := range links {
		l.Visits = n
		f.Links = append(f.Links, l)
	}
	slices.SortFunc(f.Links, func(x, y Link) int {
		return cmp.Or(y.Visits-x.Visits, strings.Compare(x.Source+x.Page, y.Source+y.Page))
	})
	f.Nodes.Sources, f.Nodes.Pages = sources.nodes(), landings.nodes()
	return f, nil
}

type tally map[string]int

func (t tally) add(k string, n int) { t[k] += n }

func (t tally) nodes() []Node {
	out := []Node{}
	for k, n := range t {
		out = append(out, Node{k, n})
	}
	slices.SortFunc(out, func(x, y Node) int { return cmp.Or(y.Visits-x.Visits, strings.Compare(x.Name, y.Name)) })
	return out
}

func (t tally) top(n int) []string {
	out := []string{}
	for _, node := range t.nodes() {
		if len(out) < n {
			out = append(out, node.Name)
		}
	}
	return out
}

// ExportRow never includes visitor or session ids.
type ExportRow struct {
	Time, Name, Hostname, Pathname string
	ReferrerDomain                 string `json:"referrer_domain"`
	Channel                        string
	UTMSource                      string `json:"utm_source"`
	UTMMedium                      string `json:"utm_medium"`
	UTMCampaign                    string `json:"utm_campaign"`
	Country, Region, City, Browser string
	OS, Device, Language, Props    string
	Revenue                        string
	Currency                       string
}

func (a *Analytics) Export(ctx context.Context, q Query, limit int) ([]ExportRow, error) {
	if len(q.Sites) == 0 {
		return nil, nil
	}
	where, params := whereSQL(q)
	params["tz"], params["limit"] = q.Zone.String(), limit
	return clickhouse.Select[ExportRow](ctx, a.ch, "SELECT formatDateTime(toTimeZone(ts, {tz:String}), '%Y-%m-%d %H:%i:%S') AS time, name,"+
		" hostname, pathname, referrer_domain, channel, utm_source, utm_medium, utm_campaign, country, region, city,"+
		" browser, os, device, language, toJSONString(props) AS props, toString(revenue) AS revenue, currency FROM events WHERE "+where+
		" AND name != 'engagement' ORDER BY ts DESC LIMIT {limit:UInt32}", params)
}

// sessionsSQL has one row per visit.
func sessionsSQL(q Query) (string, map[string]any) {
	where, params := whereSQL(q)
	return "SELECT project_id, session_id, any(visitor_id) AS visitor_id," +
		" countIf(name = 'pageview') AS pv, countIf(name NOT IN ('pageview', 'engagement')) AS ev," +
		" countIf(name != 'engagement') AS interactions," +
		" greatest(dateDiff('second', min(ts), max(ts)), intDiv(sum(engagement_ms), 1000)) AS duration," +
		" argMinIf(pathname, ts, name = 'pageview') AS entry_page, argMaxIf(pathname, ts, name = 'pageview') AS exit_page," +
		" any(channel) AS visit_channel FROM events WHERE " + where + " GROUP BY project_id, session_id", params
}

// whereSQL holds the access boundary and the filters. Column names come from Dimensions and
// every value is a bound parameter.
func whereSQL(q Query) (string, map[string]any) {
	params := map[string]any{"projects": q.Sites, "from": q.From, "to": q.To}
	sql := "project_id IN {projects:Array(UUID)} AND ts >= {from:DateTime64(3)} AND ts < {to:DateTime64(3)}"
	for i, f := range q.Filters {
		name := fmt.Sprintf("f%d", i)
		value, negate := strings.CutPrefix(f.Value, "!")
		op := "="
		if negate {
			op = "!="
		}
		if f.Dimension == "page" && strings.Contains(value, "*") {
			value, op = likePattern(value), "LIKE"
			if negate {
				op = "NOT LIKE"
			}
		}
		params[name] = value
		sql += " AND " + Dimensions[f.Dimension] + " " + op + " {" + name + ":String}"
	}
	return sql, params
}

// likePattern turns /blog/* into /blog/%, with LIKE's own characters escaped.
func likePattern(glob string) string {
	return strings.NewReplacer(`\`, `\\`, "%", `\%`, "_", `\_`, "*", "%").Replace(glob)
}

func bucketSQL(interval string) string {
	switch interval {
	case "hour":
		return "formatDateTime(toStartOfHour(toTimeZone(ts, {tz:String})), '%Y-%m-%d %H:00')"
	case "day":
		return "formatDateTime(toDate(ts, {tz:String}), '%Y-%m-%d')"
	}
	return "formatDateTime(toStartOfMonth(toDate(ts, {tz:String})), '%Y-%m')"
}

func round(v float64, places int) float64 {
	p := math.Pow10(places)
	return math.Round(v*p) / p
}

func sum(v []int) (n int) {
	for _, x := range v {
		n += x
	}
	return
}
