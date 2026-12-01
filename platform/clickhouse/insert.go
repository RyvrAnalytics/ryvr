package clickhouse

import (
	"context"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strings"
)

// Insert writes JSON rows and returns once they are stored. ClickHouse ignores a repeat of
// the same token. The table name must be a constant.
func (c *Client) Insert(ctx context.Context, table string, rows []string, token string) error {
	if len(rows) == 0 {
		return nil
	}
	q := url.Values{
		"database":                      {c.database},
		"query":                         {"INSERT INTO " + table + " FORMAT JSONEachRow"},
		"async_insert":                  {"0"},
		"insert_deduplication_token":    {token},
		"date_time_input_format":        {"best_effort"},
		"input_format_parallel_parsing": {"0"},
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, c.base+"/?"+q.Encode(), strings.NewReader(strings.Join(rows, "\n")))
	if err != nil {
		return err
	}
	req.Header.Set("X-ClickHouse-User", c.user)
	req.Header.Set("X-ClickHouse-Key", c.password)
	res, err := c.http.Do(req)
	if err != nil {
		return err
	}
	defer res.Body.Close()
	body, err := io.ReadAll(res.Body)
	if err != nil {
		return err
	}
	if res.StatusCode != http.StatusOK {
		return fmt.Errorf("clickhouse: insert into %s: HTTP %d: %.2000s", table, res.StatusCode, strings.TrimSpace(string(body)))
	}
	return nil
}
