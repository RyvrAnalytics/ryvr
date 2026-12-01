package identity

import (
	"context"
	"errors"
	"net/http"
	"strconv"
	"strings"
	"time"

	"github.com/RyvrAnalytics/ryvr/platform/database"
	"github.com/RyvrAnalytics/ryvr/platform/web"
)

type userKey struct{}

// Gate decides who may reach a page.
type Gate struct{ store *Store }

func NewGate(store *Store) *Gate { return &Gate{store} }

// Current is the signed-in user, or nil.
func (g *Gate) Current(c *web.Ctx) (*User, error) {
	if u, ok := c.Get(userKey{}).(*User); ok {
		return u, nil
	}
	if c.Session.UserID == 0 {
		return nil, nil
	}
	u, err := g.store.User(c.Context(), c.Session.UserID)
	if errors.Is(err, database.ErrNotFound) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	c.Set(userKey{}, &u)
	return &u, nil
}

type UserHandler func(*web.Ctx, User) error

// SignedIn sends visitors to the sign-in page first.
func (g *Gate) SignedIn(h UserHandler) web.Handler {
	return func(c *web.Ctx) error {
		u, err := g.Current(c)
		if err != nil {
			return err
		}
		if u == nil {
			if c.WantsJSON() {
				return web.Status{Code: http.StatusUnauthorized, Message: "Sign in first."}
			}
			if c.Method == http.MethodGet {
				c.Session.SetValue("intended", c.URL.RequestURI())
			}
			return c.Redirect("/login")
		}
		return h(c, *u)
	}
}

// Can also requires a capability.
func (g *Gate) Can(want Capability, h UserHandler) web.Handler {
	return g.SignedIn(func(c *web.Ctx, u User) error {
		if !u.Can(want) {
			return web.Forbidden
		}
		return h(c, u)
	})
}

// Guest sends people who are already signed in to their sites.
func (g *Gate) Guest(h web.Handler) web.Handler {
	return func(c *web.Ctx) error {
		u, err := g.Current(c)
		if err != nil {
			return err
		}
		if u != nil {
			return c.Redirect("/sites")
		}
		return h(c)
	}
}

const confirmFor = 3 * time.Hour

// Confirmed asks for the password again before sensitive pages.
func (g *Gate) Confirmed(h UserHandler) web.Handler {
	return g.SignedIn(func(c *web.Ctx, u User) error {
		at, _ := strconv.ParseInt(c.Session.Value("confirmed"), 10, 64)
		if time.Since(time.Unix(at, 0)) > confirmFor {
			if c.WantsJSON() {
				return web.Status{Code: http.StatusLocked, Message: "Confirm your password first."}
			}
			if c.Method == http.MethodGet {
				c.Session.SetValue("intended", c.URL.RequestURI())
			}
			return c.Redirect("/user/confirm-password")
		}
		return h(c, u)
	})
}

func confirm(c *web.Ctx) { c.Session.SetValue("confirmed", strconv.FormatInt(time.Now().Unix(), 10)) }

// intended is where the visitor was going before signing in.
func intended(c *web.Ctx, def string) string {
	to := c.Session.Value("intended")
	if to == "" || !strings.HasPrefix(to, "/") || strings.HasPrefix(to, "//") {
		return def
	}
	c.Session.SetValue("intended", "")
	return to
}

type keyContext struct{}

// WithKey authenticates API requests with a bearer key and a scope.
func (g *Gate) WithKey(scope string, limiter *web.Limiter, perMinute int, next func(http.ResponseWriter, *http.Request, APIKey)) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		deny := func(code int, message string) {
			if code == http.StatusUnauthorized {
				w.Header().Set("WWW-Authenticate", `Bearer realm="ryvr"`)
			}
			web.WriteJSON(w, code, map[string]string{"message": message})
		}
		token, _ := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
		key, err := g.store.APIKeyByToken(r.Context(), token)
		switch {
		case errors.Is(err, database.ErrNotFound):
			deny(http.StatusUnauthorized, `A valid API key is required. Send it as "Authorization: Bearer <key>".`)
		case err != nil:
			web.ServerError(w, r, err)
		case !key.Has(scope):
			deny(http.StatusForbidden, "This key is missing the "+scope+" permission.")
		case !g.ownerMayUseAPI(r.Context(), key):
			deny(http.StatusForbidden, "The owner of this key may no longer use the API.")
		case !limiter.Allow(key.ID, perMinute):
			w.Header().Set("Retry-After", "60")
			deny(http.StatusTooManyRequests, "Too many requests. Slow down and retry in a minute.")
		default:
			next(w, r, key)
		}
	})
}

// A personal key never does more than its owner may do now.
func (g *Gate) ownerMayUseAPI(ctx context.Context, k APIKey) bool {
	if k.UserID == 0 {
		return true
	}
	u, err := g.store.User(ctx, k.UserID)
	return err == nil && u.Can(UseAPI) && (!k.Has(ScopeEmbed) || u.Can(ManageEmbeds))
}
