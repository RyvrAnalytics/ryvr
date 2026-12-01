package ingestion

import (
	_ "embed"
	"net/http"

	"github.com/RyvrAnalytics/ryvr/platform/web"
)

//go:embed r.js
var tracker []byte

// Routes serves the tracker and what it and other servers send to.
func (c *Collector) Routes(r web.Router) {
	if !c.opt.Off {
		r.Handle("POST /e", c)
		r.Handle("OPTIONS /e", c)
		r.Handle("POST /v1/batch", http.HandlerFunc(c.Batch))
	}
	r.Handle("GET /r.js", http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		h := w.Header()
		h.Set("Content-Type", "text/javascript; charset=utf-8")
		h.Set("Cache-Control", "public, max-age=3600")
		h.Set("Access-Control-Allow-Origin", "*")
		h.Set("Cross-Origin-Resource-Policy", "cross-origin")
		h.Set("X-Content-Type-Options", "nosniff")
		_, _ = w.Write(tracker)
	}))
}
