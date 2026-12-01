package importphp

import (
	"bytes"
	"context"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/RyvrAnalytics/ryvr/domains/identity"
	"github.com/RyvrAnalytics/ryvr/platform/config"
	"github.com/RyvrAnalytics/ryvr/server"
	"github.com/jackc/pgx/v5"
	"golang.org/x/crypto/bcrypt"
)

// The tables of ryvr-php, as far as the import reads them.
const oldSchema = `
DROP SCHEMA IF EXISTS ryvr_import_test CASCADE; CREATE SCHEMA ryvr_import_test;
CREATE TABLE organizations (id uuid PRIMARY KEY, name varchar(255), slug varchar(255), timezone varchar(255), mcp_enabled boolean);
CREATE TABLE users (id bigserial PRIMARY KEY, name varchar(255), email varchar(255), password varchar(255), two_factor_secret text, two_factor_recovery_codes text, two_factor_confirmed_at timestamp);
CREATE TABLE organization_user (organization_id uuid, user_id bigint, role varchar(20), project_access varchar(20));
CREATE TABLE projects (id uuid PRIMARY KEY, organization_id uuid, name varchar(255), domain varchar(255), allowed_hostnames json, timezone varchar(255), environment varchar(20), ingest_key varchar(64), settings json, archived_at timestamp, created_at timestamp);
CREATE TABLE goals (organization_id uuid, project_id uuid, name varchar(255), type varchar(20), value varchar(500), created_at timestamp);
CREATE TABLE exclusion_rules (organization_id uuid, project_id uuid, field varchar(20), operator varchar(20), value varchar(500), note varchar(255), enabled boolean, created_at timestamp);
CREATE TABLE api_keys (organization_id uuid, user_id bigint, name varchar(255), type varchar(10), token_hash varchar(64), last_four varchar(4), scopes json, project_ids json, last_used_at timestamp, expires_at timestamp, revoked_at timestamp, created_at timestamp);
CREATE TABLE secret_ingest_keys (project_id uuid, token_hash varchar(64), last_four varchar(4), revoked_at timestamp);
CREATE TABLE embed_keys (organization_id uuid, public_id varchar(40), name varchar(255), secret text, last_four varchar(4), allowed_origins json, project_ids json, widgets json, max_ttl_seconds int, max_period_days int, rate_limit_per_minute int, revoked_at timestamp, created_at timestamp);
CREATE TABLE daily_salts (day date PRIMARY KEY, salt varchar(64));
`

type writerFunc func([]byte) (int, error)

func (f writerFunc) Write(b []byte) (int, error) { return f(b) }

func TestRun(t *testing.T) {
	base := os.Getenv("RYVR_TEST_POSTGRES_URL")
	if base == "" {
		t.Skip("RYVR_TEST_POSTGRES_URL is not set")
	}
	// Everything happens in a schema of its own.
	u, err := url.Parse(base)
	if err != nil {
		t.Fatal(err)
	}
	q := u.Query()
	q.Set("search_path", "ryvr_import_test")
	u.RawQuery = q.Encode()
	dsn := u.String()

	ctx := context.Background()
	pg, err := pgx.Connect(ctx, dsn)
	if err != nil {
		t.Fatal(err)
	}
	defer pg.Close(ctx)
	if _, err := pg.Exec(ctx, oldSchema); err != nil {
		t.Fatal(err)
	}
	put := func(sql string, args ...any) {
		t.Helper()
		if _, err := pg.Exec(ctx, sql, args...); err != nil {
			t.Fatal(err)
		}
	}
	const (
		org    = "01900000-0000-7000-8000-000000000001"
		other  = "01900000-0000-7000-8000-000000000002"
		site   = "01900000-0000-7000-8000-000000000003"
		theirs = "01900000-0000-7000-8000-000000000004"
	)
	hash, _ := bcrypt.GenerateFromPassword([]byte("an old password"), bcrypt.MinCost)
	old := strings.Replace(string(hash), "$2a$", "$2y$", 1) // How PHP writes it.
	put("INSERT INTO organizations VALUES ($1, 'Example', 'example', 'Europe/Paris', true), ($2, 'Other', 'other', 'UTC', true)", org, other)
	put("INSERT INTO users VALUES (1, 'Ada', 'ada@example.com', $1, $2, $3, now())", old, vectors["GEZDGNBVGY3TQOJQ"], vectors[`["one-two","three-four"]`])
	put("INSERT INTO users (id, name, email, password) VALUES (2, 'Limited', 'limited@example.com', $1), (3, 'Biller', 'biller@example.com', $1), (4, 'Stranger', 'stranger@example.com', $1)", old)
	put("INSERT INTO organizations VALUES ('01900000-0000-7000-8000-000000000009', 'Clash', 'clash', 'UTC', true)")
	put("INSERT INTO users VALUES (5, 'Codeless', 'codeless@example.com', $1, $2, NULL, now()), (6, 'Twin', 'twin@example.com', $1, NULL, NULL, NULL), (7, 'Twin', 'TWIN@example.com', $1, NULL, NULL, NULL)", old, vectors["GEZDGNBVGY3TQOJQ"])
	put("INSERT INTO organization_user VALUES ($1, 5, 'viewer', 'all'), ('01900000-0000-7000-8000-000000000009', 6, 'owner', 'all'), ('01900000-0000-7000-8000-000000000009', 7, 'viewer', 'all')", org)
	put("INSERT INTO organization_user VALUES ($1, 1, 'owner', 'all'), ($1, 2, 'viewer', 'granted_only'), ($1, 3, 'billing', 'all'), ($2, 4, 'owner', 'all')", org, other)
	put(`INSERT INTO projects VALUES ($1, $2, 'Site', 'example.com', '["*.example.com"]', 'UTC', 'production', 'ryvr_ingest_x', '{"hash_routing":true}', NULL, now())`, site, org)
	put(`INSERT INTO projects VALUES ($1, $2, 'Theirs', 'other.com', NULL, 'UTC', 'production', 'ryvr_ingest_y', '[]', NULL, now())`, theirs, other)
	put("INSERT INTO goals VALUES ($1, $2, 'Signup', 'event', 'Signup', now())", org, site)
	put(`INSERT INTO exclusion_rules VALUES ($1, NULL, 'path', 'regex', '^/(?=x)', NULL, true, now()), ($1, $2, 'path', 'starts_with', '/admin', 'ours', true, now())`, org, site)
	put(`INSERT INTO api_keys (organization_id, user_id, name, type, token_hash, last_four, scopes, created_at, revoked_at) VALUES
		($1, NULL, 'live', 'org', 'h1', 'abcd', '["analytics:read","no:such"]', now(), NULL),
		($1, 2, 'personal', 'pat', 'h2', 'abcd', '["analytics:read"]', now(), NULL),
		($1, NULL, 'revoked', 'org', 'h3', 'abcd', '["analytics:read"]', now(), now())`, org)
	put("INSERT INTO secret_ingest_keys VALUES ($1, 's1', 'abcd', NULL), ($1, 's2', 'abcd', now())", site)
	for name, days := range map[string]int{"whole": 400, "brief": 30} {
		put(`INSERT INTO embed_keys VALUES ($1, $2, $3, $4, 'abcd', '["https://app.example"]', NULL, '["kpi"]', 600, $5, 600, NULL, now())`, org, "ryvr_embed_"+name, name, vectors["ryvr_embed_plain"], days)
	}
	put("INSERT INTO daily_salts VALUES (current_date, 'salty')")

	fresh := func() *server.Server {
		cfg := config.FromEnv()
		cfg.DataFile, cfg.ClickHouse.URL = filepath.Join(t.TempDir(), "ryvr.db"), "http://127.0.0.1:1"
		s, err := server.New(cfg)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { s.Close() })
		return s
	}
	var out bytes.Buffer
	if err := Run(ctx, fresh(), dsn, testKey, "", &out); err == nil || !strings.Contains(err.Error(), "example") {
		t.Errorf("two organizations, none chosen: %v", err)
	}
	if err := Run(ctx, fresh(), dsn, "base64:AQECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=", "example", &out); err == nil {
		t.Error("the wrong app key was accepted")
	}
	// Two people who differ only by case cannot both move, so nobody does.
	empty := func(s *server.Server, want int) {
		t.Helper()
		var users, meta int
		e1 := s.DB.Row(ctx, "SELECT count(*) FROM users").Scan(&users)
		e2 := s.DB.Row(ctx, "SELECT count(*) FROM meta WHERE key LIKE 'setting.%'").Scan(&meta)
		if users != want || meta != 0 || e1 != nil || e2 != nil {
			t.Errorf("left behind: %d users, %d settings %v %v", users, meta, e1, e2)
		}
	}
	twins := fresh()
	if err := Run(ctx, twins, dsn, testKey, "clash", &out); err == nil || !strings.Contains(err.Error(), "nothing was imported") {
		t.Errorf("twins: %v", err)
	}
	empty(twins, 0)
	// Someone claims the install while the import is reading.
	claimed := fresh()
	if err := Run(ctx, claimed, dsn, testKey, "example", writerFunc(func(b []byte) (int, error) {
		if strings.HasPrefix(string(b), "Members") {
			if _, err := claimed.Identity.AddFirstOwner(ctx, "Eve", "eve@example.com", "a long enough password"); err != nil {
				t.Error(err)
			}
			// An id that no imported account has, so only the check itself can stop the import.
			if err := claimed.DB.Exec(ctx, "UPDATE users SET id = 99"); err != nil {
				t.Error(err)
			}
		}
		return len(b), nil
	})); err == nil {
		t.Error("imported beside a stranger")
	}
	empty(claimed, 1)
	out.Reset()
	s := fresh()
	if err := Run(ctx, s, dsn, testKey, "example", &out); err != nil {
		t.Fatal(err)
	}
	for table, want := range map[string]int{
		"users": 2, "sites": 1, "sites WHERE hash_routing": 1, "goals": 1, "exclusion_rules": 2, "exclusion_rules WHERE enabled": 1,
		"api_keys": 1, "secret_keys": 1, "embed_keys": 1, "embed_keys WHERE name = 'whole'": 1, "daily_salts": 1,
	} {
		var got int
		if err := s.DB.Row(ctx, "SELECT count(*) FROM "+table).Scan(&got); err != nil || got != want {
			t.Errorf("%s: %d, want %d (%v)", table, got, want, err)
		}
	}
	ada, err := s.Identity.UserByEmail(ctx, "ADA@example.com")
	if err != nil || !ada.CheckPassword("an old password") || ada.Role != identity.Owner || !ada.TOTPConfirmed || ada.TOTPSecret != "GEZDGNBVGY3TQOJQ" {
		t.Errorf("%+v %v", ada, err)
	}
	if u, err := s.Identity.UserByEmail(ctx, "codeless@example.com"); err != nil || !u.TOTPConfirmed || u.TOTPSecret != "GEZDGNBVGY3TQOJQ" {
		t.Errorf("two-factor was lost: %+v %v", u, err)
	}
	if ok, _ := s.Identity.UseRecoveryCode(ctx, ada, "one-two"); !ok {
		t.Error("an old recovery code does not work")
	}
	var id string
	if err := s.DB.Row(ctx, "SELECT value FROM meta WHERE key = 'organization_id'").Scan(&id); err != nil || id != org {
		t.Errorf("organization %s %v", id, err)
	}
	var scopes string
	if err := s.DB.Row(ctx, "SELECT scopes FROM api_keys").Scan(&scopes); err != nil || scopes != `["analytics:read"]` {
		t.Errorf("scopes %s %v", scopes, err)
	}
	if set, _ := s.Installation.Settings(ctx); set.Name != "Example" || set.Timezone != "Europe/Paris" {
		t.Errorf("%+v", set)
	}
	for _, skipped := range []string{"limited@example.com", "biller@example.com", "personal", "brief", "(?=x)"} {
		if !strings.Contains(out.String(), skipped) {
			t.Errorf("%s is not reported:\n%s", skipped, out.String())
		}
	}
	if err := Run(ctx, s, dsn, testKey, "example", &out); err == nil {
		t.Error("a second import was accepted")
	}
}
