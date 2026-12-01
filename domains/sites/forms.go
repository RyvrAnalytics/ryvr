package sites

import (
	"regexp"
	"strings"
	"time"

	_ "embed"

	"github.com/RyvrAnalytics/ryvr/platform/web"
)

//go:embed timezones.txt
var timezoneList string

// Timezones lists the choices for a reporting timezone.
func Timezones() []string { return strings.Fields(timezoneList) }

// ReadTimezone accepts any IANA name.
func ReadTimezone(f *web.Form) string {
	v := f.Text("timezone")
	if _, err := time.LoadLocation(v); err != nil || v == "" || v == "Local" {
		f.Fail("timezone", "Choose a timezone.")
	}
	return v
}

var (
	domainPattern   = regexp.MustCompile(`(?i)^(https?://)?([a-z0-9.-]+\.[a-z]{2,}|localhost)(:\d+)?/?$`)
	hostnamePattern = regexp.MustCompile(`(?i)^(\*\.)?[a-z0-9.-]+\.[a-z]{2,}$`)
)

// ReadDomain accepts a hostname, with or without a scheme.
func ReadDomain(f *web.Form) string {
	v := f.Required("domain", 255)
	if v != "" && !domainPattern.MatchString(v) {
		f.Fail("domain", "Enter a domain such as example.com.")
	}
	return NormalizeHost(v)
}

// ReadHostnames accepts extra hostnames, which may start with "*.".
func ReadHostnames(f *web.Form) []string {
	out := []string{}
	for _, h := range f.List("allowed_hostnames") {
		if !hostnamePattern.MatchString(h) || len(h) > 255 {
			f.Fail("allowed_hostnames", "%s is not a hostname.", h)
			continue
		}
		out = append(out, NormalizeHost(h))
	}
	if len(out) > 50 {
		f.Fail("allowed_hostnames", "Add at most 50 hostnames.")
	}
	return out
}

// ReadGoal validates a submitted goal.
func ReadGoal(f *web.Form) Goal {
	g := Goal{Name: f.Required("name", 100), Type: f.OneOf("type", "pageview", "event"), Value: f.Required("value", 500)}
	if g.Type == "pageview" && !strings.HasPrefix(g.Value, "/") {
		f.Fail("value", "Start the path with a slash.")
	}
	return g
}
