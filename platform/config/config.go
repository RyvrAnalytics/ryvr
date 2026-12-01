// Package config reads RYVR settings from the environment.
package config

import (
	"cmp"
	"os"
	"strconv"
	"strings"
	"time"
)

type Config struct {
	// URL is the public address, such as https://analytics.example.com.
	URL    string
	Listen string
	// TLSDomain turns on automatic certificates for this hostname, on ports 80 and 443.
	TLSDomain string
	// ACMEDirectory is the certificate authority. Empty means Let's Encrypt.
	ACMEDirectory   string
	DataFile        string
	HealthToken     string
	ClickHouse      ClickHouse
	ClientIPHeader  string
	TrustCDNCountry bool
	GeoIPDatabase   string
	GeoIPUpdate     bool
	SessionTimeout  time.Duration
	RateLimit       int
	MaxBuffered     int
	// MaxDataMB is how large the data file may grow before new hits are refused.
	MaxDataMB int
	// RetentionMonths deletes older events. Zero keeps them.
	RetentionMonths int
	// TrackerURL is where snippets load r.js from, when another collector takes the hits.
	TrackerURL string
	// Collector says whether this server accepts hits itself.
	Collector bool
	// IngestPepper is mixed into stored secret ingest keys, so another collector can check them.
	IngestPepper string
	SMTP         string
	MailFrom     string
}

type ClickHouse struct {
	URL, Database, User, Password string
	// ReadUser runs the reports. Empty means User does.
	ReadUser, ReadPassword string
}

// FromEnv uses the PHP app's variable names and defaults where one exists.
func FromEnv() Config {
	env := func(key, def string) string { return cmp.Or(os.Getenv(key), def) }
	num := func(key string, def int) int {
		if n, err := strconv.Atoi(os.Getenv(key)); err == nil && n > 0 {
			return n
		}
		return def
	}
	c := Config{
		URL:           strings.TrimRight(env("RYVR_URL", ""), "/"),
		Listen:        env("RYVR_LISTEN", ":8080"),
		TLSDomain:     env("RYVR_TLS_DOMAIN", ""),
		ACMEDirectory: env("RYVR_ACME_DIRECTORY", ""),
		DataFile:      env("RYVR_DATA_FILE", "ryvr.db"),
		HealthToken:   env("RYVR_HEALTH_TOKEN", ""),
		ClickHouse: ClickHouse{URL: env("CLICKHOUSE_URL", "http://127.0.0.1:8123"), Database: env("CLICKHOUSE_DATABASE", "ryvr"), User: env("CLICKHOUSE_USERNAME", "default"), Password: env("CLICKHOUSE_PASSWORD", ""),
			ReadUser: env("CLICKHOUSE_READ_USERNAME", ""), ReadPassword: env("CLICKHOUSE_READ_PASSWORD", "")},
		ClientIPHeader:  env("RYVR_CLIENT_IP_HEADER", ""),
		TrustCDNCountry: env("RYVR_TRUST_CDN_COUNTRY", "false") == "true",
		GeoIPDatabase:   env("RYVR_GEOIP_DATABASE", ""),
		GeoIPUpdate:     env("RYVR_GEOIP_AUTO_UPDATE", "false") == "true",
		SessionTimeout:  time.Duration(num("RYVR_SESSION_TIMEOUT", 30)) * time.Minute,
		RateLimit:       num("RYVR_INGEST_RATE_LIMIT", 300),
		MaxBuffered:     num("RYVR_INGEST_MAX_BUFFERED", 2_000_000),
		MaxDataMB:       num("RYVR_MAX_DATA_MB", 4096),
		RetentionMonths: num("RYVR_RETENTION_MONTHS", 0),
		TrackerURL:      strings.TrimRight(env("RYVR_TRACKER_URL", ""), "/"),
		Collector:       env("RYVR_COLLECTOR_ENABLED", "true") != "false",
		IngestPepper:    env("RYVR_INGEST_KEY_PEPPER", ""),
		SMTP:            env("RYVR_SMTP_URL", ""),
		MailFrom:        env("RYVR_MAIL_FROM", ""),
	}
	if c.TLSDomain != "" && c.URL == "" {
		first, _, _ := strings.Cut(c.TLSDomain, ",")
		c.URL = "https://" + strings.TrimSpace(first)
	}
	return c
}
