// Package health reports whether RYVR and its stores work.
package health

import (
	"context"
	"crypto/subtle"
	"encoding/json"
	"net"
	"net/http"
	"strings"
	"time"
)

type Probe func(context.Context) error

// Handler answers GET /health. Anyone gets ok or error; the individual checks are
// shown to loopback callers and to holders of the health token.
func Handler(token string, probes map[string]Probe) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		ctx, cancel := context.WithTimeout(r.Context(), 3*time.Second)
		defer cancel()

		ok, checks := true, map[string]bool{}
		for name, probe := range probes {
			checks[name] = probe(ctx) == nil
			ok = ok && checks[name]
		}

		details := canViewDetails(r, token)
		body := map[string]any{"status": "ok"}
		if !ok {
			body["status"] = "error"
			if details {
				body["status"] = "degraded"
			}
		}
		if details {
			body["checks"] = checks
		}

		w.Header().Set("Content-Type", "application/json")
		w.Header().Set("Cache-Control", "no-store")
		if !ok {
			w.WriteHeader(http.StatusServiceUnavailable)
		}
		_ = json.NewEncoder(w).Encode(body)
	}
}

func canViewDetails(r *http.Request, token string) bool {
	// A reverse proxy on the same machine makes every visitor look like loopback,
	// so a forwarded request never counts as local.
	if r.Header.Get("X-Forwarded-For") == "" && r.Header.Get("Forwarded") == "" {
		if host, _, err := net.SplitHostPort(r.RemoteAddr); err == nil {
			if ip := net.ParseIP(host); ip != nil && ip.IsLoopback() {
				return true
			}
		}
	}
	given, found := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
	return found && token != "" && subtle.ConstantTimeCompare([]byte(given), []byte(token)) == 1
}
