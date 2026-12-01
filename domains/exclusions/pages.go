package exclusions

import (
	"context"
	"errors"
	"net/netip"
	"regexp"
	"slices"
	"strings"

	"github.com/RyvrAnalytics/ryvr/domains/identity"
	"github.com/RyvrAnalytics/ryvr/platform/database"
	"github.com/RyvrAnalytics/ryvr/platform/web"
)

type option struct {
	Value string `json:"value"`
	Label string `json:"label"`
}

type fieldOption struct {
	option
	Operators []option `json:"operators"`
}

var (
	operatorLabels = map[string]string{"equals": "is", "contains": "contains", "starts_with": "starts with", "regex": "matches regex", "cidr": "is in range (CIDR)"}
	fields         = []struct {
		value, label string
		operators    []string
	}{
		{"ip", "IP address", []string{"equals", "cidr"}},
		{"user_agent", "User agent", textOperators},
		{"path", "Page path", textOperators},
		{"hostname", "Hostname", textOperators},
		{"referrer", "Referrer", textOperators},
		{"country", "Country code", []string{"equals"}},
	}
	textOperators = []string{"equals", "contains", "starts_with", "regex"}
	countryCode   = regexp.MustCompile(`^[A-Z]{2}$`)
)

// FieldOptions are the choices of the rule form.
func FieldOptions() []fieldOption {
	out := []fieldOption{}
	for _, f := range fields {
		o := fieldOption{option: option{f.value, f.label}}
		for _, op := range f.operators {
			o.Operators = append(o.Operators, option{op, operatorLabels[op]})
		}
		out = append(out, o)
	}
	return out
}

func fieldLabel(value string) string {
	for _, f := range fields {
		if f.value == value {
			return f.label
		}
	}
	return value
}

// Show lists rules for a page.
func Show(rules []Rule) []web.Props {
	out := []web.Props{}
	for _, r := range rules {
		out = append(out, web.Props{"id": r.ID, "field": r.Field, "field_label": fieldLabel(r.Field), "operator": r.Operator,
			"operator_label": operatorLabels[r.Operator], "value": r.Value, "note": r.Note, "enabled": r.Enabled})
	}
	return out
}

// Read validates a submitted rule.
func Read(f *web.Form) Rule {
	r := Rule{Field: f.Text("field"), Operator: f.Text("operator"), Value: f.Required("value", 500), Note: f.Optional("note", 200)}
	i := slices.IndexFunc(fields, func(x struct {
		value, label string
		operators    []string
	}) bool {
		return x.value == r.Field
	})
	if i < 0 {
		f.Fail("field", "Choose what to match.")
		return r
	}
	if !slices.Contains(fields[i].operators, r.Operator) {
		f.Fail("operator", "That condition does not apply to %s.", fields[i].label)
		return r
	}
	switch {
	case r.Operator == "regex":
		if _, err := regexp.Compile("(?i)" + r.Value); err != nil {
			f.Fail("value", "This is not a valid regular expression. Lookarounds and backreferences are not supported.")
		}
	case r.Operator == "cidr":
		if _, err := netip.ParsePrefix(r.Value); err != nil {
			f.Fail("value", "Enter a range such as 203.0.113.0/24 or 2001:db8::/32.")
		}
	case r.Field == "ip":
		if _, err := netip.ParseAddr(r.Value); err != nil {
			f.Fail("value", "Enter a single IPv4 or IPv6 address.")
		}
	case r.Field == "country":
		if r.Value = strings.ToUpper(r.Value); !countryCode.MatchString(r.Value) {
			f.Fail("value", "Use a two-letter country code, such as CA.")
		}
	}
	return r
}

// Pages manage rules, for one site and for every site.
type Pages struct {
	store *Store
	gate  *identity.Gate
	// exists says whether a site is in use.
	exists func(context.Context, string) (bool, error)
}

func NewPages(store *Store, gate *identity.Gate, exists func(context.Context, string) (bool, error)) *Pages {
	return &Pages{store, gate, exists}
}

func (p *Pages) Routes(r web.Router) {
	can := func(h func(c *web.Ctx, site string) error) web.Handler {
		return p.gate.Can(identity.ManageExclusions, func(c *web.Ctx, _ identity.User) error {
			site := c.PathValue("site")
			if site != "" {
				ok, err := p.exists(c.Context(), site)
				if err != nil {
					return err
				}
				if !ok {
					return web.NotFound
				}
			}
			return h(c, site)
		})
	}
	r.Page("GET /workspace/exclusions", p.gate.SignedIn(p.index))
	for _, base := range []string{"/workspace/exclusions", "/sites/{site}/exclusions"} {
		r.Page("POST "+base, can(p.add))
		r.Page("PATCH "+base+"/{id}", can(p.enable))
		r.Page("DELETE "+base+"/{id}", can(p.remove))
	}
}

func (p *Pages) index(c *web.Ctx, u identity.User) error {
	rules, err := p.store.Own(c.Context(), "")
	if err != nil {
		return err
	}
	return c.Render("workspace/Exclusions", web.Props{"rules": Show(rules), "fields": FieldOptions(), "canManage": u.Can(identity.ManageExclusions), "clientIp": c.ClientIP()})
}

func (p *Pages) add(c *web.Ctx, site string) error {
	f, err := c.ReadForm()
	if err != nil {
		return err
	}
	rule := Read(f)
	if err := f.Err(); err != nil {
		return err
	}
	if err := p.store.Add(c.Context(), site, rule); err != nil {
		return err
	}
	c.Session.Toast("Exclusion rule added. It applies to new traffic now.")
	return c.Back()
}

func (p *Pages) enable(c *web.Ctx, site string) error {
	f, err := c.ReadForm()
	if err != nil {
		return err
	}
	if err := p.store.Enable(c.Context(), site, c.PathValue("id"), f.Bool("enabled")); err != nil {
		return notFound(err)
	}
	return c.Back()
}

func (p *Pages) remove(c *web.Ctx, site string) error {
	if err := p.store.Delete(c.Context(), site, c.PathValue("id")); err != nil {
		return notFound(err)
	}
	c.Session.Toast("Exclusion rule removed.")
	return c.Back()
}

func notFound(err error) error {
	if errors.Is(err, database.ErrNotFound) {
		return web.NotFound
	}
	return err
}
