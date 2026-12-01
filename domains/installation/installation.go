// Package installation is the domain of this install's own settings and first run.
package installation

import (
	"context"
	"errors"
	"time"

	"github.com/RyvrAnalytics/ryvr/domains/identity"
	"github.com/RyvrAnalytics/ryvr/domains/sites"
	"github.com/RyvrAnalytics/ryvr/platform/database"
	"github.com/RyvrAnalytics/ryvr/platform/web"
)

type Settings struct {
	Name     string `json:"name"`
	Timezone string `json:"timezone"`
	MCP      bool   `json:"mcp_enabled"`
}

func (s Settings) Zone() *time.Location {
	if z, err := time.LoadLocation(s.Timezone); err == nil {
		return z
	}
	return time.UTC
}

type Store struct{ db *database.DB }

func NewStore(db *database.DB) *Store { return &Store{db} }

func (s *Store) Settings(ctx context.Context) (Settings, error) {
	name, e1 := s.db.Setting(ctx, "name", "RYVR")
	zone, e2 := s.db.Setting(ctx, "timezone", "UTC")
	mcp, e3 := s.db.Setting(ctx, "mcp", "on")
	return Settings{name, zone, mcp == "on"}, errors.Join(e1, e2, e3)
}

func (s *Store) Save(ctx context.Context, v Settings) error {
	mcp := "off"
	if v.MCP {
		mcp = "on"
	}
	return errors.Join(s.db.SetSetting(ctx, "name", v.Name), s.db.SetSetting(ctx, "timezone", v.Timezone), s.db.SetSetting(ctx, "mcp", mcp))
}

// Pages are the first-run page and the workspace settings.
type Pages struct {
	store *Store
	sites *sites.Store
	gate  *identity.Gate
}

func NewPages(store *Store, sites *sites.Store, gate *identity.Gate) *Pages {
	return &Pages{store, sites, gate}
}

func (p *Pages) Routes(r web.Router) {
	r.Page("GET /{$}", p.gate.SignedIn(func(c *web.Ctx, _ identity.User) error { return c.Redirect("/sites") }))
	r.Page("GET /dashboard", p.gate.SignedIn(func(c *web.Ctx, _ identity.User) error { return c.Redirect("/sites") }))
	r.Page("GET /start", p.gate.Can(identity.ManageInstall, p.start))
	r.Page("POST /start", p.gate.Can(identity.ManageInstall, p.finish))
	r.Page("GET /workspace", p.gate.SignedIn(p.edit))
	r.Page("PUT /workspace", p.gate.Can(identity.ManageInstall, p.update))
	r.Page("POST /workspace/sites/{id}/restore", p.gate.Can(identity.ManageSites, p.restore))
}

func (p *Pages) start(c *web.Ctx, _ identity.User) error {
	return c.Render("onboarding/Start", web.Props{"timezones": sites.Timezones()})
}

func (p *Pages) finish(c *web.Ctx, _ identity.User) error {
	f, err := c.ReadForm()
	if err != nil {
		return err
	}
	s, err := p.store.Settings(c.Context())
	if err != nil {
		return err
	}
	s.Name, s.Timezone = f.Required("workspace", 100), sites.ReadTimezone(f)
	name, domain := f.Required("site_name", 100), sites.ReadDomain(f)
	if err := f.Err(); err != nil {
		return err
	}
	if err := p.store.Save(c.Context(), s); err != nil {
		return err
	}
	site, err := p.sites.Add(c.Context(), name, domain, s.Timezone)
	if err != nil {
		return err
	}
	return c.Redirect("/sites/" + site.ID)
}

func (p *Pages) edit(c *web.Ctx, u identity.User) error {
	s, err := p.store.Settings(c.Context())
	if err != nil {
		return err
	}
	archived, err := p.sites.Archived(c.Context())
	if err != nil {
		return err
	}
	list := []web.Props{}
	for _, a := range archived {
		list = append(list, web.Props{"id": a.ID, "name": a.Name, "domain": a.Domain, "archived_at": a.ArchivedAt})
	}
	return c.Render("workspace/General", web.Props{"settings": s, "timezones": sites.Timezones(), "archived": list,
		"canManage": u.Can(identity.ManageInstall), "canManageSites": u.Can(identity.ManageSites)})
}

func (p *Pages) update(c *web.Ctx, _ identity.User) error {
	f, err := c.ReadForm()
	if err != nil {
		return err
	}
	s := Settings{Name: f.Required("name", 100), Timezone: sites.ReadTimezone(f), MCP: f.Bool("mcp_enabled")}
	if err := f.Err(); err != nil {
		return err
	}
	if err := p.store.Save(c.Context(), s); err != nil {
		return err
	}
	c.Session.Toast("Settings saved.")
	return c.Back()
}

func (p *Pages) restore(c *web.Ctx, _ identity.User) error {
	if err := p.sites.Restore(c.Context(), c.PathValue("id")); errors.Is(err, database.ErrNotFound) {
		return web.NotFound
	} else if err != nil {
		return err
	}
	c.Session.Toast("Site restored. It is collecting again.")
	return c.Back()
}
