// Package settings has the pages that add, change and remove sites.
package settings

import (
	"cmp"
	"context"
	"errors"
	"log/slog"

	"github.com/RyvrAnalytics/ryvr/domains/exclusions"
	"github.com/RyvrAnalytics/ryvr/domains/identity"
	"github.com/RyvrAnalytics/ryvr/domains/ingestion"
	"github.com/RyvrAnalytics/ryvr/domains/sites"
	"github.com/RyvrAnalytics/ryvr/platform/database"
	"github.com/RyvrAnalytics/ryvr/platform/web"
)

// EventEraser removes a site's recorded events for good.
type EventEraser interface {
	EraseSite(ctx context.Context, siteID string) error
}

type Pages struct {
	sites  *sites.Store
	rules  *exclusions.Store
	ingest *ingestion.Store
	events EventEraser
	gate   *identity.Gate
	// tracker is another server that serves r.js, or "".
	tracker string
}

func NewPages(s *sites.Store, rules *exclusions.Store, ingest *ingestion.Store, events EventEraser, gate *identity.Gate, tracker string) *Pages {
	return &Pages{s, rules, ingest, events, gate, tracker}
}

type siteHandler func(*web.Ctx, identity.User, sites.Site) error

func (p *Pages) Routes(r web.Router) {
	can := func(want identity.Capability, h siteHandler) web.Handler {
		return p.gate.Can(want, func(c *web.Ctx, u identity.User) error {
			s, err := p.sites.Find(c.Context(), c.PathValue("site"))
			if err != nil {
				return missing(err)
			}
			return h(c, u, s)
		})
	}
	r.Page("GET /sites/new", p.gate.Can(identity.ManageSites, p.create))
	r.Page("POST /sites", p.gate.Can(identity.ManageSites, p.add))
	r.Page("GET /sites/{site}/settings", can(identity.ViewAnalytics, p.edit))
	r.Page("PUT /sites/{site}/settings", can(identity.ManageSites, p.update))
	r.Page("POST /sites/{site}/rotate-key", can(identity.ManageSites, p.rotateKey))
	r.Page("POST /sites/{site}/archive", can(identity.ManageSites, p.archive))
	r.Page("DELETE /sites/{site}", can(identity.ManageSites, p.remove))
	r.Page("POST /sites/{site}/secret-keys", can(identity.ManageSites, p.addSecretKey))
	r.Page("POST /sites/{site}/secret-keys/{id}/rotate", can(identity.ManageSites, p.addSecretKey))
	r.Page("DELETE /sites/{site}/secret-keys/{id}", can(identity.ManageSites, p.removeSecretKey))
	r.Page("POST /sites/{site}/goals", can(identity.ManageGoals, p.addGoal))
	r.Page("DELETE /sites/{site}/goals/{id}", can(identity.ManageGoals, p.removeGoal))
}

func missing(err error) error {
	if errors.Is(err, database.ErrNotFound) {
		return web.NotFound
	}
	return err
}

func (p *Pages) create(c *web.Ctx, _ identity.User) error {
	return c.Render("sites/Create", web.Props{"timezone": "UTC", "timezones": sites.Timezones()})
}

func (p *Pages) add(c *web.Ctx, _ identity.User) error {
	f, err := c.ReadForm()
	if err != nil {
		return err
	}
	name, domain, zone := f.Required("name", 100), sites.ReadDomain(f), sites.ReadTimezone(f)
	if err := f.Err(); err != nil {
		return err
	}
	s, err := p.sites.Add(c.Context(), name, domain, zone)
	if err != nil {
		return err
	}
	c.Session.Toast("Site added.")
	return c.Redirect("/sites/" + s.ID)
}

func (p *Pages) edit(c *web.Ctx, u identity.User, s sites.Site) error {
	ctx, manage := c.Context(), u.Can(identity.ManageSites)
	own, e1 := p.rules.Own(ctx, s.ID)
	everywhere, e2 := p.rules.Own(ctx, "")
	goals, e3 := p.sites.Goals(ctx, s.ID)
	secrets, e4 := p.ingest.SecretKeys(ctx, s.ID)
	if err := errors.Join(e1, e2, e3, e4); err != nil {
		return err
	}
	// The ingest key is public by design, but only managers need the form.
	var key any
	list := []web.Props{}
	if manage {
		key = s.IngestKey
		for _, k := range secrets {
			list = append(list, web.Props{"id": k.ID, "preview": ingestion.SecretPrefix + "…" + k.LastFour})
		}
	}
	return c.Render("sites/Settings", web.Props{
		"site": web.Props{"id": s.ID, "name": s.Name, "domain": s.Domain, "allowed_hostnames": s.AllowedHostnames, "timezone": s.Timezone,
			"environment": s.Environment, "hash_routing": s.HashRouting, "ingest_key": key},
		"scriptUrl": cmp.Or(p.tracker, c.BaseURL()) + "/r.js", "timezones": sites.Timezones(), "rules": exclusions.Show(own), "orgRules": exclusions.Show(everywhere),
		"goals": goals, "fields": exclusions.FieldOptions(), "canManage": manage, "canManageGoals": u.Can(identity.ManageGoals),
		"canManageExclusions": u.Can(identity.ManageExclusions), "clientIp": c.ClientIP(), "secretKeys": list,
	})
}

func (p *Pages) update(c *web.Ctx, _ identity.User, s sites.Site) error {
	f, err := c.ReadForm()
	if err != nil {
		return err
	}
	s.Name, s.Domain, s.AllowedHostnames, s.Timezone = f.Required("name", 100), sites.ReadDomain(f), sites.ReadHostnames(f), sites.ReadTimezone(f)
	s.Environment, s.HashRouting = f.OneOf("environment", "production", "staging", "development"), f.Bool("hash_routing")
	if err := f.Err(); err != nil {
		return err
	}
	if err := p.sites.Update(c.Context(), s); err != nil {
		return err
	}
	c.Session.Toast("Site settings saved.")
	return c.Back()
}

func (p *Pages) rotateKey(c *web.Ctx, _ identity.User, s sites.Site) error {
	if err := p.sites.RotateKey(c.Context(), s.ID); err != nil {
		return err
	}
	c.Session.Toast("New tracking key created. Update the snippet on your site; the old key no longer works.")
	return c.Back()
}

func (p *Pages) archive(c *web.Ctx, _ identity.User, s sites.Site) error {
	if err := p.sites.Archive(c.Context(), s.ID); err != nil {
		return err
	}
	c.Session.Toast(s.Name + " archived. Its data is kept; tracking stopped.")
	return c.Redirect("/sites")
}

func (p *Pages) remove(c *web.Ctx, _ identity.User, s sites.Site) error {
	f, err := c.ReadForm()
	if err != nil {
		return err
	}
	if f.Text("confirm") != s.Domain {
		return web.Errors{"confirm": "Type the domain exactly to confirm."}
	}
	if err := p.sites.Delete(c.Context(), s.ID); err != nil {
		return err
	}
	// The server erases again later, for hits that were still queued and for a store that is down.
	if err := p.events.EraseSite(c.Context(), s.ID); err != nil {
		slog.Warn("site data not erased yet", "site", s.ID, "error", err)
		c.Session.Toast("Site deleted. Its data is erased as soon as the event store answers.")
		return c.Redirect("/sites")
	}
	c.Session.Toast("Site and all of its data deleted.")
	return c.Redirect("/sites")
}

func (p *Pages) addSecretKey(c *web.Ctx, _ identity.User, s sites.Site) error {
	key, err := p.ingest.AddSecretKey(c.Context(), s.ID, c.PathValue("id"))
	if err != nil {
		return missing(err)
	}
	c.Session.Once("newIngestKey", key)
	return c.Back()
}

func (p *Pages) removeSecretKey(c *web.Ctx, _ identity.User, s sites.Site) error {
	if err := p.ingest.DeleteSecretKey(c.Context(), s.ID, c.PathValue("id")); err != nil {
		return missing(err)
	}
	c.Session.Toast("Secret ingest key revoked.")
	return c.Back()
}

func (p *Pages) addGoal(c *web.Ctx, _ identity.User, s sites.Site) error {
	f, err := c.ReadForm()
	if err != nil {
		return err
	}
	g := sites.ReadGoal(f)
	if err := f.Err(); err != nil {
		return err
	}
	g.Site = s.ID
	if err := p.sites.AddGoal(c.Context(), g); err != nil {
		return err
	}
	c.Session.Toast("Goal added.")
	return c.Back()
}

func (p *Pages) removeGoal(c *web.Ctx, _ identity.User, s sites.Site) error {
	if err := p.sites.DeleteGoal(c.Context(), s.ID, c.PathValue("id")); err != nil {
		return missing(err)
	}
	c.Session.Toast("Goal removed.")
	return c.Back()
}
