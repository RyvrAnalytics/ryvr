// Package config reads RYVR settings from the environment.
package config

import (
	"cmp"
	"os"
	"strconv"
	"time"
)

type Config struct {
	Listen             string
	DataFile           string
	HealthToken        string
	ClickHouseURL      string
	ClickHouseDatabase string
	ClickHouseUser     string
	ClickHousePassword string
	ClientIPHeader     string
	TrustCDNCountry    bool
	SessionTimeout     time.Duration
	RateLimit          int
	MaxBuffered        int
}

// FromEnv uses the PHP app's variable names and defaults, so an existing .env works.
func FromEnv() Config {
	env := func(key, def string) string { return cmp.Or(os.Getenv(key), def) }
	num := func(key string, def int) int {
		if n, err := strconv.Atoi(os.Getenv(key)); err == nil && n > 0 {
			return n
		}
		return def
	}
	return Config{
		Listen:             env("RYVR_LISTEN", ":8080"),
		DataFile:           env("RYVR_DATA_FILE", "ryvr.db"),
		HealthToken:        env("RYVR_HEALTH_TOKEN", ""),
		ClickHouseURL:      env("CLICKHOUSE_URL", "http://127.0.0.1:8123"),
		ClickHouseDatabase: env("CLICKHOUSE_DATABASE", "ryvr"),
		ClickHouseUser:     env("CLICKHOUSE_USERNAME", "default"),
		ClickHousePassword: env("CLICKHOUSE_PASSWORD", ""),
		ClientIPHeader:     env("RYVR_CLIENT_IP_HEADER", ""),
		TrustCDNCountry:    env("RYVR_TRUST_CDN_COUNTRY", "true") == "true",
		SessionTimeout:     time.Duration(num("RYVR_SESSION_TIMEOUT", 30)) * time.Minute,
		RateLimit:          num("RYVR_INGEST_RATE_LIMIT", 300),
		MaxBuffered:        num("RYVR_INGEST_MAX_BUFFERED", 2_000_000),
	}
}
