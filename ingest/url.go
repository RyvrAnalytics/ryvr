package ingest

import (
	"strings"
)

type urlParts struct{ scheme, host, path, query, fragment string }

// splitURL is lenient on purpose: browsers send URLs that net/url rejects, such as ones
// with stray percent signs. It only accepts absolute URLs with an authority.
func splitURL(raw string) (urlParts, bool) {
	var p urlParts
	scheme, rest, ok := strings.Cut(raw, "://")
	if !ok || scheme == "" || strings.ContainsAny(scheme, "/?# ") {
		return p, false
	}
	p.scheme = strings.ToLower(scheme)
	rest, p.fragment, _ = strings.Cut(rest, "#")
	rest, p.query, _ = strings.Cut(rest, "?")
	authority := rest
	if i := strings.IndexByte(rest, '/'); i >= 0 {
		authority, p.path = rest[:i], rest[i:]
	}
	if i := strings.LastIndexByte(authority, '@'); i >= 0 {
		authority = authority[i+1:]
	}
	if strings.HasPrefix(authority, "[") {
		if i := strings.IndexByte(authority, ']'); i >= 0 {
			authority = authority[:i+1]
		}
	} else {
		authority, _, _ = strings.Cut(authority, ":")
	}
	p.host = authority
	return p, authority != ""
}

// parseQuery keeps the last value per name and skips array parameters.
func parseQuery(raw string) map[string]string {
	out := map[string]string{}
	for pair := range strings.SplitSeq(raw, "&") {
		name, value, _ := strings.Cut(pair, "=")
		name = unescape(name, true)
		if name == "" || strings.Contains(name, "[") {
			continue
		}
		out[strings.NewReplacer(".", "_", " ", "_").Replace(name)] = unescape(value, true)
	}
	return out
}

// unescape decodes valid percent escapes and leaves broken ones as they are.
func unescape(s string, plus bool) string {
	if !strings.ContainsAny(s, "%+") {
		return s
	}
	var b strings.Builder
	for i := 0; i < len(s); i++ {
		switch {
		case s[i] == '%' && i+2 < len(s) && isHex(s[i+1]) && isHex(s[i+2]):
			b.WriteByte(unhex(s[i+1])<<4 | unhex(s[i+2]))
			i += 2
		case s[i] == '+' && plus:
			b.WriteByte(' ')
		default:
			b.WriteByte(s[i])
		}
	}
	return b.String()
}

func isHex(c byte) bool {
	return c >= '0' && c <= '9' || c >= 'a' && c <= 'f' || c >= 'A' && c <= 'F'
}

func unhex(c byte) byte {
	switch {
	case c <= '9':
		return c - '0'
	case c >= 'a':
		return c - 'a' + 10
	}
	return c - 'A' + 10
}

func pagePath(p urlParts, hashRouting bool) string {
	path := unescape("/"+strings.TrimLeft(p.path, "/"), false)
	if hashRouting && strings.HasPrefix(p.fragment, "/") {
		path = strings.TrimRight(path, "/") + p.fragment
	}
	if len(path) > 1 {
		path = strings.TrimRight(path, "/")
	}
	return truncate(strings.ToValidUTF8(path, "�"), 1024)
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
