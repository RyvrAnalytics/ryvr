package ingestion

import (
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"net/netip"
	"net/url"
	"strings"
	"time"

	"github.com/RyvrAnalytics/ryvr/platform/database"
	"github.com/RyvrAnalytics/ryvr/platform/web"
	"github.com/google/uuid"
)

const (
	maxBatch   = 500
	batchLimit = 120
)

type batchEvent struct {
	Name      string         `json:"name"`
	URL       string         `json:"url"`
	Referrer  string         `json:"referrer"`
	Props     map[string]any `json:"props"`
	Revenue   *float64       `json:"revenue"`
	Currency  string         `json:"currency"`
	EventID   string         `json:"event_id"`
	IP        string         `json:"ip"`
	UserAgent string         `json:"user_agent"`
	TS        any            `json:"ts"`
}

// Batch answers POST /v1/batch: events a server sends with a secret key.
func (c *Collector) Batch(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Cache-Control", "no-store")
	fail := func(code int, message string) { web.WriteJSON(w, code, map[string]string{"message": message}) }
	token, _ := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
	id, err := c.store.siteForSecret(r.Context(), token)
	if err != nil {
		web.ServerError(w, r, err)
		return
	}
	site, err := c.sites.Find(r.Context(), id)
	if errors.Is(err, database.ErrNotFound) {
		w.Header().Set("WWW-Authenticate", `Bearer realm="ryvr"`)
		fail(http.StatusUnauthorized, "A valid secret ingest key is required.")
		return
	}
	if err != nil {
		web.ServerError(w, r, err)
		return
	}
	if !c.limiter.Allow("batch|"+site.ID, batchLimit) {
		w.Header().Set("Retry-After", "60")
		fail(http.StatusTooManyRequests, "Too many requests.")
		return
	}
	raw, err := io.ReadAll(http.MaxBytesReader(w, r.Body, maxBatch*maxBody))
	if err != nil {
		fail(http.StatusRequestEntityTooLarge, "Batch is too large.")
		return
	}
	var events []json.RawMessage
	if json.Unmarshal(raw, &events) != nil || len(events) > maxBatch {
		fail(http.StatusUnprocessableEntity, "Send a JSON array of up to 500 events.")
		return
	}

	accepted := 0
	for _, item := range events {
		var e batchEvent
		if json.Unmarshal(item, &e) != nil || !e.valid() {
			continue
		}
		at, ok := c.eventTime(e.TS)
		if !ok {
			continue
		}
		h := hit{site: site, at: at, ip: e.IP, userAgent: e.UserAgent, eventID: uuid.Must(uuid.NewV7()).String(),
			payload: map[string]any{"n": e.Name, "u": e.URL, "r": e.Referrer, "p": e.Props, "cur": e.Currency}}
		if h.ip == "" {
			h.ip = web.ClientIP(r, c.opt.ClientIPHeader)
		}
		if h.userAgent == "" {
			h.userAgent = r.UserAgent()
		}
		if e.Revenue != nil {
			h.payload["$"] = *e.Revenue
		}
		if e.EventID != "" {
			// A repeated id is counted once, even after the secret key was rotated.
			// The stored form is always the plain one: the event store reads no other.
			if id, err := uuid.Parse(e.EventID); err == nil {
				h.eventID = id.String()
			} else {
				h.eventID = uuid.NewSHA1(uuid.NameSpaceURL, []byte(site.ID+":"+e.EventID)).String()
			}
			fresh, err := c.store.claimEvent(r.Context(), site.ID, e.EventID, c.now().Add(24*time.Hour))
			if err != nil {
				web.ServerError(w, r, err)
				return
			}
			if !fresh {
				continue
			}
		}
		err := c.record(r.Context(), h)
		if err == nil {
			accepted++
			continue
		}
		if e.EventID != "" {
			// Only accepted events use up their id.
			if err := c.store.releaseEvent(r.Context(), site.ID, e.EventID); err != nil {
				web.ServerError(w, r, err)
				return
			}
		}
		if !errors.Is(err, errDropped) && !errors.Is(err, errInvalid) {
			web.ServerError(w, r, err)
			return
		}
	}
	web.WriteJSON(w, http.StatusAccepted, map[string]int{"accepted": accepted, "rejected": len(events) - accepted})
}

func (e batchEvent) valid() bool {
	u, err := url.Parse(e.URL)
	if err != nil || u.Scheme != "http" && u.Scheme != "https" || u.Host == "" || len(e.URL) > maxURL {
		return false
	}
	if e.IP != "" {
		if _, err := netip.ParseAddr(e.IP); err != nil {
			return false
		}
	}
	if e.Revenue != nil && (*e.Revenue < 0 || *e.Revenue > 1e12) {
		return false
	}
	if e.Currency != "" && !currencyCode.MatchString(strings.ToUpper(e.Currency)) {
		return false
	}
	return e.Name != "" && len([]rune(e.Name)) <= maxEventName && len(e.Referrer) <= maxURL && len(e.EventID) <= 255 && len(e.UserAgent) <= 512
}

// eventTime accepts seconds or RFC 3339, up to three days ago and five minutes ahead.
func (c *Collector) eventTime(v any) (time.Time, bool) {
	now := c.now().UTC()
	at := now
	switch t := v.(type) {
	case nil:
	case float64:
		at = time.UnixMilli(int64(t * 1000)).UTC()
	case string:
		parsed, err := time.Parse(time.RFC3339, t)
		if err != nil {
			return at, false
		}
		at = parsed.UTC()
	default:
		return at, false
	}
	if earliest := now.Add(-72 * time.Hour); at.Before(earliest) {
		at = earliest
	}
	if latest := now.Add(5 * time.Minute); at.After(latest) {
		at = latest
	}
	return at, true
}
