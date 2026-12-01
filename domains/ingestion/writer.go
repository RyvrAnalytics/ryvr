package ingestion

import (
	"context"
	"encoding/json"
	"errors"
	"log/slog"
	"maps"
	"slices"
	"strings"
	"time"

	"github.com/RyvrAnalytics/ryvr/platform/clickhouse"
	"github.com/google/uuid"
)

const batchSize = 5000

// Writer moves queued entries into the event store.
type Writer struct {
	store     *Store
	ch        *clickhouse.Client
	collector *Collector
}

func NewWriter(s *Store, ch *clickhouse.Client, c *Collector) *Writer {
	return &Writer{store: s, ch: ch, collector: c}
}

// Run writes until ctx ends, then drains what is already queued.
func (w *Writer) Run(ctx context.Context) {
	failures, purged := 0, time.Time{}
	for ctx.Err() == nil {
		if time.Since(purged) > time.Hour {
			purged = time.Now()
			if err := w.store.purge(ctx, purged); err != nil {
				slog.Warn("purge failed", "error", err)
			}
		}
		n, err := w.Flush(ctx)
		wait := time.Second
		switch {
		case err != nil && ctx.Err() == nil:
			failures++
			wait = min(30*time.Second, time.Second<<min(failures, 5))
			slog.Warn("write failed; events stay queued", "error", err, "attempt", failures)
		case n >= batchSize:
			failures, wait = 0, 0
		default:
			failures = 0
		}
		select {
		case <-ctx.Done():
		case <-time.After(wait):
		}
	}
	drain, cancel := context.WithTimeout(context.WithoutCancel(ctx), 10*time.Second)
	defer cancel()
	for {
		if n, err := w.Flush(drain); err != nil || n == 0 {
			return
		}
	}
}

// Flush writes one batch and returns how many entries it held.
func (w *Writer) Flush(ctx context.Context) (int, error) {
	if err := w.flushShed(ctx); err != nil {
		return 0, err
	}
	entries, token, err := w.store.nextBatch(ctx, batchSize)
	if err != nil || len(entries) == 0 {
		return 0, err
	}
	var events []string
	drops := map[Drop]int{}
	for _, e := range entries {
		switch e.Kind {
		case "event":
			events = append(events, e.Data)
		case "drop":
			var d Drop
			if err := json.Unmarshal([]byte(e.Data), &d); err != nil {
				return 0, err
			}
			drops[d]++
		}
	}
	// The same batch always has the same token, so a retry is not counted twice.
	var rejected []rejection
	if err := w.insert(ctx, events, token, &rejected); err != nil {
		return 0, err
	}
	// Rows arrive in a form this program made, so when none can be read it is the store that changed.
	if len(rejected) == len(events) && len(events) >= 20 {
		return 0, errors.New("the event store cannot read any event: " + rejected[0].reason)
	}
	for _, r := range rejected {
		slog.Error("an event was set aside in rejected_events because the event store cannot read it", "error", r.reason)
	}
	if err := w.ch.Insert(ctx, "ingest_drops", dropRows(drops), token); err != nil {
		return 0, err
	}
	return len(entries), w.store.done(ctx, entries[len(entries)-1].ID, rejected)
}

// insert stores events. When the store cannot read one, the rest are still written: one bad
// row must not stop every site. Halving is the same on every retry, so tokens still match.
func (w *Writer) insert(ctx context.Context, events []string, token string, rejected *[]rejection) error {
	err := w.ch.Insert(ctx, "events", events, token)
	if err == nil || !clickhouse.IsBadData(err) {
		return err
	}
	if len(events) == 1 {
		*rejected = append(*rejected, rejection{events[0], truncate(err.Error(), 500)})
		return nil
	}
	half := len(events) / 2
	if err := w.insert(ctx, events[:half], token+"<", rejected); err != nil {
		return err
	}
	return w.insert(ctx, events[half:], token+">", rejected)
}

func (w *Writer) flushShed(ctx context.Context) error {
	counts := w.collector.takeShed()
	if len(counts) == 0 {
		return nil
	}
	drops := map[Drop]int{}
	for k, n := range counts {
		site, day, _ := strings.Cut(k, "|")
		drops[Drop{site, day, ReasonShed}] = n
	}
	err := w.ch.Insert(ctx, "ingest_drops", dropRows(drops), uuid.NewString())
	if err != nil {
		w.collector.mu.Lock()
		for k, n := range counts {
			w.collector.shed[k] += n
		}
		w.collector.mu.Unlock()
	}
	return err
}

// dropRows are sorted so a retried batch is byte for byte the same.
func dropRows(drops map[Drop]int) []string {
	var rows []string
	for d, n := range maps.All(drops) {
		b, _ := json.Marshal(struct {
			Drop
			Hits int `json:"hits"`
		}{d, n})
		rows = append(rows, string(b))
	}
	slices.Sort(rows)
	return rows
}
