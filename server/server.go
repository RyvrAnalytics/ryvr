// Package server assembles the domains into one program. Other programs can import it and add
// domains of their own.
package server

import (
	"context"
	"errors"
	"log/slog"
	"net/http"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"github.com/RyvrAnalytics/ryvr/domains/embedding"
	"github.com/RyvrAnalytics/ryvr/domains/exclusions"
	"github.com/RyvrAnalytics/ryvr/domains/identity"
	"github.com/RyvrAnalytics/ryvr/domains/ingestion"
	"github.com/RyvrAnalytics/ryvr/domains/installation"
	"github.com/RyvrAnalytics/ryvr/domains/reporting"
	"github.com/RyvrAnalytics/ryvr/domains/sites"
	"github.com/RyvrAnalytics/ryvr/domains/sites/icons"
	"github.com/RyvrAnalytics/ryvr/domains/sites/settings"
	"github.com/RyvrAnalytics/ryvr/platform/clickhouse"
	"github.com/RyvrAnalytics/ryvr/platform/config"
	"github.com/RyvrAnalytics/ryvr/platform/database"
	"github.com/RyvrAnalytics/ryvr/platform/health"
	"github.com/RyvrAnalytics/ryvr/platform/mail"
	"github.com/RyvrAnalytics/ryvr/platform/web"
	frontend "github.com/RyvrAnalytics/ryvr/web"
	"golang.org/x/crypto/acme"
	"golang.org/x/crypto/acme/autocert"
)

// Domain is a part of the program that serves something.
type Domain interface{ Routes(web.Router) }

// Server is the assembled program. Its stores are open to programs that import it.
type Server struct {
	Config       config.Config
	DB           *database.DB
	ClickHouse   *clickhouse.Client
	Identity     *identity.Store
	Gate         *identity.Gate
	Sites        *sites.Store
	Exclusions   *exclusions.Store
	Ingestion    *ingestion.Store
	Installation *installation.Store
	Analytics    *reporting.Analytics
	Embedding    *embedding.Store
	Geo          *ingestion.Geo

	writer *ingestion.Writer
	web    *web.Web
	mux    *http.ServeMux
}

// New opens the data file. Extra schemas belong to domains added by an importing program.
func New(cfg config.Config, extra ...database.Schema) (*Server, error) {
	assets, err := frontend.Assets()
	if err != nil {
		return nil, err
	}
	mailer, err := mail.New(cfg.SMTP, cfg.MailFrom)
	if err != nil {
		return nil, err
	}
	if mailer.Enabled() && cfg.URL == "" {
		return nil, errors.New("set RYVR_URL: links in email must not depend on what a request claims")
	}
	schemas := append([]database.Schema{sites.Schema, exclusions.Schema, identity.Schema, ingestion.Schema, embedding.Schema}, extra...)
	db, err := database.Open(cfg.DataFile, schemas...)
	if err != nil {
		return nil, err
	}
	organization, err := db.Once(context.Background(), "organization_id")
	if err != nil {
		return nil, errors.Join(err, db.Close())
	}

	ch := clickhouse.New(cfg.ClickHouse.URL, cfg.ClickHouse.Database, cfg.ClickHouse.User, cfg.ClickHouse.Password)
	reader := ch
	if cfg.ClickHouse.ReadUser != "" {
		reader = clickhouse.New(cfg.ClickHouse.URL, cfg.ClickHouse.Database, cfg.ClickHouse.ReadUser, cfg.ClickHouse.ReadPassword)
	}
	s := &Server{
		Config: cfg, DB: db, ClickHouse: ch, Identity: identity.NewStore(db), Sites: sites.NewStore(db), Exclusions: exclusions.NewStore(db),
		Ingestion: ingestion.NewStore(db), Installation: installation.NewStore(db), Analytics: reporting.New(reader), Embedding: embedding.NewStore(db),
		Geo: ingestion.NewGeo(cfg.GeoIPDatabase), mux: http.NewServeMux(),
	}
	s.Ingestion.Pepper = cfg.IngestPepper
	s.Gate = identity.NewGate(s.Identity)
	s.web = web.New(web.Options{URL: cfg.URL, ClientIPHeader: cfg.ClientIPHeader, Assets: assets, Sessions: s.Identity, Shared: s.shared})

	collector := ingestion.NewCollector(s.Ingestion, s.Sites, s.Exclusions, s.Geo, organization, ingestion.Options{
		ClientIPHeader: cfg.ClientIPHeader, TrustCDNCountry: cfg.TrustCDNCountry, SessionTimeout: cfg.SessionTimeout,
		RateLimit: cfg.RateLimit, Off: !cfg.Collector, MaxBuffered: int64(cfg.MaxBuffered), MaxBytes: int64(cfg.MaxDataMB) << 20,
	})
	s.writer = ingestion.NewWriter(s.Ingestion, ch, collector)
	reports, apiLimiter := reporting.NewReports(s.Analytics, s.Sites, s.zone), web.NewLimiter()
	for _, d := range []Domain{
		collector,
		identity.NewPages(s.Identity, s.Gate, mailer, s.name),
		identity.NewKeyPages(s.Identity, s.Gate, s.siteNames),
		installation.NewPages(s.Installation, s.Sites, s.Gate),
		settings.NewPages(s.Sites, s.Exclusions, s.Ingestion, ch, s.Gate, cfg.TrackerURL),
		icons.New(s.Gate),
		exclusions.NewPages(s.Exclusions, s.Gate, s.siteExists),
		reporting.NewPages(s.Analytics, s.Sites, s.Gate, s.zone),
		reporting.NewAPI(reports, s.Gate, apiLimiter),
		reporting.NewMCP(reports, s.Gate, apiLimiter, s.mcpEnabled),
		embedding.NewPages(s.Embedding, s.Gate, s.siteNames),
		embedding.NewEndpoints(s.Embedding, embedding.NewTokens(s.Embedding, s.Sites), s.Sites, s.Analytics, s.Gate, s.zone, cfg.URL, cfg.ClientIPHeader),
	} {
		s.Add(d)
	}
	s.Handle("GET /health", health.Handler(cfg.HealthToken, map[string]health.Probe{"clickhouse": ch.Ping, "database": db.Ping, "ingest_writer": s.backlog}))
	if err := frontend.Routes(s); err != nil {
		return nil, errors.Join(err, db.Close())
	}
	s.Page("/", func(*web.Ctx) error { return web.NotFound })
	return s, nil
}

// Add registers what a domain serves.
func (s *Server) Add(d Domain) { d.Routes(s) }

// Page serves a dashboard page or form.
func (s *Server) Page(pattern string, h web.Handler) { s.mux.Handle(pattern, s.web.Handle(h)) }

// Handle serves anything else.
func (s *Server) Handle(pattern string, h http.Handler) { s.mux.Handle(pattern, h) }

func (s *Server) ServeHTTP(w http.ResponseWriter, r *http.Request) { s.mux.ServeHTTP(w, r) }

func (s *Server) Close() error { return s.DB.Close() }

// shared is what every page receives.
func (s *Server) shared(c *web.Ctx) (web.Props, error) {
	u, err := s.Gate.Current(c)
	if err != nil {
		return nil, err
	}
	props := web.Props{"name": "RYVR", "auth": web.Props{"user": nil}, "workspace": nil, "rail": []any{}, "once": c.Session.TakeOnce()}
	if u == nil {
		return props, nil
	}
	set, err := s.Installation.Settings(c.Context())
	if err != nil {
		return nil, err
	}
	props["auth"] = web.Props{"user": web.Props{"id": u.ID, "name": u.Name, "email": u.Email}}
	props["workspace"] = web.Props{"name": set.Name, "timezone": set.Timezone, "role": u.Role, "can": u.Role.Abilities()}
	props["rail"] = web.Lazy(func() (any, error) { return s.rail(c.Context()) })
	return props, nil
}

// rail lists the sites with the visitors online now.
func (s *Server) rail(ctx context.Context) (any, error) {
	list, err := s.Sites.Active(ctx)
	if err != nil {
		return nil, err
	}
	ids := []string{}
	for _, x := range list {
		ids = append(ids, x.ID)
	}
	live, err := s.Analytics.Realtime(ctx, ids)
	if err != nil {
		// Settings must stay reachable while ClickHouse is down.
		slog.Warn("visitors online unknown", "error", err)
		live = map[string]int{}
	}
	out := []web.Props{}
	for _, x := range list {
		out = append(out, web.Props{"id": x.ID, "name": x.Name, "domain": x.Domain, "live": live[x.ID]})
	}
	return out, nil
}

func (s *Server) siteNames(ctx context.Context) ([]identity.SiteName, error) {
	list, err := s.Sites.Active(ctx)
	out := []identity.SiteName{}
	for _, x := range list {
		out = append(out, identity.SiteName{ID: x.ID, Name: x.Name})
	}
	return out, err
}

func (s *Server) siteExists(ctx context.Context, id string) (bool, error) {
	_, err := s.Sites.Find(ctx, id)
	if errors.Is(err, database.ErrNotFound) {
		return false, nil
	}
	return err == nil, err
}

func (s *Server) zone(ctx context.Context) (*time.Location, error) {
	set, err := s.Installation.Settings(ctx)
	return set.Zone(), err
}

func (s *Server) name(c *web.Ctx) string {
	set, err := s.Installation.Settings(c.Context())
	if err != nil || set.Name == "" {
		return "RYVR"
	}
	return set.Name
}

func (s *Server) mcpEnabled(ctx context.Context) (bool, error) {
	set, err := s.Installation.Settings(ctx)
	return set.MCP, err
}

// A large backlog means ClickHouse is down or refusing inserts.
func (s *Server) backlog(ctx context.Context) error {
	n, err := s.Ingestion.QueueLength(ctx)
	if err == nil && n >= 50_000 {
		err = errors.New("the ingest queue is backing up")
	}
	return err
}

// Run migrates the event store, then serves and writes events until ctx ends.
func (s *Server) Run(ctx context.Context) error {
	if _, err := s.ClickHouse.Migrate(ctx); err != nil {
		return err
	}
	// The writer stops after the listener, so hits accepted during shutdown are drained too.
	background, stop := context.WithCancel(context.WithoutCancel(ctx))
	var wg sync.WaitGroup
	wg.Go(func() { s.writer.Run(background) })
	wg.Go(func() { s.housekeeping(background) })
	wg.Go(func() { s.erasing(background) })
	if s.Config.GeoIPUpdate && s.Config.GeoIPDatabase != "" {
		wg.Go(func() { s.Geo.KeepFresh(background) })
	}
	defer wg.Wait()
	defer stop()

	servers, failed := []*http.Server{}, make(chan error, 2)
	start := func(addr string, h http.Handler, serve func(*http.Server) error) {
		srv := &http.Server{Addr: addr, Handler: h, ReadHeaderTimeout: 5 * time.Second, ReadTimeout: 30 * time.Second, IdleTimeout: 60 * time.Second}
		servers = append(servers, srv)
		go func() { failed <- serve(srv) }()
		slog.Info("listening", "addr", addr)
	}
	if domain := s.Config.TLSDomain; domain != "" {
		certs := &autocert.Manager{Prompt: autocert.AcceptTOS, HostPolicy: autocert.HostWhitelist(strings.FieldsFunc(domain, func(r rune) bool { return r == ',' || r == ' ' })...),
			Cache: autocert.DirCache(filepath.Join(filepath.Dir(s.Config.DataFile), "certificates"))}
		if s.Config.ACMEDirectory != "" {
			certs.Client = &acme.Client{DirectoryURL: s.Config.ACMEDirectory}
		}
		start(":80", certs.HTTPHandler(nil), (*http.Server).ListenAndServe)
		start(":443", s, func(srv *http.Server) error {
			srv.TLSConfig = certs.TLSConfig()
			return srv.ListenAndServeTLS("", "")
		})
	} else {
		start(s.Config.Listen, s, (*http.Server).ListenAndServe)
	}

	var err error
	select {
	case err = <-failed:
	case <-ctx.Done():
	}
	shutdown, cancel := context.WithTimeout(context.WithoutCancel(ctx), 10*time.Second)
	defer cancel()
	for _, srv := range servers {
		err = errors.Join(err, srv.Shutdown(shutdown))
	}
	return err
}

func (s *Server) erasing(ctx context.Context) {
	for {
		if err := s.Erase(ctx, time.Now()); err != nil && ctx.Err() == nil {
			slog.Warn("deleted sites not erased yet", "error", err)
		}
		select {
		case <-ctx.Done():
			return
		case <-time.After(5 * time.Minute):
		}
	}
}

// Erase removes the events of deleted sites. Hits that were queued, or on their way, when a site was
// deleted reach the event store later, so it waits for those.
func (s *Server) Erase(ctx context.Context, now time.Time) error {
	list, err := s.Sites.Erasures(ctx)
	errs := []error{err}
	for _, e := range list {
		if now.Sub(e.DeletedAt) < 5*time.Minute {
			continue
		}
		if held, err := s.Ingestion.Holds(ctx, e.SiteID); err != nil || held {
			errs = append(errs, err)
			continue
		}
		if err := errors.Join(s.Ingestion.Forget(ctx, e.SiteID), s.ClickHouse.EraseSite(ctx, e.SiteID)); err != nil {
			errs = append(errs, err)
			continue
		}
		errs = append(errs, s.Sites.Erased(ctx, e.SiteID))
	}
	return errors.Join(errs...)
}

// housekeeping removes what has expired, every hour, and old events once a day.
func (s *Server) housekeeping(ctx context.Context) {
	pruned := time.Time{}
	for {
		now := time.Now()
		if err := errors.Join(s.Identity.Purge(ctx, now), s.Embedding.Purge(ctx, now)); err != nil && ctx.Err() == nil {
			slog.Warn("purge failed", "error", err)
		}
		if s.Config.RetentionMonths > 0 && now.Sub(pruned) > 24*time.Hour {
			pruned = now
			if err := s.Prune(ctx, now); err != nil && ctx.Err() == nil {
				slog.Warn("old events not removed", "error", err)
			}
		}
		select {
		case <-ctx.Done():
			return
		case <-time.After(time.Hour):
		}
	}
}

// Prune deletes events older than the retention period, in whole months.
func (s *Server) Prune(ctx context.Context, now time.Time) error {
	if s.Config.RetentionMonths <= 0 {
		return nil
	}
	now = now.UTC()
	cutoff := time.Date(now.Year(), now.Month()-time.Month(s.Config.RetentionMonths), 1, 0, 0, 0, 0, time.UTC)
	active, e1 := s.Sites.Active(ctx)
	archived, e2 := s.Sites.Archived(ctx)
	errs := []error{e1, e2}
	for _, x := range append(active, archived...) {
		errs = append(errs, s.ClickHouse.EraseBefore(ctx, x.ID, cutoff))
	}
	return errors.Join(errs...)
}
