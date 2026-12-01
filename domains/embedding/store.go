// Package embedding is the domain of analytics shown inside other sites: keys, short-lived
// tokens and the widgets they allow.
package embedding

import (
	"context"
	"crypto/rand"
	"database/sql"
	"encoding/base64"
	"errors"
	"regexp"
	"strings"
	"time"

	"github.com/RyvrAnalytics/ryvr/platform/database"
)

const secretPrefix = "ryvr_embed_"

var Schema = database.Schema{Domain: "embedding", Steps: []string{`
CREATE TABLE embed_keys (
	id INTEGER PRIMARY KEY, public_id TEXT NOT NULL UNIQUE, name TEXT NOT NULL, secret TEXT NOT NULL, last_four TEXT NOT NULL,
	origins TEXT NOT NULL, site_ids TEXT, widgets TEXT NOT NULL, max_ttl INTEGER NOT NULL, creator TEXT NOT NULL,
	created_at INTEGER NOT NULL, last_used_at INTEGER
);
CREATE TABLE revoked_tokens (jti TEXT PRIMARY KEY, expires_at INTEGER NOT NULL);
`}}

// Key signs tokens. Its limits are ceilings: a token can only narrow them.
type Key struct {
	ID, PublicID, Name, Secret, LastFour string
	Origins                              []string
	SiteIDs                              []string // nil means every site
	Widgets                              []string
	MaxTTL                               int
	Creator                              string
	CreatedAt                            time.Time
	LastUsedAt                           *time.Time
}

var publicID = regexp.MustCompile(`^ek_[a-z0-9]{20}$`)

type Store struct{ db *database.DB }

func NewStore(db *database.DB) *Store { return &Store{db} }

const columns = "id, public_id, name, secret, last_four, origins, site_ids, widgets, max_ttl, creator, created_at, last_used_at FROM embed_keys"

func (s *Store) scan(row database.Scanner) (Key, error) {
	var k Key
	var secret string
	var origins, widgets, sites sql.NullString
	var created int64
	var used sql.NullInt64
	err := row.Scan(&k.ID, &k.PublicID, &k.Name, &secret, &k.LastFour, &origins, &sites, &widgets, &k.MaxTTL, &k.Creator, &created, &used)
	if err != nil {
		return k, err
	}
	k.CreatedAt, k.LastUsedAt = time.Unix(created, 0).UTC(), database.Time(used)
	var e1, e2, e3, e4 error
	k.Secret, e1 = s.db.Unseal(secret)
	k.Origins, e2 = database.Strings(origins)
	k.SiteIDs, e3 = database.Strings(sites)
	k.Widgets, e4 = database.Strings(widgets)
	return k, errors.Join(e1, e2, e3, e4)
}

func (s *Store) Keys(ctx context.Context) ([]Key, error) {
	return database.List(ctx, s.db, s.scan, "SELECT "+columns+" ORDER BY id DESC")
}

func (s *Store) Key(ctx context.Context, id string) (Key, error) {
	return database.One(ctx, s.db, s.scan, "SELECT "+columns+" WHERE id = ?", id)
}

func (s *Store) ByPublicID(ctx context.Context, id string) (Key, error) {
	if !publicID.MatchString(id) {
		return Key{}, database.ErrNotFound
	}
	return database.One(ctx, s.db, s.scan, "SELECT "+columns+" WHERE public_id = ?", id)
}

// Add fills in the public id and the secret. The secret is sealed, because RYVR has to
// recompute signatures with it.
func (s *Store) Add(ctx context.Context, k Key) (Key, error) {
	raw := make([]byte, 32)
	rand.Read(raw)
	k.Secret = secretPrefix + base64.RawURLEncoding.EncodeToString(raw)
	k.PublicID, k.LastFour = "ek_"+strings.ToLower(database.RandomString(20)), k.Secret[len(k.Secret)-4:]
	return k, s.db.Exec(ctx, "INSERT INTO embed_keys (public_id, name, secret, last_four, origins, site_ids, widgets, max_ttl, creator, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
		k.PublicID, k.Name, s.db.Seal(k.Secret), k.LastFour, database.JSON(k.Origins), database.JSONOrNull(k.SiteIDs), database.JSON(k.Widgets), k.MaxTTL, k.Creator, time.Now().Unix())
}

func (s *Store) Update(ctx context.Context, k Key) error {
	return s.db.ExecOne(ctx, "UPDATE embed_keys SET name = ?, origins = ?, site_ids = ?, widgets = ?, max_ttl = ? WHERE id = ?",
		k.Name, database.JSON(k.Origins), database.JSONOrNull(k.SiteIDs), database.JSON(k.Widgets), k.MaxTTL, k.ID)
}

func (s *Store) touch(ctx context.Context, k Key) error {
	if k.LastUsedAt != nil && time.Since(*k.LastUsedAt) < time.Minute {
		return nil
	}
	return s.db.Exec(ctx, "UPDATE embed_keys SET last_used_at = ? WHERE id = ?", time.Now().Unix(), k.ID)
}

func (s *Store) Delete(ctx context.Context, id string) error {
	return s.db.ExecOne(ctx, "DELETE FROM embed_keys WHERE id = ?", id)
}

func (s *Store) revoke(ctx context.Context, jti string, until time.Time) error {
	return s.db.Exec(ctx, "INSERT OR REPLACE INTO revoked_tokens (jti, expires_at) VALUES (?, ?)", database.Digest(jti), until.Unix())
}

func (s *Store) revoked(ctx context.Context, jti string) (bool, error) {
	var yes bool
	return yes, s.db.Row(ctx, "SELECT EXISTS (SELECT 1 FROM revoked_tokens WHERE jti = ?)", database.Digest(jti)).Scan(&yes)
}

// Purge forgets revocations of tokens that have expired anyway.
func (s *Store) Purge(ctx context.Context, now time.Time) error {
	return s.db.Exec(ctx, "DELETE FROM revoked_tokens WHERE expires_at <= ?", now.Unix())
}
