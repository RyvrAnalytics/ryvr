package ingestion

import (
	"context"
	"crypto/hmac"
	"crypto/rand"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"encoding/json"
	"errors"
	"time"

	"github.com/RyvrAnalytics/ryvr/platform/database"
)

// SecretPrefix starts the keys that servers use to send batches.
const SecretPrefix = "ryvr_sk_"

var Schema = database.Schema{Domain: "ingestion", Steps: []string{`
CREATE TABLE secret_keys (
	id INTEGER PRIMARY KEY, site_id TEXT NOT NULL REFERENCES sites(id) ON DELETE CASCADE,
	token_hash TEXT NOT NULL UNIQUE, last_four TEXT NOT NULL
);
CREATE TABLE daily_salts (day TEXT PRIMARY KEY, salt TEXT NOT NULL);
CREATE TABLE sessions (
	site_id TEXT NOT NULL, visitor_id TEXT NOT NULL, session_id TEXT NOT NULL, source TEXT NOT NULL, expires_at INTEGER NOT NULL,
	PRIMARY KEY (site_id, visitor_id)
) WITHOUT ROWID;
CREATE INDEX sessions_expiry ON sessions (expires_at);
-- AUTOINCREMENT: ids are never reused, so a batch's deduplication token stays unique.
CREATE TABLE queue (id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL, data TEXT NOT NULL);
CREATE TABLE seen_events (id TEXT PRIMARY KEY, expires_at INTEGER NOT NULL) WITHOUT ROWID;
`, `
-- Events the event store could not read, kept for a month.
CREATE TABLE rejected_events (id INTEGER PRIMARY KEY, data TEXT NOT NULL, reason TEXT NOT NULL, created_at INTEGER NOT NULL);
`}}

type Store struct {
	db *database.DB
	// Pepper is mixed into stored secret keys.
	Pepper string
}

func (s *Store) secretDigest(token string) string {
	if s.Pepper == "" {
		return database.Digest(token)
	}
	h := hmac.New(sha256.New, []byte(s.Pepper))
	h.Write([]byte(token))
	return hex.EncodeToString(h.Sum(nil))
}

func NewStore(db *database.DB) *Store { return &Store{db: db} }

// salt returns the day's salt, creating it the first time.
func (s *Store) salt(ctx context.Context, day string) (string, error) {
	if err := s.db.Exec(ctx, "INSERT OR IGNORE INTO daily_salts (day, salt) VALUES (?, ?)", day, rand.Text()+rand.Text()+rand.Text()); err != nil {
		return "", err
	}
	var v string
	return v, s.db.Row(ctx, "SELECT salt FROM daily_salts WHERE day = ?", day).Scan(&v)
}

// purge deletes salts older than yesterday and visits that have ended.
func (s *Store) purge(ctx context.Context, now time.Time) error {
	return errors.Join(
		s.db.Exec(ctx, "DELETE FROM daily_salts WHERE day < ?", now.UTC().AddDate(0, 0, -1).Format(time.DateOnly)),
		s.db.Exec(ctx, "DELETE FROM sessions WHERE expires_at <= ?", now.Unix()),
		s.db.Exec(ctx, "DELETE FROM seen_events WHERE expires_at <= ?", now.Unix()),
		s.db.Exec(ctx, "DELETE FROM rejected_events WHERE created_at <= ?", now.AddDate(0, 0, -30).Unix()),
	)
}

// session extends the visitor's session, or starts one with the given id and source.
func (s *Store) session(ctx context.Context, siteID, visitorID, newID, newSource string, now time.Time, timeout time.Duration) (id, source string, err error) {
	err = s.db.Row(ctx, `
		INSERT INTO sessions (site_id, visitor_id, session_id, source, expires_at) VALUES (?1, ?2, ?3, ?4, ?5)
		ON CONFLICT (site_id, visitor_id) DO UPDATE SET
			session_id = CASE WHEN expires_at > ?6 THEN session_id ELSE excluded.session_id END,
			source     = CASE WHEN expires_at > ?6 THEN source ELSE excluded.source END,
			expires_at = excluded.expires_at
		RETURNING session_id, source`,
		siteID, visitorID, newID, newSource, now.Add(timeout).Unix(), now.Unix()).Scan(&id, &source)
	return
}

// maxBatchBytes keeps one insert small enough for a small server.
const maxBatchBytes = 8 << 20

type entry struct {
	ID         int64
	Kind, Data string
}

func (s *Store) enqueue(ctx context.Context, kind, data string) error {
	return s.db.Exec(ctx, "INSERT INTO queue (kind, data) VALUES (?, ?)", kind, data)
}

// Ids have no gaps, so counting does not read every entry.
const queueLength = "SELECT ifnull((SELECT max(id) FROM queue) - (SELECT min(id) FROM queue) + 1, 0)"

// QueueLength counts the entries that are not written yet.
func (s *Store) QueueLength(ctx context.Context) (n int64, err error) {
	return n, s.db.Row(ctx, queueLength).Scan(&n)
}

// Holds says whether the queue still has something for a site.
func (s *Store) Holds(ctx context.Context, siteID string) (yes bool, err error) {
	return yes, s.db.Row(ctx, "SELECT EXISTS (SELECT 1 FROM queue WHERE instr(data, ?))", siteID).Scan(&yes)
}

// Forget removes what is kept here about a deleted site, except the queue.
func (s *Store) Forget(ctx context.Context, siteID string) error {
	return errors.Join(
		s.db.Exec(ctx, "DELETE FROM rejected_events WHERE instr(data, ?)", siteID),
		s.db.Exec(ctx, "DELETE FROM sessions WHERE site_id = ?", siteID),
	)
}

// nextBatch returns the oldest entries. The batch's end and a random token are remembered until
// done, so a retry after a crash covers exactly the same entries. The token is not made of ids:
// a restored backup repeats those.
func (s *Store) nextBatch(ctx context.Context, limit int) (entries []entry, token string, err error) {
	var some bool
	if err := s.db.Row(ctx, "SELECT EXISTS (SELECT 1 FROM queue)").Scan(&some); err != nil || !some {
		return nil, "", err
	}
	// The token must be on disk before the batch is sent, even if the power fails.
	err = s.db.DurableTx(ctx, func(tx *sql.Tx) error {
		if _, err := tx.ExecContext(ctx, "INSERT OR IGNORE INTO meta (key, value) SELECT 'batch_end', max(id) || '|' || ? FROM (SELECT id, sum(length(data)) OVER (ORDER BY id) - length(data) AS before FROM (SELECT id, data FROM queue ORDER BY id LIMIT ?)) WHERE before < ? HAVING max(id) IS NOT NULL", rand.Text(), limit, maxBatchBytes); err != nil {
			return err
		}
		if err := tx.QueryRowContext(ctx, "SELECT value FROM meta WHERE key = 'batch_end'").Scan(&token); err != nil {
			return err
		}
		rows, err := tx.QueryContext(ctx, "SELECT id, kind, data FROM queue WHERE id <= (SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'batch_end') ORDER BY id")
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var e entry
			if err := rows.Scan(&e.ID, &e.Kind, &e.Data); err != nil {
				return err
			}
			entries = append(entries, e)
		}
		return rows.Err()
	})
	if err != nil || len(entries) == 0 {
		return nil, "", err
	}
	install, err := s.db.Once(ctx, "install_id")
	b, _ := json.Marshal([]any{install, token})
	return entries, string(b), err
}

// bytes is the size of what the data file holds.
func (s *Store) bytes(ctx context.Context) (n int64, err error) {
	return n, s.db.Row(ctx, "SELECT (SELECT page_count FROM pragma_page_count()) * (SELECT page_size FROM pragma_page_size()) - (SELECT freelist_count FROM pragma_freelist_count()) * (SELECT page_size FROM pragma_page_size())").Scan(&n)
}

type rejection struct{ data, reason string }

// maxRejected bounds the events kept for looking at.
const maxRejected = 10_000

// done removes a written batch and keeps the events that could not be read.
func (s *Store) done(ctx context.Context, lastID int64, rejected []rejection) error {
	return s.db.Tx(ctx, func(tx *sql.Tx) error {
		for _, r := range rejected {
			if _, err := tx.ExecContext(ctx, "INSERT INTO rejected_events (data, reason, created_at) SELECT ?, ?, ? WHERE (SELECT count(*) FROM rejected_events) < ?", r.data, r.reason, time.Now().Unix(), maxRejected); err != nil {
				return err
			}
		}
		if _, err := tx.ExecContext(ctx, "DELETE FROM queue WHERE id <= ?", lastID); err != nil {
			return err
		}
		_, err := tx.ExecContext(ctx, "DELETE FROM meta WHERE key = 'batch_end'")
		return err
	})
}

// SecretKey sends batches from a server. Only a digest is stored.
type SecretKey struct{ ID, LastFour string }

func (s *Store) SecretKeys(ctx context.Context, siteID string) ([]SecretKey, error) {
	return database.List(ctx, s.db, func(r database.Scanner) (SecretKey, error) {
		var k SecretKey
		return k, r.Scan(&k.ID, &k.LastFour)
	}, "SELECT id, last_four FROM secret_keys WHERE site_id = ? ORDER BY id", siteID)
}

// AddSecretKey returns the plain key. replace names an older key to remove.
func (s *Store) AddSecretKey(ctx context.Context, siteID, replace string) (string, error) {
	plain := SecretPrefix + database.RandomString(40)
	return plain, s.db.Tx(ctx, func(tx *sql.Tx) error {
		if replace != "" {
			res, err := tx.ExecContext(ctx, "DELETE FROM secret_keys WHERE site_id = ? AND id = ?", siteID, replace)
			if err != nil {
				return err
			}
			if n, _ := res.RowsAffected(); n == 0 {
				return database.ErrNotFound
			}
		}
		_, err := tx.ExecContext(ctx, "INSERT INTO secret_keys (site_id, token_hash, last_four) VALUES (?, ?, ?)", siteID, s.secretDigest(plain), plain[len(plain)-4:])
		return err
	})
}

func (s *Store) DeleteSecretKey(ctx context.Context, siteID, id string) error {
	return s.db.ExecOne(ctx, "DELETE FROM secret_keys WHERE site_id = ? AND id = ?", siteID, id)
}

// siteForSecret returns "" when the key does not exist.
func (s *Store) siteForSecret(ctx context.Context, token string) (string, error) {
	var id string
	current, legacy := s.db.Digests(token)
	err := s.db.Row(ctx, "SELECT site_id FROM secret_keys WHERE token_hash IN (?, ?, ?)", s.secretDigest(token), current, legacy).Scan(&id)
	if errors.Is(err, sql.ErrNoRows) {
		return "", nil
	}
	return id, err
}

// claimEvent is true the first time a site sends an event id.
func (s *Store) claimEvent(ctx context.Context, siteID, eventID string, until time.Time) (bool, error) {
	err := s.db.ExecOne(ctx, "INSERT OR IGNORE INTO seen_events (id, expires_at) VALUES (?, ?)", database.Digest(siteID+":"+eventID), until.Unix())
	if errors.Is(err, database.ErrNotFound) {
		return false, nil
	}
	return err == nil, err
}

func (s *Store) releaseEvent(ctx context.Context, siteID, eventID string) error {
	return s.db.Exec(ctx, "DELETE FROM seen_events WHERE id = ?", database.Digest(siteID+":"+eventID))
}
