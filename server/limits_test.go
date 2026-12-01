package server

import (
	"bufio"
	"context"
	"fmt"
	"net"
	"net/http"
	"strings"
	"testing"
	"time"

	"github.com/RyvrAnalytics/ryvr/domains/identity"
	"github.com/RyvrAnalytics/ryvr/platform/config"
)

// mailbox is a mail server that hands over what it receives.
func mailbox(t *testing.T) (addr string, messages <-chan string) {
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { l.Close() })
	ch := make(chan string, 20)
	go func() {
		for {
			conn, err := l.Accept()
			if err != nil {
				return
			}
			go func() {
				defer conn.Close()
				fmt.Fprint(conn, "220 ok\r\n")
				in := bufio.NewScanner(conn)
				var body strings.Builder
				reading := false
				for in.Scan() {
					switch line := in.Text(); {
					case reading && line == ".":
						ch <- body.String()
						reading = false
						fmt.Fprint(conn, "250 ok\r\n")
					case reading:
						body.WriteString(line + "\n")
					case line == "DATA":
						reading = true
						fmt.Fprint(conn, "354 go on\r\n")
					case line == "QUIT":
						fmt.Fprint(conn, "221 bye\r\n")
						return
					default:
						fmt.Fprint(conn, "250 ok\r\n")
					}
				}
			}()
		}
	}()
	return l.Addr().String(), ch
}

func TestWrongCodesLockAndWarn(t *testing.T) {
	addr, messages := mailbox(t)
	a := newAppWith(t, func(c *config.Config) {
		c.URL, c.SMTP, c.MailFrom = "https://analytics.example.com", "smtp://"+addr, "ryvr@example.com"
	})
	ctx := context.Background()
	u, err := a.s.Identity.AddUser(ctx, "Ada", "ada@example.com", password, identity.Owner)
	if err != nil {
		t.Fatal(err)
	}
	if err := a.s.Identity.SetTOTP(ctx, u.ID, "GEZDGNBVGY3TQOJQ", true, []string{"one"}); err != nil {
		t.Fatal(err)
	}
	// Nine wrong codes so far; the tenth locks.
	for range 9 {
		if _, err := a.s.Identity.RecordCode(ctx, u.ID, false, time.Now()); err != nil {
			t.Fatal(err)
		}
	}
	b := a.browser()
	b.login("ada@example.com", password)
	if e := b.visit("POST", "/two-factor-challenge", map[string]any{"recovery_code": "wrong"}).errors(); e["recovery_code"] == nil {
		t.Errorf("a wrong code: %v", e)
	}
	select {
	case m := <-messages:
		if !strings.Contains(m, "ada@example.com") || !strings.Contains(m, "wrong two-factor codes") {
			t.Errorf("the warning reads %q", m)
		}
	case <-time.After(5 * time.Second):
		t.Error("nobody was warned")
	}
	// A right code does not help while locked.
	if p := b.visit("POST", "/two-factor-challenge", map[string]any{"recovery_code": "one"}); p.Component != "auth/TwoFactorChallenge" {
		t.Errorf("a locked account let someone in: %s", p.Component)
	}
}

func TestAFullDataFileRefusesHits(t *testing.T) {
	// The answer is 202 either way, so only the queue tells.
	queued := func(a *app) int64 {
		ctx := context.Background()
		site, err := a.s.Sites.Add(ctx, "Site", "example.com", "UTC")
		if err != nil {
			t.Fatal(err)
		}
		req, _ := http.NewRequest("POST", a.url+"/e", strings.NewReader(fmt.Sprintf(`{"k":%q,"u":"https://example.com/"}`, site.IngestKey)))
		req.Header.Set("User-Agent", chrome)
		res, err := http.DefaultClient.Do(req)
		if err != nil || res.StatusCode != 202 {
			t.Fatal(res, err)
		}
		res.Body.Close()
		n, err := a.s.Ingestion.QueueLength(ctx)
		if err != nil {
			t.Fatal(err)
		}
		return n
	}
	for _, limit := range []int{0, 64} {
		if n := queued(newAppWith(t, func(c *config.Config) { c.MaxDataMB = limit })); n != 1 {
			t.Errorf("limit %d: %d queued", limit, n)
		}
	}
	full := newAppWith(t, func(c *config.Config) { c.MaxDataMB = 1 })
	if err := full.s.DB.Exec(context.Background(), "INSERT INTO meta (key, value) VALUES ('filler', hex(zeroblob(1048576)))"); err != nil {
		t.Fatal(err)
	}
	if n := queued(full); n != 0 {
		t.Errorf("a full data file queued %d", n)
	}
}
