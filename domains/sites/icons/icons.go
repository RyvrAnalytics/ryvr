// Package icons serves favicons of sites and referrers. RYVR fetches them itself, so visitors'
// referrers are not told to a third-party service.
package icons

import (
	"bytes"
	"context"
	"errors"
	"io"
	"net"
	"net/http"
	"net/netip"
	"regexp"
	"strings"
	"sync"
	"syscall"
	"time"

	"github.com/RyvrAnalytics/ryvr/domains/identity"
	"github.com/RyvrAnalytics/ryvr/platform/web"
)

const (
	maxBytes = 100_000
	maxKept  = 2000
	keepFor  = 7 * 24 * time.Hour
)

var hostPattern = regexp.MustCompile(`^([a-z0-9-]{1,63}\.)+[a-z][a-z0-9-]{1,62}$`)

type icon struct {
	body, kind string
	until      time.Time
}

type Icons struct {
	gate   *identity.Gate
	client *http.Client
	mu     sync.Mutex
	kept   map[string]icon
}

func New(gate *identity.Gate) *Icons {
	dialer := &net.Dialer{Timeout: 2 * time.Second, Control: publicOnly}
	return &Icons{gate: gate, kept: map[string]icon{}, client: &http.Client{
		Timeout:       3 * time.Second,
		Transport:     &http.Transport{DialContext: dialer.DialContext, TLSHandshakeTimeout: 2 * time.Second, Proxy: nil, DisableKeepAlives: true},
		CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
	}}
}

// publicOnly runs after the name is resolved, on the address that will be connected to, so a
// visitor-chosen referrer cannot make RYVR reach an internal service.
func publicOnly(_, address string, _ syscall.RawConn) error {
	ap, err := netip.ParseAddrPort(address)
	if err != nil {
		return err
	}
	if ip := ap.Addr().Unmap(); !ip.IsGlobalUnicast() || ip.IsPrivate() || reserved(ip) || ap.Port() != 443 {
		return errors.New("not a public address")
	}
	return nil
}

var reservedRanges = func() []netip.Prefix {
	out := []netip.Prefix{}
	for _, p := range []string{"0.0.0.0/8", "100.64.0.0/10", "192.0.0.0/24", "192.0.2.0/24", "198.18.0.0/15", "198.51.100.0/24", "203.0.113.0/24", "240.0.0.0/4", "64:ff9b::/96", "2001:db8::/32", "2002::/16"} {
		out = append(out, netip.MustParsePrefix(p))
	}
	return out
}()

func reserved(ip netip.Addr) bool {
	for _, p := range reservedRanges {
		if p.Contains(ip) {
			return true
		}
	}
	return false
}

func (i *Icons) Routes(r web.Router) {
	r.Page("GET /icons/{domain}", i.gate.Can(identity.ViewAnalytics, i.serve))
}

func (i *Icons) serve(c *web.Ctx, _ identity.User) error {
	domain := strings.ToLower(strings.Trim(c.PathValue("domain"), "."))
	var got icon
	if len(domain) <= 253 && hostPattern.MatchString(domain) {
		got = i.get(c.Context(), domain)
	}
	h := c.W.Header()
	if got.body == "" {
		h.Set("Cache-Control", "private, max-age=86400")
		c.W.WriteHeader(http.StatusNotFound)
		return nil
	}
	h.Set("Content-Type", got.kind)
	h.Set("Cache-Control", "private, max-age=604800")
	h.Set("Content-Security-Policy", "default-src 'none'")
	_, err := c.W.Write([]byte(got.body))
	return err
}

func (i *Icons) get(ctx context.Context, domain string) icon {
	i.mu.Lock()
	got, ok := i.kept[domain]
	i.mu.Unlock()
	if ok && time.Now().Before(got.until) {
		return got
	}
	got = i.fetch(ctx, domain)
	if got.body == "" && !strings.HasPrefix(domain, "www.") {
		got = i.fetch(ctx, "www."+domain)
	}
	got.until = time.Now().Add(keepFor)
	i.mu.Lock()
	defer i.mu.Unlock()
	if len(i.kept) >= maxKept {
		clear(i.kept)
	}
	i.kept[domain] = got
	return got
}

func (i *Icons) fetch(ctx context.Context, host string) icon {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, "https://"+host+"/favicon.ico", nil)
	if err != nil {
		return icon{}
	}
	req.Header.Set("User-Agent", "RYVR favicon fetcher")
	res, err := i.client.Do(req)
	if err != nil {
		return icon{}
	}
	defer res.Body.Close()
	body, err := io.ReadAll(io.LimitReader(res.Body, maxBytes+1))
	if err != nil || res.StatusCode != http.StatusOK || len(body) > maxBytes {
		return icon{}
	}
	if kind := sniff(body); kind != "" {
		return icon{body: string(body), kind: kind}
	}
	return icon{}
}

// sniff trusts the bytes, not the server's content type: only real images are served.
func sniff(b []byte) string {
	switch {
	case bytes.HasPrefix(b, []byte("\x00\x00\x01\x00")):
		return "image/x-icon"
	case bytes.HasPrefix(b, []byte("\x89PNG")):
		return "image/png"
	case bytes.HasPrefix(b, []byte("GIF8")):
		return "image/gif"
	case bytes.HasPrefix(b, []byte("\xff\xd8\xff")):
		return "image/jpeg"
	case bytes.HasPrefix(b, []byte("RIFF")) && len(b) > 12 && string(b[8:12]) == "WEBP":
		return "image/webp"
	}
	return ""
}
