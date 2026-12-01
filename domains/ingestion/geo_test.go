package ingestion

import (
	"context"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestGeoFallsBackToLastMonth(t *testing.T) {
	var asked []string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		asked = append(asked, r.URL.Path)
		if strings.Contains(r.URL.Path, "2026-01") {
			w.WriteHeader(http.StatusNotFound)
			return
		}
		_, _ = w.Write([]byte("not a database"))
	}))
	defer srv.Close()
	defer func(old string) { geoSource = old }(geoSource)
	geoSource = srv.URL + "/%s"
	path := filepath.Join(t.TempDir(), "city.mmdb")
	if err := os.WriteFile(path, []byte("the working file"), 0o600); err != nil {
		t.Fatal(err)
	}
	if err := NewGeo(path).Update(context.Background(), time.Date(2026, 1, 31, 12, 0, 0, 0, time.UTC)); err == nil {
		t.Error("a broken download was accepted")
	}
	if strings.Join(asked, " ") != "/2026-01 /2025-12" {
		t.Errorf("asked for %v", asked)
	}
	if raw, _ := os.ReadFile(path); string(raw) != "the working file" {
		t.Error("a broken download replaced the working file")
	}
	if p := (&Geo{}).Locate("203.0.113.9"); p != (Place{}) {
		t.Errorf("%+v", p)
	}
}
