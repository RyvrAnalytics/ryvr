package reporting

import (
	"errors"
	"net/http"
	"net/url"
	"strconv"
	"strings"

	"github.com/RyvrAnalytics/ryvr/domains/identity"
	"github.com/RyvrAnalytics/ryvr/platform/web"
)

const apiLimit = 120

// API is the read-only REST API.
type API struct {
	reports *Reports
	gate    *identity.Gate
	limiter *web.Limiter
}

func NewAPI(r *Reports, gate *identity.Gate, limiter *web.Limiter) *API {
	return &API{r, gate, limiter}
}

func (a *API) Routes(r web.Router) {
	get := func(path string, h func(*http.Request, identity.APIKey) (any, error)) {
		r.Handle("GET /api/v1/"+path, a.gate.WithKey(identity.ScopeRead, a.limiter, apiLimit, func(w http.ResponseWriter, req *http.Request, key identity.APIKey) {
			data, err := h(req, key)
			var problem Problem
			switch {
			case errors.As(err, &problem) && problem.Missing:
				web.WriteJSON(w, http.StatusNotFound, Object{"message": problem.Message})
			case errors.As(err, &problem):
				web.WriteJSON(w, http.StatusUnprocessableEntity, Object{"message": problem.Message})
			case err != nil:
				web.ServerError(w, req, err)
			default:
				w.Header().Set("Cache-Control", "private, no-store")
				web.WriteJSON(w, http.StatusOK, Object{"data": data})
			}
		}))
	}
	get("sites", func(r *http.Request, k identity.APIKey) (any, error) { return a.reports.Sites(r.Context(), k) })
	get("sites/compare", func(r *http.Request, k identity.APIKey) (any, error) {
		return a.reports.Compare(r.Context(), k, readParams(r.URL.Query()))
	})
	get("realtime", func(r *http.Request, k identity.APIKey) (any, error) { return a.reports.Realtime(r.Context(), k) })
	get("changes", func(r *http.Request, k identity.APIKey) (any, error) {
		return a.reports.Changes(r.Context(), k, r.URL.Query().Get("site"), readParams(r.URL.Query()))
	})
	get("sites/{site}/overview", func(r *http.Request, k identity.APIKey) (any, error) {
		return a.reports.Overview(r.Context(), k, r.PathValue("site"), readParams(r.URL.Query()))
	})
	get("sites/{site}/trend", func(r *http.Request, k identity.APIKey) (any, error) {
		return a.reports.Trend(r.Context(), k, r.PathValue("site"), readParams(r.URL.Query()))
	})
	get("sites/{site}/top/{dimension}", func(r *http.Request, k identity.APIKey) (any, error) {
		return a.reports.Top(r.Context(), k, r.PathValue("site"), r.PathValue("dimension"), readParams(r.URL.Query()))
	})
	get("sites/{site}/goals", func(r *http.Request, k identity.APIKey) (any, error) {
		return a.reports.Goals(r.Context(), k, r.PathValue("site"), readParams(r.URL.Query()))
	})
}

func readParams(v url.Values) Params {
	limit, _ := strconv.Atoi(v.Get("limit"))
	p := Params{Period: v.Get("period"), From: v.Get("from"), To: v.Get("to"), Interval: v.Get("interval"), Limit: limit, Filters: map[string]string{}}
	for key, values := range v {
		if name, ok := strings.CutPrefix(key, "filters["); ok && strings.HasSuffix(name, "]") {
			p.Filters[strings.TrimSuffix(name, "]")] = values[0]
		}
		if key == "sites[]" || key == "sites" {
			p.Sites = append(p.Sites, values...)
		}
	}
	return p
}
