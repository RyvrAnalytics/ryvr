// Package exclusions is the domain of rules that stop chosen traffic from being counted.
package exclusions

import (
	"net/netip"
	"regexp"
	"strings"
)

// Rule drops hits whose field matches. Regex rules use Go syntax, which has no lookarounds.
type Rule struct {
	ID, Field, Operator, Value, Note string
	Enabled                          bool
}

func (r Rule) Matches(subject string) bool {
	s, v := strings.ToLower(subject), strings.ToLower(r.Value)
	switch r.Operator {
	case "equals":
		return s == v
	case "contains":
		return v != "" && strings.Contains(s, v)
	case "starts_with":
		return v != "" && strings.HasPrefix(s, v)
	case "regex":
		// A bad pattern must never break ingestion.
		re, err := regexp.Compile("(?i)" + r.Value)
		return err == nil && re.MatchString(subject)
	case "cidr":
		ip, err := netip.ParseAddr(subject)
		if err != nil {
			return false
		}
		if p, err := netip.ParsePrefix(r.Value); err == nil {
			return p.Contains(ip)
		}
		one, err := netip.ParseAddr(r.Value)
		return err == nil && one == ip
	}
	return false
}
