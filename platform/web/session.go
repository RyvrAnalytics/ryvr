package web

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/url"
	"regexp"
	"strings"
	"time"

	"github.com/RyvrAnalytics/ryvr/platform/database"
)

const (
	cookieName  = "ryvr_session"
	idleTimeout = 12 * time.Hour
	rememberFor = 60 * 24 * time.Hour
	guestFor    = time.Hour
	maxSession  = 32 << 10
)

var bagName = regexp.MustCompile(`^[A-Za-z]{1,64}$`)

// SessionStore keeps sessions on the server; the cookie only holds a random token.
type SessionStore interface {
	LoadLogin(ctx context.Context, token string) (userID int64, data string, expires time.Time, err error)
	// CreateLogin reports database.ErrNotFound when the user's fingerprint is no longer proof:
	// their password changed while they were signing in.
	CreateLogin(ctx context.Context, token string, userID int64, proof, data string, expires time.Time) error
	// UpdateLogin reports database.ErrNotFound for a session that was ended meanwhile.
	UpdateLogin(ctx context.Context, token string, data string, expires time.Time) error
	DeleteLogin(ctx context.Context, token string) error
}

// Session is one browser. It is only stored once it holds something.
type Session struct {
	proof   string
	UserID  int64
	Token   string
	data    sessionData
	expires time.Time
	dirty   bool
	stored  bool
}

type sessionData struct {
	Values   map[string]string            `json:"v,omitempty"`
	Flash    map[string]any               `json:"f,omitempty"`
	Once     map[string]any               `json:"o,omitempty"`
	Errors   map[string]string            `json:"e,omitempty"`
	Bags     map[string]map[string]string `json:"b,omitempty"`
	Remember bool                         `json:"r,omitempty"`
}

func (w *Web) loadSession(c *Ctx) (*Session, error) {
	s := &Session{}
	cookie, err := c.Cookie(cookieName)
	if err != nil || cookie.Value == "" {
		return s, nil
	}
	uid, data, expires, err := w.opt.Sessions.LoadLogin(c.Context(), cookie.Value)
	if errors.Is(err, database.ErrNotFound) {
		return s, nil
	}
	if err != nil {
		return nil, err
	}
	s.UserID, s.Token, s.expires, s.stored = uid, cookie.Value, expires, true
	// Keep an active session alive without writing on every request.
	if left := time.Until(expires); left < s.lifetime()*3/4 {
		s.dirty = true
	}
	return s, json.Unmarshal([]byte(data), &s.data)
}

func (s *Session) lifetime() time.Duration {
	switch {
	case s.data.Remember:
		return rememberFor
	case s.UserID == 0:
		return guestFor
	}
	return idleTimeout
}

// saveSession runs before the response is written, so the cookie can still be set.
func (c *Ctx) saveSession() error {
	s := c.Session
	if !s.dirty || s.Token == "" {
		return nil
	}
	expires := time.Now().Add(s.lifetime())
	data, err := json.Marshal(s.data)
	if err != nil {
		return err
	}
	if len(data) > maxSession {
		// Messages are worth less than a bounded table.
		s.data.Flash, s.data.Once, s.data.Errors, s.data.Bags = nil, nil, nil, nil
		if data, err = json.Marshal(s.data); err != nil {
			return err
		}
	}
	if s.stored {
		// Never bring back a session that was ended while this request was running.
		err = c.web.opt.Sessions.UpdateLogin(c.Context(), s.Token, string(data), expires)
		if errors.Is(err, database.ErrNotFound) {
			c.Session = &Session{}
			return Status{http.StatusUnauthorized, "You were signed out."}
		}
	} else {
		err = c.web.opt.Sessions.CreateLogin(c.Context(), s.Token, s.UserID, s.proof, string(data), expires)
		if errors.Is(err, database.ErrNotFound) {
			c.Session = &Session{}
			return Status{http.StatusUnauthorized, "Your password changed. Sign in again."}
		}
	}
	if err != nil {
		return err
	}
	s.dirty, s.stored, s.expires = false, true, expires
	cookie := &http.Cookie{Name: cookieName, Value: s.Token, Path: "/", HttpOnly: true, Secure: c.Secure(), SameSite: http.SameSiteLaxMode}
	if s.data.Remember {
		cookie.Expires = s.expires
	}
	http.SetCookie(c.W, cookie)
	return nil
}

// SaveSession stores changes before a response that does not render or redirect.
func (c *Ctx) SaveSession() error { return c.saveSession() }

func (s *Session) touch() {
	if s.Token == "" {
		s.Token = database.RandomString(43)
	}
	s.dirty = true
}

func (s *Session) Value(key string) string { return s.data.Values[key] }

func (s *Session) SetValue(key, value string) {
	if s.data.Values == nil {
		s.data.Values = map[string]string{}
	}
	if value == "" {
		delete(s.data.Values, key)
	} else {
		s.data.Values[key] = value
	}
	s.touch()
}

// SignIn starts a new session, so a token from before signing in is worthless. proof is the
// fingerprint of the password that was checked.
func (c *Ctx) SignIn(userID int64, proof string, remember bool) error {
	old := c.Session
	if old.stored {
		if err := c.web.opt.Sessions.DeleteLogin(c.Context(), old.Token); err != nil {
			return err
		}
	}
	c.Session = &Session{UserID: userID, proof: proof, data: sessionData{Remember: remember}}
	c.Session.touch()
	return nil
}

func (c *Ctx) SignOut() error {
	if c.Session.stored {
		if err := c.web.opt.Sessions.DeleteLogin(c.Context(), c.Session.Token); err != nil {
			return err
		}
	}
	c.Session = &Session{}
	http.SetCookie(c.W, &http.Cookie{Name: cookieName, Path: "/", MaxAge: -1, HttpOnly: true, Secure: c.Secure(), SameSite: http.SameSiteLaxMode})
	return nil
}

// Toast shows a short message on the next page.
func (s *Session) Toast(message string) { s.toast("success", message) }

func (s *Session) ToastError(message string) { s.toast("error", message) }

func (s *Session) toast(kind, message string) {
	s.data.Flash = map[string]any{"toast": map[string]string{"type": kind, "message": message}}
	s.touch()
}

// Once shows a value, such as a new key, on the next page only.
func (s *Session) Once(key string, value any) {
	if s.data.Once == nil {
		s.data.Once = map[string]any{}
	}
	s.data.Once[key] = value
	s.touch()
}

// TakeOnce returns and forgets the values set with Once.
func (s *Session) TakeOnce() map[string]any {
	out := s.data.Once
	if out == nil {
		return map[string]any{}
	}
	s.data.Once = nil
	s.touch()
	return out
}

func (s *Session) takeFlash() map[string]any {
	out := s.data.Flash
	if out != nil {
		s.data.Flash = nil
		s.touch()
	}
	return out
}

func (s *Session) flashErrors(bag string, e Errors) {
	if bagName.MatchString(bag) {
		s.data.Bags = map[string]map[string]string{bag: e}
	} else {
		s.data.Errors = e
	}
	s.touch()
}

func (s *Session) takeErrors() map[string]any {
	out := map[string]any{}
	for k, v := range s.data.Errors {
		out[k] = v
	}
	for k, v := range s.data.Bags {
		out[k] = v
	}
	if len(out) > 0 {
		s.data.Errors, s.data.Bags = nil, nil
		s.touch()
	}
	return out
}

const intendedCookie = "ryvr_intended"

// Remember keeps where the visitor was going until they have signed in.
func (c *Ctx) Remember(path string) {
	if len(path) > 2000 {
		return
	}
	http.SetCookie(c.W, &http.Cookie{Name: intendedCookie, Value: url.QueryEscape(path), Path: "/", MaxAge: 3600, HttpOnly: true, Secure: c.Secure(), SameSite: http.SameSiteLaxMode})
}

// Intended returns the remembered page once. It only leads to this app's own pages.
func (c *Ctx) Intended(def string) string {
	cookie, err := c.Cookie(intendedCookie)
	if err != nil {
		return def
	}
	http.SetCookie(c.W, &http.Cookie{Name: intendedCookie, Path: "/", MaxAge: -1})
	to, err := url.QueryUnescape(cookie.Value)
	if err != nil || !localPath(to) {
		return def
	}
	return to
}

// localPath refuses anything a browser could read as another host.
func localPath(p string) bool {
	u, err := url.Parse(p)
	return err == nil && u.Host == "" && u.Scheme == "" && strings.HasPrefix(p, "/") && !strings.HasPrefix(p, "//") && !strings.ContainsAny(p, "\\\r\n")
}
