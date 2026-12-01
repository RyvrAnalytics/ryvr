package reporting

import (
	"sync"
	"time"
)

const maxCached = 2000

type entry struct {
	value   any
	expires time.Time
}

// cache keeps results for a short time. Cached values are shared, so callers only read them.
type cache struct {
	mu      sync.Mutex
	entries map[string]entry
}

func newCache() *cache { return &cache{entries: map[string]entry{}} }

// cached runs fn unless a fresh result exists. fn says whether its result may be kept:
// empty answers are not, so first visits appear immediately.
func cached[T any](c *cache, key string, ttl time.Duration, now time.Time, fn func() (T, bool, error)) (T, error) {
	c.mu.Lock()
	e, ok := c.entries[key]
	c.mu.Unlock()
	if ok && now.Before(e.expires) {
		if v, ok := e.value.(T); ok {
			return v, nil
		}
	}
	v, keep, err := fn()
	if err != nil || !keep {
		return v, err
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	if len(c.entries) >= maxCached {
		for k, e := range c.entries {
			if !now.Before(e.expires) {
				delete(c.entries, k)
			}
		}
		if len(c.entries) >= maxCached {
			clear(c.entries)
		}
	}
	c.entries[key] = entry{v, now.Add(ttl)}
	return v, nil
}

// remember keeps ranges that end in the past longer than live ones.
func remember[T any](a *Analytics, q Query, kind string, fn func() (T, bool, error)) (T, error) {
	now, ttl := a.now(), time.Hour
	if q.To.After(now.Add(-5 * time.Minute)) {
		ttl = time.Minute
	}
	return cached(a.cache, kind+"|"+q.key(), ttl, now, fn)
}
