package embedding

import (
	"context"
	"encoding/json"
	"errors"
	"math"
	"path/filepath"
	"testing"
	"time"

	"github.com/RyvrAnalytics/ryvr/domains/sites"
	"github.com/RyvrAnalytics/ryvr/platform/database"
)

func TestTokenTimes(t *testing.T) {
	db, err := database.Open(filepath.Join(t.TempDir(), "ryvr.db"), sites.Schema, Schema)
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	ctx := context.Background()
	store, st := NewStore(db), sites.NewStore(db)
	site, _ := st.Add(ctx, "Site", "example.com", "UTC")
	key, err := store.Add(ctx, Key{Name: "k", Origins: []string{"https://app.example"}, Widgets: Widgets, MaxTTL: 300})
	if err != nil {
		t.Fatal(err)
	}
	tokens := NewTokens(store, st)
	scope, _ := json.Marshal(Scope{Sites: []string{site.ID}, Widgets: []string{"kpi"}, Origins: []string{"https://app.example"}})
	now := time.Now().Unix()
	for _, c := range []struct {
		name     string
		iat, exp int64
		code     string
	}{
		{"fine", now, now + 300, ""},
		{"too long", now, now + 301, "token_lifetime_too_long"},
		{"expired", now - 400, now - 100, "token_expired"},
		{"future", now + 120, now + 200, "token_not_yet_valid"},
		{"backwards", now, now - 1, "invalid_claims"},
		{"overflow", math.MinInt64, 4102444800, "token_expired"},
		{"overflow at the top", now, math.MaxInt64, "token_lifetime_too_long"},
	} {
		token, err := encode(key, claims{Iss: key.PublicID, Aud: audience, Iat: &c.iat, Exp: &c.exp, Jti: "abcdefgh", Ryvr: scope})
		if err != nil {
			t.Fatal(err)
		}
		_, err = tokens.Verify(ctx, token, key.PublicID)
		var no Refusal
		errors.As(err, &no)
		if no.Code != c.code || c.code == "" && err != nil {
			t.Errorf("%s: %q, want %q (%v)", c.name, no.Code, c.code, err)
		}
	}
}

func TestOrigins(t *testing.T) {
	for in, want := range map[string]string{
		"https://App.Example.com/": "https://app.example.com", "https://*.example.com": "https://*.example.com", "http://localhost:3000": "http://localhost:3000",
		"http://example.com": "", "*": "", "https://*": "", "https://*.com": "", "https://example.com/path": "", "https://example.com:99999": "", "javascript:alert(1)": "",
	} {
		if got := NormalizeOrigin(in); got != want {
			t.Errorf("%s: %q", in, got)
		}
	}
	for _, c := range []struct {
		origin, pattern string
		want            bool
	}{
		{"https://a.example.com", "https://*.example.com", true}, {"https://a.b.example.com", "https://*.example.com", true},
		{"https://example.com", "https://*.example.com", false}, {"https://evilexample.com", "https://*.example.com", false},
		{"https://x@a.example.com", "https://*.example.com", false}, {"http://a.example.com", "https://*.example.com", false},
	} {
		if got := matchesOrigin(c.origin, c.pattern); got != c.want {
			t.Errorf("%+v", c)
		}
	}
	if coversOrigin([]string{"https://*.a.example.com"}, "https://*.example.com") || !coversOrigin([]string{"https://*.example.com"}, "https://*.a.example.com") {
		t.Error("wildcards widen")
	}
}
