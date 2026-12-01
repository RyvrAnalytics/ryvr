// Command ryvr runs the RYVR server and its maintenance commands.
package main

import (
	"context"
	"fmt"
	"log/slog"
	"os"
	"os/signal"
	"syscall"

	"github.com/RyvrAnalytics/ryvr/platform/config"
	"github.com/RyvrAnalytics/ryvr/domains/ingestion"
	"github.com/RyvrAnalytics/ryvr/server"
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
	s, err := server.New(config.FromEnv())
	if err != nil {
		return err
	}
	defer s.Close()
	cmd := "serve"
	if len(args) > 0 {
		cmd = args[0]
	}
	switch cmd {
	case "migrate":
		applied, err := s.ClickHouse.Migrate(ctx)
		for _, name := range applied {
			fmt.Println("applied", name)
		}
		if err == nil && len(applied) == 0 {
			fmt.Println("ClickHouse is up to date.")
		}
		return err
	case "serve":
		return s.Run(ctx)
	case "site":
		if len(args) != 3 || args[1] != "add" {
			return fmt.Errorf("usage: ryvr site add <domain>")
		}
		site, err := s.Store.AddSite(ctx, args[2], ingest.NormalizeHost(args[2]), "UTC")
		if err == nil {
			fmt.Println(site.IngestKey)
		}
		return err
	default:
		return fmt.Errorf("unknown command %q (use serve, migrate or site add)", cmd)
	}
}
