// Package clickhouse talks to the event store over its HTTP interface.
package clickhouse

import (
	"context"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strings"
	"time"
)

type Client struct {
	base, database, user, password string
	http                           *http.Client
}

func New(base, database, user, password string) *Client {
	return &Client{
		base: strings.TrimRight(base, "/"), database: database, user: user, password: password,
		http: &http.Client{Timeout: 30 * time.Second},
	}
}

// Exec runs one statement and returns the response body. Params bind to
// {name:Type} placeholders, so values never become part of the SQL text.
func (c *Client) Exec(ctx context.Context, sql string, params map[string]string) (string, error) {
	q := url.Values{"database": {c.database}}
	for k, v := range params {
		q.Set("param_"+k, escapeParam(v))
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, c.base+"/?"+q.Encode(), strings.NewReader(sql))
	if err != nil {
		return "", err
	}
	// Credentials go in headers so they stay out of access logs.
	req.Header.Set("X-ClickHouse-User", c.user)
	req.Header.Set("X-ClickHouse-Key", c.password)
	res, err := c.http.Do(req)
	if err != nil {
		return "", err
	}
	defer res.Body.Close()
	body, err := io.ReadAll(res.Body)
	if err != nil {
		return "", err
	}
	if res.StatusCode != http.StatusOK {
		return "", fmt.Errorf("clickhouse: HTTP %d: %.500s", res.StatusCode, strings.TrimSpace(string(body)))
	}
	return string(body), nil
}

func (c *Client) Ping(ctx context.Context) error {
	_, err := c.Exec(ctx, "SELECT 1", nil)
	return err
}

func (c *Client) Version(ctx context.Context) (string, error) {
	v, err := c.Exec(ctx, "SELECT version()", nil)
	return strings.TrimSpace(v), err
}

// escapeParam applies the TSV escaping ClickHouse expects in query parameters.
func escapeParam(v string) string {
	return strings.NewReplacer(`\`, `\\`, "\t", `\t`, "\n", `\n`, "\r", `\r`).Replace(v)
}
