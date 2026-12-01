// Package server assembles RYVR. Other programs can import it and add routes.
package server

import (
	"context"
	"log/slog"
	"net/http"
	"time"

	"github.com/RyvrAnalytics/ryvr/clickhouse"
	"github.com/RyvrAnalytics/ryvr/config"
	"github.com/RyvrAnalytics/ryvr/httpapi"
)

type Server struct {
	Config     config.Config
	ClickHouse *clickhouse.Client
	mux        *http.ServeMux
}

func New(cfg config.Config) *Server {
	s := &Server{
		Config:     cfg,
		ClickHouse: clickhouse.New(cfg.ClickHouseURL, cfg.ClickHouseDatabase, cfg.ClickHouseUser, cfg.ClickHousePassword),
		mux:        http.NewServeMux(),
	}
	s.Handle("GET /health", httpapi.Health(cfg.HealthToken, map[string]httpapi.Probe{"clickhouse": s.ClickHouse.Ping}))
	return s
}

// Handle adds a route. Patterns follow net/http.ServeMux.
func (s *Server) Handle(pattern string, h http.Handler) { s.mux.Handle(pattern, h) }

func (s *Server) ServeHTTP(w http.ResponseWriter, r *http.Request) { s.mux.ServeHTTP(w, r) }

// Run migrates the event store, then serves until ctx ends.
func (s *Server) Run(ctx context.Context) error {
	if _, err := s.ClickHouse.Migrate(ctx); err != nil {
		return err
	}
	srv := &http.Server{Addr: s.Config.Listen, Handler: s, ReadHeaderTimeout: 5 * time.Second, ReadTimeout: 15 * time.Second, IdleTimeout: 60 * time.Second}
	failed := make(chan error, 1)
	go func() { failed <- srv.ListenAndServe() }()
	slog.Info("listening", "addr", s.Config.Listen)
	select {
	case err := <-failed:
		return err
	case <-ctx.Done():
	}
	shutdown, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	return srv.Shutdown(shutdown)
}
