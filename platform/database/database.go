// Package database opens the SQLite file that holds settings and the event queue.
package database

import (
	"context"
	"crypto/cipher"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"time"

	"github.com/google/uuid"
	_ "modernc.org/sqlite"
)

// ErrNotFound reports a record that does not exist.
var ErrNotFound = errors.New("not found")

// Schema is one domain's tables. Steps run once, in order: never edit a released step, add another.
type Schema struct {
	Domain string
	Steps  []string
}

type DB struct {
	sql  *sql.DB
	seal cipher.AEAD
	// legacy is the app key that tokens moved from ryvr-php were stored with.
	legacy string
}

// Open creates or upgrades the file. A schema may refer to tables of the ones before it.
func Open(path string, schemas ...Schema) (*DB, error) {
	conn, err := sql.Open("sqlite", "file:"+path+"?_pragma=journal_mode(WAL)&_pragma=synchronous(NORMAL)&_pragma=busy_timeout(5000)&_pragma=foreign_keys(1)&_txlock=immediate")
	if err != nil {
		return nil, err
	}
	// SQLite has one writer; a single connection avoids lock contention.
	conn.SetMaxOpenConns(1)
	db := &DB{sql: conn}
	if err := db.migrate(schemas); err != nil {
		return nil, errors.Join(err, conn.Close())
	}
	if db.seal, err = openKey(path + ".key"); err != nil {
		return nil, errors.Join(err, conn.Close())
	}
	sealed, err := db.Setting(context.Background(), "legacy_tokens", "")
	if err == nil {
		db.legacy, err = db.Unseal(sealed)
	}
	if err != nil {
		return nil, errors.Join(err, conn.Close())
	}
	return db, nil
}

func (db *DB) migrate(schemas []Schema) error {
	ctx := context.Background()
	if err := db.Exec(ctx, `CREATE TABLE IF NOT EXISTS schema_versions (domain TEXT PRIMARY KEY, version INTEGER NOT NULL);
		CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);`); err != nil {
		return err
	}
	for _, s := range schemas {
		var version int
		err := db.sql.QueryRow("SELECT version FROM schema_versions WHERE domain = ?", s.Domain).Scan(&version)
		if err != nil && !errors.Is(err, sql.ErrNoRows) {
			return err
		}
		if version > len(s.Steps) {
			return fmt.Errorf("this data file was made by a newer version of RYVR (%s)", s.Domain)
		}
		for i := version; i < len(s.Steps); i++ {
			err := db.Tx(ctx, func(tx *sql.Tx) error {
				if _, err := tx.Exec(s.Steps[i]); err != nil {
					return fmt.Errorf("%s step %d: %w", s.Domain, i+1, err)
				}
				_, err := tx.Exec("INSERT INTO schema_versions (domain, version) VALUES (?1, ?2) ON CONFLICT (domain) DO UPDATE SET version = ?2", s.Domain, i+1)
				return err
			})
			if err != nil {
				return err
			}
		}
	}
	return nil
}

func (db *DB) Close() error { return db.sql.Close() }

func (db *DB) Ping(ctx context.Context) error {
	var n int
	return db.Row(ctx, "SELECT 1").Scan(&n)
}

func (db *DB) Row(ctx context.Context, q string, args ...any) *sql.Row {
	return db.sql.QueryRowContext(ctx, q, args...)
}

func (db *DB) Exec(ctx context.Context, q string, args ...any) error {
	_, err := db.sql.ExecContext(ctx, q, args...)
	return err
}

// ExecOne reports ErrNotFound when nothing matched.
func (db *DB) ExecOne(ctx context.Context, q string, args ...any) error {
	res, err := db.sql.ExecContext(ctx, q, args...)
	if err != nil {
		return err
	}
	if n, err := res.RowsAffected(); err != nil || n > 0 {
		return err
	}
	return ErrNotFound
}

// Insert returns the new row's id, or ErrNotFound when nothing was inserted.
func (db *DB) Insert(ctx context.Context, q string, args ...any) (int64, error) {
	res, err := db.sql.ExecContext(ctx, q, args...)
	if err != nil {
		return 0, err
	}
	if n, err := res.RowsAffected(); err != nil || n == 0 {
		return 0, errors.Join(err, ErrNotFound)
	}
	return res.LastInsertId()
}

func (db *DB) Tx(ctx context.Context, fn func(*sql.Tx) error) error {
	tx, err := db.sql.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	if err := fn(tx); err != nil {
		return errors.Join(err, tx.Rollback())
	}
	return tx.Commit()
}

// DurableTx is on disk when it returns, with everything before it, even if the power fails then.
func (db *DB) DurableTx(ctx context.Context, fn func(*sql.Tx) error) (err error) {
	// Only this transaction waits for the disk: others run on this connection before or after it.
	conn, err := db.sql.Conn(ctx)
	if err != nil {
		return err
	}
	defer func() { err = errors.Join(err, conn.Close()) }()
	// The connection is the only one, so it must be left as it was: not inside a transaction, and not
	// waiting for the disk each time, whatever happens to the caller's context or in fn.
	uncancelled := context.WithoutCancel(ctx)
	defer func() {
		_, e := conn.ExecContext(uncancelled, "PRAGMA synchronous = NORMAL")
		err = errors.Join(err, e)
	}()
	if _, err := conn.ExecContext(uncancelled, "PRAGMA synchronous = FULL"); err != nil {
		return err
	}
	tx, err := conn.BeginTx(uncancelled, nil)
	if err != nil {
		return err
	}
	defer func() { _ = tx.Rollback() }() // Does nothing after a commit.
	if err := fn(tx); err != nil {
		return err
	}
	return tx.Commit()
}

// Scanner is a row that can be read, from either a single-row or a list query.
type Scanner interface{ Scan(...any) error }

// One reads a single row and reports ErrNotFound when there is none.
func One[T any](ctx context.Context, db *DB, scan func(Scanner) (T, error), q string, args ...any) (T, error) {
	v, err := scan(db.Row(ctx, q, args...))
	if errors.Is(err, sql.ErrNoRows) {
		err = ErrNotFound
	}
	return v, err
}

// List reads every row. It never returns nil without an error, so JSON shows [].
func List[T any](ctx context.Context, db *DB, scan func(Scanner) (T, error), q string, args ...any) ([]T, error) {
	rows, err := db.sql.QueryContext(ctx, q, args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	out := []T{}
	for rows.Next() {
		v, err := scan(rows)
		if err != nil {
			return nil, err
		}
		out = append(out, v)
	}
	return out, rows.Err()
}

// Once returns a stored UUID, creating it the first time.
func (db *DB) Once(ctx context.Context, key string) (string, error) {
	if err := db.Exec(ctx, "INSERT OR IGNORE INTO meta (key, value) VALUES (?, ?)", key, uuid.Must(uuid.NewV7()).String()); err != nil {
		return "", err
	}
	var v string
	return v, db.Row(ctx, "SELECT value FROM meta WHERE key = ?", key).Scan(&v)
}

// Setting reads an install setting, or def when it was never set.
func (db *DB) Setting(ctx context.Context, key, def string) (string, error) {
	var v string
	err := db.Row(ctx, "SELECT value FROM meta WHERE key = ?", "setting."+key).Scan(&v)
	if errors.Is(err, sql.ErrNoRows) {
		return def, nil
	}
	return v, err
}

func (db *DB) SetSetting(ctx context.Context, key, value string) error {
	return db.Exec(ctx, "INSERT INTO meta (key, value) VALUES (?, ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value", "setting."+key, value)
}

// Time reads an optional Unix timestamp.
func Time(v sql.NullInt64) *time.Time {
	if !v.Valid {
		return nil
	}
	t := time.Unix(v.Int64, 0).UTC()
	return &t
}

// Unix writes an optional time.
func Unix(t *time.Time) any {
	if t == nil {
		return nil
	}
	return t.Unix()
}

// JSON writes a list; nil becomes [].
func JSON(v []string) string {
	if v == nil {
		v = []string{}
	}
	b, _ := json.Marshal(v)
	return string(b)
}

// JSONOrNull writes a list; nil becomes NULL.
func JSONOrNull(v []string) any {
	if v == nil {
		return nil
	}
	return JSON(v)
}

// Strings reads a list written by JSON or JSONOrNull.
func Strings(v sql.NullString) ([]string, error) {
	if !v.Valid {
		return nil, nil
	}
	out := []string{}
	return out, json.Unmarshal([]byte(v.String), &out)
}
