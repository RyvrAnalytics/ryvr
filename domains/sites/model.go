// Package sites is the domain of measured websites and their goals.
package sites

import (
	"slices"
	"strings"
	"time"
)

const IngestPrefix = "ryvr_ingest_"

type Site struct {
	ID, Name, Domain, IngestKey string
	AllowedHostnames            []string
	HashRouting                 bool
	Timezone, Environment       string
	ArchivedAt                  *time.Time
}

// Zone is the reporting timezone.
func (s Site) Zone() *time.Location {
	if z, err := time.LoadLocation(s.Timezone); err == nil {
		return z
	}
	return time.UTC
}

// Hostnames may send events for the site: the domain, its www. twin and any extra ones.
func (s Site) Hostnames() []string {
	domain := NormalizeHost(s.Domain)
	twin := "www." + domain
	if strings.HasPrefix(domain, "www.") {
		twin = domain[4:]
	}
	out := []string{domain, twin}
	for _, h := range s.AllowedHostnames {
		if h = NormalizeHost(h); h != "" {
			out = append(out, h)
		}
	}
	return out
}

// Accepts matches a hostname; a pattern starting with "*." covers every subdomain.
func (s Site) Accepts(host string) bool {
	return host != "" && slices.ContainsFunc(s.Hostnames(), func(a string) bool {
		return a == host || strings.HasPrefix(a, "*.") && strings.HasSuffix(host, a[1:])
	})
}

// NormalizeHost strips the scheme, port, path and trailing dot, and lowercases the rest.
func NormalizeHost(v string) string {
	v = strings.ToLower(strings.TrimSpace(v))
	if scheme, rest, ok := strings.Cut(v, "://"); ok && isScheme(scheme) {
		v = rest
	}
	v, _, _ = strings.Cut(v, "/")
	v, _, _ = strings.Cut(v, ":")
	return strings.TrimRight(v, ".")
}

func isScheme(s string) bool {
	if s == "" || s[0] < 'a' || s[0] > 'z' {
		return false
	}
	return strings.Trim(s, "abcdefghijklmnopqrstuvwxyz0123456789+.-") == ""
}
