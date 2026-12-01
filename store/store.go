// Package store keeps settings and the event queue in one SQLite file.
package store

import (
	"context"
	"crypto/rand"
	"database/sql"
	"encoding/json"
	"errors"
	"strings"
	"time"

	"github.com/google/uuid"
	_ "modernc.org/sqlite"
)

const IngestPrefix = "ryvr_ingest_"

const schema = `
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS sites (
	id TEXT PRIMARY KEY, name TEXT NOT NULL, domain TEXT NOT NULL, ingest_key TEXT NOT NULL UNIQUE,
	allowed_hostnames TEXT NOT NULL DEFAULT '[]', hash_routing INTEGER NOT NULL DEFAULT 0,
	created_at TEXT NOT NULL, archived_at TEXT
);
CREATE TABLE IF NOT EXISTS exclusion_rules (
	id INTEGER PRIMARY KEY, site_id TEXT REFERENCES sites(id) ON DELETE CASCADE,
	field TEXT NOT NULL, operator TEXT NOT NULL, value TEXT NOT NULL, enabled INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE IF NOT EXISTS daily_salts (day TEXT PRIMARY KEY, salt TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS sessions (
	site_id TEXT NOT NULL, visitor_id TEXT NOT NULL, session_id TEXT NOT NULL, source TEXT NOT NULL, expires_at INTEGER NOT NULL,
	PRIMARY KEY (site_id, visitor_id)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS sessions_expiry ON sessions (expires_at);
-- AUTOINCREMENT: ids are never reused, so a batch's deduplication token stays unique.
CREATE TABLE IF NOT EXISTS queue (id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL, data TEXT NOT NULL);
`

type Store struct {
	db *sql.DB
	// OrganizationID is this install's single organization, as stored on events.
	OrganizationID string
}

type Site struct {
	ID, Name, Domain, IngestKey string
	AllowedHostnames            []string
	HashRouting                 bool
}

type Rule struct{ Field, Operator, Value string }

func Open(path string) (*Store, error) {
	db, err := sql.Open("sqlite", "file:"+path+"?_pragma=journal_mode(WAL)&_pragma=synchronous(NORMAL)&_pragma=busy_timeout(5000)&_pragma=foreign_keys(1)&_txlock=immediate")
	if err != nil {
		return nil, err
	}
	// SQLite has one writer; a single connection avoids lock contention.
	db.SetMaxOpenConns(1)
	if _, err := db.Exec(schema); err != nil {
		return nil, errors.Join(err, db.Close())
	}
	s := &Store{db: db}
	if s.OrganizationID, err = s.once("organization_id"); err != nil {
		return nil, errors.Join(err, db.Close())
	}
	return s, nil
}

func (s *Store) Close() error { return s.db.Close() }

func (s *Store) Ping(ctx context.Context) error {
	var n int
	return s.db.QueryRowContext(ctx, "SELECT 1").Scan(&n)
}

// once returns a stored UUID, creating it the first time.
func (s *Store) once(key string) (string, error) {
	if _, err := s.db.Exec("INSERT OR IGNORE INTO meta (key, value) VALUES (?, ?)", key, uuid.Must(uuid.NewV7()).String()); err != nil {
		return "", err
	}
	var v string
	return v, s.db.QueryRow("SELECT value FROM meta WHERE key = ?", key).Scan(&v)
}

func (s *Store) AddSite(ctx context.Context, name, domain string) (Site, error) {
	site := Site{ID: uuid.Must(uuid.NewV7()).String(), Name: name, Domain: domain, IngestKey: IngestPrefix + strings.ToLower(rand.Text()[:24])}
	_, err := s.db.ExecContext(ctx, "INSERT INTO sites (id, name, domain, ingest_key, created_at) VALUES (?, ?, ?, ?, ?)",
		site.ID, site.Name, site.Domain, site.IngestKey, time.Now().UTC().Format(time.RFC3339))
	return site, err
}

// SiteByKey returns nil when no active site has the key.
func (s *Store) SiteByKey(ctx context.Context, key string) (*Site, error) {
	var site Site
	var hosts string
	err := s.db.QueryRowContext(ctx, "SELECT id, name, domain, ingest_key, allowed_hostnames, hash_routing FROM sites WHERE ingest_key = ? AND archived_at IS NULL", key).
		Scan(&site.ID, &site.Name, &site.Domain, &site.IngestKey, &hosts, &site.HashRouting)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	return &site, json.Unmarshal([]byte(hosts), &site.AllowedHostnames)
}

func (s *Store) AddRule(ctx context.Context, siteID string, r Rule) error {
	_, err := s.db.ExecContext(ctx, "INSERT INTO exclusion_rules (site_id, field, operator, value) VALUES (NULLIF(?, ''), ?, ?, ?)", siteID, r.Field, r.Operator, r.Value)
	return err
}

// Rules returns the site's enabled rules and the install-wide ones.
func (s *Store) Rules(ctx context.Context, siteID string) ([]Rule, error) {
	rows, err := s.db.QueryContext(ctx, "SELECT field, operator, value FROM exclusion_rules WHERE enabled = 1 AND (site_id IS NULL OR site_id = ?)", siteID)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []Rule
	for rows.Next() {
		var r Rule
		if err := rows.Scan(&r.Field, &r.Operator, &r.Value); err != nil {
			return nil, err
		}
		out = append(out, r)
	}
	return out, rows.Err()
}

// Salt returns the day's salt, creating it the first time.
func (s *Store) Salt(ctx context.Context, day string) (string, error) {
	if _, err := s.db.ExecContext(ctx, "INSERT OR IGNORE INTO daily_salts (day, salt) VALUES (?, ?)", day, rand.Text()+rand.Text()+rand.Text()); err != nil {
		return "", err
	}
	var v string
	return v, s.db.QueryRowContext(ctx, "SELECT salt FROM daily_salts WHERE day = ?", day).Scan(&v)
}

// Purge deletes salts older than yesterday and sessions that have ended.
func (s *Store) Purge(ctx context.Context, now time.Time) error {
	_, err := s.db.ExecContext(ctx, "DELETE FROM daily_salts WHERE day < ?", now.UTC().AddDate(0, 0, -1).Format(time.DateOnly))
	_, err2 := s.db.ExecContext(ctx, "DELETE FROM sessions WHERE expires_at <= ?", now.Unix())
	return errors.Join(err, err2)
}

// Session extends the visitor's session, or starts one with the given id and source.
func (s *Store) Session(ctx context.Context, siteID, visitorID, newID, newSource string, now time.Time, timeout time.Duration) (id, source string, err error) {
	err = s.db.QueryRowContext(ctx, `
		INSERT INTO sessions (site_id, visitor_id, session_id, source, expires_at) VALUES (?1, ?2, ?3, ?4, ?5)
		ON CONFLICT (site_id, visitor_id) DO UPDATE SET
			session_id = CASE WHEN expires_at > ?6 THEN session_id ELSE excluded.session_id END,
			source     = CASE WHEN expires_at > ?6 THEN source ELSE excluded.source END,
			expires_at = excluded.expires_at
		RETURNING session_id, source`,
		siteID, visitorID, newID, newSource, now.Add(timeout).Unix(), now.Unix()).Scan(&id, &source)
	return
}

type Entry struct {
	ID         int64
	Kind, Data string
}

func (s *Store) Enqueue(ctx context.Context, kind, data string) error {
	_, err := s.db.ExecContext(ctx, "INSERT INTO queue (kind, data) VALUES (?, ?)", kind, data)
	return err
}

func (s *Store) QueueLength(ctx context.Context) (n int64, err error) {
	return n, s.db.QueryRowContext(ctx, "SELECT count(*) FROM queue").Scan(&n)
}

// NextBatch returns the oldest entries. The batch's end is remembered until Done, so a
// retry after a crash covers exactly the same entries and gets the same token.
func (s *Store) NextBatch(ctx context.Context, limit int) (entries []Entry, token string, err error) {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return nil, "", err
	}
	defer tx.Rollback()
	if _, err = tx.ExecContext(ctx, "INSERT OR IGNORE INTO meta (key, value) SELECT 'batch_end', max(id) FROM (SELECT id FROM queue ORDER BY id LIMIT ?) HAVING max(id) IS NOT NULL", limit); err != nil {
		return nil, "", err
	}
	rows, err := tx.QueryContext(ctx, "SELECT id, kind, data FROM queue WHERE id <= (SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'batch_end') ORDER BY id")
	if err != nil {
		return nil, "", err
	}
	defer rows.Close()
	for rows.Next() {
		var e Entry
		if err = rows.Scan(&e.ID, &e.Kind, &e.Data); err != nil {
			return nil, "", err
		}
		entries = append(entries, e)
	}
	if err = rows.Err(); err != nil || len(entries) == 0 {
		return nil, "", err
	}
	if err = tx.Commit(); err != nil {
		return nil, "", err
	}
	install, err := s.once("install_id")
	b, _ := json.Marshal([]any{install, entries[0].ID, entries[len(entries)-1].ID})
	return entries, string(b), err
}

// Done removes a written batch.
func (s *Store) Done(ctx context.Context, lastID int64) error {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if _, err := tx.ExecContext(ctx, "DELETE FROM queue WHERE id <= ?", lastID); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, "DELETE FROM meta WHERE key = 'batch_end'"); err != nil {
		return err
	}
	return tx.Commit()
}
