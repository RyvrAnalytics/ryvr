package web

import (
	"bytes"
	"encoding/json"
	"html/template"
	"net/http"
	"slices"
	"strings"
)

// Assets are the built scripts and styles.
type Assets struct {
	Version string
	Scripts []string
	Styles  []string
	Preload []string
}

type page struct {
	Component string         `json:"component"`
	Props     map[string]any `json:"props"`
	URL       string         `json:"url"`
	Version   string         `json:"version"`
	Flash     map[string]any `json:"flash,omitempty"`
}

// Render shows a page: JSON for a visit from the running app, HTML for a first load.
func (c *Ctx) Render(component string, props Props) error {
	visit := c.Request.Header.Get("X-Inertia") != ""
	if visit && c.Method == http.MethodGet && c.Request.Header.Get("X-Inertia-Version") != c.web.opt.Assets.Version {
		// The app was updated: the browser reloads the page to get the new scripts.
		c.W.Header().Set("X-Inertia-Location", c.URL.RequestURI())
		c.W.WriteHeader(http.StatusConflict)
		return nil
	}

	shared, err := c.web.opt.Shared(c)
	if err != nil {
		return err
	}
	all := Props{}
	for _, set := range []Props{shared, props} {
		for k, v := range set {
			all[k] = v
		}
	}
	wanted := func(string) bool { return true }
	if c.Request.Header.Get("X-Inertia-Partial-Component") == component {
		only, except := split(c.Request.Header.Get("X-Inertia-Partial-Data")), split(c.Request.Header.Get("X-Inertia-Partial-Except"))
		wanted = func(k string) bool {
			return (len(only) == 0 || slices.Contains(only, k)) && !slices.Contains(except, k)
		}
	}
	p := page{Component: component, Props: map[string]any{}, URL: c.URL.RequestURI(), Version: c.web.opt.Assets.Version}
	for k, v := range all {
		if !wanted(k) {
			continue
		}
		if lazy, ok := v.(Lazy); ok {
			if v, err = lazy(); err != nil {
				return err
			}
		}
		p.Props[k] = v
	}
	p.Props["errors"] = c.Session.takeErrors()
	p.Flash = c.Session.takeFlash()
	if err := c.saveSession(); err != nil {
		return err
	}

	c.W.Header().Add("Vary", "X-Inertia")
	if visit {
		c.W.Header().Set("X-Inertia", "true")
		return c.JSON(http.StatusOK, p)
	}
	// json.Marshal escapes <, > and &, so the page data cannot close the script element.
	data, err := json.Marshal(p)
	if err != nil {
		return err
	}
	return c.html(http.StatusOK, shellTemplate, map[string]any{"Nonce": c.Nonce, "Assets": c.web.opt.Assets, "Data": template.JS(data)})
}

func split(v string) []string {
	if v == "" {
		return nil
	}
	return strings.Split(v, ",")
}

func (c *Ctx) html(code int, t *template.Template, data any) error {
	var b bytes.Buffer
	if err := t.Execute(&b, data); err != nil {
		return err
	}
	c.W.Header().Set("Content-Type", "text/html; charset=utf-8")
	c.W.WriteHeader(code)
	_, err := c.W.Write(b.Bytes())
	return err
}

func (c *Ctx) errorPage(s Status) {
	_ = c.html(s.Code, errorTemplate, map[string]any{"Nonce": c.Nonce, "Code": s.Code, "Message": s.Message})
}

var shellTemplate = template.Must(template.New("shell").Parse(`<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<script nonce="{{.Nonce}}">(function(){var a=null;try{a=localStorage.getItem('appearance')}catch(e){}if(a==='dark'||(a!=='light'&&matchMedia('(prefers-color-scheme: dark)').matches))document.documentElement.classList.add('dark')})()</script>
<style nonce="{{.Nonce}}">html{background-color:#fff}html.dark{background-color:#161615}</style>
<link rel="icon" href="/favicon.ico" sizes="any">
<link rel="icon" href="/favicon-32.png" type="image/png" sizes="32x32">
<link rel="apple-touch-icon" href="/apple-touch-icon.png">
{{range .Assets.Styles}}<link rel="stylesheet" href="{{.}}">
{{end}}{{range .Assets.Preload}}<link rel="modulepreload" href="{{.}}">
{{end}}{{range .Assets.Scripts}}<script type="module" src="{{.}}" nonce="{{$.Nonce}}"></script>
{{end}}<title>RYVR</title>
</head>
<body class="font-sans antialiased"><script data-page="app" type="application/json" nonce="{{.Nonce}}">{{.Data}}</script><div id="app"></div></body>
</html>
`))

var errorTemplate = template.Must(template.New("error").Parse(`<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{{.Message}} - RYVR</title>
<style nonce="{{.Nonce}}">body{margin:0;min-height:100vh;display:grid;place-items:center;font:16px/1.5 system-ui,sans-serif;background:#f3f5f4;color:#1c2321}main{text-align:center;padding:2rem}p{font-size:3rem;font-weight:300;margin:0}a{color:#1d6a86}@media(prefers-color-scheme:dark){body{background:#161615;color:#e8ecea}a{color:#7fc4dc}}</style>
</head>
<body><main><p>{{.Code}}</p><h1>{{.Message}}</h1><a href="/">Back to RYVR</a></main></body>
</html>
`))
