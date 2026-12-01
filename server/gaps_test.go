package server

import (
	"context"
	"fmt"
	"net/http"
	"strings"
	"testing"
	"time"

	"github.com/RyvrAnalytics/ryvr/domains/identity"
	"github.com/RyvrAnalytics/ryvr/platform/config"
)

func TestMovingAnAccountTellsTheOldAddress(t *testing.T) {
	addr, messages := mailbox(t)
	a := newAppWith(t, func(c *config.Config) {
		c.URL, c.SMTP, c.MailFrom = "https://analytics.example.com", "smtp://"+addr, "ryvr@example.com"
	})
	b := a.member("ada@example.com", identity.Owner)
	if e := b.visit("PATCH", "/settings/profile", map[string]any{"name": "Ada", "email": "new@example.com", "current_password": password}).errors(); len(e) > 0 {
		t.Fatal(e)
	}
	select {
	case m := <-messages:
		if !strings.Contains(m, "ada@example.com") || !strings.Contains(m, "new@example.com") {
			t.Errorf("the message reads %q", m)
		}
	case <-time.After(5 * time.Second):
		t.Error("the old address was not told")
	}
}

func TestHitsAreLimitedByNetwork(t *testing.T) {
	a := newAppWith(t, func(c *config.Config) { c.RateLimit, c.ClientIPHeader = 1, "X-Forwarded-For" })
	ctx := context.Background()
	site, err := a.s.Sites.Add(ctx, "Site", "example.com", "UTC")
	if err != nil {
		t.Fatal(err)
	}
	for i := range 5 {
		req, _ := http.NewRequest("POST", a.url+"/e", strings.NewReader(fmt.Sprintf(`{"k":%q,"u":"https://example.com/"}`, site.IngestKey)))
		req.Header.Set("User-Agent", chrome)
		req.Header.Set("X-Forwarded-For", fmt.Sprintf("2001:db8:1:2::%d", i+1))
		res, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		res.Body.Close()
	}
	// Two, in case the minute turned meanwhile.
	if n, _ := a.s.Ingestion.QueueLength(ctx); n < 1 || n > 2 {
		t.Errorf("%d hits from one network", n)
	}
}

func TestAHeldRequestUsesTheRoleAtItsEnd(t *testing.T) {
	a := newApp(t)
	ctx := context.Background()
	a.member("other@example.com", identity.Owner)
	b := a.member("owner@example.com", identity.Owner)
	owner, _ := a.s.Identity.UserByEmail(ctx, "owner@example.com")
	// The same request works while the role lasts.
	res := b.hold("PUT", "/workspace", `{"name":"Ours","timezone":"UTC"}`)()
	if set, _ := a.s.Installation.Settings(ctx); set.Name != "Ours" {
		t.Fatalf("the settings did not change: %d %q", res.StatusCode, set.Name)
	}
	finish := b.hold("PUT", "/workspace", `{"name":"Taken over","timezone":"UTC"}`)
	if err := a.s.Identity.SetRole(ctx, owner.ID, identity.Viewer); err != nil {
		t.Fatal(err)
	}
	res = finish()
	if set, _ := a.s.Installation.Settings(ctx); set.Name != "Ours" || res.StatusCode != http.StatusForbidden {
		t.Errorf("someone demoted changed the settings: %d %q", res.StatusCode, set.Name)
	}
}

func TestARecoveryCodeWorksOnce(t *testing.T) {
	a := newApp(t)
	ctx := context.Background()
	u, err := a.s.Identity.AddUser(ctx, "Ada", "ada@example.com", password, identity.Owner)
	if err != nil {
		t.Fatal(err)
	}
	if err := a.s.Identity.SetTOTP(ctx, u.ID, "GEZDGNBVGY3TQOJQ", true, []string{"one"}); err != nil {
		t.Fatal(err)
	}
	const tries = 30
	results := make(chan bool, tries)
	for range tries {
		go func() {
			ok, err := a.s.Identity.UseRecoveryCode(ctx, u, "one")
			if err != nil {
				t.Error(err)
			}
			results <- ok
		}()
	}
	used := 0
	for range tries {
		if <-results {
			used++
		}
	}
	if used != 1 {
		t.Errorf("the code worked %d times", used)
	}
	// Codes made during setup do nothing until setup is confirmed.
	if err := a.s.Identity.SetTOTP(ctx, u.ID, "GEZDGNBVGY3TQOJQ", false, []string{"two"}); err != nil {
		t.Fatal(err)
	}
	if ok, _ := a.s.Identity.UseRecoveryCode(ctx, u, "two"); ok {
		t.Error("an unconfirmed code worked")
	}
}
