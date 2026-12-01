package embedding

import (
	"bytes"
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"regexp"
	"slices"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/RyvrAnalytics/ryvr/domains/reporting"
	"github.com/RyvrAnalytics/ryvr/domains/sites"
	"github.com/RyvrAnalytics/ryvr/platform/database"
	"github.com/google/uuid"
)

const (
	audience   = "ryvr:embed"
	hardTTL    = 3600
	defaultTTL = 600
	clockSkew  = 60
	maxToken   = 4096
	maxSites   = 50
	maxOrigins = 20
)

var (
	Widgets    = []string{"kpi", "trend", "top_pages", "top_sources", "realtime"}
	TTLChoices = []int{300, 600, 900, 1800, 3600}
	periods    = []string{"today", "yesterday", "24h", "7d", "30d", "month", "last_month", "90d", "12mo", "year"}
	themes     = []string{"auto", "light", "dark"}
	tokenID    = regexp.MustCompile(`^[A-Za-z0-9._:-]{8,128}$`)
	// City is left out on purpose: embeds show country and region at most.
	dimensions = slices.DeleteFunc(slices.Clone(reporting.DimensionNames), func(d string) bool { return d == "city" })
)

// Refusal says why a token or a request is not accepted.
type Refusal struct {
	Status       int
	Code, Reason string
}

func (r Refusal) Error() string { return r.Reason }

func unauthorized(code, format string, args ...any) error {
	return Refusal{http.StatusUnauthorized, code, fmt.Sprintf(format, args...)}
}

func forbidden(code, format string, args ...any) error {
	return Refusal{http.StatusForbidden, code, fmt.Sprintf(format, args...)}
}

func invalid(format string, args ...any) error {
	return unauthorized("invalid_claims", format, args...)
}

type header struct {
	Alg string `json:"alg"`
	Typ string `json:"typ"`
	Kid string `json:"kid"`
}

type claims struct {
	Iss  string          `json:"iss"`
	Aud  string          `json:"aud"`
	Sub  *string         `json:"sub,omitempty"`
	Iat  *int64          `json:"iat"`
	Exp  *int64          `json:"exp"`
	Nbf  *int64          `json:"nbf,omitempty"`
	Jti  string          `json:"jti"`
	Ryvr json.RawMessage `json:"ryvr"`
}

// Scope is what a token may show.
type Scope struct {
	Sites    []string     `json:"sites"`
	Widgets  []string     `json:"widgets"`
	Origins  []string     `json:"origins"`
	Period   *PeriodScope `json:"period,omitempty"`
	Filters  *FilterScope `json:"filters,omitempty"`
	Timezone string       `json:"timezone,omitempty"`
	Theme    string       `json:"theme,omitempty"`
}

type PeriodScope struct {
	Default string   `json:"default,omitempty"`
	Allowed []string `json:"allowed"`
}

type FilterScope struct {
	Locked     map[string]string `json:"locked,omitempty"`
	Adjustable []string          `json:"adjustable,omitempty"`
}

// Grant is a verified token, limited by its key and by the sites that still exist. Embed
// queries take their sites only from here.
type Grant struct {
	Key           Key
	Sites         []sites.Site
	Widgets       []string
	Origins       []string
	DefaultPeriod string
	Periods       []string
	Locked        map[string]string
	Adjustable    []string
	Zone          *time.Location // nil means the site's own
	Theme         string
	TokenID       string
	ExpiresAt     int64
}

func (g Grant) siteIDs() []string {
	out := []string{}
	for _, s := range g.Sites {
		out = append(out, s.ID)
	}
	return out
}

func (g Grant) site(id string) (sites.Site, bool) {
	i := slices.IndexFunc(g.Sites, func(s sites.Site) bool { return s.ID == id })
	if i < 0 {
		return sites.Site{}, false
	}
	return g.Sites[i], true
}

// Tokens signs and verifies compact HS256 tokens. The header must be exactly
// {alg: HS256, typ: JWT, kid}; anything else is refused before a key is loaded.
type Tokens struct {
	store *Store
	sites *sites.Store
	now   func() time.Time
}

func NewTokens(store *Store, s *sites.Store) *Tokens { return &Tokens{store, s, time.Now} }

func sign(secret, input string) []byte {
	h := hmac.New(sha256.New, []byte(secret))
	h.Write([]byte(input))
	return h.Sum(nil)
}

func encode(k Key, c claims) (string, error) {
	head, e1 := json.Marshal(header{"HS256", "JWT", k.PublicID})
	body, e2 := json.Marshal(c)
	input := base64.RawURLEncoding.EncodeToString(head) + "." + base64.RawURLEncoding.EncodeToString(body)
	return input + "." + base64.RawURLEncoding.EncodeToString(sign(k.Secret, input)), errors.Join(e1, e2)
}

// strict decodes JSON and refuses fields that do not exist.
func strict(raw []byte, v any) error {
	d := json.NewDecoder(bytes.NewReader(raw))
	d.DisallowUnknownFields()
	if err := d.Decode(v); err != nil {
		return err
	}
	if d.More() {
		return errors.New("trailing data")
	}
	return nil
}

// Verify checks a token that was sent for the key in the address.
func (t *Tokens) Verify(ctx context.Context, token, expectedKey string) (Grant, error) {
	var g Grant
	if token == "" {
		return g, unauthorized("token_missing", `An embed token is required. Send it as "Authorization: Bearer <token>".`)
	}
	if len(token) > maxToken {
		return g, unauthorized("token_too_large", "The embed token is too large.")
	}
	parts := strings.Split(token, ".")
	if len(parts) != 3 {
		return g, unauthorized("token_malformed", "The embed token is malformed.")
	}
	raw := make([][]byte, 3)
	for i, p := range parts {
		b, err := base64.RawURLEncoding.Strict().DecodeString(p)
		if err != nil || p == "" {
			return g, unauthorized("token_malformed", "The embed token is malformed.")
		}
		raw[i] = b
	}
	var h header
	if strict(raw[0], &h) != nil || h.Alg != "HS256" || h.Typ != "JWT" || !publicID.MatchString(h.Kid) {
		return g, unauthorized("invalid_header", `The embed token header must be exactly {"alg":"HS256","typ":"JWT","kid":"ek_..."}.`)
	}
	if h.Kid != expectedKey {
		return g, unauthorized("key_mismatch", "The embed token was signed with a different key.")
	}
	key, err := t.store.ByPublicID(ctx, h.Kid)
	if errors.Is(err, database.ErrNotFound) {
		return g, unauthorized("key_not_found", "The embed key does not exist or was revoked.")
	}
	if err != nil {
		return g, err
	}
	if !hmac.Equal(sign(key.Secret, parts[0]+"."+parts[1]), raw[2]) {
		return g, unauthorized("signature_invalid", "The embed token signature is not valid.")
	}
	var c claims
	if json.Unmarshal(raw[1], &c) != nil {
		return g, invalid("The embed token payload is not valid.")
	}
	if err := t.checkTimes(ctx, c, key); err != nil {
		return g, err
	}
	var scope Scope
	if len(c.Ryvr) == 0 || strict(c.Ryvr, &scope) != nil {
		return g, invalid(`The "ryvr" claim is required, with only: sites, widgets, origins, period, filters, timezone, theme.`)
	}
	g, err = t.grant(ctx, scope, key)
	g.TokenID, g.ExpiresAt = c.Jti, *c.Exp
	return g, err
}

func (t *Tokens) checkTimes(ctx context.Context, c claims, key Key) error {
	now := t.now().Unix()
	ttl := min(key.MaxTTL, hardTTL)
	switch {
	case c.Iss != key.PublicID:
		return invalid(`The "iss" claim must equal the key id.`)
	case c.Aud != audience:
		return invalid(`The "aud" claim must be %q.`, audience)
	case c.Iat == nil || c.Exp == nil:
		return invalid(`The "iat" and "exp" claims are required (seconds since the epoch).`)
	case *c.Exp <= now-clockSkew:
		return unauthorized("token_expired", "The embed token has expired.")
	case *c.Iat > now+clockSkew:
		return unauthorized("token_not_yet_valid", "The embed token was issued in the future. Check your server clock.")
	case c.Nbf != nil && *c.Nbf > now+clockSkew:
		return unauthorized("token_not_yet_valid", "The embed token is not valid yet.")
	case *c.Iat < now-hardTTL-clockSkew:
		return unauthorized("token_expired", "The embed token was issued too long ago.")
	case *c.Exp <= *c.Iat:
		return invalid(`The "exp" claim must be after "iat".`)
	case *c.Exp-*c.Iat > int64(ttl):
		return unauthorized("token_lifetime_too_long", "The embed token lives longer than this key allows (%d seconds).", ttl)
	case !tokenID.MatchString(c.Jti):
		return invalid(`The "jti" claim is required: a unique id of 8 to 128 characters.`)
	case c.Sub != nil && utf8.RuneCountInString(*c.Sub) > 128:
		return invalid(`The "sub" claim must be a string of at most 128 characters.`)
	}
	gone, err := t.store.revoked(ctx, c.Jti)
	if err != nil {
		return err
	}
	if gone {
		return unauthorized("token_revoked", "This embed token was revoked.")
	}
	return nil
}

func (t *Tokens) grant(ctx context.Context, s Scope, key Key) (Grant, error) {
	g := Grant{Key: key, Theme: "auto", Locked: map[string]string{}, Adjustable: []string{}}

	if len(s.Sites) == 0 || len(s.Sites) > maxSites {
		return g, invalid("ryvr.sites must list between 1 and %d site ids.", maxSites)
	}
	for _, id := range s.Sites {
		if uuid.Validate(id) != nil {
			return g, invalid("ryvr.sites must contain site ids.")
		}
		if key.SiteIDs != nil && !slices.Contains(key.SiteIDs, id) {
			return g, forbidden("site_not_allowed", "The token names a site this embed key may not show.")
		}
	}
	// Archived and deleted sites drop out here; tokens never widen access.
	active, err := t.sites.Active(ctx)
	if err != nil {
		return g, err
	}
	for _, site := range active {
		if slices.Contains(s.Sites, site.ID) {
			g.Sites = append(g.Sites, site)
		}
	}
	if len(g.Sites) == 0 {
		return g, forbidden("no_sites", "None of the sites in this token can be shown.")
	}

	if len(s.Widgets) == 0 {
		return g, invalid("ryvr.widgets must list at least one of: %s.", strings.Join(Widgets, ", "))
	}
	for _, w := range s.Widgets {
		if !slices.Contains(Widgets, w) {
			return g, invalid("Unknown widget [%s].", w)
		}
		if !slices.Contains(key.Widgets, w) {
			return g, forbidden("widget_not_allowed", "This embed key does not allow the %s widget.", w)
		}
	}
	g.Widgets = unique(s.Widgets)

	if len(s.Origins) == 0 || len(s.Origins) > maxOrigins {
		return g, invalid("ryvr.origins must list between 1 and %d origins, such as https://app.example.com.", maxOrigins)
	}
	for _, o := range s.Origins {
		if NormalizeOrigin(o) != o {
			return g, invalid("ryvr.origins must contain origins like https://app.example.com (no paths, no trailing slash).")
		}
		if !coversOrigin(key.Origins, o) {
			return g, forbidden("origin_not_allowed", "The token names an origin this embed key does not allow.")
		}
	}
	g.Origins = unique(s.Origins)

	if err := g.readPeriod(s.Period); err != nil {
		return g, err
	}
	if err := g.readFilters(s.Filters); err != nil {
		return g, err
	}
	if s.Timezone != "" {
		if g.Zone, err = time.LoadLocation(s.Timezone); err != nil || s.Timezone == "Local" {
			return g, invalid("ryvr.timezone must be an IANA timezone such as Europe/London.")
		}
	}
	if s.Theme != "" {
		if !slices.Contains(themes, s.Theme) {
			return g, invalid("ryvr.theme must be one of: %s.", strings.Join(themes, ", "))
		}
		g.Theme = s.Theme
	}
	return g, nil
}

func (g *Grant) readPeriod(p *PeriodScope) error {
	if p == nil {
		g.DefaultPeriod, g.Periods = "30d", []string{"7d", "30d", "90d"}
		return nil
	}
	if len(p.Allowed) == 0 {
		return invalid("ryvr.period.allowed must list at least one period.")
	}
	for _, v := range p.Allowed {
		if !slices.Contains(periods, v) {
			return invalid("Unknown period [%s]. Use: %s.", v, strings.Join(periods, ", "))
		}
	}
	g.Periods, g.DefaultPeriod = unique(p.Allowed), p.Default
	if g.DefaultPeriod == "" {
		g.DefaultPeriod = g.Periods[0]
		if slices.Contains(g.Periods, "30d") {
			g.DefaultPeriod = "30d"
		}
	}
	if !slices.Contains(g.Periods, g.DefaultPeriod) {
		return invalid("ryvr.period.default must be one of ryvr.period.allowed.")
	}
	return nil
}

func (g *Grant) readFilters(f *FilterScope) error {
	if f == nil {
		return nil
	}
	for d, v := range f.Locked {
		if !slices.Contains(dimensions, d) {
			return forbidden("filter_not_allowed", "Embeds cannot filter on [%s].", d)
		}
		if v == "" || utf8.RuneCountInString(v) > 500 {
			return invalid("Locked filter values must be non-empty strings.")
		}
		g.Locked[d] = v
	}
	for _, d := range f.Adjustable {
		if !slices.Contains(dimensions, d) {
			return forbidden("filter_not_allowed", "Embeds cannot filter on [%s].", d)
		}
		if _, locked := g.Locked[d]; locked {
			return invalid("The dimension [%s] cannot be both locked and adjustable.", d)
		}
	}
	if f.Adjustable != nil {
		g.Adjustable = unique(f.Adjustable)
	}
	return nil
}

func unique(v []string) []string {
	out := []string{}
	for _, x := range v {
		if !slices.Contains(out, x) {
			out = append(out, x)
		}
	}
	return out
}
