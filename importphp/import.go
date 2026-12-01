package importphp

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"regexp"
	"slices"
	"time"

	"github.com/RyvrAnalytics/ryvr/domains/identity"
	"github.com/RyvrAnalytics/ryvr/domains/installation"
	"github.com/RyvrAnalytics/ryvr/platform/database"
	"github.com/RyvrAnalytics/ryvr/server"
	"github.com/jackc/pgx/v5"
)

// Run copies one organization: its settings, members, sites, goals, rules and keys. Events stay
// in ClickHouse, because site ids do not change. Nothing is written to the old database.
func Run(ctx context.Context, s *server.Server, dsn, appKey, slug string, out io.Writer) error {
	key, err := parseAppKey(appKey)
	if err != nil {
		return err
	}
	used, err := s.Identity.HasUsers(ctx)
	if err != nil {
		return err
	}
	if used {
		return errUsed
	}
	pg, err := pgx.Connect(ctx, dsn)
	if err != nil {
		return err
	}
	defer pg.Close(ctx)
	// One read-only snapshot, so nothing changes half way.
	tx, err := pg.BeginTx(ctx, pgx.TxOptions{IsoLevel: pgx.RepeatableRead, AccessMode: pgx.ReadOnly})
	if err != nil {
		return err
	}
	defer tx.Rollback(ctx)
	m := &move{ctx: ctx, s: s, tx: tx, key: key, out: out, users: map[int64]int64{}}
	if err := m.organization(slug); err != nil {
		return err
	}
	for _, step := range []func() error{m.members, m.sites, m.goals, m.rules, m.apiKeys, m.secretKeys, m.embedKeys, m.salts} {
		if err := step(); err != nil {
			return err
		}
	}
	// Old keys were stored with the app key mixed in.
	m.setting("legacy_tokens", s.DB.Seal(appKey))
	// All or nothing, and only while the install is still empty.
	err = s.DB.Tx(ctx, func(tx *sql.Tx) error {
		var used bool
		if err := tx.QueryRowContext(ctx, "SELECT EXISTS (SELECT 1 FROM users)").Scan(&used); err != nil {
			return err
		}
		if used {
			return errUsed
		}
		for _, x := range m.writes {
			if _, err := tx.ExecContext(ctx, x.sql, x.args...); err != nil {
				return err
			}
		}
		return nil
	})
	if err != nil {
		return fmt.Errorf("nothing was imported: %w", err)
	}
	m.say("Done. Start the server now; if it is running, restart it.")
	return nil
}

var errUsed = errors.New("this install already has accounts; import into an empty one")

type move struct {
	ctx   context.Context
	s     *server.Server
	tx    pgx.Tx
	key   []byte
	out   io.Writer
	org   string
	users map[int64]int64
	// writes are applied together at the end.
	writes []write
}

type write struct {
	sql  string
	args []any
}

func (m *move) say(format string, args ...any) { fmt.Fprintf(m.out, format+"\n", args...) }

func (m *move) exec(sql string, args ...any) error {
	m.writes = append(m.writes, write{sql, args})
	return nil
}

func (m *move) setting(key, value string) {
	m.writes = append(m.writes, write{"INSERT INTO meta (key, value) VALUES (?, ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value", []any{"setting." + key, value}})
}

// each calls fn for every row of a query about the organization.
func (m *move) each(sql string, fn func(scan func(...any) error) error) error {
	rows, err := m.tx.Query(m.ctx, sql, m.org)
	if err != nil {
		return err
	}
	defer rows.Close()
	for rows.Next() {
		if err := fn(rows.Scan); err != nil {
			return err
		}
	}
	return rows.Err()
}

func (m *move) organization(slug string) error {
	rows, err := m.tx.Query(m.ctx, "SELECT id::text, slug, name, timezone, mcp_enabled FROM organizations ORDER BY slug")
	if err != nil {
		return err
	}
	type org struct {
		id, slug string
		set      installation.Settings
	}
	var list []org
	for rows.Next() {
		var o org
		if err := rows.Scan(&o.id, &o.slug, &o.set.Name, &o.set.Timezone, &o.set.MCP); err != nil {
			rows.Close()
			return err
		}
		list = append(list, o)
	}
	if err := rows.Err(); err != nil {
		return err
	}
	if slug == "" && len(list) == 1 {
		slug = list[0].slug
	}
	names := []string{}
	for _, o := range list {
		names = append(names, o.slug)
		if o.slug == slug {
			m.org = o.id
			m.say("Organization: %s", o.set.Name)
			mcp := "off"
			if o.set.MCP {
				mcp = "on"
			}
			// Events carry the organization's id, so it stays the same.
			m.writes = append(m.writes, write{"INSERT INTO meta (key, value) VALUES ('organization_id', ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value", []any{o.id}})
			m.setting("name", o.set.Name)
			m.setting("timezone", o.set.Timezone)
			m.setting("mcp", mcp)
			return nil
		}
	}
	return fmt.Errorf("choose an organization: %v", names)
}

func (m *move) members() error {
	owners := 0
	err := m.each(`SELECT u.id, u.name, u.email, u.password, o.role, o.project_access, u.two_factor_secret, u.two_factor_recovery_codes, u.two_factor_confirmed_at
		FROM organization_user o JOIN users u ON u.id = o.user_id WHERE o.organization_id = $1 ORDER BY u.id`, func(scan func(...any) error) error {
		var id int64
		var name, email, password, role, access string
		var secret, codes *string
		var confirmed *time.Time
		if err := scan(&id, &name, &email, &password, &role, &access, &secret, &codes, &confirmed); err != nil {
			return err
		}
		// Here everyone sees every site, so someone with limited access must not come along.
		if access != "all" {
			m.say("Skipped %s: they could only see some sites, and this version has no such limit", email)
			return nil
		}
		if !slices.Contains(identity.Roles, identity.Role(role)) {
			m.say("Skipped %s: the role %s does not exist here", email, role)
			return nil
		}
		u := identity.Imported{ID: id, Name: name, Email: email, PasswordHash: password, Role: identity.Role(role)}
		if confirmed != nil && secret != nil {
			var err error
			if u.TOTPSecret, err = decrypt(m.key, *secret); err != nil {
				return fmt.Errorf("two-factor secret of %s: %w", email, err)
			}
			if codes != nil {
				plain, err := decrypt(m.key, *codes)
				if err == nil {
					err = json.Unmarshal([]byte(plain), &u.RecoveryCodes)
				}
				if err != nil {
					return fmt.Errorf("recovery codes of %s: %w", email, err)
				}
			}
		}
		sql, args := m.s.Identity.ImportSQL(u)
		if err := m.exec(sql, args...); err != nil {
			return err
		}
		m.users[id] = id
		if role == "owner" {
			owners++
		}
		return nil
	})
	if err == nil && owners == 0 {
		err = errors.New("the organization has no owner who can see every site")
	}
	m.say("Members: %d (passkeys have to be added again)", len(m.users))
	return err
}

func (m *move) sites() error {
	n := 0
	err := m.each("SELECT id::text, name, domain, allowed_hostnames::text, timezone, environment, ingest_key, settings::text, archived_at, coalesce(created_at, now()) FROM projects WHERE organization_id = $1", func(scan func(...any) error) error {
		var id, name, domain, zone, env, key string
		var hosts, settings *string
		var archived *time.Time
		var created time.Time
		if err := scan(&id, &name, &domain, &hosts, &zone, &env, &key, &settings, &archived, &created); err != nil {
			return err
		}
		list, err := stringList(hosts)
		if err != nil {
			return err
		}
		var set struct {
			HashRouting bool `json:"hash_routing"`
		}
		if settings != nil && *settings != "[]" {
			if err := json.Unmarshal([]byte(*settings), &set); err != nil {
				return err
			}
		}
		n++
		return m.exec("INSERT INTO sites (id, name, domain, ingest_key, allowed_hostnames, hash_routing, timezone, environment, created_at, archived_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
			id, name, domain, key, database.JSON(list), set.HashRouting, zone, env, created.Unix(), database.Unix(archived))
	})
	m.say("Sites: %d", n)
	return err
}

func (m *move) goals() error {
	n := 0
	err := m.each("SELECT project_id::text, name, type, value FROM goals WHERE organization_id = $1 ORDER BY created_at", func(scan func(...any) error) error {
		var site, name, kind, value string
		if err := scan(&site, &name, &kind, &value); err != nil {
			return err
		}
		n++
		return m.exec("INSERT INTO goals (site_id, name, type, value) VALUES (?, ?, ?, ?)", site, name, kind, value)
	})
	m.say("Goals: %d", n)
	return err
}

func (m *move) rules() error {
	n := 0
	err := m.each("SELECT project_id::text, field, operator, value, coalesce(note, ''), enabled FROM exclusion_rules WHERE organization_id = $1 ORDER BY created_at", func(scan func(...any) error) error {
		var site *string
		var field, operator, value, note string
		var enabled bool
		if err := scan(&site, &field, &operator, &value, &note, &enabled); err != nil {
			return err
		}
		if operator == "regex" && !validRegex(value) {
			m.say("Paused a rule: %q uses a pattern this version does not support", value)
			enabled = false
		}
		n++
		return m.exec("INSERT INTO exclusion_rules (site_id, field, operator, value, note, enabled) VALUES (?, ?, ?, ?, ?, ?)", site, field, operator, value, note, enabled)
	})
	m.say("Exclusion rules: %d", n)
	return err
}

func (m *move) apiKeys() error {
	n := 0
	err := m.each("SELECT user_id, name, type, token_hash, last_four, scopes::text, project_ids::text, coalesce(created_at, now()), last_used_at, expires_at FROM api_keys WHERE organization_id = $1 AND revoked_at IS NULL ORDER BY created_at", func(scan func(...any) error) error {
		var user *int64
		var name, kind, hash, four, scopes string
		var limit *string
		var created time.Time
		var used, expires *time.Time
		if err := scan(&user, &name, &kind, &hash, &four, &scopes, &limit, &created, &used, &expires); err != nil {
			return err
		}
		var owner any
		if kind == "pat" {
			id, ok := int64(0), false
			if user != nil {
				id, ok = m.users[*user]
			}
			if !ok {
				m.say("Skipped the key %q: its owner was not moved", name)
				return nil
			}
			owner = id
		}
		list, e1 := stringList(&scopes)
		ids, e2 := stringList(limit)
		if err := errors.Join(e1, e2); err != nil {
			return err
		}
		list = slices.DeleteFunc(list, func(s string) bool { return !slices.Contains(identity.Scopes, s) })
		if len(list) == 0 {
			m.say("Skipped the key %q: its permissions do not exist here", name)
			return nil
		}
		n++
		return m.exec("INSERT INTO api_keys (user_id, name, token_hash, last_four, scopes, site_ids, created_at, last_used_at, expires_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
			owner, name, hash, four, database.JSON(list), database.JSONOrNull(ids), created.Unix(), database.Unix(used), database.Unix(expires))
	})
	m.say("API keys: %d", n)
	return err
}

func (m *move) secretKeys() error {
	n := 0
	err := m.each("SELECT k.project_id::text, k.token_hash, k.last_four FROM secret_ingest_keys k JOIN projects p ON p.id = k.project_id WHERE p.organization_id = $1 AND k.revoked_at IS NULL", func(scan func(...any) error) error {
		var site, hash, four string
		if err := scan(&site, &hash, &four); err != nil {
			return err
		}
		n++
		return m.exec("INSERT INTO secret_keys (site_id, token_hash, last_four) VALUES (?, ?, ?)", site, hash, four)
	})
	m.say("Secret ingest keys: %d", n)
	return err
}

// longestPeriod is the days in the longest period a widget can show.
const longestPeriod = 366

func (m *move) embedKeys() error {
	n := 0
	err := m.each("SELECT public_id, name, secret, last_four, allowed_origins::text, project_ids::text, widgets::text, max_ttl_seconds, max_period_days, rate_limit_per_minute, coalesce(created_at, now()) FROM embed_keys WHERE organization_id = $1 AND revoked_at IS NULL ORDER BY created_at", func(scan func(...any) error) error {
		var id, name, sealed, four, origins, widgets string
		var limit *string
		var ttl, days, rate int
		var created time.Time
		if err := scan(&id, &name, &sealed, &four, &origins, &limit, &widgets, &ttl, &days, &rate, &created); err != nil {
			return err
		}
		// Embeds here may show every period, so a key limited to short ones must not come along.
		if days < longestPeriod {
			m.say("Skipped the embed key %q: it could only show %d days, and this version has no such limit", name, days)
			return nil
		}
		if rate < 600 {
			m.say("The embed key %q was limited to %d requests a minute; here every key may make 600", name, rate)
		}
		secret, err := decrypt(m.key, sealed)
		if err != nil {
			return fmt.Errorf("embed key %s: %w", id, err)
		}
		ids, err := stringList(limit)
		if err != nil {
			return err
		}
		n++
		return m.exec("INSERT INTO embed_keys (public_id, name, secret, last_four, origins, site_ids, widgets, max_ttl, creator, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, '', ?)",
			id, name, m.s.DB.Seal(secret), four, origins, database.JSONOrNull(ids), widgets, ttl, created.Unix())
	})
	m.say("Embed keys: %d", n)
	return err
}

// salts come along so that today's visitors are not counted twice.
func (m *move) salts() error {
	return m.each("SELECT day::text, salt FROM daily_salts WHERE $1 <> ''", func(scan func(...any) error) error {
		var day, salt string
		if err := scan(&day, &salt); err != nil {
			return err
		}
		return m.exec("INSERT OR REPLACE INTO daily_salts (day, salt) VALUES (?, ?)", day, salt)
	})
}

func validRegex(v string) bool {
	_, err := regexp.Compile("(?i)" + v)
	return err == nil
}

func stringList(v *string) ([]string, error) {
	if v == nil {
		return nil, nil
	}
	var out []string
	return out, json.Unmarshal([]byte(*v), &out)
}
