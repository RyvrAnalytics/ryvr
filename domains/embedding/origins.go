package embedding

import (
	"regexp"
	"slices"
	"strconv"
	"strings"
)

// Origin patterns are https://host[:port], https://*.host[:port] (any subdomain, not the bare
// host), and plain-HTTP loopback for development. There are no paths and no "*" on its own.
var (
	originPattern   = regexp.MustCompile(`^https://(\*\.)?((?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z0-9-]{2,63}|localhost)(?::(\d{1,5}))?$`)
	loopbackPattern = regexp.MustCompile(`^http://(?:localhost|127\.0\.0\.1)(?::(\d{1,5}))?$`)
	hostChars       = regexp.MustCompile(`^[a-z0-9.-]+$`)
)

// NormalizeOrigin returns "" for a pattern that is not acceptable.
func NormalizeOrigin(v string) string {
	v = strings.TrimRight(strings.ToLower(strings.TrimSpace(v)), "/")
	if len(v) > 255 {
		return ""
	}
	if m := loopbackPattern.FindStringSubmatch(v); m != nil {
		return ifPort(v, m[1])
	}
	m := originPattern.FindStringSubmatch(v)
	if m == nil || m[1] != "" && !strings.Contains(m[2], ".") {
		return ""
	}
	return ifPort(v, m[3])
}

func ifPort(v, port string) string {
	if port == "" {
		return v
	}
	if n, err := strconv.Atoi(port); err != nil || n < 1 || n > 65535 {
		return ""
	}
	return v
}

func matchesOrigin(origin, pattern string) bool {
	origin = strings.ToLower(origin)
	scheme, rest, wild := strings.Cut(pattern, "://*.")
	if !wild {
		return origin == pattern
	}
	host, ok := strings.CutPrefix(origin, scheme+"://")
	if !ok {
		return false
	}
	sub, ok := strings.CutSuffix(host, "."+rest)
	return ok && sub != "" && hostChars.MatchString(sub)
}

func matchesAny(origin string, patterns []string) bool {
	return slices.ContainsFunc(patterns, func(p string) bool { return matchesOrigin(origin, p) })
}

// coversOrigin says whether a token's origin is inside a key's. A wildcard is only covered by
// the same or a broader wildcard.
func coversOrigin(keyPatterns []string, claimed string) bool {
	if slices.Contains(keyPatterns, claimed) {
		return true
	}
	scheme, rest, wild := strings.Cut(claimed, "://*.")
	if !wild {
		return matchesAny(claimed, keyPatterns)
	}
	return slices.ContainsFunc(keyPatterns, func(p string) bool {
		broader, ok := strings.CutPrefix(p, scheme+"://*.")
		return ok && strings.HasSuffix(rest, "."+broader)
	})
}
