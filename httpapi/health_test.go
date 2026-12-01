package httpapi

import (
	"context"
	"errors"
	"net/http/httptest"
	"strings"
	"testing"
)

func TestHealth(t *testing.T) {
	up := func(context.Context) error { return nil }
	down := func(context.Context) error { return errors.New("down") }
	cases := []struct {
		name, remote, auth, forwarded string
		probe                         Probe
		code                          int
		status                        string
		details                       bool
	}{
		{"public ok", "203.0.113.5:1", "", "", up, 200, "ok", false},
		{"public down hides checks", "203.0.113.5:1", "", "", down, 503, "error", false},
		{"loopback down", "127.0.0.1:1", "", "", down, 503, "degraded", true},
		{"proxied loopback is public", "127.0.0.1:1", "", "203.0.113.5", up, 200, "ok", false},
		{"token", "203.0.113.5:1", "Bearer secret", "", up, 200, "ok", true},
		{"wrong token", "203.0.113.5:1", "Bearer nope", "", up, 200, "ok", false},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			r := httptest.NewRequest("GET", "/health", nil)
			r.RemoteAddr = c.remote
			if c.auth != "" {
				r.Header.Set("Authorization", c.auth)
			}
			if c.forwarded != "" {
				r.Header.Set("X-Forwarded-For", c.forwarded)
			}
			w := httptest.NewRecorder()
			Health("secret", map[string]Probe{"clickhouse": c.probe})(w, r)
			body := w.Body.String()
			if w.Code != c.code || !strings.Contains(body, `"status":"`+c.status+`"`) || strings.Contains(body, "checks") != c.details {
				t.Fatalf("%d %s", w.Code, body)
			}
		})
	}
	t.Run("empty token never matches", func(t *testing.T) {
		r := httptest.NewRequest("GET", "/health", nil)
		r.RemoteAddr = "203.0.113.5:1"
		r.Header.Set("Authorization", "Bearer ")
		if canViewDetails(r, "") {
			t.Fatal("empty token accepted")
		}
	})
}
