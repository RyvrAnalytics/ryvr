package server

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"math/rand/v2"
	"time"

	"github.com/RyvrAnalytics/ryvr/domains/exclusions"
	"github.com/RyvrAnalytics/ryvr/domains/identity"
	"github.com/RyvrAnalytics/ryvr/domains/ingestion"
	"github.com/RyvrAnalytics/ryvr/domains/installation"
	"github.com/RyvrAnalytics/ryvr/domains/sites"
	"github.com/google/uuid"
)

// DemoEmail and DemoPassword sign in to the example data.
const (
	DemoEmail    = "alex@northwind.test"
	DemoPassword = "northwind-demo"
)

type weighted[T any] struct {
	value  T
	weight int
}

func pick[T any](r *rand.Rand, list []weighted[T]) T {
	total := 0
	for _, x := range list {
		total += x.weight
	}
	roll := r.IntN(total)
	for _, x := range list {
		if roll -= x.weight; roll < 0 {
			return x.value
		}
	}
	return list[0].value
}

type demoSource struct{ referrer, source, medium string }

type demoClient struct {
	ingestion.Client
	width int
}

func client(browser, version, os, osVersion, device string, width int) demoClient {
	return demoClient{ingestion.Client{Browser: browser, BrowserVersion: version, OS: os, OSVersion: osVersion, Device: device}, width}
}

var (
	demoSites = []struct {
		name, domain string
		visits, live int
	}{{"Northwind", "northwind.example", 420, 30}, {"Northwind Docs", "docs.northwind.example", 260, 14}, {"Fieldnote", "fieldnote.example", 170, 8}, {"Harbor Coffee", "harborcoffee.example", 90, 4}}

	demoPages = []weighted[string]{{"/", 30}, {"/pricing", 12}, {"/features", 10}, {"/blog", 8}, {"/blog/launch-week", 6}, {"/blog/privacy-first-analytics", 5},
		{"/docs", 7}, {"/docs/install", 6}, {"/about", 4}, {"/contact", 3}, {"/signup", 5}, {"/login", 4}}
	demoSources = []weighted[demoSource]{{demoSource{}, 30}, {demoSource{referrer: "https://www.google.com/"}, 28}, {demoSource{referrer: "https://duckduckgo.com/"}, 4},
		{demoSource{referrer: "https://news.ycombinator.com/"}, 5}, {demoSource{referrer: "https://www.reddit.com/r/selfhosted/"}, 5}, {demoSource{referrer: "https://chatgpt.com/"}, 4},
		{demoSource{referrer: "https://www.perplexity.ai/"}, 2}, {demoSource{referrer: "https://t.co/x"}, 4}, {demoSource{referrer: "https://www.linkedin.com/"}, 3},
		{demoSource{referrer: "https://github.com/"}, 5}, {demoSource{"", "newsletter", "email"}, 4}, {demoSource{"https://www.google.com/", "google", "cpc"}, 3}}
	demoPlaces = []weighted[ingestion.Place]{{ingestion.Place{Country: "US", City: "New York"}, 20}, {ingestion.Place{Country: "US", City: "Seattle"}, 14}, {ingestion.Place{Country: "CA", City: "Toronto"}, 14},
		{ingestion.Place{Country: "GB", City: "London"}, 10}, {ingestion.Place{Country: "DE", City: "Berlin"}, 8}, {ingestion.Place{Country: "FR", City: "Paris"}, 5}, {ingestion.Place{Country: "IN", City: "Bengaluru"}, 6},
		{ingestion.Place{Country: "NL", City: "Amsterdam"}, 4}, {ingestion.Place{Country: "AU", City: "Sydney"}, 4}, {ingestion.Place{Country: "BR", City: "Recife"}, 3}, {ingestion.Place{Country: "JP", City: "Osaka"}, 3}, {ingestion.Place{Country: "SE", City: "Malmö"}, 2}}
	demoClients = []weighted[demoClient]{{client("Chrome", "131", "Windows", "10/11", "desktop", 1536), 30}, {client("Chrome", "131", "macOS", "10.15", "desktop", 1440), 16},
		{client("Safari", "18", "macOS", "10.15", "desktop", 1512), 8}, {client("Safari", "18", "iOS", "18", "mobile", 393), 18}, {client("Chrome", "131", "Android", "14", "mobile", 412), 14},
		{client("Firefox", "133", "Windows", "10/11", "desktop", 1920), 5}, {client("Edge", "131", "Windows", "10/11", "desktop", 1536), 6}, {client("Safari", "18", "iPadOS", "18", "tablet", 820), 1}}
	demoHours = []weighted[int]{{0, 1}, {3, 1}, {6, 3}, {8, 6}, {9, 8}, {10, 9}, {11, 9}, {13, 9}, {14, 9}, {15, 8}, {17, 6}, {19, 5}, {21, 4}, {23, 2}}
	demoDepth = []weighted[int]{{1, 45}, {2, 22}, {3, 14}, {4, 9}, {5, 6}, {7, 4}}
	demoPlans = []weighted[string]{{"starter", 5}, {"pro", 3}, {"team", 1}}
	demoDrops = []weighted[string]{{ingestion.ReasonBot, 40}, {ingestion.ReasonAIAgent, 22}, {ingestion.ReasonMonitor, 18}, {ingestion.ReasonAutomation, 6}, {ingestion.ReasonRule, 9}, {ingestion.ReasonSpam, 3}}
)

// Demo fills an empty install with example sites and traffic. It refuses to touch a used one.
func (s *Server) Demo(ctx context.Context) error {
	used, err := s.Identity.HasUsers(ctx)
	if err != nil {
		return err
	}
	if used {
		return errors.New("this install already has accounts; the demo only fills an empty one")
	}
	if _, err := s.ClickHouse.Migrate(ctx); err != nil {
		return err
	}
	const zone = "America/Toronto"
	organization, err := s.DB.Once(ctx, "organization_id")
	if err != nil {
		return err
	}
	owner, err := s.Identity.AddFirstOwner(ctx, "Alex Morgan", DemoEmail, DemoPassword)
	if err != nil {
		return err
	}
	errs := []error{s.Installation.Save(ctx, installation.Settings{Name: "Northwind Studio", Timezone: zone, MCP: true})}
	for _, m := range []struct {
		name, email string
		role        identity.Role
	}{{"Priya Shah", "priya@northwind.test", identity.Admin}, {"Sam Lee", "sam@northwind.test", identity.Analyst}, {"Jordan Ellis", "jordan@northwind.test", identity.Viewer}} {
		_, err := s.Identity.AddUser(ctx, m.name, m.email, DemoPassword, m.role)
		errs = append(errs, err)
	}
	expires := time.Now().AddDate(0, 0, 90)
	for _, k := range []identity.APIKey{{Name: "Weekly report script", Scopes: []string{identity.ScopeRead}, ExpiresAt: &expires}, {Name: "Assistant over MCP", UserID: owner.ID, Scopes: []string{identity.ScopeRead}}} {
		_, err := s.Identity.AddAPIKey(ctx, k)
		errs = append(errs, err)
	}

	var all []sites.Site
	for _, d := range demoSites {
		site, err := s.Sites.Add(ctx, d.name, d.domain, zone)
		errs, all = append(errs, err), append(all, site)
	}
	main, docs := all[0].ID, all[1].ID
	for _, g := range []sites.Goal{{Site: main, Name: "Signed up", Type: "event", Value: "Signup"}, {Site: main, Name: "Saw pricing", Type: "pageview", Value: "/pricing"}, {Site: docs, Name: "Read the install guide", Type: "pageview", Value: "/docs/install"}} {
		errs = append(errs, s.Sites.AddGoal(ctx, g))
	}
	for _, r := range []struct {
		site string
		exclusions.Rule
	}{
		{"", exclusions.Rule{Field: "ip", Operator: "cidr", Value: "203.0.113.0/24", Note: "Studio office network"}},
		{"", exclusions.Rule{Field: "user_agent", Operator: "contains", Value: "uptime-checker", Note: "Our own uptime checks"}},
		{main, exclusions.Rule{Field: "path", Operator: "starts_with", Value: "/admin", Note: "Staff pages"}},
		{main, exclusions.Rule{Field: "hostname", Operator: "equals", Value: "staging.northwind.example", Note: "Staging"}},
		{main, exclusions.Rule{Field: "referrer", Operator: "contains", Value: "free-traffic", Note: "Referrer spam"}},
	} {
		errs = append(errs, s.Exclusions.Add(ctx, r.site, r.Rule))
	}
	if err := errors.Join(errs...); err != nil {
		return err
	}
	for i, site := range all {
		r := rand.New(rand.NewPCG(1000+uint64(i), 7))
		if err := s.demoTraffic(ctx, r, site, organization, demoSites[i].visits, demoSites[i].live, i); err != nil {
			return err
		}
		fmt.Println(site.Name)
	}
	fmt.Printf("Sign in as %s with the password %s\n", DemoEmail, DemoPassword)
	return nil
}

func (s *Server) demoTraffic(ctx context.Context, r *rand.Rand, site sites.Site, organization string, visits, live, order int) error {
	const days = 60
	now := time.Now()
	var rows []string
	flush := func() error {
		err := s.ClickHouse.Insert(ctx, "events", rows, uuid.NewString())
		rows = rows[:0]
		return err
	}
	today := now.In(site.Zone())
	for d := days - 1; d >= 0; d-- {
		day := time.Date(today.Year(), today.Month(), today.Day()-d, 0, 0, 0, 0, site.Zone())
		weight := 1.0
		if w := day.Weekday(); w == time.Saturday || w == time.Sunday {
			weight = 0.65
		}
		growth := 0.7 + 0.6*(1-float64(d)/days)
		for range int(float64(visits) * weight * growth * (0.85 + r.Float64()*0.3)) {
			start := day.Add(time.Duration(pick(r, demoHours))*time.Hour + time.Duration(r.IntN(3600))*time.Second)
			if start.After(now) {
				start = now.Add(-time.Duration(1+r.IntN(300)) * time.Minute)
			}
			rows = append(rows, demoVisit(r, site, organization, start, now)...)
		}
		if len(rows) > 20_000 {
			if err := flush(); err != nil {
				return err
			}
		}
	}
	for range live {
		rows = append(rows, demoVisit(r, site, organization, now.Add(-time.Duration(30+r.IntN(1470))*time.Second), now)...)
	}
	if err := flush(); err != nil {
		return err
	}
	var drops []string
	for d := range days {
		for _, x := range demoDrops {
			b, _ := json.Marshal(map[string]any{"project_id": site.ID, "day": now.UTC().AddDate(0, 0, -d).Format(time.DateOnly), "reason": x.value,
				"hits": x.weight * (8 + (d*7+order*3)%5) / (10 * (order + 1))})
			drops = append(drops, string(b))
		}
	}
	return s.ClickHouse.Insert(ctx, "ingest_drops", drops, uuid.NewString())
}

func demoVisit(r *rand.Rand, site sites.Site, organization string, at, until time.Time) []string {
	src, c := pick(r, demoSources), pick(r, demoClients)
	query := map[string]string{}
	if src.source != "" {
		query["utm_source"], query["utm_medium"], query["utm_campaign"] = src.source, src.medium, "autumn-launch"
	}
	id := func() json.Number { return json.Number(fmt.Sprint(r.Int64N(1<<60-1) + 1)) }
	e := ingestion.Event{ProjectID: site.ID, OrganizationID: organization, VisitorID: id(), SessionID: id(), Hostname: site.Domain, ScreenWidth: c.width, Language: "en-us",
		Revenue: "0", Consent: "none", Place: pick(r, demoPlaces), Source: ingestion.ResolveSource(src.referrer, query, site.Hostnames()), Client: c.Client}
	var rows []string
	add := func(when time.Time, name, path string, engaged int, props map[string]string) {
		if when.After(until) {
			return
		}
		e.TS, e.EventID, e.Name, e.Pathname, e.EngagementMS, e.Props = when.UTC().Format("2006-01-02 15:04:05.000"), uuid.NewString(), name, path, engaged, props
		b, _ := json.Marshal(e)
		rows = append(rows, string(b))
	}
	path := "/"
	if src != (demoSource{}) {
		path = pick(r, demoPages)
	}
	none := map[string]string{}
	for range pick(r, demoDepth) {
		stay := 4 + r.IntN(177)
		add(at, "pageview", path, 0, none)
		add(at.Add(time.Duration(stay)*time.Second), "engagement", path, stay*1000, none)
		if path == "/pricing" && r.IntN(100) < 18 {
			add(at.Add(time.Duration(stay-1)*time.Second), "Signup", path, 0, map[string]string{"plan": pick(r, demoPlans)})
		}
		if r.IntN(100) < 4 {
			add(at.Add(2*time.Second), "Outbound link", path, 0, map[string]string{"url": "https://github.com/"})
		}
		at = at.Add(time.Duration(stay+1+r.IntN(5)) * time.Second)
		path = pick(r, demoPages)
	}
	return rows
}
