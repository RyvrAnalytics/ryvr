package database

import (
	"context"
	"errors"
	"path/filepath"
	"testing"
)

func TestSchemasUpgradeOnce(t *testing.T) {
	ctx, path := context.Background(), filepath.Join(t.TempDir(), "a.db")
	one := Schema{"one", []string{"CREATE TABLE a (id INTEGER PRIMARY KEY, v TEXT NOT NULL)"}}
	db, err := Open(path, one)
	if err != nil {
		t.Fatal(err)
	}
	if err := db.Exec(ctx, "INSERT INTO a (v) VALUES ('kept')"); err != nil {
		t.Fatal(err)
	}
	sealed := db.Seal("secret")
	db.Close()

	one.Steps = append(one.Steps, "ALTER TABLE a ADD COLUMN w TEXT NOT NULL DEFAULT 'x'")
	db, err = Open(path, one, Schema{"two", []string{"CREATE TABLE b (a_id INTEGER REFERENCES a(id))"}})
	if err != nil {
		t.Fatal(err)
	}
	var v, w string
	if err := db.Row(ctx, "SELECT v, w FROM a").Scan(&v, &w); err != nil || v != "kept" || w != "x" {
		t.Fatal(v, w, err)
	}
	if got, err := db.Unseal(sealed); err != nil || got != "secret" {
		t.Fatal(got, err)
	}
	if err := db.Exec(ctx, "INSERT INTO b (a_id) VALUES (99)"); err == nil {
		t.Fatal("foreign keys are off")
	}
	if err := db.ExecOne(ctx, "DELETE FROM a WHERE id = 99"); !errors.Is(err, ErrNotFound) {
		t.Fatal(err)
	}
	db.Close()

	one.Steps = one.Steps[:1]
	if _, err := Open(path, one); err == nil {
		t.Fatal("an older program opened a newer file")
	}
}

func TestAFailedStepChangesNothing(t *testing.T) {
	path := filepath.Join(t.TempDir(), "a.db")
	bad := Schema{"bad", []string{"CREATE TABLE c (id INTEGER); CREATE TABLE c (id INTEGER)"}}
	if _, err := Open(path, bad); err == nil {
		t.Fatal("expected an error")
	}
	db, err := Open(path, Schema{"bad", []string{"CREATE TABLE c (id INTEGER)"}})
	if err != nil {
		t.Fatal(err)
	}
	db.Close()
}

func TestRandomString(t *testing.T) {
	a, b := RandomString(40), RandomString(40)
	if len(a) != 40 || a == b {
		t.Fatal(a, b)
	}
}
