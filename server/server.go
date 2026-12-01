// Package server assembles RYVR. Other programs can import it and add routes.
package server

import (
	"context"
	_ "embed"
	"errors"
	"log/slog"
	"net/http"
	"sync"
	"time"

	"github.com/RyvrAnalytics/ryvr/platform/clickhouse"
	"github.com/RyvrAnalytics/ryvr/platform/config"
	"github.com/RyvrAnalytics/ryvr/platform/health"
	"github.com/RyvrAnalytics/ryvr/domains/ingestion"
	"github.com/RyvrAnalytics/ryvr/domains/sites"
)

//go:embed r.js
var tracker []byte

type Server struct {
	Config     config.Config
	ClickHouse *clickhouse.Client
	Store      *store.Store
	writer     *ingest.Writer
	mux        *http.ServeMux
}

func New(cfg config.Config) (*Server, error) {
	st, err := store.Open(cfg.DataFile)
	if err != nil {
		return nil, err
	}
	s := &Server{
		Config:     cfg,
		ClickHouse: clickhouse.New(cfg.ClickHouseURL, cfg.ClickHouseDatabase, cfg.ClickHouseUser, cfg.ClickHousePassword),
		Store:      st,
		mux:        http.NewServeMux(),
	}
	collector := ingest.NewCollector(st, ingest.Options{
		ClientIPHeader: cfg.ClientIPHeader, TrustCDNCountry: cfg.TrustCDNCountry,
		SessionTimeout: cfg.SessionTimeout, RateLimit: cfg.RateLimit, MaxBuffered: int64(cfg.MaxBuffered),
	})
	s.writer = ingest.NewWriter(st, s.ClickHouse, collector)
	s.Handle("GET /health", httpapi.Health(cfg.HealthToken, map[string]httpapi.Probe{
		"clickhouse": s.ClickHouse.Ping, "database": st.Ping, "ingest_writer": s.backlog,
	}))
	s.Handle("POST /e", collector)
	s.Handle("OPTIONS /e", collector)
	s.Handle("GET /r.js", http.HandlerFunc(serveTracker))
	return s, nil
}

func (s *Server) Close() error { return s.Store.Close() }

// Handle adds a route. Patterns follow net/http.ServeMux.
func (s *Server) Handle(pattern string, h http.Handler) { s.mux.Handle(pattern, h) }

func (s *Server) ServeHTTP(w http.ResponseWriter, r *http.Request) { s.mux.ServeHTTP(w, r) }

// Run migrates the event store, then serves and writes events until ctx ends.
func (s *Server) Run(ctx context.Context) error {
	if _, err := s.ClickHouse.Migrate(ctx); err != nil {
		return err
	}
	// The writer stops after the listener, so hits accepted during shutdown are drained too.
	writing, stopWriting := context.WithCancel(context.WithoutCancel(ctx))
	var wg sync.WaitGroup
	wg.Go(func() { s.writer.Run(writing) })
	defer wg.Wait()
	defer stopWriting()

	srv := &http.Server{Addr: s.Config.Listen, Handler: s, ReadHeaderTimeout: 5 * time.Second, ReadTimeout: 15 * time.Second, IdleTimeout: 60 * time.Second}
	failed := make(chan error, 1)
	go func() { failed <- srv.ListenAndServe() }()
	slog.Info("listening", "addr", s.Config.Listen)
	select {
	case err := <-failed:
		return err
	case <-ctx.Done():
	}
	shutdown, cancel := context.WithTimeout(context.WithoutCancel(ctx), 10*time.Second)
	defer cancel()
	return srv.Shutdown(shutdown)
}

// A large backlog means ClickHouse is down or refusing inserts.
func (s *Server) backlog(ctx context.Context) error {
	n, err := s.Store.QueueLength(ctx)
	if err == nil && n >= 50_000 {
		err = errors.New("the ingest queue is backing up")
	}
	return err
}

func serveTracker(w http.ResponseWriter, _ *http.Request) {
	w.Header().Set("Content-Type", "text/javascript; charset=utf-8")
	w.Header().Set("Cache-Control", "public, max-age=3600")
	w.Header().Set("Access-Control-Allow-Origin", "*")
	w.Header().Set("Cross-Origin-Resource-Policy", "cross-origin")
	_, _ = w.Write(tracker)
}
