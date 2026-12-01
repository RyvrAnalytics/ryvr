package embedding

import (
	"context"
	"errors"
	"slices"

	"github.com/RyvrAnalytics/ryvr/domains/identity"
	"github.com/RyvrAnalytics/ryvr/platform/database"
	"github.com/RyvrAnalytics/ryvr/platform/web"
)

const maxKeys = 20

// Pages manage embed keys.
type Pages struct {
	store *Store
	gate  *identity.Gate
	sites func(context.Context) ([]identity.SiteName, error)
}

func NewPages(store *Store, gate *identity.Gate, sites func(context.Context) ([]identity.SiteName, error)) *Pages {
	return &Pages{store, gate, sites}
}

func (p *Pages) Routes(r web.Router) {
	r.Page("GET /workspace/embedding", p.gate.Can(identity.ManageEmbeds, p.index))
	r.Page("POST /workspace/embedding", p.gate.Can(identity.ManageEmbeds, p.create))
	r.Page("PATCH /workspace/embedding/{id}", p.gate.Can(identity.ManageEmbeds, p.update))
	r.Page("POST /workspace/embedding/{id}/rotate", p.gate.Can(identity.ManageEmbeds, p.rotate))
	r.Page("DELETE /workspace/embedding/{id}", p.gate.Can(identity.ManageEmbeds, p.remove))
}

func (p *Pages) index(c *web.Ctx, _ identity.User) error {
	keys, err := p.store.Keys(c.Context())
	if err != nil {
		return err
	}
	names, err := p.sites(c.Context())
	if err != nil {
		return err
	}
	list := []web.Props{}
	for _, k := range keys {
		list = append(list, web.Props{"id": k.ID, "public_id": k.PublicID, "name": k.Name, "preview": secretPrefix + "…" + k.LastFour,
			"allowed_origins": k.Origins, "projects": k.SiteIDs, "widgets": k.Widgets, "max_ttl_seconds": k.MaxTTL, "creator": k.Creator,
			"last_used_at": k.LastUsedAt, "created_at": k.CreatedAt, "manageable": true})
	}
	return c.Render("workspace/Embedding", web.Props{"keys": list, "projects": names, "canCreateUnlimited": true, "widgets": Widgets, "ttlChoices": TTLChoices,
		"embedUrl": c.BaseURL() + "/embed/v1", "mintUrl": c.BaseURL() + "/api/v1/embed/tokens", "scriptUrl": c.BaseURL() + "/embed.js"})
}

func (p *Pages) read(c *web.Ctx) (Key, error) {
	f, err := c.ReadForm()
	if err != nil {
		return Key{}, err
	}
	k := Key{Name: f.Required("name", 100), MaxTTL: f.Int("max_ttl_seconds")}
	if !slices.Contains(TTLChoices, k.MaxTTL) {
		f.Fail("max_ttl_seconds", "Choose how long tokens may live.")
	}
	for _, o := range f.List("allowed_origins") {
		n := NormalizeOrigin(o)
		if n == "" {
			f.Fail("allowed_origins", "%q is not an allowed origin. Use https://host, https://*.host, or http://localhost:port for development.", o)
		}
		k.Origins = append(k.Origins, n)
	}
	if k.Origins = unique(k.Origins); len(k.Origins) == 0 || len(k.Origins) > maxOrigins {
		f.Fail("allowed_origins", "Add between 1 and %d origins.", maxOrigins)
	}
	chosen := f.List("widgets")
	k.Widgets = slices.DeleteFunc(slices.Clone(Widgets), func(w string) bool { return !slices.Contains(chosen, w) })
	if len(k.Widgets) == 0 || len(k.Widgets) != len(unique(chosen)) {
		f.Fail("widgets", "Choose at least one widget.")
	}
	if k.SiteIDs, err = identity.SiteLimit(c.Context(), f, p.sites); err != nil {
		return k, err
	}
	return k, f.Err()
}

func (p *Pages) create(c *web.Ctx, u identity.User) error {
	k, err := p.read(c)
	if err != nil {
		return err
	}
	keys, err := p.store.Keys(c.Context())
	if err != nil {
		return err
	}
	if len(keys) >= maxKeys {
		return web.Errors{"name": "There are too many embed keys. Revoke one first."}
	}
	k.Creator = u.Name
	return p.issue(c, k, "Embed key created. Copy the secret now: it is shown only once.")
}

func (p *Pages) issue(c *web.Ctx, k Key, message string) error {
	k, err := p.store.Add(c.Context(), k)
	if err != nil {
		return err
	}
	c.Session.Once("newEmbedKey", map[string]string{"id": k.PublicID, "secret": k.Secret})
	c.Session.Toast(message)
	return c.Back()
}

func (p *Pages) find(c *web.Ctx) (Key, error) {
	k, err := p.store.Key(c.Context(), c.PathValue("id"))
	if errors.Is(err, database.ErrNotFound) {
		err = web.NotFound
	}
	return k, err
}

func (p *Pages) update(c *web.Ctx, _ identity.User) error {
	old, err := p.find(c)
	if err != nil {
		return err
	}
	k, err := p.read(c)
	if err != nil {
		return err
	}
	k.ID = old.ID
	if err := p.store.Update(c.Context(), k); err != nil {
		return err
	}
	c.Session.Toast("Embed key updated.")
	return c.Back()
}

// rotate makes a copy with a new secret. The old key works until it is revoked, so servers can
// switch over without downtime.
func (p *Pages) rotate(c *web.Ctx, u identity.User) error {
	k, err := p.find(c)
	if err != nil {
		return err
	}
	k.Creator = u.Name
	return p.issue(c, k, "New key created. Deploy it, then revoke the old one.")
}

func (p *Pages) remove(c *web.Ctx, _ identity.User) error {
	k, err := p.find(c)
	if err != nil {
		return err
	}
	if err := p.store.Delete(c.Context(), k.ID); err != nil {
		return err
	}
	c.Session.Toast("Embed key revoked. Its tokens stop working now.")
	return c.Back()
}
