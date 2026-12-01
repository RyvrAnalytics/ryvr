package ingestion

import (
	"context"
	"encoding/json"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/RyvrAnalytics/ryvr/domains/exclusions"
	"github.com/RyvrAnalytics/ryvr/domains/sites"
	"github.com/RyvrAnalytics/ryvr/platform/clickhouse"
	"github.com/RyvrAnalytics/ryvr/platform/database"
)

const chrome = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"

type fixture struct {
	t     *testing.T
	s     *Store
	rules *exclusions.Store
	c     *Collector
	site  sites.Site
	now   time.Time
}

func newFixture(t *testing.T) *fixture {
	db, err := database.Open(filepath.Join(t.TempDir(), "ryvr.db"), sites.Schema, exclusions.Schema, Schema)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { db.Close() })
	s, st, rules := NewStore(db), sites.NewStore(db), exclusions.NewStore(db)
	site, err := st.Add(context.Background(), "Example", "example.com", "UTC")
	if err != nil {
		t.Fatal(err)
	}
	f := &fixture{t: t, s: s, rules: rules, site: site, now: time.Date(2026, 11, 30, 12, 0, 0, 0, time.UTC)}
	f.c = NewCollector(s, st, rules, NewGeo(""), "01960000-0000-7000-8000-0000000000ff", Options{SessionTimeout: 30 * time.Minute, RateLimit: 300, MaxBuffered: 1000, TrustCDNCountry: true})
	f.c.now = func() time.Time { return f.now }
	return f
}

func (f *fixture) hit(body, ua string) int {
	r := httptest.NewRequest("POST", "/e", strings.NewReader(strings.ReplaceAll(body, "KEY", f.site.IngestKey)))
	r.Header.Set("User-Agent", ua)
	r.Header.Set("CF-IPCountry", "ca")
	r.Header.Set("Accept-Language", "en-CA,en;q=0.9")
	w := httptest.NewRecorder()
	f.c.ServeHTTP(w, r)
	return w.Code
}

func (f *fixture) queued() []entry {
	e, _, err := f.s.nextBatch(context.Background(), 100)
	if err != nil {
		f.t.Fatal(err)
	}
	return e
}

func TestAcceptedHit(t *testing.T) {
	f := newFixture(t)
	if code := f.hit(`{"k":"KEY","u":"https://www.example.com/a%20b/?utm_source=news&utm_medium=email","w":1920,"p":{"plan":"pro","n":3,"ok":true,"x":[1]},"$":19.999951,"cur":"cad"}`, chrome); code != 202 {
		t.Fatal(code)
	}
	q := f.queued()
	if len(q) != 1 || q[0].Kind != "event" {
		t.Fatalf("%+v", q)
	}
	var e Event
	if err := json.Unmarshal([]byte(q[0].Data), &e); err != nil {
		t.Fatal(err)
	}
	if e.Pathname != "/a b" || e.Hostname != "www.example.com" || e.Channel != "Email" || e.Country != "CA" || e.Language != "en-ca" ||
		e.Browser != "Chrome" || e.Device != "desktop" || e.Revenue != "20.0000" || e.Currency != "CAD" || e.Name != "pageview" ||
		len(e.Props) != 3 || e.Props["n"] != "3" || e.Props["ok"] != "true" || e.TS != "2026-11-30 12:00:00.000" {
		t.Fatalf("%+v", e)
	}
	if strings.Contains(q[0].Data, "192.0.2.1") {
		t.Fatal("the IP address was stored")
	}
}

func TestDropsAndRejections(t *testing.T) {
	f := newFixture(t)
	if err := f.rules.Add(context.Background(), f.site.ID, exclusions.Rule{Field: "path", Operator: "starts_with", Value: "/admin"}); err != nil {
		t.Fatal(err)
	}
	cases := []struct {
		body, ua, reason string
		code             int
	}{
		{`{"k":"KEY","u":"https://example.com/"}`, "curl/8.9.1", ReasonAutomation, 202},
		{`{"k":"KEY","u":"https://example.com/","wd":1}`, chrome, ReasonAutomation, 202},
		{`{"k":"KEY","u":"https://evil.test/"}`, chrome, ReasonHostname, 202},
		{`{"k":"KEY","u":"https://example.com/admin/x"}`, chrome, ReasonRule, 202},
		{`{"k":"KEY","u":"https://example.com/","r":"https://semalt.com/"}`, chrome, ReasonSpam, 202},
		{`{"k":"ryvr_ingest_nope","u":"https://example.com/"}`, chrome, "", 400},
		{`{"k":"KEY","u":"javascript:alert(1)"}`, chrome, "", 400},
		{`{"k":"KEY","u":"ftp://example.com/"}`, chrome, "", 400},
		{`not json`, chrome, "", 400},
		{`null`, chrome, "", 400},
		{`{"k":"KEY","u":"https://example.com/","x":"` + strings.Repeat("a", maxBody) + `"}`, chrome, "", 400},
	}
	want := 0
	for _, c := range cases {
		if code := f.hit(c.body, c.ua); code != c.code {
			t.Errorf("%.60s: got %d", c.body, code)
		}
		if c.reason != "" {
			want++
		}
	}
	q := f.queued()
	if len(q) != want {
		t.Fatalf("queued %d, want %d", len(q), want)
	}
	i := 0
	for _, c := range cases {
		if c.reason == "" {
			continue
		}
		if q[i].Kind != "drop" || !strings.Contains(q[i].Data, `"`+c.reason+`"`) {
			t.Errorf("%s: %s", c.reason, q[i].Data)
		}
		i++
	}
}

func TestSessionsKeepTheirSourceAndEnd(t *testing.T) {
	f := newFixture(t)
	f.hit(`{"k":"KEY","u":"https://example.com/","r":"https://www.google.com/"}`, chrome)
	f.now = f.now.Add(29 * time.Minute)
	f.hit(`{"k":"KEY","u":"https://example.com/two"}`, chrome)
	f.now = f.now.Add(31 * time.Minute)
	f.hit(`{"k":"KEY","u":"https://example.com/three"}`, chrome)
	var e [3]Event
	for i, q := range f.queued() {
		if err := json.Unmarshal([]byte(q.Data), &e[i]); err != nil {
			t.Fatal(err)
		}
	}
	if e[0].SessionID != e[1].SessionID || e[1].Channel != "Search" {
		t.Errorf("the second hit left the session: %+v", e[1])
	}
	if e[2].SessionID == e[0].SessionID || e[2].Channel != "Direct" || e[2].VisitorID != e[0].VisitorID {
		t.Errorf("the third hit should start a session: %+v", e[2])
	}
	f.now = f.now.Add(24 * time.Hour)
	f.hit(`{"k":"KEY","u":"https://example.com/"}`, chrome)
	var next Event
	q := f.queued()
	// The batch end is fixed at three entries until Done, so finish it first.
	if len(q) != 3 {
		t.Fatalf("an unfinished batch grew to %d", len(q))
	}
	if err := f.s.done(context.Background(), q[2].ID, nil); err != nil {
		t.Fatal(err)
	}
	json.Unmarshal([]byte(f.queued()[0].Data), &next)
	if next.VisitorID == e[0].VisitorID {
		t.Error("the visitor id survived the day")
	}
}

func TestRateLimitAndShedding(t *testing.T) {
	f := newFixture(t)
	f.c.opt.RateLimit = 2
	for range 4 {
		f.hit(`{"k":"KEY","u":"https://example.com/"}`, chrome)
	}
	if n := len(f.queued()); n != 2 {
		t.Fatalf("rate limit let %d through", n)
	}
	f.c.opt.RateLimit, f.c.opt.MaxBuffered = 100, 2
	f.now = f.now.Add(time.Minute)
	f.hit(`{"k":"KEY","u":"https://example.com/"}`, chrome)
	shed := f.c.takeShed()
	if shed[f.site.ID+"|2026-11-30"] != 1 {
		t.Fatalf("%v", shed)
	}
}

func TestBatch(t *testing.T) {
	f := newFixture(t)
	ctx := context.Background()
	key, err := f.s.AddSecretKey(ctx, f.site.ID, "")
	if err != nil {
		t.Fatal(err)
	}
	send := func(token, body string) (int, string) {
		r := httptest.NewRequest("POST", "/v1/batch", strings.NewReader(body))
		r.Header.Set("Authorization", "Bearer "+token)
		r.Header.Set("User-Agent", "my-server/1.0")
		w := httptest.NewRecorder()
		f.c.Batch(w, r)
		return w.Code, strings.TrimSpace(w.Body.String())
	}
	event := `{"name":"Paid","url":"https://example.com/x","user_agent":"` + chrome + `","ip":"203.0.113.9","event_id":"order-1","ts":"2026-11-29T10:00:00Z","revenue":5,"currency":"cad"}`
	for _, c := range []struct {
		token, body, want string
		code              int
	}{
		{"", "[]", "", 401}, {"ryvr_sk_nope", "[]", "", 401}, {key, "{}", "", 422},
		{key, "[" + event + "]", `{"accepted":1,"rejected":0}`, 202},
		{key, "[" + event + "]", `{"accepted":0,"rejected":1}`, 202},
		{key, `[{"name":"x","url":"ftp://example.com"},{"name":"x","url":"https://example.com/","ts":"yesterday"},7,{"url":"https://example.com/"}]`, `{"accepted":0,"rejected":4}`, 202},
		// Without a visitor's user agent the server itself is filtered as automation.
		{key, `[{"name":"x","url":"https://example.com/","event_id":"again"}]`, `{"accepted":0,"rejected":1}`, 202},
		{key, `[{"name":"x","url":"https://example.com/","event_id":"again","user_agent":"` + chrome + `"}]`, `{"accepted":1,"rejected":0}`, 202},
	} {
		code, body := send(c.token, c.body)
		if code != c.code || c.want != "" && body != c.want {
			t.Errorf("%.60s: %d %s", c.body, code, body)
		}
	}
	var e Event
	if err := json.Unmarshal([]byte(f.queued()[0].Data), &e); err != nil || e.TS != "2026-11-29 10:00:00.000" || e.Revenue != "5.0000" || e.Currency != "CAD" {
		t.Fatalf("%+v %v", e, err)
	}
	rotated, err := f.s.AddSecretKey(ctx, f.site.ID, "1")
	if err != nil {
		t.Fatal(err)
	}
	if code, _ := send(key, "[]"); code != 401 {
		t.Error("a rotated key still works")
	}
	if _, body := send(rotated, "["+event+"]"); body != `{"accepted":0,"rejected":1}` {
		t.Error("an event id was counted again after rotation")
	}
}

func TestWritesToClickHouseOnce(t *testing.T) {
	base := os.Getenv("RYVR_TEST_CLICKHOUSE_URL")
	if base == "" {
		t.Skip("RYVR_TEST_CLICKHOUSE_URL is not set")
	}
	ctx := context.Background()
	user, pass := os.Getenv("RYVR_TEST_CLICKHOUSE_USER"), os.Getenv("RYVR_TEST_CLICKHOUSE_PASSWORD")
	admin := clickhouse.New(base, "default", user, pass)
	for _, sql := range []string{"DROP DATABASE IF EXISTS ryvr_go_ingest_test", "CREATE DATABASE ryvr_go_ingest_test"} {
		if _, err := admin.Exec(ctx, sql, nil); err != nil {
			t.Fatal(err)
		}
	}
	ch := clickhouse.New(base, "ryvr_go_ingest_test", user, pass)
	if _, err := ch.Migrate(ctx); err != nil {
		t.Fatal(err)
	}
	f := newFixture(t)
	f.now = time.Now()
	for range 3 {
		f.hit(`{"k":"KEY","u":"https://example.com/é","p":{"a":"b"},"$":1.5,"cur":"USD"}`, chrome)
	}
	f.hit(`{"k":"KEY","u":"https://example.com/"}`, "curl/8")
	f.hit(`{"k":"KEY","u":"https://example.com/"}`, "curl/8")

	// Simulate a crash after ClickHouse accepted the batch but before it was marked done.
	entries, token, err := f.s.nextBatch(ctx, batchSize)
	if err != nil || len(entries) != 5 {
		t.Fatalf("%d %v", len(entries), err)
	}
	var events []string
	for _, e := range entries {
		if e.Kind == "event" {
			events = append(events, e.Data)
		}
	}
	if err := ch.Insert(ctx, "events", events, token); err != nil {
		t.Fatal(err)
	}
	f.hit(`{"k":"KEY","u":"https://example.com/late"}`, chrome)

	w := NewWriter(f.s, ch, f.c)
	for {
		n, err := w.Flush(ctx)
		if err != nil {
			t.Fatal(err)
		}
		if n == 0 {
			break
		}
	}
	for sql, want := range map[string]string{
		"SELECT count(), uniqExact(visitor_id), uniqExact(session_id), toString(sum(revenue)), countIf(props['a'] = 'b'), countIf(pathname = '/é') FROM events": "4\t1\t1\t4.5\t3\t3\n",
		"SELECT reason, sum(hits) FROM ingest_drops GROUP BY reason": "automation\t2\n",
	} {
		got, err := ch.Exec(ctx, sql+" FORMAT TSV", nil)
		if err != nil || got != want {
			t.Errorf("%s\n got %q %v\nwant %q", sql, got, err, want)
		}
	}
}
