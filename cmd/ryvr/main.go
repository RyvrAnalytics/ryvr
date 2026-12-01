// Command ryvr runs the RYVR server and its maintenance commands.
package main

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"os"
	"os/signal"
	"syscall"
	"time"
	_ "time/tzdata"

	"github.com/RyvrAnalytics/ryvr/domains/identity"
	"github.com/RyvrAnalytics/ryvr/domains/sites"
	"github.com/RyvrAnalytics/ryvr/importphp"
	"github.com/RyvrAnalytics/ryvr/platform/config"
	"github.com/RyvrAnalytics/ryvr/platform/database"
	"github.com/RyvrAnalytics/ryvr/server"
)

const usage = `Usage: ryvr <command>

  serve                       run the server (the default)
  migrate                     update the ClickHouse schema
  site add <domain>           add a site and print its tracking key
  user reset-password <email> print a link that sets a new password
  user disable-2fa <email>    turn off someone's two-factor authentication
  geoip update                download the free location database
  prune                       delete events past the retention period
  import-php [organization]   move an organization from ryvr-php
  demo                        fill an empty install with example data`

func main() {
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	if err := run(ctx, os.Args[1:]); err != nil {
		slog.Error(err.Error())
		os.Exit(1)
	}
}

func run(ctx context.Context, args []string) error {
	cmd, arg := "serve", ""
	if len(args) > 0 {
		cmd = args[0]
	}
	if len(args) > 1 {
		cmd += " " + args[1]
	}
	if len(args) > 2 {
		arg = args[2]
	}
	s, err := server.New(config.FromEnv())
	if err != nil {
		return err
	}
	defer s.Close()
	switch {
	case cmd == "serve":
		return s.Run(ctx)
	case cmd == "migrate":
		applied, err := s.ClickHouse.Migrate(ctx)
		for _, name := range applied {
			fmt.Println("applied", name)
		}
		if err == nil && len(applied) == 0 {
			fmt.Println("ClickHouse is up to date.")
		}
		return err
	case cmd == "site add" && arg != "":
		domain := sites.NormalizeHost(arg)
		site, err := s.Sites.Add(ctx, domain, domain, "UTC")
		if err == nil {
			fmt.Println(site.IngestKey)
		}
		return err
	case cmd == "user reset-password" && arg != "":
		u, err := findUser(ctx, s, arg)
		if err != nil {
			return err
		}
		token, err := s.Identity.AddPasswordReset(ctx, u.ID, time.Hour)
		if err == nil {
			fmt.Printf("%s/reset-password/%s\n", s.Config.URL, token)
		}
		return err
	case cmd == "user disable-2fa" && arg != "":
		u, err := findUser(ctx, s, arg)
		if err != nil {
			return err
		}
		return s.Identity.SetTOTP(ctx, u.ID, "", false, nil)
	case cmd == "geoip update":
		return s.Geo.Update(ctx, time.Now())
	case cmd == "prune":
		return s.Prune(ctx, time.Now())
	case args0(args) == "import-php":
		slug := ""
		if len(args) > 1 {
			slug = args[1]
		}
		return importphp.Run(ctx, s, os.Getenv("RYVR_IMPORT_DATABASE"), os.Getenv("RYVR_IMPORT_APP_KEY"), slug, os.Stdout)
	case cmd == "demo":
		return s.Demo(ctx)
	}
	return errors.New(usage)
}

func args0(args []string) string {
	if len(args) == 0 {
		return ""
	}
	return args[0]
}

func findUser(ctx context.Context, s *server.Server, email string) (identity.User, error) {
	u, err := s.Identity.UserByEmail(ctx, email)
	if errors.Is(err, database.ErrNotFound) {
		err = fmt.Errorf("no account uses %s", email)
	}
	return u, err
}
