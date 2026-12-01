package clickhouse

import (
	"context"
	"os"
	"testing"
)

func TestStatementsSkipsCommentsAndBlanks(t *testing.T) {
	got := statements("-- note; not SQL\nSELECT 1;\n\nSELECT 2\n;\n")
	if len(got) != 2 || got[0] != "SELECT 1" || got[1] != "SELECT 2" {
		t.Fatalf("got %q", got)
	}
}

func TestOlderThan(t *testing.T) {
	for v, want := range map[string]bool{"24.7.9.1": true, "24.8.1.1": false, "25.1": false, "23.12": true, "24": true} {
		if olderThan(v, "24.8") != want {
			t.Errorf("olderThan(%s) != %v", v, want)
		}
	}
}

// Runs only against a real server, because the point is that ClickHouse accepts the SQL.
func TestMigrateIsIdempotent(t *testing.T) {
	base := os.Getenv("RYVR_TEST_CLICKHOUSE_URL")
	if base == "" {
		t.Skip("RYVR_TEST_CLICKHOUSE_URL is not set")
	}
	ctx := context.Background()
	admin := New(base, "default", os.Getenv("RYVR_TEST_CLICKHOUSE_USER"), os.Getenv("RYVR_TEST_CLICKHOUSE_PASSWORD"))
	for _, sql := range []string{"DROP DATABASE IF EXISTS ryvr_go_test", "CREATE DATABASE ryvr_go_test"} {
		if _, err := admin.Exec(ctx, sql, nil); err != nil {
			t.Fatal(err)
		}
	}
	c := New(base, "ryvr_go_test", admin.user, admin.password)
	first, err := c.Migrate(ctx)
	if err != nil || len(first) != 5 {
		t.Fatalf("first run: %v %v", first, err)
	}
	second, err := c.Migrate(ctx)
	if err != nil || len(second) != 0 {
		t.Fatalf("second run: %v %v", second, err)
	}
	in := "tab\t newline\n back\\slash 'quote' é"
	out, err := c.Exec(ctx, "SELECT {v:String} = concat('tab', char(9), ' newline', char(10), ' back', char(92), 'slash ', char(39), 'quote', char(39), ' é')", map[string]string{"v": in})
	if err != nil || out != "1\n" {
		t.Fatalf("parameter round trip: %q %v", out, err)
	}
}
