package identity

import (
	"context"
	"errors"
	"slices"
	"time"

	"github.com/RyvrAnalytics/ryvr/platform/database"
	"github.com/RyvrAnalytics/ryvr/platform/web"
)

// SiteName is what a key form needs to know about a site.
type SiteName struct {
	ID   string `json:"id"`
	Name string `json:"name"`
}

// KeyPages manage API keys.
type KeyPages struct {
	store *Store
	gate  *Gate
	sites func(context.Context) ([]SiteName, error)
}

func NewKeyPages(store *Store, gate *Gate, sites func(context.Context) ([]SiteName, error)) *KeyPages {
	return &KeyPages{store, gate, sites}
}

func (p *KeyPages) Routes(r web.Router) {
	r.Page("GET /workspace/api-keys", p.gate.Can(UseAPI, p.index))
	r.Page("POST /workspace/api-keys", p.gate.Can(UseAPI, p.create))
	r.Page("DELETE /workspace/api-keys/{id}", p.gate.SignedIn(p.revoke))
}

func mayRevoke(u User, k APIKey) bool {
	return k.UserID != 0 && k.UserID == u.ID || u.Can(ManageAPIKeys)
}

func (p *KeyPages) index(c *web.Ctx, u User) error {
	keys, err := p.store.APIKeys(c.Context())
	if err != nil {
		return err
	}
	list := []web.Props{}
	for _, k := range keys {
		// People see their own keys; admins see every key.
		if k.UserID != u.ID && !u.Can(ManageAPIKeys) {
			continue
		}
		list = append(list, web.Props{
			"id": k.ID, "name": k.Name, "type": k.Type(), "owner": k.Owner, "preview": k.Preview(), "scopes": k.Scopes, "projects": k.SiteIDs,
			"last_used_at": k.LastUsedAt, "expires_at": k.ExpiresAt, "created_at": k.CreatedAt, "mine": k.UserID == u.ID, "revocable": mayRevoke(u, k),
		})
	}
	names, err := p.sites(c.Context())
	if err != nil {
		return err
	}
	return c.Render("workspace/ApiKeys", web.Props{
		"keys": list, "projects": names, "scopes": scopesFor(u), "canUseApi": true, "canManage": u.Can(ManageAPIKeys), "canCreateOrgWide": true,
		"mcpUrl": c.BaseURL() + "/mcp", "apiUrl": c.BaseURL() + "/api/v1",
	})
}

func scopesFor(u User) []string {
	if u.Can(ManageEmbeds) {
		return Scopes
	}
	return []string{ScopeRead}
}

func (p *KeyPages) create(c *web.Ctx, u User) error {
	f, err := c.ReadForm()
	if err != nil {
		return err
	}
	k := APIKey{Name: f.Required("name", 100), UserID: u.ID, Scopes: f.List("scopes")}
	if f.OneOf("type", "pat", "org") == "org" {
		if !u.Can(ManageAPIKeys) {
			return web.Forbidden
		}
		k.UserID = 0
	}
	allowed := scopesFor(u)
	if len(k.Scopes) == 0 || slices.ContainsFunc(k.Scopes, func(s string) bool { return !slices.Contains(allowed, s) }) {
		f.Fail("scopes", "Choose at least one permission.")
	}
	k.SiteIDs, err = SiteLimit(c.Context(), f, p.sites)
	if err != nil {
		return err
	}
	if f.Text("expires_in_days") != "" {
		days := f.Int("expires_in_days")
		if !slices.Contains([]int{30, 90, 365}, days) {
			f.Fail("expires_in_days", "Choose when the key expires.")
		}
		t := time.Now().AddDate(0, 0, days)
		k.ExpiresAt = &t
	}
	if err := f.Err(); err != nil {
		return err
	}
	token, err := p.store.AddAPIKey(c.Context(), k)
	if err != nil {
		return err
	}
	c.Session.Once("newToken", token)
	c.Session.Toast("Key created. Copy it now: it is shown only once.")
	return c.Back()
}

// SiteLimit reads an optional list of sites; nil means every site.
func SiteLimit(ctx context.Context, f *web.Form, sites func(context.Context) ([]SiteName, error)) ([]string, error) {
	ids := f.List("project_ids")
	if len(ids) == 0 {
		return nil, nil
	}
	known, err := sites(ctx)
	if err != nil {
		return nil, err
	}
	slices.Sort(ids)
	ids = slices.Compact(ids)
	for _, id := range ids {
		if !slices.ContainsFunc(known, func(s SiteName) bool { return s.ID == id }) {
			f.Fail("project_ids", "One of the chosen sites does not exist.")
		}
	}
	return ids, nil
}

func (p *KeyPages) revoke(c *web.Ctx, u User) error {
	k, err := p.store.APIKey(c.Context(), c.PathValue("id"))
	if errors.Is(err, database.ErrNotFound) || err == nil && !mayRevoke(u, k) {
		return web.NotFound
	}
	if err != nil {
		return err
	}
	if err := p.store.DeleteAPIKey(c.Context(), k.ID); err != nil {
		return err
	}
	c.Session.Toast("Key revoked. Requests using it now fail.")
	return c.Back()
}
