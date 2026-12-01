package web

import (
	"encoding/json"
	"log/slog"
	"net/http"
)

// Router is where domains register what they serve.
type Router interface {
	// Page serves a dashboard page or form, with a session.
	Page(pattern string, h Handler)
	// Handle serves anything else, such as an API, without a session.
	Handle(pattern string, h http.Handler)
}

func WriteJSON(w http.ResponseWriter, code int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(code)
	if err := json.NewEncoder(w).Encode(v); err != nil {
		slog.Debug("response not sent", "error", err)
	}
}

// ServerError logs the cause and tells the caller nothing about it.
func ServerError(w http.ResponseWriter, r *http.Request, err error) {
	slog.Error("request failed", "method", r.Method, "path", r.URL.Path, "error", err)
	WriteJSON(w, http.StatusInternalServerError, map[string]string{"message": "Something went wrong."})
}

// SetStatus shows a sentence on the next sign-in page.
func (s *Session) SetStatus(v string) { s.SetValue("status", v) }

// TakeStatus returns the sentence once, or nil.
func (s *Session) TakeStatus() any {
	v := s.Value("status")
	if v == "" {
		return nil
	}
	s.SetValue("status", "")
	return v
}
