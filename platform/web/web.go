// Package web serves the dashboard: it speaks the Inertia page protocol and handles sessions,
// form errors and security headers. It knows nothing about any domain.
package web

import (
	"bytes"
	"crypto/rand"
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"net"
	"net/http"
	"net/netip"
	"net/url"
	"strings"
)

// Props are what a page receives. A Lazy value is only computed when the page asks for it.
type Props map[string]any

type Lazy func() (any, error)

// Handler answers one request. Errors become error pages or form errors.
type Handler func(*Ctx) error

// Status is an HTTP error with a message for the reader.
type Status struct {
	Code    int
	Message string
}

func (s Status) Error() string { return s.Message }

var (
	NotFound  = Status{http.StatusNotFound, "Page not found."}
	Forbidden = Status{http.StatusForbidden, "You do not have access to this."}
)

// Errors are form errors by field.
type Errors map[string]string

func (e Errors) Error() string { return "the form has errors" }

type Options struct {
	// URL is the public address, such as https://analytics.example.com. Empty means the request's own.
	URL            string
	ClientIPHeader string
	Assets         Assets
	Sessions       SessionStore
	// Shared adds props to every page.
	Shared func(*Ctx) (Props, error)
}

type Web struct{ opt Options }

func New(opt Options) *Web { return &Web{opt} }

// Ctx is one request.
type Ctx struct {
	W http.ResponseWriter
	*http.Request
	Session *Session
	Nonce   string
	web     *Web
	values  map[any]any
}

func (c *Ctx) Set(key, value any) { c.values[key] = value }
func (c *Ctx) Get(key any) any    { return c.values[key] }

// Handle wraps a handler with sessions, CSRF protection and headers.
func (w *Web) Handle(h Handler) http.Handler {
	protect := http.NewCrossOriginProtection()
	if u, err := url.Parse(w.opt.URL); err == nil && u.Host != "" {
		_ = protect.AddTrustedOrigin(u.Scheme + "://" + u.Host)
	}
	return protect.Handler(http.HandlerFunc(func(rw http.ResponseWriter, r *http.Request) {
		c := &Ctx{W: rw, Request: r, Nonce: rand.Text(), web: w, values: map[any]any{}}
		w.headers(c)
		// The whole body is read before the session and the reader's role are, so a slow
		// request cannot act on rights that were taken away meanwhile.
		err := c.readBody()
		if err != nil {
			c.Session = &Session{}
			c.fail(err)
			return
		}
		if c.Session, err = w.loadSession(c); err == nil {
			err = h(c)
		}
		if err != nil {
			c.fail(err)
		}
	}))
}

func (c *Ctx) readBody() error {
	if c.Method == http.MethodGet || c.Method == http.MethodHead {
		return nil
	}
	raw, err := io.ReadAll(http.MaxBytesReader(c.W, c.Body, maxForm))
	if err != nil {
		return Status{http.StatusBadRequest, "The request could not be read."}
	}
	c.Body = io.NopCloser(bytes.NewReader(raw))
	return nil
}

func (w *Web) headers(c *Ctx) {
	h := c.W.Header()
	h.Set("X-Content-Type-Options", "nosniff")
	h.Set("X-Frame-Options", "DENY")
	h.Set("Referrer-Policy", "strict-origin-when-cross-origin")
	h.Set("Permissions-Policy", "camera=(), microphone=(), geolocation=(), interest-cohort=()")
	h.Set("Cross-Origin-Opener-Policy", "same-origin")
	h.Set("Cache-Control", "no-store")
	if c.Secure() {
		h.Set("Strict-Transport-Security", "max-age=31536000; includeSubDomains")
	}
	// Style attributes stay allowed: style bindings use them, and they cannot run code.
	h.Set("Content-Security-Policy", "default-src 'self'; script-src 'self' 'nonce-"+c.Nonce+"'; style-src 'self' 'unsafe-inline'; style-src-elem 'self' 'nonce-"+c.Nonce+
		"'; style-src-attr 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'self'; form-action 'self'; object-src 'none'")
}

// BaseURL is the public address without a trailing slash.
func (c *Ctx) BaseURL() string {
	if c.web.opt.URL != "" {
		return strings.TrimRight(c.web.opt.URL, "/")
	}
	scheme := "http"
	if c.TLS != nil {
		scheme = "https"
	}
	return scheme + "://" + c.Host
}

func (c *Ctx) Secure() bool { return strings.HasPrefix(c.BaseURL(), "https://") }

// ClientIP is the visitor's address. The header is only used when the operator named one.
func (c *Ctx) ClientIP() string { return ClientIP(c.Request, c.web.opt.ClientIPHeader) }

// ClientNetwork is the address to count attempts by.
func (c *Ctx) ClientNetwork() string { return Network(c.ClientIP()) }

// Network is the address itself, or the /64 around an IPv6 address: one person usually has all of it.
func Network(ip string) string {
	addr, err := netip.ParseAddr(ip)
	if err != nil || !addr.Is6() {
		return ip
	}
	p, err := addr.WithZone("").Prefix(64)
	if err != nil {
		return ip
	}
	return p.String()
}

func ClientIP(r *http.Request, header string) string {
	if header != "" {
		// Proxies append, so the last address is the one the operator's own proxy saw.
		values := strings.Join(r.Header.Values(header), ",")
		last := values[strings.LastIndexByte(values, ',')+1:]
		if ip, err := netip.ParseAddr(strings.TrimSpace(last)); err == nil {
			return ip.Unmap().String()
		}
	}
	host, _, err := net.SplitHostPort(r.RemoteAddr)
	if err != nil {
		return r.RemoteAddr
	}
	if ip, err := netip.ParseAddr(host); err == nil {
		return ip.Unmap().String()
	}
	return host
}

// WantsJSON is true for background requests that are not page visits.
func (c *Ctx) WantsJSON() bool {
	return c.Request.Header.Get("X-Inertia") == "" && strings.Contains(c.Request.Header.Get("Accept"), "application/json")
}

func (c *Ctx) JSON(code int, v any) error {
	c.W.Header().Set("Content-Type", "application/json")
	c.W.WriteHeader(code)
	return json.NewEncoder(c.W).Encode(v)
}

// Redirect goes to another page. 303 makes the browser follow with GET after any form.
func (c *Ctx) Redirect(to string) error {
	if err := c.saveSession(); err != nil {
		return err
	}
	http.Redirect(c.W, c.Request, to, http.StatusSeeOther)
	return nil
}

// Back returns to the page that sent the form.
func (c *Ctx) Back() error { return c.Redirect(c.referer()) }

// referer only follows the app's own pages.
func (c *Ctx) referer() string {
	u, err := url.Parse(c.Request.Header.Get("Referer"))
	if err != nil || u.Host != c.Host || !localPath(u.RequestURI()) {
		return "/"
	}
	return u.RequestURI()
}

func (c *Ctx) fail(err error) {
	var form Errors
	var status Status
	switch {
	case errors.As(err, &form):
		if c.WantsJSON() {
			list := map[string][]string{}
			first := "The form has errors."
			for k, v := range form {
				list[k], first = []string{v}, v
			}
			_ = c.JSON(http.StatusUnprocessableEntity, map[string]any{"message": first, "errors": list})
			return
		}
		c.Session.flashErrors(c.Request.Header.Get("X-Inertia-Error-Bag"), form)
		if err := c.Back(); err != nil {
			c.fail(err)
		}
		return
	case errors.As(err, &status):
	default:
		slog.Error("request failed", "method", c.Method, "path", c.URL.Path, "error", err)
		status = Status{http.StatusInternalServerError, "Something went wrong."}
	}
	if c.WantsJSON() {
		_ = c.JSON(status.Code, map[string]string{"message": status.Message})
		return
	}
	c.errorPage(status)
}
