package database

import (
	"context"
	"database/sql"
	"path/filepath"
	"testing"
	"time"
)

func TestDurableTxLeavesTheConnectionAsItWas(t *testing.T) {
	db, err := Open(filepath.Join(t.TempDir(), "ryvr.db"))
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	check := func(what string) {
		t.Helper()
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		var level int
		if err := db.Row(ctx, "PRAGMA synchronous").Scan(&level); err != nil || level != 1 {
			t.Fatalf("%s: synchronous is %d (%v)", what, level, err)
		}
	}
	insert := func(tx *sql.Tx) error {
		_, err := tx.Exec("INSERT INTO meta (key, value) VALUES ('x', 'y')")
		return err
	}
	if err := db.DurableTx(context.Background(), insert); err != nil {
		t.Fatal(err)
	}
	check("committed")
	if err := db.DurableTx(context.Background(), insert); err == nil {
		t.Error("a duplicate was accepted")
	}
	check("failed")
	for range 300 {
		ctx, cancel := context.WithCancel(context.Background())
		go cancel()
		_ = db.DurableTx(ctx, func(tx *sql.Tx) error { _, err := tx.Exec("UPDATE meta SET value = 'z'"); return err })
		check("cancelled")
	}
	func() {
		defer func() { _ = recover() }()
		_ = db.DurableTx(context.Background(), func(*sql.Tx) error { panic("x") })
	}()
	check("panicked")
}
