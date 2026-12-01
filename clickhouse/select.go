package clickhouse

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"
)

type limitsKey struct{}

// Limits tightens what one query may cost, for callers that are not signed in.
type Limits struct{ Seconds, Rows int }

func WithLimits(ctx context.Context, l Limits) context.Context {
	return context.WithValue(ctx, limitsKey{}, l)
}

// Select runs a read-only query and decodes each row into T. Params bind to {name:Type}
// placeholders, so values never become part of the SQL text.
func Select[T any](ctx context.Context, c *Client, sql string, params map[string]any) ([]T, error) {
	q := url.Values{
		"database":           {c.database},
		"session_timezone":   {"UTC"},
		"readonly":           {"2"},
		"max_execution_time": {"20"},
		"output_format_json_quote_64bit_integers":      {"0"},
		"output_format_json_quote_denormals":           {"0"},
		"http_write_exception_in_output_format":        {"0"},
		"cancel_http_readonly_queries_on_client_close": {"1"},
	}
	if l, ok := ctx.Value(limitsKey{}).(Limits); ok {
		q.Set("max_execution_time", strconv.Itoa(l.Seconds))
		q.Set("max_rows_to_read", strconv.Itoa(l.Rows))
		q.Set("timeout_overflow_mode", "throw")
		q.Set("read_overflow_mode", "throw")
	}
	for k, v := range params {
		q.Set("param_"+k, formatParam(v))
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, c.base+"/?"+q.Encode(), strings.NewReader(sql+" FORMAT JSONEachRow"))
	if err != nil {
		return nil, err
	}
	req.Header.Set("X-ClickHouse-User", c.user)
	req.Header.Set("X-ClickHouse-Key", c.password)
	res, err := c.http.Do(req)
	if err != nil {
		return nil, err
	}
	defer res.Body.Close()
	body, err := io.ReadAll(res.Body)
	if err != nil {
		return nil, err
	}
	if res.StatusCode != http.StatusOK {
		return nil, fmt.Errorf("clickhouse: HTTP %d: %.500s", res.StatusCode, strings.TrimSpace(string(body)))
	}
	rows := []T{}
	dec := json.NewDecoder(bytes.NewReader(body))
	for {
		var row T
		err := dec.Decode(&row)
		if err == io.EOF {
			return rows, nil
		}
		if err != nil {
			// An exception can follow the first rows, after the status was sent.
			return nil, fmt.Errorf("clickhouse: unreadable response: %.500s", strings.TrimSpace(string(body[max(0, len(body)-500):])))
		}
		rows = append(rows, row)
	}
}

func formatParam(v any) string {
	switch t := v.(type) {
	case string:
		return escapeParam(t)
	case time.Time:
		return t.UTC().Format("2006-01-02 15:04:05")
	case []string:
		quoted := make([]string, len(t))
		for i, s := range t {
			quoted[i] = "'" + strings.NewReplacer(`\`, `\\`, `'`, `\'`).Replace(s) + "'"
		}
		return "[" + strings.Join(quoted, ",") + "]"
	}
	return fmt.Sprint(v)
}
