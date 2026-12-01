package server

import (
	"context"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/RyvrAnalytics/ryvr/domains/identity"
	"github.com/RyvrAnalytics/ryvr/platform/config"
	"github.com/RyvrAnalytics/ryvr/platform/database"
)

// These hold what a second review found.

func TestStrangersCannotLockAnOwnerOut(t *testing.T) {
	a := newApp(t)
	b := a.member("ada@example.com", identity.Owner)
	b.visit("POST", "/logout", nil)
	other := a.browser()
	other.login("ada@example.com", password)
	other.visit("POST", "/logout", nil)
	guess := func() {
		for i := range 30 {
			req := httptest.NewRequest("POST", "/login", strings.NewReader(`{"email":"ada@example.com","password":"wrong"}`))
			req.Header.Set("Content-Type", "application/json")
			req.Header.Set("Accept", "application/json")
			req.RemoteAddr = fmt.Sprintf("203.0.113.%d:1", i)
			a.s.ServeHTTP(httptest.NewRecorder(), req)
		}
	}
	guess()
	// A browser that never signed in is held back.
	if e := a.browser().login("ada@example.com", password).errors(); e["email"] == nil {
		t.Error("the account limit is gone")
	}
	guess()
	// One that signed in before is not, but it has a limit too.
	for range 4 {
		b.login("ada@example.com", "wrong")
	}
	if e := b.login("ada@example.com", password).errors(); len(e) > 0 {
		t.Errorf("the owner is locked out: %v", e)
	}
	b.visit("POST", "/logout", nil)
	for range 5 {
		b.login("ada@example.com", "wrong")
	}
	if e := b.login("ada@example.com", password).errors(); e["email"] == nil {
		t.Error("a known browser may guess without limit")
	}
	// A mark from before a password change means nothing.
	ctx := context.Background()
	u, _ := a.s.Identity.UserByEmail(ctx, "ada@example.com")
	if err := a.s.Identity.SetPassword(ctx, u.ID, "a brand new password", ""); err != nil {
		t.Fatal(err)
	}
	guess()
	if e := other.login("ada@example.com", "a brand new password").errors(); e["email"] == nil {
		t.Error("the mark outlived the password")
	}
}

func TestOldResetLinksStoreNothing(t *testing.T) {
	a := newApp(t)
	a.browser().register("Ada", "ada@example.com")
	b := a.browser()
	before := a.logins()
	for range 50 {
		if p := b.visit("GET", "/reset-password/x", nil); p.Component != "auth/Login" || !strings.Contains(fmt.Sprint(p.Props["status"]), "expired") {
			t.Fatalf("%s %v", p.Component, p.Props["status"])
		}
	}
	if n := a.logins(); n != before {
		t.Errorf("%d new sessions", n-before)
	}
}

func TestASignInEndsWithThePasswordItUsed(t *testing.T) {
	a := newApp(t)
	ctx := context.Background()
	a.browser().register("Ada", "ada@example.com")
	u, _ := a.s.Identity.UserByEmail(ctx, "ada@example.com")
	proof := u.Fingerprint()
	if err := a.s.Identity.SetPassword(ctx, u.ID, "a brand new password", ""); err != nil {
		t.Fatal(err)
	}
	if err := a.s.Identity.CreateLogin(ctx, "late", u.ID, proof, "{}", time.Now().Add(time.Hour)); !errors.Is(err, database.ErrNotFound) {
		t.Errorf("a sign-in with the old password was stored: %v", err)
	}
}

func TestInvitationsNeedTheInvitersRights(t *testing.T) {
	a := newApp(t)
	ctx := context.Background()
	owner, _ := a.s.Identity.AddUser(ctx, "Ada", "ada@example.com", password, identity.Owner)
	admin, _ := a.s.Identity.AddUser(ctx, "Bo", "bo@example.com", password, identity.Admin)
	must := func(token string, err error) string {
		t.Helper()
		if err != nil {
			t.Fatal(err)
		}
		return token
	}
	works := func(token string) bool {
		_, err := a.s.Identity.Invitation(ctx, token)
		return err == nil
	}
	top := must(a.s.Identity.Invite(ctx, "new@example.com", identity.Owner, owner, time.Hour))
	if _, err := a.s.Identity.Invite(ctx, "new@example.com", identity.Viewer, admin, time.Hour); !errors.Is(err, identity.ErrChanged) || !works(top) {
		t.Errorf("an admin replaced an owner's invitation: %v", err)
	}
	token := must(a.s.Identity.Invite(ctx, "two@example.com", identity.Admin, admin, time.Hour))
	i, err := a.s.Identity.Invitation(ctx, token)
	if err != nil {
		t.Fatal(err)
	}
	if err := a.s.Identity.SetRole(ctx, admin.ID, identity.Analyst); err != nil {
		t.Fatal(err)
	}
	if works(token) {
		t.Error("an invitation outlived its inviter's role")
	}
	if _, err := a.s.Identity.Accept(ctx, i, "Two", "two@example.com", password); !errors.Is(err, database.ErrNotFound) {
		t.Errorf("accepted meanwhile: %v", err)
	}
	if err := a.s.Identity.DeleteUser(ctx, admin.ID); err != nil {
		t.Fatal(err)
	}
	if i, err = a.s.Identity.Invitation(ctx, top); err != nil {
		t.Fatal(err)
	}
	if u, err := a.s.Identity.Accept(ctx, i, "New", "new@example.com", password); err != nil || u.Role != identity.Owner {
		t.Errorf("%+v %v", u, err)
	}
	if _, err := a.s.Identity.Accept(ctx, i, "New", "again@example.com", password); !errors.Is(err, database.ErrNotFound) {
		t.Errorf("an invitation worked twice: %v", err)
	}
}

func TestAnAddressThatOnlyLooksTheSame(t *testing.T) {
	a := newApp(t)
	b := a.member("sam@example.com", identity.Owner)
	if e := b.visit("PATCH", "/settings/profile", map[string]any{"name": "Sam", "email": "ſam@example.com"}).errors(); len(e) == 0 {
		t.Error("the address changed without the password")
	}
}

func TestQueueLengthIsExact(t *testing.T) {
	a := newApp(t)
	ctx := context.Background()
	for want := range int64(4) {
		if n, err := a.s.Ingestion.QueueLength(ctx); n != want || err != nil {
			t.Errorf("%d, want %d (%v)", n, want, err)
		}
		if err := a.s.DB.Exec(ctx, "INSERT INTO queue (kind, data) VALUES ('event', '{}')"); err != nil {
			t.Fatal(err)
		}
	}
}

func TestDeletedSitesAreErasedLater(t *testing.T) {
	needClickHouse(t)
	a := newApp(t)
	ctx := context.Background()
	if _, err := a.s.ClickHouse.Migrate(ctx); err != nil {
		t.Fatal(err)
	}
	b := a.member("ada@example.com", identity.Owner)
	site, _ := a.s.Sites.Add(ctx, "Site", "example.com", "UTC")
	key, _ := a.s.Ingestion.AddSecretKey(ctx, site.ID, "")
	a.call("POST", "/v1/batch", key, []any{map[string]any{"name": "Paid", "url": "https://example.com/x", "user_agent": chrome, "ip": "203.0.113.9"}}, nil)
	b.visit("DELETE", "/sites/"+site.ID, map[string]any{"confirm": "example.com"})
	count := func() string {
		n, err := a.s.ClickHouse.Exec(ctx, "SELECT count() FROM events", nil)
		if err != nil {
			t.Fatal(err)
		}
		return strings.TrimSpace(n)
	}
	later := time.Now().Add(time.Hour)
	if err := a.s.Erase(ctx, later); err != nil {
		t.Fatal(err)
	}
	if list, _ := a.s.Sites.Erasures(ctx); len(list) != 1 {
		t.Error("the erasure did not wait for the queue")
	}
	if _, err := a.s.writer.Flush(ctx); err != nil || count() != "1" {
		t.Fatal(err, count())
	}
	if err := a.s.Erase(ctx, later); err != nil || count() != "0" {
		t.Errorf("left: %s %v", count(), err)
	}
	if list, _ := a.s.Sites.Erasures(ctx); len(list) != 0 {
		t.Error("the erasure is still open")
	}
}

func TestDeletingASiteWhileTheStoreIsDown(t *testing.T) {
	a := newAppWith(t, func(c *config.Config) { c.ClickHouse.URL = "http://127.0.0.1:1" })
	ctx := context.Background()
	b := a.member("ada@example.com", identity.Owner)
	site, _ := a.s.Sites.Add(ctx, "Site", "example.com", "UTC")
	// The page shown afterwards needs the store, so only the answer to the form counts.
	b.client.CheckRedirect = func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }
	res, _ := b.raw("DELETE", "/sites/"+site.ID, map[string]any{"confirm": "example.com"}, map[string]string{"Sec-Fetch-Site": "same-origin"})
	if res.StatusCode != http.StatusSeeOther {
		t.Errorf("status %d", res.StatusCode)
	}
	if err := a.s.Erase(ctx, time.Now().Add(time.Hour)); err == nil {
		t.Error("the failure is not reported")
	}
	if list, _ := a.s.Sites.Erasures(ctx); len(list) != 1 {
		t.Error("the erasure was forgotten")
	}
}

func TestARestoredBackupLosesNothing(t *testing.T) {
	needClickHouse(t)
	a := newApp(t)
	ctx := context.Background()
	if _, err := a.s.ClickHouse.Migrate(ctx); err != nil {
		t.Fatal(err)
	}
	site, _ := a.s.Sites.Add(ctx, "Site", "example.com", "UTC")
	for i := range 3 {
		a.seed(site.IngestKey, fmt.Sprintf("/old%d", i))
	}
	if err := a.s.DB.Exec(ctx, "DELETE FROM sqlite_sequence WHERE name = 'queue'"); err != nil {
		t.Fatal(err)
	}
	for i := range 3 {
		a.seed(site.IngestKey, fmt.Sprintf("/new%d", i))
	}
	if n, _ := a.s.ClickHouse.Exec(ctx, "SELECT count() FROM events", nil); strings.TrimSpace(n) != "6" {
		t.Errorf("%s of 6 hits", strings.TrimSpace(n))
	}
}

func TestAStoreFaultKeepsTheBatch(t *testing.T) {
	needClickHouse(t)
	a := newApp(t)
	ctx := context.Background()
	run := func(sql string) string {
		t.Helper()
		out, err := a.s.ClickHouse.Exec(ctx, sql, nil)
		if err != nil {
			t.Fatal(err)
		}
		return strings.TrimSpace(out)
	}
	if _, err := a.s.ClickHouse.Migrate(ctx); err != nil {
		t.Fatal(err)
	}
	site, _ := a.s.Sites.Add(ctx, "Site", "example.com", "UTC")
	key, _ := a.s.Ingestion.AddSecretKey(ctx, site.ID, "")
	var list []any
	for range 8 {
		list = append(list, map[string]any{"name": "Paid", "url": "https://example.com/x", "user_agent": chrome, "ip": "203.0.113.9"})
	}
	a.call("POST", "/v1/batch", key, list, nil)
	run("CREATE TABLE broken (x UInt8) ENGINE = MergeTree ORDER BY x")
	run("CREATE MATERIALIZED VIEW broken_view TO broken AS SELECT toUInt8(pathname) AS x FROM events")
	if _, err := a.s.writer.Flush(ctx); err == nil {
		t.Error("the fault is not reported")
	}
	if n, _ := a.s.Ingestion.QueueLength(ctx); n != 8 {
		t.Errorf("%d of 8 entries are still queued", n)
	}
	run("DROP VIEW broken_view")
	if _, err := a.s.writer.Flush(ctx); err != nil {
		t.Fatal(err)
	}
	if n := run("SELECT count() FROM events"); n != "8" {
		t.Errorf("%s of 8 events", n)
	}
	var kept int
	if err := a.s.DB.Row(ctx, "SELECT count(*) FROM rejected_events").Scan(&kept); err != nil || kept != 0 {
		t.Errorf("%d rejected (%v)", kept, err)
	}

	// A whole batch of rows that cannot be read means the store changed, so it waits.
	for range 20 {
		if err := a.s.DB.Exec(ctx, `INSERT INTO queue (kind, data) VALUES ('event', '{"project_id":"not a uuid"}')`); err != nil {
			t.Fatal(err)
		}
	}
	if _, err := a.s.writer.Flush(ctx); err == nil {
		t.Error("a batch without a readable row was dropped")
	}
	if n, _ := a.s.Ingestion.QueueLength(ctx); n != 20 {
		t.Errorf("%d of 20 entries are still queued", n)
	}
}

func TestResetLinksCannotBeBlocked(t *testing.T) {
	addr, messages := mailbox(t)
	a := newAppWith(t, func(c *config.Config) {
		c.URL, c.SMTP, c.MailFrom = "https://analytics.example.com", "smtp://"+addr, "ryvr@example.com"
	})
	if _, err := a.s.Identity.AddUser(context.Background(), "Ada", "ada@example.com", password, identity.Owner); err != nil {
		t.Fatal(err)
	}
	b := a.browser()
	b.visit("GET", "/forgot-password", nil)
	for i := range 4 {
		p := b.visit("POST", "/forgot-password", map[string]any{"email": "ada@example.com"})
		if len(p.errors()) > 0 || !strings.Contains(fmt.Sprint(p.Props["status"]), "on its way") {
			t.Errorf("request %d: %v %v", i+1, p.errors(), p.Props["status"])
		}
	}
	// Two, or four in case the minute turned meanwhile: the rest are not sent.
	time.Sleep(300 * time.Millisecond)
	if n := len(messages); n < 2 || n > 4 {
		t.Errorf("%d messages", n)
	}
}

func TestGuestSessionsAreShort(t *testing.T) {
	a := newApp(t)
	a.browser().login("nobody@example.com", "wrong")
	var left int64
	if err := a.s.DB.Row(context.Background(), "SELECT max(expires_at) - unixepoch() FROM logins WHERE user_id IS NULL").Scan(&left); err != nil || left > 3700 {
		t.Errorf("a guest session lasts %d seconds (%v)", left, err)
	}
}
