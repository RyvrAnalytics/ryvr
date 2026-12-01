package server

import (
	"net/http/httptest"
	"path/filepath"
	"strings"
	"testing"

	"github.com/RyvrAnalytics/ryvr/platform/config"
)

func TestRoutes(t *testing.T) {
	cfg := config.FromEnv()
	cfg.DataFile = filepath.Join(t.TempDir(), "ryvr.db")
	cfg.ClickHouseURL = "http://127.0.0.1:1"
	s, err := New(cfg)
	if err != nil {
		t.Fatal(err)
	}
	defer s.Close()
	for _, c := range []struct {
		method, path, body string
		code               int
	}{
		{"GET", "/r.js", "", 200}, {"OPTIONS", "/e", "", 204}, {"POST", "/e", "{}", 400},
		{"GET", "/e", "", 405}, {"GET", "/health", "", 503}, {"GET", "/nope", "", 404},
	} {
		w := httptest.NewRecorder()
		s.ServeHTTP(w, httptest.NewRequest(c.method, c.path, strings.NewReader(c.body)))
		if w.Code != c.code {
			t.Errorf("%s %s: got %d want %d", c.method, c.path, w.Code, c.code)
		}
	}
}
