package ingestion

import (
	"compress/gzip"
	"context"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"net/netip"
	"os"
	"sync/atomic"
	"time"

	"github.com/oschwald/maxminddb-golang/v2"
)

// Geo looks addresses up in a local database file, if there is one.
type Geo struct {
	path   string
	reader atomic.Pointer[maxminddb.Reader]
}

func NewGeo(path string) *Geo {
	g := &Geo{path: path}
	if path == "" {
		return g
	}
	if err := g.load(); err != nil && !errors.Is(err, os.ErrNotExist) {
		slog.Warn("location database not loaded", "error", err)
	}
	return g
}

func (g *Geo) load() error {
	// Reading into memory lets an update replace the file while it is in use.
	raw, err := os.ReadFile(g.path)
	if err != nil {
		return err
	}
	r, err := maxminddb.OpenBytes(raw)
	if err != nil {
		return err
	}
	g.reader.Store(r)
	return nil
}

type name struct {
	EN string `maxminddb:"en"`
}

type record struct {
	Country struct {
		Code string `maxminddb:"iso_code"`
	} `maxminddb:"country"`
	Subdivisions []struct {
		Names name `maxminddb:"names"`
	} `maxminddb:"subdivisions"`
	City struct {
		Names name `maxminddb:"names"`
	} `maxminddb:"city"`
}

func (g *Geo) Locate(ip string) Place {
	r := g.reader.Load()
	addr, err := netip.ParseAddr(ip)
	if r == nil || err != nil {
		return Place{}
	}
	var v record
	if err := r.Lookup(addr).Decode(&v); err != nil {
		return Place{}
	}
	p := Place{Country: v.Country.Code, City: v.City.Names.EN}
	if n := len(v.Subdivisions); n > 0 {
		p.Region = v.Subdivisions[n-1].Names.EN
	}
	return p
}

const maxGeoBytes = 512 << 20

// geoSource is where the free database is published, by month.
var geoSource = "https://download.db-ip.com/free/dbip-city-lite-%s.mmdb.gz"

var errNotPublished = errors.New("location database: not published yet")

func (g *Geo) download(ctx context.Context, month time.Time) (*http.Response, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, fmt.Sprintf(geoSource, month.Format("2006-01")), nil)
	if err != nil {
		return nil, err
	}
	res, err := http.DefaultClient.Do(req)
	if err != nil {
		return nil, err
	}
	switch res.StatusCode {
	case http.StatusOK:
		return res, nil
	case http.StatusNotFound:
		return nil, errors.Join(errNotPublished, res.Body.Close())
	}
	return nil, errors.Join(fmt.Errorf("location database: HTTP %d", res.StatusCode), res.Body.Close())
}

// Update downloads the current free city database from DB-IP, which is licensed CC BY 4.0.
func (g *Geo) Update(ctx context.Context, now time.Time) error {
	if g.path == "" {
		return errors.New("set RYVR_GEOIP_DATABASE to where the file should be kept")
	}
	// A month's file appears some time after the month starts.
	now = now.UTC()
	thisMonth := time.Date(now.Year(), now.Month(), 1, 0, 0, 0, 0, time.UTC)
	res, err := g.download(ctx, thisMonth)
	if errors.Is(err, errNotPublished) {
		res, err = g.download(ctx, thisMonth.AddDate(0, -1, 0))
	}
	if err != nil {
		return err
	}
	defer res.Body.Close()
	zip, err := gzip.NewReader(res.Body)
	if err != nil {
		return err
	}
	tmp := g.path + ".new"
	f, err := os.Create(tmp)
	if err != nil {
		return err
	}
	n, err := io.Copy(f, io.LimitReader(zip, maxGeoBytes+1))
	if err = errors.Join(err, f.Close()); err != nil || n > maxGeoBytes {
		return errors.Join(err, os.Remove(tmp), errors.New("location database: download failed"))
	}
	// A broken download must not replace a working file.
	raw, err := os.ReadFile(tmp)
	if err != nil {
		return err
	}
	if _, err := maxminddb.OpenBytes(raw); err != nil {
		return errors.Join(err, os.Remove(tmp))
	}
	if err := os.Rename(tmp, g.path); err != nil {
		return err
	}
	return g.load()
}

// KeepFresh downloads the database when it is missing or over a month old.
func (g *Geo) KeepFresh(ctx context.Context) {
	for {
		info, err := os.Stat(g.path)
		if err != nil || time.Since(info.ModTime()) > 31*24*time.Hour {
			if err := g.Update(ctx, time.Now()); err != nil && ctx.Err() == nil {
				slog.Warn("location database not updated", "error", err)
			}
		}
		select {
		case <-ctx.Done():
			return
		case <-time.After(24 * time.Hour):
		}
	}
}
