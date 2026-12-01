package web

import (
	"sync"
	"time"
)

// maxKeys bounds the memory of one limiter.
const maxKeys = 200_000

// Limiter counts attempts per key in windows of one minute.
type Limiter struct {
	mu     sync.Mutex
	minute int64
	hits   map[string]int
}

func NewLimiter() *Limiter { return &Limiter{hits: map[string]int{}} }

// Allow records an attempt and says whether it is within the limit.
func (l *Limiter) Allow(key string, limit int) bool {
	l.mu.Lock()
	defer l.mu.Unlock()
	l.roll()
	if len(l.hits) >= maxKeys {
		clear(l.hits)
	}
	l.hits[key]++
	return l.hits[key] <= limit
}

// Over says whether the limit is already used up, without recording an attempt.
func (l *Limiter) Over(key string, limit int) bool {
	l.mu.Lock()
	defer l.mu.Unlock()
	l.roll()
	return l.hits[key] >= limit
}

// Reset forgets a key, after a successful sign-in.
func (l *Limiter) Reset(key string) {
	l.mu.Lock()
	defer l.mu.Unlock()
	delete(l.hits, key)
}

func (l *Limiter) roll() {
	if m := time.Now().Unix() / 60; m != l.minute {
		l.minute = m
		clear(l.hits)
	}
}
