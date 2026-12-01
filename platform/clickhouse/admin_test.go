package clickhouse

import (
	"errors"
	"testing"
)

func TestIsBadData(t *testing.T) {
	const row = "clickhouse: insert into events: HTTP 400: Code: 376. DB::Exception: Cannot parse uuid: (at row 1)"
	for message, want := range map[string]bool{
		row: true,
		row + ": while pushing to view ryvr.copy":                                                         false,
		"clickhouse: insert into events: HTTP 400: Code: 376. DB::Exception: Cannot parse uuid":           false,
		"clickhouse: insert into events: HTTP 500: Code: 241. DB::Exception: Memory limit (at row 1)":     false,
		"clickhouse: insert into events: HTTP 400: Code: 53. DB::Exception: Type mismatch (at row 1)":     false,
		"clickhouse: insert into events: HTTP 400: Code: 60. DB::Exception: Code: 376. DB:: x (at row 1)": false,
	} {
		if got := IsBadData(errors.New(message)); got != want {
			t.Errorf("%s: %v", message, got)
		}
	}
	if IsBadData(nil) {
		t.Error("nil")
	}
}
