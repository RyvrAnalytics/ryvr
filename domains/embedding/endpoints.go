package embedding

import (
	"context"
	"crypto/rand"
	"encoding/json"
	"errors"
	"fmt"
	"html/template"
	"io"
	"net/http"
	"net/url"
	"slices"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/RyvrAnalytics/ryvr/domains/identity"
	"github.com/RyvrAnalytics/ryvr/domains/reporting"
	"github.com/RyvrAnalytics/ryvr/domains/sites"
	"github.com/RyvrAnalytics/ryvr/platform/clickhouse"
	"github.com/RyvrAnalytics/ryvr/platform/database"
	"github.com/RyvrAnalytics/ryvr/platform/web"
	"github.com/google/uuid"
)

const (
	perToken    = 120
	perKey      = 600
	perRejected = 30
	mintLimit   = 120
)

// Viewers are not signed in, so their queries may cost less than the dashboard's.
var queryLimits = clickhouse.Limits{Seconds: 5, Rows: 200_000_000}

// Endpoints serve embeds: a page for frames, widget data and token minting. They use no cookies.
type Endpoints struct {
	store     *Store
	tokens    *Tokens
	sites     *sites.Store
	analytics *reporting.Analytics
	gate      *identity.Gate
	zone      func(context.Context) (*time.Location, error)
	limiter   *web.Limiter
	baseURL   string
	ipHeader  string
}

func NewEndpoints(store *Store, tokens *Tokens, s *sites.Store, a *reporting.Analytics, gate *identity.Gate, zone func(context.Context) (*time.Location, error), baseURL, ipHeader string) *Endpoints {
	return &Endpoints{store: store, tokens: tokens, sites: s, analytics: a, gate: gate, zone: zone, limiter: web.NewLimiter(), baseURL: strings.TrimRight(baseURL, "/"), ipHeader: ipHeader}
}

func (e *Endpoints) Routes(r web.Router) {
	r.Handle("GET /embed/v1/{key}/dashboard", http.HandlerFunc(e.page))
	r.Handle("OPTIONS /embed/v1/{key}/{path...}", http.HandlerFunc(e.preflight))
	for path, h := range map[string]func(*http.Request, Grant) (any, error){
		"meta": e.meta, "summary": e.summary, "trend": e.trend, "top/pages": e.topPages, "top/sources": e.topSources, "realtime": e.realtime,
	} {
		r.Handle("GET /embed/v1/{key}/"+path, e.data(h))
	}
	r.Handle("POST /api/v1/embed/tokens", e.gate.WithKey(identity.ScopeEmbed, e.limiter, mintLimit, e.mint))
	r.Handle("POST /api/v1/embed/tokens/{jti}/revoke", e.gate.WithKey(identity.ScopeEmbed, e.limiter, mintLimit, e.revoke))
}

func refuse(w http.ResponseWriter, code int, reason, message string) {
	if code == http.StatusUnauthorized {
		w.Header().Set("WWW-Authenticate", `Bearer realm="ryvr-embed"`)
	}
	if code == http.StatusTooManyRequests {
		w.Header().Set("Retry-After", "60")
	}
	web.WriteJSON(w, code, map[string]any{"error": map[string]string{"code": reason, "message": message}})
}

func commonHeaders(w http.ResponseWriter) {
	h := w.Header()
	h.Set("X-Content-Type-Options", "nosniff")
	h.Set("Referrer-Policy", "no-referrer")
	h.Set("X-Robots-Tag", "noindex, nofollow")
	h.Set("Cache-Control", "private, no-store, max-age=0")
	h.Set("Vary", "Origin, Authorization")
}

func (e *Endpoints) selfOrigin(r *http.Request) string {
	if e.baseURL != "" {
		return e.baseURL
	}
	if r.TLS != nil {
		return "https://" + r.Host
	}
	return "http://" + r.Host
}

// cors allows the key's origins, never with credentials.
func (e *Endpoints) cors(w http.ResponseWriter, r *http.Request) (allowed bool, err error) {
	commonHeaders(w)
	w.Header().Set("X-Frame-Options", "DENY")
	origin := r.Header.Get("Origin")
	if origin == "" || origin == e.selfOrigin(r) {
		return true, nil
	}
	key, err := e.store.ByPublicID(r.Context(), r.PathValue("key"))
	if errors.Is(err, database.ErrNotFound) {
		return false, nil
	}
	if err != nil || !matchesAny(origin, key.Origins) {
		return false, err
	}
	w.Header().Set("Access-Control-Allow-Origin", origin)
	w.Header().Set("Access-Control-Expose-Headers", "Retry-After")
	return true, nil
}

func (e *Endpoints) preflight(w http.ResponseWriter, r *http.Request) {
	ok, err := e.cors(w, r)
	if err != nil {
		web.ServerError(w, r, err)
		return
	}
	if !ok {
		w.WriteHeader(http.StatusForbidden)
		return
	}
	w.Header().Set("Access-Control-Allow-Methods", "GET, OPTIONS")
	w.Header().Set("Access-Control-Allow-Headers", "Authorization, Content-Type")
	w.Header().Set("Access-Control-Max-Age", "600")
	w.WriteHeader(http.StatusNoContent)
}

var frame = template.Must(template.New("frame").Parse(`<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex, nofollow">
<meta name="referrer" content="no-referrer">
<title>Analytics</title>
<style nonce="{{.Nonce}}">html,body{margin:0;padding:0;background:transparent}</style>
</head>
<body><div id="ryvr-embed" data-kid="{{.Key}}" data-host="{{.Host}}"></div>
<script src="/embed.js" nonce="{{.Nonce}}"></script>
<script nonce="{{.Nonce}}">window.RyvrEmbed && window.RyvrEmbed.frame(document.getElementById('ryvr-embed'));</script>
</body>
</html>
`))

// page is the iframe. The token arrives in the address fragment or by message, never in the
// path or query, so it is not logged. The key is in the path so frame-ancestors can be sent.
func (e *Endpoints) page(w http.ResponseWriter, r *http.Request) {
	commonHeaders(w)
	if !e.limiter.Allow("page|"+web.Network(web.ClientIP(r, e.ipHeader)), 120) {
		refuse(w, http.StatusTooManyRequests, "rate_limited", "Too many requests.")
		return
	}
	key, err := e.store.ByPublicID(r.Context(), r.PathValue("key"))
	if errors.Is(err, database.ErrNotFound) {
		w.Header().Set("Content-Security-Policy", "default-src 'none'; frame-ancestors 'none'")
		http.Error(w, "Not found.", http.StatusNotFound)
		return
	}
	if err != nil {
		web.ServerError(w, r, err)
		return
	}
	nonce := rand.Text()
	w.Header().Set("Content-Type", "text/html; charset=utf-8")
	w.Header().Set("Content-Security-Policy", "frame-ancestors "+strings.Join(key.Origins, " ")+"; default-src 'none'; script-src 'self' 'nonce-"+nonce+
		"'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'none'")
	_ = frame.Execute(w, map[string]string{"Nonce": nonce, "Key": key.PublicID, "Host": e.selfOrigin(r)})
}

// data verifies the token before every widget request.
func (e *Endpoints) data(h func(*http.Request, Grant) (any, error)) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if _, err := e.cors(w, r); err != nil {
			web.ServerError(w, r, err)
			return
		}
		rejected := "rejected|" + web.Network(web.ClientIP(r, e.ipHeader))
		if e.limiter.Over(rejected, perRejected) {
			refuse(w, http.StatusTooManyRequests, "rate_limited", "Too many rejected requests. Retry in a minute.")
			return
		}
		token, _ := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
		grant, err := e.tokens.Verify(r.Context(), token, r.PathValue("key"))
		// The browser's origin must be one the token names; the frame itself is same-origin.
		if origin := r.Header.Get("Origin"); err == nil && origin != "" && origin != e.selfOrigin(r) && !matchesAny(origin, grant.Origins) {
			err = forbidden("origin_not_allowed", "This page is not allowed to show the embed.")
		}
		var no Refusal
		if errors.As(err, &no) {
			e.limiter.Allow(rejected, perRejected)
			refuse(w, no.Status, no.Code, no.Reason)
			return
		}
		if err != nil {
			web.ServerError(w, r, err)
			return
		}
		if !e.limiter.Allow("token|"+grant.TokenID, perToken) || !e.limiter.Allow("key|"+grant.Key.ID, perKey) {
			refuse(w, http.StatusTooManyRequests, "rate_limited", "Too many requests. Slow down and retry in a minute.")
			return
		}
		if err := e.store.touch(r.Context(), grant.Key); err != nil {
			web.ServerError(w, r, err)
			return
		}
		out, err := h(r.WithContext(clickhouse.WithLimits(r.Context(), queryLimits)), grant)
		switch {
		case errors.As(err, &no):
			refuse(w, no.Status, no.Code, no.Reason)
		case err != nil && clickhouse.IsLimit(err):
			refuse(w, http.StatusServiceUnavailable, "query_limit_exceeded", "This embed query exceeded its resource limit. Try a shorter period or fewer sites.")
		case err != nil:
			web.ServerError(w, r, err)
		default:
			web.WriteJSON(w, http.StatusOK, map[string]any{"data": out})
		}
	})
}

type choice struct {
	site, period, by string
	filters          map[string]string
	limit            int
}

func bad(format string, args ...any) error {
	return Refusal{http.StatusBadRequest, "invalid_parameter", fmt.Sprintf(format, args...)}
}

// choose reads what the viewer picked. Anything outside the grant is refused, never ignored.
func choose(v url.Values, g Grant, allowed ...string) (choice, error) {
	c := choice{limit: 10, by: "channel", filters: map[string]string{}}
	for name, values := range v {
		value := values[0]
		base, dimension, isFilter := strings.Cut(strings.TrimSuffix(name, "]"), "[")
		if !slices.Contains(allowed, base) || len(values) > 1 || isFilter != (base == "filters") {
			return c, bad("Unknown parameter [%s].", name)
		}
		switch base {
		case "site":
			if _, ok := g.site(value); !ok {
				return c, bad("The site is not part of this embed.")
			}
			c.site = value
		case "period":
			if !slices.Contains(g.Periods, value) {
				return c, bad("The period is not allowed. Use one of: %s.", strings.Join(g.Periods, ", "))
			}
			c.period = value
		case "filters":
			if !slices.Contains(g.Adjustable, dimension) {
				return c, bad("Filtering on [%s] is not allowed in this embed.", dimension)
			}
			if value == "" || utf8.RuneCountInString(value) > 500 {
				return c, bad("Filter values must be non-empty strings of at most 500 characters.")
			}
			c.filters[dimension] = value
		case "limit":
			n, err := strconv.Atoi(value)
			if err != nil || n < 1 || n > 50 {
				return c, bad("limit must be between 1 and 50.")
			}
			c.limit = n
		case "by":
			if value != "channel" && value != "referrer" {
				return c, bad("by must be channel or referrer.")
			}
			c.by = value
		}
	}
	return c, nil
}

func (e *Endpoints) query(r *http.Request, g Grant, c choice) (reporting.Query, error) {
	ids, zone := g.siteIDs(), g.Zone
	if c.site != "" {
		ids = []string{c.site}
	}
	if zone == nil && len(ids) == 1 {
		s, _ := g.site(ids[0])
		zone = s.Zone()
	}
	if zone == nil {
		var err error
		if zone, err = e.zone(r.Context()); err != nil {
			return reporting.Query{}, err
		}
	}
	// Locked filters come last, so a viewer's filter can never replace them.
	all := c.filters
	for d, v := range g.Locked {
		all[d] = v
	}
	var filters []reporting.Filter
	for d, v := range all {
		filters = append(filters, reporting.Filter{Dimension: d, Value: v})
	}
	period := c.period
	if period == "" {
		period = g.DefaultPeriod
	}
	return reporting.NewQuery(ids, period, zone, filters, "", "", time.Now())
}

func need(g Grant, widget string) error {
	if !slices.Contains(g.Widgets, widget) {
		return forbidden("widget_not_allowed", "This token does not allow the %s widget.", widget)
	}
	return nil
}

func (e *Endpoints) prepare(r *http.Request, g Grant, widget string, allowed ...string) (choice, reporting.Query, error) {
	if err := need(g, widget); err != nil {
		return choice{}, reporting.Query{}, err
	}
	c, err := choose(r.URL.Query(), g, allowed...)
	if err != nil {
		return c, reporting.Query{}, err
	}
	q, err := e.query(r, g, c)
	return c, q, err
}

type object = map[string]any

func rangeOf(q reporting.Query) object {
	return object{"period": q.Period, "from": q.FromDate(), "to": q.ToDate(), "timezone": q.Zone.String()}
}

func (e *Endpoints) meta(r *http.Request, g Grant) (any, error) {
	if _, err := choose(r.URL.Query(), g); err != nil {
		return nil, err
	}
	list, locked := []object{}, []string{}
	for _, s := range g.Sites {
		list = append(list, object{"id": s.ID, "name": s.Name, "domain": s.Domain})
	}
	for d := range g.Locked {
		locked = append(locked, d)
	}
	slices.Sort(locked)
	return object{"key_id": g.Key.PublicID, "sites": list, "widgets": g.Widgets, "period": object{"default": g.DefaultPeriod, "allowed": g.Periods},
		"filters": object{"adjustable": g.Adjustable, "locked": locked}, "origins": g.Origins, "theme": g.Theme, "expires_at": g.ExpiresAt}, nil
}

func (e *Endpoints) summary(r *http.Request, g Grant) (any, error) {
	_, q, err := e.prepare(r, g, "kpi", "site", "period", "filters")
	if err != nil {
		return nil, err
	}
	now, e1 := e.analytics.Summary(r.Context(), q)
	before, e2 := e.analytics.Summary(r.Context(), q.Previous())
	return object{"range": rangeOf(q), "current": now, "previous": before}, errors.Join(e1, e2)
}

func (e *Endpoints) trend(r *http.Request, g Grant) (any, error) {
	_, q, err := e.prepare(r, g, "trend", "site", "period", "filters")
	if err != nil {
		return nil, err
	}
	points, err := e.analytics.Timeseries(r.Context(), q, q.Interval())
	return object{"range": rangeOf(q), "interval": q.Interval(), "points": points[:min(400, len(points))]}, err
}

func (e *Endpoints) topPages(r *http.Request, g Grant) (any, error) {
	c, q, err := e.prepare(r, g, "top_pages", "site", "period", "filters", "limit")
	if err != nil {
		return nil, err
	}
	rows, err := e.analytics.Breakdown(r.Context(), q, "page", c.limit)
	return object{"range": rangeOf(q), "dimension": "page", "rows": rows}, err
}

func (e *Endpoints) topSources(r *http.Request, g Grant) (any, error) {
	c, q, err := e.prepare(r, g, "top_sources", "site", "period", "filters", "limit", "by")
	if err != nil {
		return nil, err
	}
	rows, err := e.analytics.Breakdown(r.Context(), q, c.by, c.limit)
	return object{"range": rangeOf(q), "dimension": c.by, "rows": rows}, err
}

func (e *Endpoints) realtime(r *http.Request, g Grant) (any, error) {
	if err := need(g, "realtime"); err != nil {
		return nil, err
	}
	c, err := choose(r.URL.Query(), g, "site")
	if err != nil {
		return nil, err
	}
	ids := g.siteIDs()
	if c.site != "" {
		ids = []string{c.site}
	}
	var locked []reporting.Filter
	for d, v := range g.Locked {
		locked = append(locked, reporting.Filter{Dimension: d, Value: v})
	}
	total, err := e.analytics.RealtimeFiltered(r.Context(), ids, locked)
	return object{"window": "last 5 minutes", "visitors": total}, err
}

type mintRequest struct {
	KeyID string  `json:"key_id"`
	TTL   int     `json:"ttl"`
	Sub   *string `json:"sub"`
	Scope
}

// mint signs a token for servers without a JWT library. The result is verified before it is
// returned, so the same limits apply as when it is used.
func (e *Endpoints) mint(w http.ResponseWriter, r *http.Request, key identity.APIKey) {
	if r.Header.Get("Origin") != "" {
		refuse(w, http.StatusBadRequest, "browser_not_allowed", "Mint embed tokens on your server. This endpoint does not accept browser requests.")
		return
	}
	raw, err := io.ReadAll(http.MaxBytesReader(w, r.Body, 1<<16))
	var m mintRequest
	if err != nil || strict(raw, &m) != nil {
		refuse(w, http.StatusUnprocessableEntity, "invalid_parameter", "The request could not be read.")
		return
	}
	k, err := e.store.ByPublicID(r.Context(), m.KeyID)
	if errors.Is(err, database.ErrNotFound) {
		refuse(w, http.StatusNotFound, "key_not_found", "Embed key not found.")
		return
	}
	if err != nil {
		web.ServerError(w, r, err)
		return
	}
	if m.Sites == nil {
		active, err := e.sites.Active(r.Context())
		if err != nil {
			web.ServerError(w, r, err)
			return
		}
		for _, s := range active {
			if key.Covers(s.ID) && (k.SiteIDs == nil || slices.Contains(k.SiteIDs, s.ID)) {
				m.Sites = append(m.Sites, s.ID)
			}
		}
	}
	// An API key never mints access to sites it cannot read itself.
	if slices.ContainsFunc(m.Sites, func(id string) bool { return !key.Covers(id) }) {
		refuse(w, http.StatusForbidden, "site_not_allowed", "The API key cannot read one of these sites.")
		return
	}
	if m.Widgets == nil {
		m.Widgets = k.Widgets
	}
	if m.Origins == nil {
		m.Origins = k.Origins
	}
	if m.TTL == 0 {
		m.TTL = min(defaultTTL, k.MaxTTL)
	}
	if m.TTL < 30 || m.TTL > min(k.MaxTTL, hardTTL) {
		refuse(w, http.StatusUnprocessableEntity, "token_lifetime_too_long", fmt.Sprintf("ttl must be between 30 and %d seconds for this embed key.", min(k.MaxTTL, hardTTL)))
		return
	}
	scope, err := json.Marshal(m.Scope)
	if err != nil {
		web.ServerError(w, r, err)
		return
	}
	now := time.Now().Unix()
	exp := now + int64(m.TTL)
	c := claims{Iss: k.PublicID, Aud: audience, Sub: m.Sub, Iat: &now, Exp: &exp, Jti: uuid.NewString(), Ryvr: scope}
	token, err := encode(k, c)
	if err != nil {
		web.ServerError(w, r, err)
		return
	}
	var no Refusal
	if _, err := e.tokens.Verify(r.Context(), token, k.PublicID); errors.As(err, &no) {
		if no.Status != http.StatusForbidden {
			no.Status = http.StatusUnprocessableEntity
		}
		refuse(w, no.Status, no.Code, no.Reason)
		return
	} else if err != nil {
		web.ServerError(w, r, err)
		return
	}
	w.Header().Set("Cache-Control", "no-store")
	web.WriteJSON(w, http.StatusOK, object{"token": token, "key_id": k.PublicID, "jti": c.Jti, "expires_at": time.Unix(exp, 0).UTC().Format(time.RFC3339)})
}

// revoke refuses one token until it would have expired anyway.
func (e *Endpoints) revoke(w http.ResponseWriter, r *http.Request, _ identity.APIKey) {
	jti := r.PathValue("jti")
	if !tokenID.MatchString(jti) {
		refuse(w, http.StatusBadRequest, "invalid_parameter", "That is not a token id.")
		return
	}
	if err := e.store.revoke(r.Context(), jti, time.Now().Add((hardTTL+2*clockSkew)*time.Second)); err != nil {
		web.ServerError(w, r, err)
		return
	}
	web.WriteJSON(w, http.StatusOK, object{"revoked": true, "jti": jti})
}
