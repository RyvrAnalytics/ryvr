package ingestion

import (
	"context"
	"path/filepath"
	"strings"
	"testing"

	"github.com/RyvrAnalytics/ryvr/domains/sites"
	"github.com/RyvrAnalytics/ryvr/platform/database"
)

// Anyone may ask for /health, so counting a long queue must not read it.
func TestQueueLengthDoesNotScan(t *testing.T) {
	db, err := database.Open(filepath.Join(t.TempDir(), "ryvr.db"), sites.Schema, Schema)
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	steps, err := database.List(context.Background(), db, func(r database.Scanner) (string, error) {
		var id, parent, unused int
		var detail string
		return detail, r.Scan(&id, &parent, &unused, &detail)
	}, "EXPLAIN QUERY PLAN "+queueLength)
	plan := strings.Join(steps, "; ")
	if err != nil || strings.Contains(plan, "SCAN queue") || !strings.Contains(plan, "SEARCH queue") {
		t.Errorf("%s %v", plan, err)
	}
}
