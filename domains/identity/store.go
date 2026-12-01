package identity

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"regexp"
	"strings"
	"time"

	"github.com/RyvrAnalytics/ryvr/platform/database"
)

var Schema = database.Schema{Domain: "identity", Steps: []string{`
CREATE TABLE users (
	id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, email TEXT NOT NULL UNIQUE COLLATE NOCASE, password TEXT NOT NULL,
	role TEXT NOT NULL, totp_secret TEXT NOT NULL DEFAULT '', totp_confirmed INTEGER NOT NULL DEFAULT 0, totp_last INTEGER NOT NULL DEFAULT 0,
	recovery_codes TEXT NOT NULL DEFAULT '', created_at INTEGER NOT NULL
);
CREATE TABLE logins (id TEXT PRIMARY KEY, user_id INTEGER REFERENCES users(id) ON DELETE CASCADE, data TEXT NOT NULL, expires_at INTEGER NOT NULL);
CREATE TABLE invitations (
	id INTEGER PRIMARY KEY, email TEXT NOT NULL COLLATE NOCASE, role TEXT NOT NULL, token_hash TEXT NOT NULL UNIQUE,
	inviter TEXT NOT NULL, expires_at INTEGER NOT NULL
);
CREATE TABLE password_resets (token_hash TEXT PRIMARY KEY, user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE, expires_at INTEGER NOT NULL);
CREATE TABLE passkeys (
	id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE, credential_id TEXT NOT NULL UNIQUE,
	name TEXT NOT NULL, credential TEXT NOT NULL, created_at INTEGER NOT NULL, last_used_at INTEGER
);
CREATE TABLE api_keys (
	id INTEGER PRIMARY KEY, user_id INTEGER REFERENCES users(id) ON DELETE CASCADE, name TEXT NOT NULL, token_hash TEXT NOT NULL UNIQUE,
	last_four TEXT NOT NULL, scopes TEXT NOT NULL, site_ids TEXT, created_at INTEGER NOT NULL, last_used_at INTEGER, expires_at INTEGER
);
`, `
ALTER TABLE users ADD COLUMN totp_failures INTEGER NOT NULL DEFAULT 0;
ALTER TABLE users ADD COLUMN totp_locked_until INTEGER NOT NULL DEFAULT 0;
`, `
-- An invitation lasts only as long as its inviter may still make it.
DELETE FROM invitations;
ALTER TABLE invitations ADD COLUMN inviter_id INTEGER REFERENCES users(id) ON DELETE CASCADE;
`}}

type Store struct{ db *database.DB }

func NewStore(db *database.DB) *Store { return &Store{db} }

const userColumns = "id, name, email, password, role, totp_secret, totp_confirmed, recovery_codes, totp_locked_until FROM users"

func (s *Store) scanUser(row database.Scanner) (User, error) {
	var u User
	var secret, codes string
	var locked int64
	err := row.Scan(&u.ID, &u.Name, &u.Email, &u.password, &u.Role, &secret, &u.TOTPConfirmed, &codes, &locked)
	if err != nil {
		return u, err
	}
	u.TOTPLockedUntil = time.Unix(locked, 0)
	if u.TOTPSecret, err = s.db.Unseal(secret); err != nil {
		return u, err
	}
	if codes, err = s.db.Unseal(codes); err != nil || codes == "" {
		return u, err
	}
	return u, json.Unmarshal([]byte(codes), &u.RecoveryCodes)
}

func (s *Store) User(ctx context.Context, id int64) (User, error) {
	return database.One(ctx, s.db, s.scanUser, "SELECT "+userColumns+" WHERE id = ?", id)
}

func (s *Store) UserByEmail(ctx context.Context, email string) (User, error) {
	return database.One(ctx, s.db, s.scanUser, "SELECT "+userColumns+" WHERE email = ?", strings.TrimSpace(email))
}

func (s *Store) Users(ctx context.Context) ([]User, error) {
	return database.List(ctx, s.db, s.scanUser, "SELECT "+userColumns+" ORDER BY name COLLATE NOCASE, id")
}

func (s *Store) HasUsers(ctx context.Context) (bool, error) {
	var yes bool
	return yes, s.db.Row(ctx, "SELECT EXISTS (SELECT 1 FROM users)").Scan(&yes)
}

// AddFirstOwner only succeeds on an empty install, so two people cannot both claim it.
func (s *Store) AddFirstOwner(ctx context.Context, name, email, password string) (User, error) {
	return s.insertUser(ctx, "SELECT ?, ?, ?, ?, ? WHERE NOT EXISTS (SELECT 1 FROM users)", name, email, password, Owner)
}

func (s *Store) AddUser(ctx context.Context, name, email, password string, role Role) (User, error) {
	return s.insertUser(ctx, "VALUES (?, ?, ?, ?, ?)", name, email, password, role)
}

func (s *Store) insertUser(ctx context.Context, values, name, email, password string, role Role) (User, error) {
	hash, err := hashPassword(password)
	if err != nil {
		return User{}, err
	}
	id, err := s.db.Insert(ctx, "INSERT INTO users (name, email, password, role, created_at) "+values, name, email, hash, string(role), time.Now().Unix())
	if err != nil {
		return User{}, taken(err)
	}
	return s.User(ctx, id)
}

// Imported is an account from ryvr-php, whose password hashes work here too.
type Imported struct {
	ID                        int64
	Name, Email, PasswordHash string
	Role                      Role
	TOTPSecret                string
	RecoveryCodes             []string
}

// ImportSQL is the statement that adds the account.
func (s *Store) ImportSQL(u Imported) (string, []any) {
	codes := ""
	if u.RecoveryCodes != nil {
		codes = database.JSON(u.RecoveryCodes)
	}
	return "INSERT INTO users (id, name, email, password, role, totp_secret, totp_confirmed, recovery_codes, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
		[]any{u.ID, u.Name, u.Email, u.PasswordHash, string(u.Role), s.db.Seal(u.TOTPSecret), u.TOTPSecret != "", s.db.Seal(codes), time.Now().Unix()}
}

func taken(err error) error {
	if err != nil && strings.Contains(err.Error(), "UNIQUE constraint") {
		return ErrTaken
	}
	return err
}

// UpdateProfile also ends open password resets when the address changes.
func (s *Store) UpdateProfile(ctx context.Context, id int64, name, email string) error {
	return taken(s.db.Tx(ctx, func(tx *sql.Tx) error {
		if _, err := tx.ExecContext(ctx, "DELETE FROM password_resets WHERE user_id = ? AND EXISTS (SELECT 1 FROM users WHERE id = ? AND email != ?)", id, id, email); err != nil {
			return err
		}
		_, err := tx.ExecContext(ctx, "UPDATE users SET name = ?, email = ? WHERE id = ?", name, email, id)
		return err
	}))
}

// SetPassword also signs the user out everywhere except the login named by keep.
func (s *Store) SetPassword(ctx context.Context, id int64, password, keep string) error {
	hash, err := hashPassword(password)
	if err != nil {
		return err
	}
	return s.db.Tx(ctx, func(tx *sql.Tx) error {
		for _, q := range []struct {
			sql  string
			args []any
		}{
			{"UPDATE users SET password = ? WHERE id = ?", []any{hash, id}},
			{"DELETE FROM password_resets WHERE user_id = ?", []any{id}},
			{"DELETE FROM logins WHERE user_id = ? AND id != ?", []any{id, database.Digest(keep)}},
		} {
			if _, err := tx.ExecContext(ctx, q.sql, q.args...); err != nil {
				return err
			}
		}
		return nil
	})
}

func (s *Store) SetTOTP(ctx context.Context, id int64, secret string, confirmed bool, codes []string) error {
	list := ""
	if codes != nil {
		list = database.JSON(codes)
	}
	return s.db.ExecOne(ctx, "UPDATE users SET totp_secret = ?, totp_confirmed = ?, recovery_codes = ? WHERE id = ?", s.db.Seal(secret), confirmed, s.db.Seal(list), id)
}

// UseTOTPStep records a time step, so one code cannot be used twice.
func (s *Store) UseTOTPStep(ctx context.Context, id, step int64) (bool, error) {
	err := s.db.ExecOne(ctx, "UPDATE users SET totp_last = ? WHERE id = ? AND totp_last < ?", step, id, step)
	if errors.Is(err, database.ErrNotFound) {
		return false, nil
	}
	return err == nil, err
}

// lockAfter is how many wrong codes in a row are allowed before each one costs a growing wait.
const lockAfter = 10

// RecordCode counts wrong codes in a row and returns the count. A right one clears it.
func (s *Store) RecordCode(ctx context.Context, id int64, right bool, now time.Time) (failures int, err error) {
	if right {
		return 0, s.db.Exec(ctx, "UPDATE users SET totp_failures = 0, totp_locked_until = 0 WHERE id = ?", id)
	}
	// 1, 2, 4 and so on, up to 60 minutes.
	return failures, s.db.Row(ctx, `UPDATE users SET totp_failures = totp_failures + 1,
		totp_locked_until = CASE WHEN totp_failures + 1 >= ?1 THEN ?2 + 60 * min(60, 1 << min(6, totp_failures + 1 - ?1)) ELSE 0 END
		WHERE id = ?3 RETURNING totp_failures`, lockAfter, now.Unix(), id).Scan(&failures)
}

// ErrChanged reports that someone's role changed while the request was running.
var ErrChanged = errors.New("roles changed meanwhile")

// unchanged is true in SQL while both people still have the roles the decision was based on.
const unchanged = " AND role = ?3 AND EXISTS (SELECT 1 FROM users AS a WHERE a.id = ?4 AND a.role = ?5)"

// SetRoleBy changes a role only while nothing the decision rested on has changed.
func (s *Store) SetRoleBy(ctx context.Context, actor, target User, role Role) error {
	err := s.db.ExecOne(ctx, "UPDATE users SET role = ?1 WHERE id = ?2"+unchanged+" AND (?1 = 'owner' OR role != 'owner' OR (SELECT count(*) FROM users WHERE role = 'owner') > 1)",
		string(role), target.ID, string(target.Role), actor.ID, string(actor.Role))
	return s.whyNot(ctx, actor, target, err)
}

// DeleteUserBy removes someone only while nothing the decision rested on has changed.
func (s *Store) DeleteUserBy(ctx context.Context, actor, target User) error {
	err := s.db.ExecOne(ctx, "DELETE FROM users WHERE ?1 = '' AND id = ?2"+unchanged+" AND (role != 'owner' OR (SELECT count(*) FROM users WHERE role = 'owner') > 1)",
		"", target.ID, string(target.Role), actor.ID, string(actor.Role))
	return s.whyNot(ctx, actor, target, err)
}

func (s *Store) whyNot(ctx context.Context, actor, target User, err error) error {
	if !errors.Is(err, database.ErrNotFound) {
		return err
	}
	a, e1 := s.User(ctx, actor.ID)
	t, e2 := s.User(ctx, target.ID)
	if e1 != nil || e2 != nil || a.Role != actor.Role || t.Role != target.Role {
		return ErrChanged
	}
	return ErrLastOwner
}

func (s *Store) SetRole(ctx context.Context, id int64, role Role) error {
	return s.lastOwner(ctx, id, s.db.ExecOne(ctx,
		"UPDATE users SET role = ?1 WHERE id = ?2 AND (?1 = 'owner' OR role != 'owner' OR (SELECT count(*) FROM users WHERE role = 'owner') > 1)", string(role), id))
}

func (s *Store) DeleteUser(ctx context.Context, id int64) error {
	return s.lastOwner(ctx, id, s.db.ExecOne(ctx,
		"DELETE FROM users WHERE id = ? AND (role != 'owner' OR (SELECT count(*) FROM users WHERE role = 'owner') > 1)", id))
}

func (s *Store) lastOwner(ctx context.Context, id int64, err error) error {
	if errors.Is(err, database.ErrNotFound) {
		if _, e := s.User(ctx, id); e == nil {
			return ErrLastOwner
		}
	}
	return err
}

// CreateLogin stores a browser session, unless the password changed since proof was taken. Only a
// digest of its token is kept.
func (s *Store) CreateLogin(ctx context.Context, token string, userID int64, proof, data string, expires time.Time) error {
	return s.db.Tx(ctx, func(tx *sql.Tx) error {
		if userID != 0 {
			var u User
			err := tx.QueryRowContext(ctx, "SELECT password FROM users WHERE id = ?", userID).Scan(&u.password)
			if errors.Is(err, sql.ErrNoRows) || err == nil && u.Fingerprint() != proof {
				return database.ErrNotFound
			}
			if err != nil {
				return err
			}
		}
		_, err := tx.ExecContext(ctx, "INSERT INTO logins (id, user_id, data, expires_at) VALUES (?, NULLIF(?, 0), ?, ?)", database.Digest(token), userID, data, expires.Unix())
		return err
	})
}

// UpdateLogin reports ErrNotFound for a session that was ended meanwhile.
func (s *Store) UpdateLogin(ctx context.Context, token string, data string, expires time.Time) error {
	return s.db.ExecOne(ctx, "UPDATE logins SET data = ?, expires_at = ? WHERE id = ?", data, expires.Unix(), database.Digest(token))
}

// LoadLogin returns ErrNotFound for a session that expired or never existed.
func (s *Store) LoadLogin(ctx context.Context, token string) (userID int64, data string, expires time.Time, err error) {
	var uid sql.NullInt64
	var exp int64
	err = s.db.Row(ctx, "SELECT user_id, data, expires_at FROM logins WHERE id = ? AND expires_at > ?", database.Digest(token), time.Now().Unix()).Scan(&uid, &data, &exp)
	if errors.Is(err, sql.ErrNoRows) {
		err = database.ErrNotFound
	}
	return uid.Int64, data, time.Unix(exp, 0), err
}

func (s *Store) DeleteLogin(ctx context.Context, token string) error {
	return s.db.Exec(ctx, "DELETE FROM logins WHERE id = ?", database.Digest(token))
}

func scanInvitation(row database.Scanner) (Invitation, error) {
	var i Invitation
	var exp int64
	err := row.Scan(&i.ID, &i.Email, &i.Role, &i.Inviter, &i.inviterID, &exp)
	i.ExpiresAt = time.Unix(exp, 0).UTC()
	return i, err
}

// Only invitations that their inviter could make now.
var invitationColumns = "id, email, role, inviter, inviter_id, expires_at FROM invitations JOIN (SELECT id AS uid, role AS urole FROM users) ON uid = inviter_id AND (urole = '" +
	string(Owner) + "' OR urole = '" + string(Admin) + "' AND role != '" + string(Owner) + "')"

// Invite replaces an earlier invitation to the same address and returns the new token. The
// inviter must still have the role the decision was based on.
func (s *Store) Invite(ctx context.Context, email string, role Role, by User, ttl time.Duration) (string, error) {
	token := database.RandomString(40)
	return token, s.db.Tx(ctx, func(tx *sql.Tx) error {
		var now Role
		if err := tx.QueryRowContext(ctx, "SELECT role FROM users WHERE id = ?", by.ID).Scan(&now); errors.Is(err, sql.ErrNoRows) || err == nil && now != by.Role {
			return ErrChanged
		} else if err != nil {
			return err
		}
		// Replacing an invitation is revoking it, so it takes the same right.
		var old Role
		err := tx.QueryRowContext(ctx, "SELECT role FROM invitations WHERE email = ? AND expires_at > ? AND role = ?", email, time.Now().Unix(), string(Owner)).Scan(&old)
		if err == nil && !mayManage(by, old) {
			return ErrChanged
		}
		if err != nil && !errors.Is(err, sql.ErrNoRows) {
			return err
		}
		if _, err := tx.ExecContext(ctx, "DELETE FROM invitations WHERE email = ?", email); err != nil {
			return err
		}
		_, err = tx.ExecContext(ctx, "INSERT INTO invitations (email, role, token_hash, inviter, inviter_id, expires_at) VALUES (?, ?, ?, ?, ?, ?)",
			email, string(role), database.Digest(token), by.Name, by.ID, time.Now().Add(ttl).Unix())
		return err
	})
}

// Accept uses up an invitation and adds the account. It reports ErrNotFound when the invitation
// was revoked, or its inviter lost the right to make it, meanwhile.
func (s *Store) Accept(ctx context.Context, i Invitation, name, email, password string) (User, error) {
	hash, err := hashPassword(password)
	if err != nil {
		return User{}, err
	}
	var id int64
	err = s.db.Tx(ctx, func(tx *sql.Tx) error {
		res, err := tx.ExecContext(ctx, "DELETE FROM invitations WHERE id IN (SELECT id FROM (SELECT "+invitationColumns+") WHERE id = ? AND role = ? AND expires_at > ?)", i.ID, string(i.Role), time.Now().Unix())
		if err != nil {
			return err
		}
		if n, err := res.RowsAffected(); err != nil || n == 0 {
			return errors.Join(err, database.ErrNotFound)
		}
		if res, err = tx.ExecContext(ctx, "INSERT INTO users (name, email, password, role, created_at) VALUES (?, ?, ?, ?, ?)", name, email, hash, string(i.Role), time.Now().Unix()); err != nil {
			return err
		}
		id, err = res.LastInsertId()
		return err
	})
	if err != nil {
		return User{}, taken(err)
	}
	return s.User(ctx, id)
}

func (s *Store) Invitations(ctx context.Context) ([]Invitation, error) {
	return database.List(ctx, s.db, scanInvitation, "SELECT "+invitationColumns+" WHERE expires_at > ? ORDER BY id", time.Now().Unix())
}

func (s *Store) Invitation(ctx context.Context, token string) (Invitation, error) {
	return database.One(ctx, s.db, scanInvitation, "SELECT "+invitationColumns+" WHERE token_hash = ? AND expires_at > ?", database.Digest(token), time.Now().Unix())
}

func (s *Store) DeleteInvitation(ctx context.Context, id string) error {
	return s.db.ExecOne(ctx, "DELETE FROM invitations WHERE id = ?", id)
}

func (s *Store) AddPasswordReset(ctx context.Context, userID int64, ttl time.Duration) (string, error) {
	token := database.RandomString(40)
	return token, s.db.Exec(ctx, "INSERT INTO password_resets (token_hash, user_id, expires_at) VALUES (?, ?, ?)", database.Digest(token), userID, time.Now().Add(ttl).Unix())
}

// PasswordReset returns the user a reset token belongs to.
func (s *Store) PasswordReset(ctx context.Context, token string) (User, error) {
	return database.One(ctx, s.db, s.scanUser, "SELECT "+userColumns+" WHERE id = (SELECT user_id FROM password_resets WHERE token_hash = ? AND expires_at > ?)", database.Digest(token), time.Now().Unix())
}

func scanPasskey(r database.Scanner) (Passkey, error) {
	var p Passkey
	var created int64
	var used sql.NullInt64
	err := r.Scan(&p.ID, &p.UserID, &p.Name, &p.Credential, &created, &used)
	p.CreatedAt, p.LastUsedAt = time.Unix(created, 0).UTC(), database.Time(used)
	return p, err
}

func (s *Store) Passkeys(ctx context.Context, userID int64) ([]Passkey, error) {
	return database.List(ctx, s.db, scanPasskey, "SELECT id, user_id, name, credential, created_at, last_used_at FROM passkeys WHERE user_id = ? ORDER BY id DESC", userID)
}

func (s *Store) AddPasskey(ctx context.Context, userID int64, name, credentialID, credential string) error {
	return taken(s.db.Exec(ctx, "INSERT INTO passkeys (user_id, name, credential_id, credential, created_at) VALUES (?, ?, ?, ?, ?)", userID, name, credentialID, credential, time.Now().Unix()))
}

func (s *Store) UsePasskey(ctx context.Context, userID int64, credentialID, credential string) error {
	return s.db.ExecOne(ctx, "UPDATE passkeys SET credential = ?, last_used_at = ? WHERE user_id = ? AND credential_id = ?", credential, time.Now().Unix(), userID, credentialID)
}

func (s *Store) DeletePasskey(ctx context.Context, userID int64, id string) error {
	return s.db.ExecOne(ctx, "DELETE FROM passkeys WHERE user_id = ? AND id = ?", userID, id)
}

const keyColumns = "k.id, k.user_id, ifnull(u.name, ''), k.name, k.last_four, k.scopes, k.site_ids, k.created_at, k.last_used_at, k.expires_at FROM api_keys k LEFT JOIN users u ON u.id = k.user_id"

func scanAPIKey(row database.Scanner) (APIKey, error) {
	var k APIKey
	var uid, used, exp sql.NullInt64
	var created int64
	var scopes, sites sql.NullString
	if err := row.Scan(&k.ID, &uid, &k.Owner, &k.Name, &k.LastFour, &scopes, &sites, &created, &used, &exp); err != nil {
		return k, err
	}
	k.UserID, k.CreatedAt, k.LastUsedAt, k.ExpiresAt = uid.Int64, time.Unix(created, 0).UTC(), database.Time(used), database.Time(exp)
	var e1, e2 error
	k.Scopes, e1 = database.Strings(scopes)
	k.SiteIDs, e2 = database.Strings(sites)
	return k, errors.Join(e1, e2)
}

// AddAPIKey returns the plain token, which is not stored.
func (s *Store) AddAPIKey(ctx context.Context, k APIKey) (string, error) {
	plain := k.prefix() + database.RandomString(40)
	return plain, s.db.Exec(ctx, "INSERT INTO api_keys (user_id, name, token_hash, last_four, scopes, site_ids, created_at, expires_at) VALUES (NULLIF(?, 0), ?, ?, ?, ?, ?, ?, ?)",
		k.UserID, k.Name, database.Digest(plain), plain[len(plain)-4:], database.JSON(k.Scopes), database.JSONOrNull(k.SiteIDs), time.Now().Unix(), database.Unix(k.ExpiresAt))
}

func (s *Store) APIKeys(ctx context.Context) ([]APIKey, error) {
	return database.List(ctx, s.db, scanAPIKey, "SELECT "+keyColumns+" ORDER BY k.id DESC")
}

func (s *Store) APIKey(ctx context.Context, id string) (APIKey, error) {
	return database.One(ctx, s.db, scanAPIKey, "SELECT "+keyColumns+" WHERE k.id = ?", id)
}

var apiToken = regexp.MustCompile(`^ryvr_(pat|org)_[A-Za-z0-9]{40}$`)

// APIKeyByToken finds an unexpired key and notes that it was used, at most once a minute.
func (s *Store) APIKeyByToken(ctx context.Context, token string) (APIKey, error) {
	if !apiToken.MatchString(token) {
		return APIKey{}, database.ErrNotFound
	}
	now := time.Now()
	current, legacy := s.db.Digests(token)
	k, err := database.One(ctx, s.db, scanAPIKey, "SELECT "+keyColumns+" WHERE k.token_hash IN (?, ?) AND (k.expires_at IS NULL OR k.expires_at > ?)", current, legacy, now.Unix())
	if err == nil && (k.LastUsedAt == nil || now.Sub(*k.LastUsedAt) > time.Minute) {
		err = s.db.Exec(ctx, "UPDATE api_keys SET last_used_at = ? WHERE id = ?", now.Unix(), k.ID)
	}
	return k, err
}

func (s *Store) DeleteAPIKey(ctx context.Context, id string) error {
	return s.db.ExecOne(ctx, "DELETE FROM api_keys WHERE id = ?", id)
}

// Purge removes everything that has expired.
func (s *Store) Purge(ctx context.Context, now time.Time) error {
	var errs []error
	for _, table := range []string{"logins", "invitations", "password_resets"} {
		errs = append(errs, s.db.Exec(ctx, "DELETE FROM "+table+" WHERE expires_at <= ?", now.Unix()))
	}
	return errors.Join(errs...)
}
