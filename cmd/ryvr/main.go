// Command ryvr runs the RYVR server and its maintenance commands.
package main

import (
	"context"
	"fmt"
	"log/slog"
	"net/http"
	"os"
	"os/signal"
	"syscall"
	"time"

	"github.com/RyvrAnalytics/ryvr/internal/clickhouse"
	"github.com/RyvrAnalytics/ryvr/internal/config"
	"github.com/RyvrAnalytics/ryvr/internal/httpapi"
)

func main() {
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	if err := run(ctx, os.Args[1:]); err != nil {
		slog.Error(err.Error())
		os.Exit(1)
	}
}

func run(ctx context.Context, args []string) error {
	cfg := config.FromEnv()
	ch := clickhouse.New(cfg.ClickHouseURL, cfg.ClickHouseDatabase, cfg.ClickHouseUser, cfg.ClickHousePassword)

	cmd := "serve"
	if len(args) > 0 {
		cmd = args[0]
	}
	switch cmd {
	case "migrate":
		applied, err := ch.Migrate(ctx)
		for _, name := range applied {
			fmt.Println("applied", name)
		}
		if err == nil && len(applied) == 0 {
			fmt.Println("ClickHouse is up to date.")
		}
		return err
	case "serve":
		if _, err := ch.Migrate(ctx); err != nil {
			return err
		}
		return serve(ctx, cfg, ch)
	default:
		return fmt.Errorf("unknown command %q (use serve or migrate)", cmd)
	}
}

func serve(ctx context.Context, cfg config.Config, ch *clickhouse.Client) error {
	mux := http.NewServeMux()
	mux.HandleFunc("GET /health", httpapi.Health(cfg.HealthToken, map[string]httpapi.Probe{"clickhouse": ch.Ping}))
	srv := &http.Server{Addr: cfg.Listen, Handler: mux, ReadHeaderTimeout: 5 * time.Second, IdleTimeout: 60 * time.Second}

	failed := make(chan error, 1)
	go func() { failed <- srv.ListenAndServe() }()
	slog.Info("listening", "addr", cfg.Listen)
	select {
	case err := <-failed:
		return err
	case <-ctx.Done():
	}
	shutdown, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	return srv.Shutdown(shutdown)
}
