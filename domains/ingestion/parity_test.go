package ingestion

import (
	"encoding/json"
	"os"
	"testing"

	"github.com/RyvrAnalytics/ryvr/domains/exclusions"
	"github.com/RyvrAnalytics/ryvr/domains/sites"
)

// The expected values come from ryvr-php, so both versions count the same traffic the same way.
func TestParityWithPHP(t *testing.T) {
	raw, err := os.ReadFile("testdata/php.json")
	if err != nil {
		t.Fatal(err)
	}
	var v struct {
		Agents []struct {
			UA     string
			Width  int
			Parsed Client
			Class  string
		}
		Sources []struct {
			Ref   string
			Query map[string]string
			Out   Source
		}
		Operators []struct {
			Op, Subject, Value string
			Out                bool
		}
		Hosts []struct{ In, Out string }
		Spam  []struct {
			In  string
			Out bool
		}
		Uint60 string
	}
	if err := json.Unmarshal(raw, &v); err != nil {
		t.Fatal(err)
	}
	if len(v.Agents) < 100 || len(v.Sources) < 100 || len(v.Operators) < 10 {
		t.Fatal("the vectors are incomplete")
	}
	for _, c := range v.Agents {
		if got := ParseUserAgent(c.UA, c.Width); got != c.Parsed {
			t.Errorf("agent %q width %d\n got %+v\nwant %+v", c.UA, c.Width, got, c.Parsed)
		}
		if got := ClassifyAgent(c.UA); got != c.Class {
			t.Errorf("class %q: got %q want %q", c.UA, got, c.Class)
		}
	}
	own := []string{"example.com", "www.example.com"}
	for _, c := range v.Sources {
		if got := ResolveSource(c.Ref, c.Query, own); got != c.Out {
			t.Errorf("source %q %v\n got %+v\nwant %+v", c.Ref, c.Query, got, c.Out)
		}
	}
	for _, c := range v.Operators {
		if got := (exclusions.Rule{Operator: c.Op, Value: c.Value}).Matches(c.Subject); got != c.Out {
			t.Errorf("operator %+v: got %v", c, got)
		}
	}
	for _, c := range v.Hosts {
		if got := sites.NormalizeHost(c.In); got != c.Out {
			t.Errorf("host %q: got %q want %q", c.In, got, c.Out)
		}
	}
	for _, c := range v.Spam {
		if got := IsSpamReferrer(c.In); got != c.Out {
			t.Errorf("spam %q: got %v", c.In, got)
		}
	}
	if got := visitorID("salt", "project", "203.0.113.5", "agent"); got != v.Uint60 {
		t.Errorf("visitor id: got %s want %s", got, v.Uint60)
	}
}
