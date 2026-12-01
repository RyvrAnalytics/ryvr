package ingestion

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"math"
	"math/rand/v2"
	"net/http"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"
	"unicode"

	"github.com/RyvrAnalytics/ryvr/domains/exclusions"
	"github.com/RyvrAnalytics/ryvr/domains/sites"
	"github.com/RyvrAnalytics/ryvr/platform/web"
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
	errDropped   = errors.New("filtered hit")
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
	// Off leaves collecting to another server.
	Off bool
	// MaxBytes is how large the data file may grow before new hits are refused.
	MaxBytes int64
}

// Locator finds where an address is. The address itself is never stored.
type Locator interface {
	Locate(ip string) Place
}

type Place struct {
	Country string `json:"country"`
	Region  string `json:"region"`
	City    string `json:"city"`
}

// Collector checks hits, enriches them and queues them.
type Collector struct {
	store *Store
	sites *sites.Store
	rules *exclusions.Store
	geo   Locator
	// organization is the install id that events carry.
	organization string
	opt          Options
	now          func() time.Time
	limiter      *web.Limiter

	mu      sync.Mutex
	backlog int64
	checked time.Time
	shed    map[string]int
}

func NewCollector(store *Store, st *sites.Store, rules *exclusions.Store, geo Locator, organization string, opt Options) *Collector {
	return &Collector{store: store, sites: st, rules: rules, geo: geo, organization: organization, opt: opt, now: time.Now, limiter: web.NewLimiter(), shed: map[string]int{}}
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
	Place
	Source
	Client
}

// Drop is a filtered hit, counted per site, day and reason.
type Drop struct {
	ProjectID string `json:"project_id"`
	Day       string `json:"day"`
	Reason    string `json:"reason"`
}

// hit is one thing a visitor did, from a browser or a server.
type hit struct {
	site      sites.Site
	payload   map[string]any
	ip        string
	userAgent string
	language  string
	country   string // from a trusted CDN header
	at        time.Time
	eventID   string
}

// ServeHTTP answers the tracker at /e.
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
	case err != nil && !errors.Is(err, errDropped):
		slog.Error("hit not stored", "error", err)
		w.WriteHeader(http.StatusServiceUnavailable)
	default:
		w.WriteHeader(http.StatusAccepted)
	}
}

func (c *Collector) collect(r *http.Request, p map[string]any) error {
	ip, key := web.ClientIP(r, c.opt.ClientIPHeader), text(p["k"])
	if !strings.HasPrefix(key, sites.IngestPrefix) || len(key) > 64 {
		return errInvalid
	}
	site, err := c.sites.ByKey(r.Context(), key)
	if err != nil {
		return err
	}
	if site == nil {
		return errInvalid
	}
	// Only keys that exist are remembered.
	if !c.limiter.Allow(web.Network(ip)+"|"+key, c.opt.RateLimit) {
		return errDropped
	}
	return c.record(r.Context(), hit{site: *site, payload: p, ip: ip, userAgent: r.UserAgent(), language: language(r.Header.Get("Accept-Language")),
		country: c.cdnCountry(r), at: c.now().UTC(), eventID: uuid.Must(uuid.NewV7()).String()})
}

// record stores a hit, or counts why it was dropped.
func (c *Collector) record(ctx context.Context, h hit) error {
	p, site := h.payload, h.site
	u, ok := splitURL(truncate(text(p["u"]), maxURL))
	if !ok || u.scheme != "http" && u.scheme != "https" {
		return errInvalid
	}
	host, path := sites.NormalizeHost(u.host), pagePath(u, site.HashRouting)
	ua := truncate(h.userAgent, 512)
	src := ResolveSource(truncate(text(p["r"]), maxURL), parseQuery(u.query), site.Hostnames())
	place := c.geo.Locate(h.ip)
	if place.Country == "" {
		place.Country = h.country
	}

	reason, err := c.dropReason(ctx, h, host, path, ua, src.ReferrerDomain, place.Country)
	if err != nil {
		return err
	}
	if reason != "" {
		day := c.now().UTC().Format(time.DateOnly)
		return errors.Join(errDropped, c.push(ctx, site.ID, "drop", Drop{site.ID, day, reason}))
	}

	salt, err := c.store.salt(ctx, h.at.Format(time.DateOnly))
	if err != nil {
		return err
	}
	width := clamp(number(p["w"]), 0, 65535)
	visitor := visitorID(salt, site.ID, h.ip, ua)
	srcJSON, _ := json.Marshal(src)
	session, stored, err := c.store.session(ctx, site.ID, visitor, strconv.FormatInt(rand.Int64N(1<<60-1)+1, 10), string(srcJSON), c.now(), c.opt.SessionTimeout)
	if err != nil {
		return err
	}
	// Every event in a visit carries the source it started with.
	if err := json.Unmarshal([]byte(stored), &src); err != nil {
		return err
	}

	e := Event{
		ProjectID: site.ID, OrganizationID: c.organization, TS: h.at.Format("2006-01-02 15:04:05.000"), EventID: h.eventID,
		Name: eventName(p["n"]), VisitorID: json.Number(visitor), SessionID: json.Number(session), Hostname: host, Pathname: path,
		ScreenWidth: int(width), Language: h.language, Props: props(p["p"]), Revenue: "0", Consent: "none",
		Place: place, Source: src, Client: ParseUserAgent(ua, int(width)),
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
	return c.push(ctx, site.ID, "event", e)
}

func (c *Collector) dropReason(ctx context.Context, h hit, host, path, ua, referrer, country string) (string, error) {
	switch {
	case !h.site.Accepts(host):
		return ReasonHostname, nil
	case truthy(h.payload["wd"]):
		return ReasonAutomation, nil
	}
	if reason := ClassifyAgent(ua); reason != "" {
		return reason, nil
	}
	if IsSpamReferrer(referrer) {
		return ReasonSpam, nil
	}
	rules, err := c.rules.Applying(ctx, h.site.ID)
	if err != nil {
		return "", err
	}
	subject := map[string]string{"ip": h.ip, "user_agent": ua, "path": path, "hostname": host, "referrer": referrer, "country": country}
	for _, rule := range rules {
		if rule.Matches(subject[rule.Field]) {
			return ReasonRule, nil
		}
	}
	return "", nil
}

// push queues an entry, or counts it as shed when the queue is full.
func (c *Collector) push(ctx context.Context, siteID, kind string, v any) error {
	now := c.now().UTC()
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
		bytes, err := c.store.bytes(ctx)
		if err != nil {
			return err
		}
		if c.opt.MaxBytes > 0 && bytes >= c.opt.MaxBytes {
			n = max(n, c.opt.MaxBuffered)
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
		return errDropped
	}
	// Escaping for HTML would make a hit up to six times larger.
	var b strings.Builder
	enc := json.NewEncoder(&b)
	enc.SetEscapeHTML(false)
	if err := enc.Encode(v); err != nil {
		return err
	}
	return c.store.enqueue(ctx, kind, strings.TrimSuffix(b.String(), "\n"))
}

// takeShed returns and clears the shed counters, keyed "site|day".
func (c *Collector) takeShed() map[string]int {
	c.mu.Lock()
	defer c.mu.Unlock()
	out := c.shed
	c.shed = map[string]int{}
	return out
}

func (c *Collector) cdnCountry(r *http.Request) string {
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
	names := []string{}
	for k := range m {
		names = append(names, k)
	}
	slices.Sort(names)
	for _, k := range names {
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

func language(header string) string {
	v := strings.ToLower(header)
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
