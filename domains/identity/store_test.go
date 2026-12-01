package identity

import (
	"context"
	"errors"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/RyvrAnalytics/ryvr/platform/database"
)

const password = "correct horse battery"

func newTestStore(t *testing.T) (*Store, User) {
	db, err := database.Open(filepath.Join(t.TempDir(), "ryvr.db"), Schema)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { db.Close() })
	s := NewStore(db)
	u, err := s.AddFirstOwner(context.Background(), "Ada", "ada@example.com", password)
	if err != nil {
		t.Fatal(err)
	}
	return s, u
}

func TestOnlyOneFirstOwner(t *testing.T) {
	s, _ := newTestStore(t)
	if _, err := s.AddFirstOwner(context.Background(), "Eve", "eve@example.com", password); !errors.Is(err, database.ErrNotFound) {
		t.Fatalf("a second person claimed the install: %v", err)
	}
	if _, err := s.AddUser(context.Background(), "Ada", "ADA@example.com", password, Viewer); !errors.Is(err, ErrTaken) {
		t.Fatalf("%v", err)
	}
}

func TestPasswords(t *testing.T) {
	s, u := newTestStore(t)
	ctx := context.Background()
	if !u.CheckPassword(password) || u.CheckPassword("wrong") || (User{}).CheckPassword("ryvr") {
		t.Fatal("password check")
	}
	for _, token := range []string{"this", "other"} {
		if err := s.CreateLogin(ctx, token, u.ID, u.Fingerprint(), "{}", time.Now().Add(time.Hour)); err != nil {
			t.Fatal(err)
		}
	}
	reset, err := s.AddPasswordReset(ctx, u.ID, time.Hour)
	if err != nil {
		t.Fatal(err)
	}
	if got, err := s.PasswordReset(ctx, reset); err != nil || got.ID != u.ID {
		t.Fatal(got, err)
	}
	if err := s.SetPassword(ctx, u.ID, "another good password", "this"); err != nil {
		t.Fatal(err)
	}
	if _, _, _, err := s.LoadLogin(ctx, "this"); err != nil {
		t.Error("the current session ended")
	}
	if _, _, _, err := s.LoadLogin(ctx, "other"); !errors.Is(err, database.ErrNotFound) {
		t.Error("another session survived a password change")
	}
	if _, err := s.PasswordReset(ctx, reset); !errors.Is(err, database.ErrNotFound) {
		t.Error("a reset link still works")
	}
}

func TestLastOwnerIsProtected(t *testing.T) {
	s, u := newTestStore(t)
	ctx := context.Background()
	if err := s.SetRole(ctx, u.ID, Viewer); !errors.Is(err, ErrLastOwner) {
		t.Fatal(err)
	}
	if err := s.DeleteUser(ctx, u.ID); !errors.Is(err, ErrLastOwner) {
		t.Fatal(err)
	}
	if _, err := s.AddUser(ctx, "Bo", "bo@example.com", password, Owner); err != nil {
		t.Fatal(err)
	}
	if err := s.DeleteUser(ctx, u.ID); err != nil {
		t.Fatal(err)
	}
}

func TestTOTP(t *testing.T) {
	// RFC 6238 appendix B, truncated to six digits.
	const secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"
	for at, want := range map[int64]string{59: "287082", 1111111109: "081804", 1234567890: "005924", 20000000000: "353130"} {
		if got := totpCode(secret, at/totpPeriod); got != want {
			t.Errorf("%d: got %s want %s", at, got, want)
		}
	}
	s, u := newTestStore(t)
	ctx, now := context.Background(), time.Now()
	codes := newRecoveryCodes()
	if err := s.SetTOTP(ctx, u.ID, secret, true, codes); err != nil {
		t.Fatal(err)
	}
	u, _ = s.User(ctx, u.ID)
	code := totpCode(secret, now.Unix()/totpPeriod)
	if ok, err := s.CheckCode(ctx, u, code, now); !ok || err != nil {
		t.Fatal(ok, err)
	}
	if ok, _ := s.CheckCode(ctx, u, code, now); ok {
		t.Error("a code worked twice")
	}
	if ok, _ := s.CheckCode(ctx, u, totpCode(secret, now.Unix()/totpPeriod+5), now); ok {
		t.Error("a code from another time worked")
	}
	if ok, err := s.UseRecoveryCode(ctx, u, codes[3]); !ok || err != nil {
		t.Fatal(ok, err)
	}
	u, _ = s.User(ctx, u.ID)
	if ok, _ := s.UseRecoveryCode(ctx, u, codes[3]); ok || len(u.RecoveryCodes) != 8 {
		t.Error("a recovery code worked twice")
	}
	var stored string
	if err := s.db.Row(ctx, "SELECT totp_secret || recovery_codes FROM users").Scan(&stored); err != nil || strings.Contains(stored, secret) || strings.Contains(stored, codes[0]) {
		t.Error("two-factor secrets are stored in plain text")
	}
	if svg, err := qrSVG(totpURL(u, "RYVR")); err != nil || !strings.HasPrefix(svg, "<svg") {
		t.Error(err)
	}
}

func TestAPIKeys(t *testing.T) {
	s, u := newTestStore(t)
	ctx := context.Background()
	past := time.Now().Add(-time.Hour)
	live, _ := s.AddAPIKey(ctx, APIKey{UserID: u.ID, Name: "a", Scopes: []string{ScopeRead}, SiteIDs: []string{"s1"}})
	expired, _ := s.AddAPIKey(ctx, APIKey{Name: "b", Scopes: []string{ScopeRead}, ExpiresAt: &past})
	k, err := s.APIKeyByToken(ctx, live)
	if err != nil || k.Type() != "pat" || !k.Covers("s1") || k.Covers("s2") || k.Has(ScopeEmbed) {
		t.Fatalf("%+v %v", k, err)
	}
	for _, token := range []string{expired, "", "ryvr_pat_x", live + "x"} {
		if _, err := s.APIKeyByToken(ctx, token); !errors.Is(err, database.ErrNotFound) {
			t.Errorf("%q: %v", token, err)
		}
	}
	if _, err := s.AddUser(ctx, "Bo", "bo@example.com", password, Owner); err != nil {
		t.Fatal(err)
	}
	if err := s.DeleteUser(ctx, u.ID); err != nil {
		t.Fatal(err)
	}
	if _, err := s.APIKeyByToken(ctx, live); !errors.Is(err, database.ErrNotFound) {
		t.Error("a key outlived its owner")
	}
}

func TestCapabilities(t *testing.T) {
	for role, can := range map[Role][]Capability{Viewer: {ViewAnalytics}, Analyst: {ManageGoals}, Admin: {ManageSites, ManageMembers}, Owner: {ManageInstall}} {
		for _, c := range can {
			if !role.Can(c) {
				t.Errorf("%s cannot %s", role, c)
			}
		}
	}
	if Viewer.Can(ManageGoals) || Admin.Can(ManageInstall) || Role("").Can(ViewAnalytics) {
		t.Error("a role can do too much")
	}
}
