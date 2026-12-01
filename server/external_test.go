package server

import (
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/hex"
	"net/http"
	"strings"
	"testing"

	"github.com/RyvrAnalytics/ryvr/domains/identity"
	"github.com/RyvrAnalytics/ryvr/platform/config"
)

func TestAnotherServerCollects(t *testing.T) {
	a := newAppWith(t, func(c *config.Config) {
		c.TrackerURL, c.Collector, c.IngestPepper = "https://in.example.net", false, "pepper"
		c.ClickHouse.URL = "http://127.0.0.1:1"
	})
	ctx := context.Background()
	b := a.member("ada@example.com", identity.Owner)
	site, _ := a.s.Sites.Add(ctx, "Site", "example.com", "UTC")
	if p := b.visit("GET", "/sites/"+site.ID+"/settings", nil); p.Props["scriptUrl"] != "https://in.example.net/r.js" {
		t.Error(p.Props["scriptUrl"])
	}
	key, _ := a.s.Ingestion.AddSecretKey(ctx, site.ID, "")
	for _, path := range []string{"/e", "/v1/e", "/v1/batch"} {
		if code, _ := a.call("POST", path, key, []any{}, nil); code != http.StatusNotFound {
			t.Errorf("%s: %d", path, code)
		}
	}
	h := hmac.New(sha256.New, []byte("pepper"))
	h.Write([]byte(key))
	var stored string
	if err := a.s.DB.Row(ctx, "SELECT token_hash FROM secret_keys").Scan(&stored); err != nil || stored != hex.EncodeToString(h.Sum(nil)) {
		t.Errorf("stored as %s %v", stored, err)
	}

	// The same key works where collecting is on.
	on := newAppWith(t, func(c *config.Config) { c.IngestPepper = "pepper" })
	site, _ = on.s.Sites.Add(ctx, "Site", "example.com", "UTC")
	key, _ = on.s.Ingestion.AddSecretKey(ctx, site.ID, "")
	code, body := on.call("POST", "/v1/batch", key, []any{map[string]any{"name": "Paid", "url": "https://example.com/", "user_agent": chrome, "ip": "203.0.113.9"}}, nil)
	if code != 202 || !strings.Contains(body, `"accepted":1`) {
		t.Errorf("%d %s", code, body)
	}
}
