// Package frontend holds the built dashboard, so the program needs no other files.
package frontend

import (
	"embed"
	"encoding/json"
	"fmt"
	"io/fs"
	"mime"
	"net/http"
	"path"
	"strings"

	"crypto/sha256"
	"encoding/hex"

	"github.com/RyvrAnalytics/ryvr/platform/web"
)

//go:embed all:dist
var dist embed.FS

// Assets reads the build manifest.
func Assets() (web.Assets, error) {
	var a web.Assets
	raw, err := dist.ReadFile("dist/.vite/manifest.json")
	if err != nil {
		return a, fmt.Errorf("the dashboard is not built: run npm run build in web: %w", err)
	}
	var manifest map[string]struct {
		File    string   `json:"file"`
		CSS     []string `json:"css"`
		Imports []string `json:"imports"`
	}
	if err := json.Unmarshal(raw, &manifest); err != nil {
		return a, err
	}
	entry, ok := manifest["src/app.ts"]
	if !ok {
		return a, fmt.Errorf("the build manifest has no entry")
	}
	sum := sha256.Sum256(raw)
	a.Version = hex.EncodeToString(sum[:8])
	a.Scripts = []string{"/" + entry.File}
	for _, f := range entry.CSS {
		a.Styles = append(a.Styles, "/"+f)
	}
	for _, name := range entry.Imports {
		a.Preload = append(a.Preload, "/"+manifest[name].File)
	}
	return a, nil
}

// Routes serves the built files and the public ones beside them.
func Routes(r web.Router) error {
	root, err := fs.Sub(dist, "dist")
	if err != nil {
		return err
	}
	_ = mime.AddExtensionType(".webp", "image/webp")
	files := http.FileServerFS(root)
	serve := func(cache string) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, req *http.Request) {
			if strings.HasSuffix(req.URL.Path, "/") {
				http.NotFound(w, req)
				return
			}
			w.Header().Set("Cache-Control", cache)
			w.Header().Set("X-Content-Type-Options", "nosniff")
			if path.Base(req.URL.Path) == "embed.js" {
				w.Header().Set("Access-Control-Allow-Origin", "*")
				w.Header().Set("Cross-Origin-Resource-Policy", "cross-origin")
			}
			files.ServeHTTP(w, req)
		})
	}
	// Built files have a hash in their name, so they never change.
	r.Handle("GET /assets/", serve("public, max-age=31536000, immutable"))
	r.Handle("GET /brand/", serve("public, max-age=86400"))
	entries, err := fs.ReadDir(root, ".")
	if err != nil {
		return err
	}
	for _, e := range entries {
		if !e.IsDir() {
			r.Handle("GET /"+e.Name(), serve("public, max-age=3600"))
		}
	}
	return nil
}
