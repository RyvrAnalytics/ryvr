package clickhouse

import (
	"context"
	"embed"
	"fmt"
	"io/fs"
	"path"
	"slices"
	"strconv"
	"strings"
)

const minimumVersion = "24.8"

//go:embed migrations/*.sql
var migrations embed.FS

// Migrate applies the versioned SQL files in order. The ledger table and the
// migration names match the PHP app, so either one can take over a database.
func (c *Client) Migrate(ctx context.Context) ([]string, error) {
	version, err := c.Version(ctx)
	if err != nil {
		return nil, err
	}
	if olderThan(version, minimumVersion) {
		return nil, fmt.Errorf("ClickHouse %s is not supported. RYVR needs %s or newer", version, minimumVersion)
	}
	if _, err := c.Exec(ctx, "CREATE TABLE IF NOT EXISTS ryvr_migrations (name String, applied_at DateTime DEFAULT now()) ENGINE = MergeTree ORDER BY name", nil); err != nil {
		return nil, err
	}
	out, err := c.Exec(ctx, "SELECT name FROM ryvr_migrations FORMAT TSV", nil)
	if err != nil {
		return nil, err
	}
	done := strings.Fields(out)

	files, err := fs.Glob(migrations, "migrations/*.sql")
	if err != nil {
		return nil, err
	}
	slices.Sort(files)

	var applied []string
	for _, file := range files {
		name := strings.TrimSuffix(path.Base(file), ".sql")
		if slices.Contains(done, name) {
			continue
		}
		sql, err := migrations.ReadFile(file)
		if err != nil {
			return applied, err
		}
		for _, stmt := range statements(string(sql)) {
			if _, err := c.Exec(ctx, stmt, nil); err != nil {
				return applied, fmt.Errorf("%s: %w", name, err)
			}
		}
		if _, err := c.Exec(ctx, "INSERT INTO ryvr_migrations (name) SELECT {name:String}", map[string]string{"name": name}); err != nil {
			return applied, err
		}
		applied = append(applied, name)
	}
	return applied, nil
}

func statements(sql string) []string {
	var kept []string
	for line := range strings.Lines(sql) {
		if !strings.HasPrefix(strings.TrimSpace(line), "--") {
			kept = append(kept, line)
		}
	}
	var out []string
	for _, s := range strings.Split(strings.Join(kept, ""), ";") {
		if s = strings.TrimSpace(s); s != "" {
			out = append(out, s)
		}
	}
	return out
}

func olderThan(version, minimum string) bool {
	v, m := strings.Split(version, "."), strings.Split(minimum, ".")
	for i := range m {
		var a int
		if i < len(v) {
			a, _ = strconv.Atoi(v[i])
		}
		b, _ := strconv.Atoi(m[i])
		if a != b {
			return a < b
		}
	}
	return false
}
