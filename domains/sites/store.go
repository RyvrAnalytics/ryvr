package sites

import (
	"context"
	"database/sql"
	"errors"
	"strings"
	"time"

	"github.com/RyvrAnalytics/ryvr/platform/database"
	"github.com/google/uuid"
)

var Schema = database.Schema{Domain: "sites", Steps: []string{`
CREATE TABLE sites (
	id TEXT PRIMARY KEY, name TEXT NOT NULL, domain TEXT NOT NULL, ingest_key TEXT NOT NULL UNIQUE,
	allowed_hostnames TEXT NOT NULL DEFAULT '[]', hash_routing INTEGER NOT NULL DEFAULT 0,
	timezone TEXT NOT NULL DEFAULT 'UTC', environment TEXT NOT NULL DEFAULT 'production',
	created_at INTEGER NOT NULL, archived_at INTEGER
);
CREATE TABLE goals (
	id INTEGER PRIMARY KEY, site_id TEXT NOT NULL REFERENCES sites(id) ON DELETE CASCADE,
	name TEXT NOT NULL, type TEXT NOT NULL, value TEXT NOT NULL
);`, `
-- Deleted sites whose events are still being erased.
CREATE TABLE erasures (site_id TEXT PRIMARY KEY, deleted_at INTEGER NOT NULL);
`}}

type Store struct{ db *database.DB }

func NewStore(db *database.DB) *Store { return &Store{db} }

const columns = "id, name, domain, ingest_key, allowed_hostnames, hash_routing, timezone, environment, archived_at"

func scan(row database.Scanner) (Site, error) {
	var s Site
	var hosts sql.NullString
	var archived sql.NullInt64
	if err := row.Scan(&s.ID, &s.Name, &s.Domain, &s.IngestKey, &hosts, &s.HashRouting, &s.Timezone, &s.Environment, &archived); err != nil {
		return s, err
	}
	var err error
	s.ArchivedAt = database.Time(archived)
	s.AllowedHostnames, err = database.Strings(hosts)
	return s, err
}

func newIngestKey() string { return IngestPrefix + strings.ToLower(database.RandomString(24)) }

func (s *Store) Add(ctx context.Context, name, domain, timezone string) (Site, error) {
	site := Site{ID: uuid.Must(uuid.NewV7()).String(), Name: name, Domain: domain, IngestKey: newIngestKey(), Timezone: timezone, Environment: "production"}
	return site, s.db.Exec(ctx, "INSERT INTO sites (id, name, domain, ingest_key, timezone, created_at) VALUES (?, ?, ?, ?, ?, ?)",
		site.ID, site.Name, site.Domain, site.IngestKey, site.Timezone, time.Now().Unix())
}

func (s *Store) Update(ctx context.Context, site Site) error {
	return s.db.ExecOne(ctx, "UPDATE sites SET name = ?, domain = ?, allowed_hostnames = ?, hash_routing = ?, timezone = ?, environment = ? WHERE id = ?",
		site.Name, site.Domain, database.JSON(site.AllowedHostnames), site.HashRouting, site.Timezone, site.Environment, site.ID)
}

// Active lists the sites in use, by name.
func (s *Store) Active(ctx context.Context) ([]Site, error) {
	return database.List(ctx, s.db, scan, "SELECT "+columns+" FROM sites WHERE archived_at IS NULL ORDER BY name COLLATE NOCASE, id")
}

// Archived lists the sites that stopped collecting but kept their data.
func (s *Store) Archived(ctx context.Context) ([]Site, error) {
	return database.List(ctx, s.db, scan, "SELECT "+columns+" FROM sites WHERE archived_at IS NOT NULL ORDER BY name COLLATE NOCASE, id")
}

// Find returns an active site.
func (s *Store) Find(ctx context.Context, id string) (Site, error) {
	return database.One(ctx, s.db, scan, "SELECT "+columns+" FROM sites WHERE id = ? AND archived_at IS NULL", id)
}

// ByKey returns nil when no active site has the ingest key.
func (s *Store) ByKey(ctx context.Context, key string) (*Site, error) {
	site, err := database.One(ctx, s.db, scan, "SELECT "+columns+" FROM sites WHERE ingest_key = ? AND archived_at IS NULL", key)
	if errors.Is(err, database.ErrNotFound) {
		return nil, nil
	}
	return &site, err
}

func (s *Store) RotateKey(ctx context.Context, id string) error {
	return s.db.ExecOne(ctx, "UPDATE sites SET ingest_key = ? WHERE id = ?", newIngestKey(), id)
}

func (s *Store) Archive(ctx context.Context, id string) error {
	return s.db.ExecOne(ctx, "UPDATE sites SET archived_at = ? WHERE id = ?", time.Now().Unix(), id)
}

func (s *Store) Restore(ctx context.Context, id string) error {
	return s.db.ExecOne(ctx, "UPDATE sites SET archived_at = NULL WHERE id = ?", id)
}

// Delete removes a site and notes that its events have to be erased.
func (s *Store) Delete(ctx context.Context, id string) error {
	return s.db.Tx(ctx, func(tx *sql.Tx) error {
		res, err := tx.ExecContext(ctx, "DELETE FROM sites WHERE id = ?", id)
		if err != nil {
			return err
		}
		if n, err := res.RowsAffected(); err != nil || n == 0 {
			return errors.Join(err, database.ErrNotFound)
		}
		_, err = tx.ExecContext(ctx, "INSERT OR REPLACE INTO erasures (site_id, deleted_at) VALUES (?, ?)", id, time.Now().Unix())
		return err
	})
}

// Erasure is a deleted site whose events are still being erased.
type Erasure struct {
	SiteID    string
	DeletedAt time.Time
}

func (s *Store) Erasures(ctx context.Context) ([]Erasure, error) {
	return database.List(ctx, s.db, func(r database.Scanner) (Erasure, error) {
		var e Erasure
		var at int64
		err := r.Scan(&e.SiteID, &at)
		e.DeletedAt = time.Unix(at, 0)
		return e, err
	}, "SELECT site_id, deleted_at FROM erasures")
}

func (s *Store) Erased(ctx context.Context, siteID string) error {
	return s.db.Exec(ctx, "DELETE FROM erasures WHERE site_id = ?", siteID)
}
