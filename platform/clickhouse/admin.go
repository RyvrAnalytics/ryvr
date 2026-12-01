package clickhouse

import (
	"context"
	"regexp"
	"strings"
	"time"
)

// Codes for queries that hit a time, row or memory limit.
var limitCode = regexp.MustCompile(`Code: (158|159|160|241|307|396)\b`)

// IsLimit says whether a query was stopped because it cost too much.
func IsLimit(err error) bool { return err != nil && limitCode.MatchString(err.Error()) }

// Codes for rows that cannot be read, as opposed to a store that is busy or broken.
var dataCode = regexp.MustCompile(`Code: (6|26|27|38|41|43|53|69|72|117|130|131|376|441|675)\b`)

// IsBadData says whether an insert failed because of the rows themselves.
func IsBadData(err error) bool {
	return err != nil && dataCode.MatchString(err.Error()) && strings.Contains(err.Error(), "HTTP 400")
}

// EraseSite deletes everything recorded for a site.
func (c *Client) EraseSite(ctx context.Context, siteID string) error {
	return c.delete(ctx, "project_id = {p:UUID}", "project_id = {p:UUID}", map[string]string{"p": siteID})
}

// EraseBefore deletes what a site recorded before a time.
func (c *Client) EraseBefore(ctx context.Context, siteID string, before time.Time) error {
	return c.delete(ctx, "project_id = {p:UUID} AND ts < {before:DateTime64(3)}", "project_id = {p:UUID} AND day < toDate({before:DateTime64(3)})",
		map[string]string{"p": siteID, "before": before.UTC().Format("2006-01-02 15:04:05")})
}

func (c *Client) delete(ctx context.Context, events, drops string, params map[string]string) error {
	if _, err := c.Exec(ctx, "DELETE FROM events WHERE "+events, params); err != nil {
		return err
	}
	_, err := c.Exec(ctx, "DELETE FROM ingest_drops WHERE "+drops, params)
	return err
}
