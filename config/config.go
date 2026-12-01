// Package config reads RYVR settings from the environment.
package config

import (
	"cmp"
	"os"
)

type Config struct {
	Listen             string
	HealthToken        string
	ClickHouseURL      string
	ClickHouseDatabase string
	ClickHouseUser     string
	ClickHousePassword string
}

// FromEnv uses the PHP app's variable names and defaults, so an existing .env works.
func FromEnv() Config {
	env := func(key, def string) string { return cmp.Or(os.Getenv(key), def) }
	return Config{
		Listen:             env("RYVR_LISTEN", ":8080"),
		HealthToken:        env("RYVR_HEALTH_TOKEN", ""),
		ClickHouseURL:      env("CLICKHOUSE_URL", "http://127.0.0.1:8123"),
		ClickHouseDatabase: env("CLICKHOUSE_DATABASE", "ryvr"),
		ClickHouseUser:     env("CLICKHOUSE_USERNAME", "default"),
		ClickHousePassword: env("CLICKHOUSE_PASSWORD", ""),
	}
}
