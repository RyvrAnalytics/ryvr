package server

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strings"
	"testing"
	"time"

	"github.com/RyvrAnalytics/ryvr/domains/identity"
	"github.com/RyvrAnalytics/ryvr/platform/web"
)

// Each test is an attack that once worked.

func TestAnonymousFormsDoNotFillTheDisk(t *testing.T) {
	a := newApp(t)
	for range 30 {
		a.call("POST", "/reset-password", "", map[string]any{}, map[string]string{"X-Inertia-Error-Bag": strings.Repeat("\xff", 100_000)})
	}
	if n := a.logins(); n > 10 {
		t.Errorf("%d sessions", n)
	}
	var largest int
	if err := a.s.DB.Row(context.Background(), "SELECT ifnull(max(length(data)), 0) FROM logins").Scan(&largest); err != nil || largest > 1000 {
		t.Errorf("a session holds %d bytes (%v)", largest, err)
	}
}

// hold sends everything but the last byte of a request, and returns a function that finishes it.
func (b *browser) hold(method, path, body string) func() *http.Response {
	b.app.t.Helper()
	u, _ := url.Parse(b.app.url)
	conn, err := net.Dial("tcp", u.Host)
	if err != nil {
		b.app.t.Fatal(err)
	}
	cookie := b.client.Jar.Cookies(u)[0]
	fmt.Fprintf(conn, "%s %s HTTP/1.1\r\nHost: %s\r\nCookie: %s=%s\r\nContent-Type: application/json\r\nSec-Fetch-Site: same-origin\r\nContent-Length: %d\r\n\r\n%s",
		method, path, u.Host, cookie.Name, cookie.Value, len(body), body[:len(body)-1])
	time.Sleep(100 * time.Millisecond)
	return func() *http.Response {
		defer conn.Close()
		fmt.Fprint(conn, body[len(body)-1:])
		res, err := http.ReadResponse(bufio.NewReader(conn), nil)
		if err != nil {
			b.app.t.Fatal(err)
		}
		return res
	}
}

func TestAHeldRequestDoesNotOutliveItsSession(t *testing.T) {
	a := newApp(t)
	b := a.browser()
	b.register("Ada", "ada@example.com")
	u, _ := a.s.Identity.UserByEmail(context.Background(), "ada@example.com")
	finish := b.hold("PATCH", "/settings/profile", "{}")
	if err := a.s.Identity.SetPassword(context.Background(), u.ID, "a brand new password", ""); err != nil {
		t.Fatal(err)
	}
	finish()
	if n := a.logins(); n != 0 {
		t.Error("the ended session came back")
	}
}

func TestAnEndedSessionIsNotSavedAgain(t *testing.T) {
	a := newApp(t)
	ctx := context.Background()
	if err := a.s.Identity.UpdateLogin(ctx, "gone", "{}", time.Now().Add(time.Hour)); err == nil || a.logins() != 0 {
		t.Errorf("saved: %v", err)
	}
}

func TestDemotionSticks(t *testing.T) {
	a := newApp(t)
	ctx := context.Background()
	a.browser().register("Ada", "ada@example.com")
	b := a.member("admin@example.com", identity.Admin)
	admin, _ := a.s.Identity.UserByEmail(ctx, "admin@example.com")
	other, _ := a.s.Identity.AddUser(ctx, "Bo", "bo@example.com", password, identity.Viewer)
	finish := b.hold("PUT", fmt.Sprintf("/workspace/members/%d", admin.ID), `{"role":"admin"}`)
	if err := a.s.Identity.SetRole(ctx, admin.ID, identity.Viewer); err != nil {
		t.Fatal(err)
	}
	finish()
	if u, _ := a.s.Identity.User(ctx, admin.ID); u.Role != identity.Viewer {
		t.Errorf("the role is %s again", u.Role)
	}
	// The same decision, made just before the change and written just after.
	for name, err := range map[string]error{
		"role":   a.s.Identity.SetRoleBy(ctx, admin, other, identity.Admin),
		"remove": a.s.Identity.DeleteUserBy(ctx, admin, other),
	} {
		if err != identity.ErrChanged {
			t.Errorf("%s: %v", name, err)
		}
	}
	if _, err := a.s.Identity.Invite(ctx, "x@example.com", identity.Admin, admin, time.Hour); !errors.Is(err, identity.ErrChanged) {
		t.Errorf("invite: %v", err)
	}
}

func TestLimitsCountNetworks(t *testing.T) {
	for in, want := range map[string]string{"2001:db8:1:2:3::4": "2001:db8:1:2::/64", "2001:db8:1:2:ffff::1": "2001:db8:1:2::/64", "203.0.113.9": "203.0.113.9", "x": "x"} {
		if got := web.Network(in); got != want {
			t.Errorf("%s: %s", in, got)
		}
	}
	r := httptest.NewRequest("GET", "/", nil)
	r.Header.Add("X-Forwarded-For", "198.51.100.1, 203.0.113.7")
	if got := web.ClientIP(r, "X-Forwarded-For"); got != "203.0.113.7" {
		t.Errorf("a visitor chose their address: %s", got)
	}
	a := newApp(t)
	a.browser().register("Ada", "ada@example.com")
	// Guesses at one account from many addresses, all at once.
	results := make(chan string, 60)
	for i := range 60 {
		go func() {
			req := httptest.NewRequest("POST", "/login", strings.NewReader(`{"email":"ada@example.com","password":"wrong"}`))
			req.Header.Set("Content-Type", "application/json")
			req.Header.Set("Accept", "application/json")
			req.RemoteAddr = fmt.Sprintf("203.0.113.%d:1", i)
			w := httptest.NewRecorder()
			a.s.ServeHTTP(w, req)
			results <- w.Body.String()
		}()
	}
	checked := 0
	for range 60 {
		if strings.Contains(<-results, "do not match") {
			checked++
		}
	}
	// Twice the limit, in case the minute turns during the test.
	if checked > 40 {
		t.Errorf("%d passwords were checked", checked)
	}
}

func TestChangingTheAddressNeedsThePassword(t *testing.T) {
	a := newApp(t)
	ctx := context.Background()
	b := a.browser()
	b.register("Ada", "ada@example.com")
	u, _ := a.s.Identity.UserByEmail(ctx, "ada@example.com")
	token, _ := a.s.Identity.AddPasswordReset(ctx, u.ID, time.Hour)
	b.visit("GET", "/settings/profile", nil)
	if e := b.visit("PATCH", "/settings/profile", map[string]any{"name": "Ada", "email": "eve@example.com"}).errors(); e["current_password"] == nil {
		t.Error("the address changed without the password")
	}
	if e := b.visit("PATCH", "/settings/profile", map[string]any{"name": "Ada L", "email": "ada@example.com"}).errors(); len(e) > 0 {
		t.Error(e)
	}
	if e := b.visit("PATCH", "/settings/profile", map[string]any{"name": "Ada", "email": "ada2@example.com", "current_password": password}).errors(); len(e) > 0 {
		t.Error(e)
	}
	if _, err := a.s.Identity.PasswordReset(ctx, token); err == nil {
		t.Error("an old reset link survived the change")
	}
	if p := b.visit("DELETE", fmt.Sprintf("/workspace/members/%d", u.ID), nil); p.status != 403 {
		t.Errorf("an account was deleted without its password: %d", p.status)
	}
}

func TestRecoveryCodesAndLocks(t *testing.T) {
	a := newApp(t)
	ctx := context.Background()
	a.browser().register("Ada", "ada@example.com")
	u, _ := a.s.Identity.UserByEmail(ctx, "ada@example.com")
	if err := a.s.Identity.SetTOTP(ctx, u.ID, "GEZDGNBVGY3TQOJQ", true, []string{"one", "two"}); err != nil {
		t.Fatal(err)
	}
	stale, _ := a.s.Identity.User(ctx, u.ID)
	for i, want := range []bool{true, false} {
		if ok, err := a.s.Identity.UseRecoveryCode(ctx, stale, "one"); ok != want || err != nil {
			t.Errorf("use %d: %v %v", i+1, ok, err)
		}
	}
	if err := a.s.Identity.SetTOTP(ctx, u.ID, "", false, nil); err != nil {
		t.Fatal(err)
	}
	if ok, _ := a.s.Identity.UseRecoveryCode(ctx, stale, "two"); ok {
		t.Error("a code worked after two-factor was turned off")
	}
	if now, _ := a.s.Identity.User(ctx, u.ID); now.TOTPConfirmed {
		t.Error("two-factor came back on")
	}

	start := time.Now()
	for i := 1; i <= 12; i++ {
		n, err := a.s.Identity.RecordCode(ctx, u.ID, false, start)
		got, _ := a.s.Identity.User(ctx, u.ID)
		locked := got.TOTPLockedUntil.After(start)
		if n != i || err != nil || locked != (i >= 10) {
			t.Errorf("failure %d: n=%d locked=%v %v", i, n, locked, err)
		}
	}
	if _, err := a.s.Identity.RecordCode(ctx, u.ID, true, start); err != nil {
		t.Fatal(err)
	}
	if got, _ := a.s.Identity.User(ctx, u.ID); got.TOTPLockedUntil.After(start) {
		t.Error("a right code did not unlock")
	}
}

func TestAPasswordChangeEndsAnOpenChallenge(t *testing.T) {
	a := newApp(t)
	ctx := context.Background()
	a.browser().register("Ada", "ada@example.com")
	u, _ := a.s.Identity.UserByEmail(ctx, "ada@example.com")
	if err := a.s.Identity.SetTOTP(ctx, u.ID, "GEZDGNBVGY3TQOJQ", true, []string{"one"}); err != nil {
		t.Fatal(err)
	}
	b := a.browser()
	b.login("ada@example.com", password)
	if err := a.s.Identity.SetPassword(ctx, u.ID, "a brand new password", ""); err != nil {
		t.Fatal(err)
	}
	if p := b.visit("POST", "/two-factor-challenge", map[string]any{"recovery_code": "one"}); p.Component != "auth/Login" {
		t.Errorf("the old password still led to %s", p.Component)
	}
}

func TestOneBadEventDoesNotStopTheOthers(t *testing.T) {
	needClickHouse(t)
	a := newApp(t)
	ctx := context.Background()
	if _, err := a.s.ClickHouse.Migrate(ctx); err != nil {
		t.Fatal(err)
	}
	site, _ := a.s.Sites.Add(ctx, "Site", "example.com", "UTC")
	key, _ := a.s.Ingestion.AddSecretKey(ctx, site.ID, "")
	event := func(id string) map[string]any {
		return map[string]any{"name": "Paid", "url": "https://example.com/", "user_agent": chrome, "ip": "203.0.113.9", "event_id": id}
	}
	// Every spelling of an id is stored as the plain one.
	ids := []string{"urn:uuid:6ba7b810-9dad-11d1-80b4-00c04fd430c8", "{6ba7b811-9dad-11d1-80b4-00c04fd430c8}", "6ba7b8129dad11d180b400c04fd430c8", "6ba7b813-9dad-11d1-80b4-00c04fd430c8", "order-1"}
	var list []any
	for _, id := range ids {
		list = append(list, event(id))
	}
	if code, body := a.call("POST", "/v1/batch", key, list, nil); code != 202 || !strings.Contains(body, `"accepted":5`) {
		t.Fatalf("%d %s", code, body)
	}
	// A row the event store cannot read, however it got there.
	if err := a.s.DB.Exec(ctx, `INSERT INTO queue (kind, data) VALUES ('event', '{"project_id":"not a uuid"}')`); err != nil {
		t.Fatal(err)
	}
	a.seed(site.IngestKey, "/after")
	if n, _ := a.s.ClickHouse.Exec(ctx, "SELECT count() FROM events", nil); strings.TrimSpace(n) != "6" {
		t.Errorf("%s events were stored", strings.TrimSpace(n))
	}
	if n, _ := a.s.Ingestion.QueueLength(ctx); n != 0 {
		t.Errorf("%d entries are stuck", n)
	}
	var kept string
	if err := a.s.DB.Row(ctx, "SELECT data FROM rejected_events").Scan(&kept); err != nil || !strings.Contains(kept, "not a uuid") {
		t.Errorf("the bad event is not kept: %q %v", kept, err)
	}
}

func TestBatchesAreBoundedInBytes(t *testing.T) {
	needClickHouse(t)
	a := newApp(t)
	ctx := context.Background()
	if _, err := a.s.ClickHouse.Migrate(ctx); err != nil {
		t.Fatal(err)
	}
	site, _ := a.s.Sites.Add(ctx, "Site", "example.com", "UTC")
	props := map[string]string{}
	for i := range 14 {
		props[fmt.Sprintf("p%d", i)] = strings.Repeat("<", 512)
	}
	var body bytes.Buffer
	enc := json.NewEncoder(&body)
	enc.SetEscapeHTML(false)
	_ = enc.Encode(map[string]any{"k": site.IngestKey, "u": "https://example.com/", "p": props})
	req, _ := http.NewRequest("POST", a.url+"/e", &body)
	req.Header.Set("User-Agent", chrome)
	if res, err := http.DefaultClient.Do(req); err != nil || res.StatusCode != 202 {
		t.Fatal(res, err)
	}
	var size int
	if err := a.s.DB.Row(ctx, "SELECT length(data) FROM queue").Scan(&size); err != nil || size > 10_000 {
		t.Errorf("an 8 KB hit takes %d bytes (%v)", size, err)
	}
	if err := a.s.DB.Exec(ctx, "INSERT INTO queue (kind, data) SELECT kind, data FROM queue, (WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000) SELECT i FROM n)"); err != nil {
		t.Fatal(err)
	}
	n, err := a.s.writer.Flush(ctx)
	if err != nil || n == 0 || n*size > 9<<20 {
		t.Errorf("a batch held %d rows of %d bytes (%v)", n, size, err)
	}
}

func TestRealtimeEmbedsKeepLockedFilters(t *testing.T) {
	needClickHouse(t)
	a := newApp(t)
	ctx := context.Background()
	if _, err := a.s.ClickHouse.Migrate(ctx); err != nil {
		t.Fatal(err)
	}
	b := a.browser()
	b.register("Ada", "ada@example.com")
	b.visit("POST", "/start", map[string]any{"workspace": "Example", "timezone": "UTC", "site_name": "Site", "domain": "example.com"})
	list, _ := a.s.Sites.Active(ctx)
	a.seed(list[0].IngestKey, "/", "/pricing")
	b.visit("GET", "/workspace/embedding", nil)
	p := b.visit("POST", "/workspace/embedding", map[string]any{"name": "k", "allowed_origins": []string{"https://app.example"}, "widgets": []string{"realtime"}, "max_ttl_seconds": 600})
	kid := fmt.Sprint(p.Props["once"].(map[string]any)["newEmbedKey"].(map[string]any)["id"])
	mint, _ := a.s.Identity.AddAPIKey(ctx, identity.APIKey{Name: "mint", Scopes: []string{identity.ScopeEmbed}})
	for hostname, want := range map[string]string{"example.com": `"visitors":1`, "tenant-b.example.com": `"visitors":0`} {
		_, raw := a.call("POST", "/api/v1/embed/tokens", mint, map[string]any{"key_id": kid, "filters": map[string]any{"locked": map[string]string{"hostname": hostname}}}, nil)
		var m struct{ Token string }
		_ = json.Unmarshal([]byte(raw), &m)
		if code, body := a.call("GET", "/embed/v1/"+kid+"/realtime", m.Token, nil, nil); code != 200 || !strings.Contains(body, want) {
			t.Errorf("%s: %d %s", hostname, code, body)
		}
	}
}
