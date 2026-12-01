package web

import (
	"context"
	"fmt"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

// savedSessions remembers what was stored.
type savedSessions struct{ data string }

func (s *savedSessions) LoadLogin(context.Context, string) (int64, string, time.Time, error) {
	return 0, "", time.Time{}, nil
}

func (s *savedSessions) CreateLogin(_ context.Context, _ string, _ int64, _, data string, _ time.Time) error {
	s.data = data
	return nil
}

func (s *savedSessions) UpdateLogin(_ context.Context, _, data string, _ time.Time) error {
	s.data = data
	return nil
}

func (s *savedSessions) DeleteLogin(context.Context, string) error { return nil }

func TestSessionsStaySmall(t *testing.T) {
	store := &savedSessions{}
	w := New(Options{Sessions: store})
	c := &Ctx{W: httptest.NewRecorder(), Request: httptest.NewRequest("POST", "/", nil), Session: &Session{}, web: w, values: map[any]any{}}
	c.Session.SetValue("challenge", "kept")
	c.Session.flashErrors("", Errors{"name": strings.Repeat("x", 2*maxSession)})
	if err := c.saveSession(); err != nil {
		t.Fatal(err)
	}
	if len(store.data) > 1000 || !strings.Contains(store.data, "kept") {
		t.Errorf("stored %d bytes: %.80s", len(store.data), store.data)
	}
}

func TestErrorBagNames(t *testing.T) {
	for name, want := range map[string]bool{"updatePassword": true, strings.Repeat("a", 65): false, "a b": false, "\xff": false, "1": false} {
		s := &Session{}
		s.flashErrors(name, Errors{"x": "y"})
		if _, got := s.data.Bags[name]; got != want {
			t.Errorf("%q: %v", name, got)
		}
	}
}

func TestLimiterIsBounded(t *testing.T) {
	l := NewLimiter()
	for i := range maxKeys + 100 {
		l.Allow(fmt.Sprint(i), 1)
	}
	if len(l.hits) > maxKeys {
		t.Errorf("%d keys", len(l.hits))
	}
}
