package sites

import (
	"context"

	"github.com/RyvrAnalytics/ryvr/platform/database"
)

// Goal is a page path (with * wildcards) or a custom event that counts as a conversion.
type Goal struct {
	ID    string `json:"id"`
	Site  string `json:"-"`
	Name  string `json:"name"`
	Type  string `json:"type"`
	Value string `json:"value"`
}

func (s *Store) Goals(ctx context.Context, siteID string) ([]Goal, error) {
	return database.List(ctx, s.db, func(r database.Scanner) (Goal, error) {
		var g Goal
		return g, r.Scan(&g.ID, &g.Site, &g.Name, &g.Type, &g.Value)
	}, "SELECT id, site_id, name, type, value FROM goals WHERE site_id = ? ORDER BY name COLLATE NOCASE, id", siteID)
}

func (s *Store) AddGoal(ctx context.Context, g Goal) error {
	return s.db.Exec(ctx, "INSERT INTO goals (site_id, name, type, value) VALUES (?, ?, ?, ?)", g.Site, g.Name, g.Type, g.Value)
}

func (s *Store) DeleteGoal(ctx context.Context, siteID, id string) error {
	return s.db.ExecOne(ctx, "DELETE FROM goals WHERE site_id = ? AND id = ?", siteID, id)
}
