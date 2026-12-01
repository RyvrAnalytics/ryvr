package ingest

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"math"
	"math/rand/v2"
	"net"
	"net/http"
	"net/netip"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"
	"unicode"

	"github.com/RyvrAnalytics/ryvr/store"
	"github.com/google/uuid"
)

const (
	maxBody      = 8192
	maxURL       = 2048
	maxEventName = 120
	maxProps     = 30
	maxPropKey   = 64
	maxPropValue = 512
)

var (
	errInvalid   = errors.New("invalid hit")
	languageCode = regexp.MustCompile(`^[a-z]{2}(-[a-z]{2})?$`)
	currencyCode = regexp.MustCompile(`^[A-Z]{3}$`)
	countryCode  = regexp.MustCompile(`^[A-Z]{2}$`)
)

type Options struct {
	ClientIPHeader  string
	TrustCDNCountry bool
	SessionTimeout  time.Duration
	RateLimit       int
	MaxBuffered     int64
}

// Collector answers POST /e: it checks a hit, enriches it and queues it.
type Collector struct {
	store *store.Store
	opt   Options
	now   func() time.Time

	mu      sync.Mutex
	minute  int64
	hits    map[string]int
	backlog int64
	checked time.Time
	shed    map[string]int
}

func NewCollector(s *store.Store, opt Options) *Collector {
	return &Collector{store: s, opt: opt, now: time.Now, hits: map[string]int{}, shed: map[string]int{}}
}

// Event is one row of the events table.
type Event struct {
	ProjectID      string            `json:"project_id"`
	OrganizationID string            `json:"organization_id"`
	TS             string            `json:"ts"`
	EventID        string            `json:"event_id"`
	Name           string            `json:"name"`
	VisitorID      json.Number       `json:"visitor_id"`
	SessionID      json.Number       `json:"session_id"`
	Hostname       string            `json:"hostname"`
	Pathname       string            `json:"pathname"`
	ScreenWidth    int               `json:"screen_width"`
	Language       string            `json:"language"`
	Props          map[string]string `json:"props"`
	EngagementMS   int               `json:"engagement_ms"`
	Revenue        json.Number       `json:"revenue"`
	Currency       string            `json:"currency"`
	Consent        string            `json:"consent"`
	Country        string            `json:"country"`
	Region         string            `json:"region"`
	City           string            `json:"city"`
	Source
	Client
}

// Drop is a filtered hit, counted per site, day and reason.
type Drop struct {
	ProjectID string `json:"project_id"`
	Day       string `json:"day"`
	Reason    string `json:"reason"`
}

func (c *Collector) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	h := w.Header()
	h.Set("Access-Control-Allow-Origin", "*")
	h.Set("Access-Control-Allow-Methods", "POST, OPTIONS")
	h.Set("Access-Control-Allow-Headers", "Content-Type")
	h.Set("Access-Control-Max-Age", "86400")
	h.Set("Cache-Control", "no-store")
	if r.Method == http.MethodOptions {
		w.WriteHeader(http.StatusNoContent)
		return
	}

	raw, err := io.ReadAll(http.MaxBytesReader(w, r.Body, maxBody))
	var p map[string]any
	if err != nil || json.Unmarshal(raw, &p) != nil || p == nil {
		w.WriteHeader(http.StatusBadRequest)
		return
	}
	// Filtered and rate-limited hits also get 202, so bots learn nothing.
	switch err := c.collect(r, p); {
	case errors.Is(err, errInvalid):
		w.WriteHeader(http.StatusBadRequest)
	case err != nil:
		slog.Error("hit not stored", "error", err)
		w.WriteHeader(http.StatusServiceUnavailable)
	default:
		w.WriteHeader(http.StatusAccepted)
	}
}

func (c *Collector) collect(r *http.Request, p map[string]any) error {
	ctx, now := r.Context(), c.now().UTC()
	ip, key := c.clientIP(r), text(p["k"])
	if !c.allow(ip+"|"+key, now) {
		return nil
	}
	if !strings.HasPrefix(key, store.IngestPrefix) || len(key) > 64 {
		return errInvalid
	}
	site, err := c.store.SiteByKey(ctx, key)
	if err != nil {
		return err
	}
	u, ok := splitURL(truncate(text(p["u"]), maxURL))
	if site == nil || !ok || u.scheme != "http" && u.scheme != "https" {
		return errInvalid
	}

	host, path := NormalizeHost(u.host), pagePath(u, site.HashRouting)
	hosts := hostnames(site)
	ua := truncate(r.UserAgent(), 512)
	src := ResolveSource(truncate(text(p["r"]), maxURL), parseQuery(u.query), hosts)
	country := c.country(r)

	reason := ""
	switch {
	case !acceptsHost(hosts, host):
		reason = ReasonHostname
	case truthy(p["wd"]):
		reason = ReasonAutomation
	default:
		reason = ClassifyAgent(ua)
	}
	if reason == "" && IsSpamReferrer(src.ReferrerDomain) {
		reason = ReasonSpam
	}
	if reason == "" {
		rules, err := c.store.Rules(ctx, site.ID)
		if err != nil {
			return err
		}
		subject := map[string]string{"ip": ip, "user_agent": ua, "path": path, "hostname": host, "referrer": src.ReferrerDomain, "country": country}
		for _, rule := range rules {
			if Rule(rule).Matches(subject[rule.Field]) {
				reason = ReasonRule
				break
			}
		}
	}
	if reason != "" {
		return c.push(ctx, site.ID, now, "drop", Drop{site.ID, now.Format(time.DateOnly), reason})
	}

	salt, err := c.store.Salt(ctx, now.Format(time.DateOnly))
	if err != nil {
		return err
	}
	width := clamp(number(p["w"]), 0, 65535)
	visitor := visitorID(salt, site.ID, ip, ua)
	srcJSON, _ := json.Marshal(src)
	session, stored, err := c.store.Session(ctx, site.ID, visitor, strconv.FormatInt(rand.Int64N(1<<60-1)+1, 10), string(srcJSON), now, c.opt.SessionTimeout)
	if err != nil {
		return err
	}
	// Every event in a visit carries the source it started with.
	if err := json.Unmarshal([]byte(stored), &src); err != nil {
		return err
	}

	e := Event{
		ProjectID: site.ID, OrganizationID: c.store.OrganizationID, TS: now.Format("2006-01-02 15:04:05.000"),
		EventID: uuid.Must(uuid.NewV7()).String(), Name: eventName(p["n"]), VisitorID: json.Number(visitor), SessionID: json.Number(session),
		Hostname: host, Pathname: path, ScreenWidth: int(width), Language: language(r), Props: props(p["p"]),
		Revenue: "0", Consent: "none", Country: country, Source: src, Client: ParseUserAgent(ua, int(width)),
	}
	if e.Name == "engagement" {
		e.EngagementMS = int(clamp(number(p["e"]), 0, 3_600_000))
	}
	if v := text(p["c"]); v == "granted" || v == "denied" || v == "minimal" {
		e.Consent = v
	}
	if v, ok := p["$"].(float64); ok {
		e.Revenue = json.Number(strconv.FormatFloat(clamp(v, 0, 1e12), 'f', 4, 64))
		if cur := strings.ToUpper(text(p["cur"])); currencyCode.MatchString(cur) {
			e.Currency = cur
		}
	}
	return c.push(ctx, site.ID, now, "event", e)
}

// push queues an entry, or counts it as shed when the queue is full.
func (c *Collector) push(ctx context.Context, siteID string, now time.Time, kind string, v any) error {
	c.mu.Lock()
	stale := now.Sub(c.checked) > 5*time.Second
	if stale {
		c.checked = now
	}
	c.mu.Unlock()
	if stale {
		n, err := c.store.QueueLength(ctx)
		if err != nil {
			return err
		}
		c.mu.Lock()
		c.backlog = n
		c.mu.Unlock()
	}
	c.mu.Lock()
	full := c.backlog >= c.opt.MaxBuffered
	if full {
		c.shed[siteID+"|"+now.Format(time.DateOnly)]++
	}
	c.mu.Unlock()
	if full {
		return nil
	}
	data, err := json.Marshal(v)
	if err != nil {
		return err
	}
	return c.store.Enqueue(ctx, kind, string(data))
}

// takeShed returns and clears the shed counters, keyed "site|day".
func (c *Collector) takeShed() map[string]int {
	c.mu.Lock()
	defer c.mu.Unlock()
	out := c.shed
	c.shed = map[string]int{}
	return out
}

// allow limits hits per minute for one address and site key.
func (c *Collector) allow(key string, now time.Time) bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	if m := now.Unix() / 60; m != c.minute {
		c.minute = m
		clear(c.hits)
	}
	c.hits[key]++
	return c.hits[key] <= c.opt.RateLimit
}

func (c *Collector) clientIP(r *http.Request) string {
	if c.opt.ClientIPHeader != "" {
		first, _, _ := strings.Cut(r.Header.Get(c.opt.ClientIPHeader), ",")
		if ip, err := netip.ParseAddr(strings.TrimSpace(first)); err == nil {
			return ip.String()
		}
	}
	host, _, err := net.SplitHostPort(r.RemoteAddr)
	if err != nil {
		return r.RemoteAddr
	}
	return host
}

func (c *Collector) country(r *http.Request) string {
	if !c.opt.TrustCDNCountry {
		return ""
	}
	v := r.Header.Get("CF-IPCountry")
	if v == "" {
		v = r.Header.Get("X-Country-Code")
	}
	if v = strings.ToUpper(v); !countryCode.MatchString(v) || v == "XX" || v == "T1" {
		return ""
	}
	return v
}

func hostnames(s *store.Site) []string {
	domain := NormalizeHost(s.Domain)
	twin := "www." + domain
	if strings.HasPrefix(domain, "www.") {
		twin = domain[4:]
	}
	out := []string{domain, twin}
	for _, h := range s.AllowedHostnames {
		if h = NormalizeHost(h); h != "" {
			out = append(out, h)
		}
	}
	return out
}

func acceptsHost(allowed []string, host string) bool {
	return host != "" && slices.ContainsFunc(allowed, func(a string) bool {
		return a == host || strings.HasPrefix(a, "*.") && strings.HasSuffix(host, a[1:])
	})
}

func eventName(v any) string {
	name := strings.TrimSpace(strings.Map(func(r rune) rune {
		if unicode.Is(unicode.Cc, r) {
			return -1
		}
		return r
	}, text(v)))
	if name == "" {
		return "pageview"
	}
	return truncate(name, maxEventName)
}

func props(v any) map[string]string {
	out := map[string]string{}
	m, _ := v.(map[string]any)
	for _, k := range slices.Sorted(mapKeys(m)) {
		if len(out) >= maxProps {
			break
		}
		switch m[k].(type) {
		case map[string]any, []any:
			continue
		}
		if key := truncate(strings.TrimSpace(k), maxPropKey); key != "" {
			out[key] = truncate(text(m[k]), maxPropValue)
		}
	}
	return out
}

func mapKeys(m map[string]any) func(func(string) bool) {
	return func(yield func(string) bool) {
		for k := range m {
			if !yield(k) {
				return
			}
		}
	}
}

func language(r *http.Request) string {
	v := strings.ToLower(r.Header.Get("Accept-Language"))
	if v = v[:min(5, len(v))]; languageCode.MatchString(v) {
		return v
	}
	return ""
}

func text(v any) string {
	switch t := v.(type) {
	case string:
		return t
	case float64:
		return strconv.FormatFloat(t, 'f', -1, 64)
	case bool:
		return strconv.FormatBool(t)
	}
	return ""
}

func number(v any) float64 {
	switch t := v.(type) {
	case float64:
		return t
	case string:
		n, _ := strconv.ParseFloat(t, 64)
		return n
	}
	return 0
}

func clamp(v, lo, hi float64) float64 {
	if math.IsNaN(v) {
		return lo
	}
	return max(lo, min(hi, v))
}

func truthy(v any) bool {
	switch t := v.(type) {
	case bool:
		return t
	case float64:
		return t != 0
	case string:
		return t != "" && t != "0"
	}
	return false
}
