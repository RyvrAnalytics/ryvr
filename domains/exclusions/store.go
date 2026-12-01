package exclusions

import (
	"context"

	"github.com/RyvrAnalytics/ryvr/platform/database"
)

var Schema = database.Schema{Domain: "exclusions", Steps: []string{`
CREATE TABLE exclusion_rules (
	id INTEGER PRIMARY KEY, site_id TEXT REFERENCES sites(id) ON DELETE CASCADE,
	field TEXT NOT NULL, operator TEXT NOT NULL, value TEXT NOT NULL, note TEXT NOT NULL DEFAULT '',
	enabled INTEGER NOT NULL DEFAULT 1
)`}}

type Store struct{ db *database.DB }

func NewStore(db *database.DB) *Store { return &Store{db} }

func scan(row database.Scanner) (Rule, error) {
	var r Rule
	return r, row.Scan(&r.ID, &r.Field, &r.Operator, &r.Value, &r.Note, &r.Enabled)
}

const columns = "id, field, operator, value, note, enabled FROM exclusion_rules"

// Applying returns the enabled rules for a site, including the ones for every site.
func (s *Store) Applying(ctx context.Context, siteID string) ([]Rule, error) {
	return database.List(ctx, s.db, scan, "SELECT "+columns+" WHERE enabled = 1 AND (site_id IS NULL OR site_id = ?)", siteID)
}

// Own lists the rules made for one site, or the ones for every site when siteID is "".
func (s *Store) Own(ctx context.Context, siteID string) ([]Rule, error) {
	return database.List(ctx, s.db, scan, "SELECT "+columns+" WHERE ifnull(site_id, '') = ? ORDER BY id", siteID)
}

func (s *Store) Add(ctx context.Context, siteID string, r Rule) error {
	return s.db.Exec(ctx, "INSERT INTO exclusion_rules (site_id, field, operator, value, note) VALUES (NULLIF(?, ''), ?, ?, ?, ?)", siteID, r.Field, r.Operator, r.Value, r.Note)
}

func (s *Store) Enable(ctx context.Context, siteID, id string, on bool) error {
	return s.db.ExecOne(ctx, "UPDATE exclusion_rules SET enabled = ? WHERE ifnull(site_id, '') = ? AND id = ?", on, siteID, id)
}

func (s *Store) Delete(ctx context.Context, siteID, id string) error {
	return s.db.ExecOne(ctx, "DELETE FROM exclusion_rules WHERE ifnull(site_id, '') = ? AND id = ?", siteID, id)
}
