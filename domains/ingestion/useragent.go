package ingestion

import (
	"regexp"
	"slices"
	"strings"
)

// The browser and platform detection follows PhpUserAgent by Jesse G. Donat (MIT), so
// numbers stay the same as in ryvr-php. See NOTICE.
var (
	uaParens   = regexp.MustCompile(`\((.*?)\)`)
	uaPlatform = regexp.MustCompile(`(?im)(BB\d+;|Android|Adr|Symbian|Sailfish|CrOS|Fuchsia|Tizen|iPhone|iPad|iPod|Linux|(?:Open|Net|Free)BSD|Macintosh|Windows(?: Phone)?|Silk|linux-gnu|BlackBerry|PlayBook|X11|(?:New )?Nintendo (?:WiiU?|3?DS|Switch)|Xbox(?: One)?)(?: [^;]*)?(?:;|$)`)
	uaAndroid  = regexp.MustCompile(`(?i)(Android)[:/ ]`)
	uaBrowser  = regexp.MustCompile(`(?i)(.)?(Camino|Kindle(?: Fire)?|Firefox|Iceweasel|IceCat|Safari|MSIE|Trident|AppleWebKit|TizenBrowser|(?:Headless)?Chrome|YaBrowser|Vivaldi|IEMobile|Opera|OPR|Silk|Midori|(?-i:Edge)|EdgA?|CriOS|UCBrowser|Puffin|OculusBrowser|SamsungBrowser|SailfishBrowser|XiaoMi/MiuiBrowser|YaApp_Android|Whale|Applebot|Facebot|Googlebot|YandexBot|bingbot|Lynx|Version|Valve Steam Tenfoot|Mastodon|NintendoBrowser|PLAYSTATION (?:\d|Vita)+)\)?;?(?:[:/ ]([0-9A-Z.]+)|/[A-Z]*)`)
	uaContact  = regexp.MustCompile(`(?i)([A-Z0-9\-]+)[/ ]([0-9A-Z.]+)\s*\(\+(?:https?:|[a-z0-9._-]+@[a-z0-9._-]+)`)
	uaSimple   = regexp.MustCompile(`(?i)^([A-Z0-9\-]+)(?:[/ :]([0-9A-Z.]+))?`)
	uaRobot    = regexp.MustCompile(`(?i)[(;]\s*([^(/;]+)(?:[:/ ]v?([0-9A-Z.]+)[^;)\s]*)?;?(?:\s*robot;)?\s*\+(?:https?:|[a-z0-9._-]+@[a-z0-9._-]+)`)
	uaRV       = regexp.MustCompile(`(?i)rv:([0-9A-Z.]+)`)

	osWindows = regexp.MustCompile(`Windows NT ([\d.]+)`)
	osMac     = regexp.MustCompile(`Mac OS X ([\d_]+)`)
	osAndroid = regexp.MustCompile(`Android ([\d.]+)`)
	osIOS     = regexp.MustCompile(`(?:iPhone|CPU) OS ([\d_]+)`)

	platformPriority = []string{"Xbox One", "Xbox", "Windows Phone", "Tizen", "Android", "FreeBSD", "NetBSD", "OpenBSD", "CrOS", "Fuchsia", "X11", "Sailfish"}
	platformNames    = map[string]string{"Windows": "Windows", "Macintosh": "macOS", "Linux": "Linux", "Android": "Android",
		"iPhone": "iOS", "iPad": "iPadOS", "iPod": "iOS", "Chrome OS": "ChromeOS", "CrOS": "ChromeOS"}
	browserAliases = [][2]string{{"OPR", "Opera"}, {"Facebot", "iMessageBot"}, {"UCBrowser", "UC Browser"}, {"YaBrowser", "Yandex"},
		{"YaApp_Android", "Yandex"}, {"Iceweasel", "Firefox"}, {"Icecat", "Firefox"}, {"CriOS", "Chrome"}, {"Edg", "Edge"},
		{"EdgA", "Edge"}, {"XiaoMi/MiuiBrowser", "MiuiBrowser"}}
)

// Client is the visitor's browser, operating system and device class.
type Client struct {
	Browser        string `json:"browser"`
	BrowserVersion string `json:"browser_version"`
	OS             string `json:"os"`
	OSVersion      string `json:"os_version"`
	Device         string `json:"device"`
}

func ParseUserAgent(ua string, width int) Client {
	platform, browser, version := detect(ua)
	for _, m := range [][2]string{{"Edg/", "Edge"}, {"OPR/", "Opera"}, {"SamsungBrowser/", "Samsung Internet"}, {"Brave", "Brave"}} {
		if strings.Contains(ua, m[0]) {
			browser = m[1]
			break
		}
	}
	c := Client{Browser: browser, OS: platform, OSVersion: osVersion(ua), Device: device(ua, platform, width)}
	c.BrowserVersion, _, _ = strings.Cut(version, ".")
	if name, ok := platformNames[platform]; ok {
		c.OS = name
	}
	if c.Browser == "" {
		c.Browser = "Unknown"
	}
	if c.OS == "" {
		c.OS = "Unknown"
	}
	return c
}

func device(ua, platform string, width int) string {
	mobile := strings.Contains(ua, "Mobile")
	switch {
	case platform == "iPad" || strings.Contains(ua, "Tablet") || platform == "Android" && !mobile:
		return "tablet"
	case platform == "iPhone" || platform == "iPod" || mobile:
		return "mobile"
	case platform == "Macintosh" && width > 0 && width < 768 && strings.Contains(ua, "Safari") && !strings.Contains(ua, "Chrome"):
		return "mobile"
	}
	return "desktop"
}

func osVersion(ua string) string {
	first := func(s, sep string) string { v, _, _ := strings.Cut(s, sep); return v }
	if m := osWindows.FindStringSubmatch(ua); m != nil {
		switch m[1] {
		case "10.0":
			return "10/11"
		case "6.3":
			return "8.1"
		case "6.2":
			return "8"
		case "6.1":
			return "7"
		}
		return m[1]
	}
	if m := osMac.FindStringSubmatch(ua); m != nil {
		p := strings.Split(m[1], "_")
		return strings.Join(p[:min(2, len(p))], ".")
	}
	if m := osAndroid.FindStringSubmatch(ua); m != nil {
		return first(m[1], ".")
	}
	if m := osIOS.FindStringSubmatch(ua); m != nil {
		return first(m[1], "_")
	}
	return ""
}

func detect(ua string) (platform, browser, version string) {
	if ua == "" {
		return
	}
	if p := uaParens.FindStringSubmatch(ua); p != nil {
		var found []string
		for _, m := range uaPlatform.FindAllStringSubmatch(p[1], -1) {
			if !slices.Contains(found, m[1]) {
				found = append(found, m[1])
			}
		}
		if len(found) > 0 {
			platform = found[0]
		}
		if len(found) > 1 {
			for _, p := range platformPriority {
				if slices.Contains(found, p) {
					platform = p
					break
				}
			}
		}
	}
	switch platform {
	case "linux-gnu", "X11":
		platform = "Linux"
	case "CrOS":
		platform = "Chrome OS"
	case "Adr":
		platform = "Android"
	case "":
		if m := uaAndroid.FindStringSubmatch(ua); m != nil {
			platform = m[1]
		}
	}

	matches := uaBrowser.FindAllStringSubmatch(ua, -1)
	if len(matches) == 0 {
		if m := uaContact.FindStringSubmatch(ua); m != nil {
			return platform, m[1], m[2]
		}
		if !strings.HasPrefix(strings.ToLower(ua), "mozilla") {
			if m := uaSimple.FindStringSubmatch(ua); m != nil {
				return platform, m[1], m[2]
			}
		}
	}
	if len(matches) == 0 || matches[0][1] != "" {
		if m := uaRobot.FindStringSubmatch(ua); m != nil {
			return platform, strings.TrimSpace(m[1]), m[2]
		}
	}
	if len(matches) == 0 {
		return platform, "", ""
	}

	names, versions, lower := []string{}, []string{}, []string{}
	for _, m := range matches {
		names, versions, lower = append(names, m[2]), append(versions, m[3]), append(lower, strings.ToLower(m[2]))
	}
	browser, version = names[0], versions[0]
	find := func(search ...string) (int, string, bool) {
		for _, s := range search {
			if i := slices.Index(lower, strings.ToLower(s)); i >= 0 {
				return i, s, true
			}
		}
		return 0, "", false
	}
	digit := func(s string) bool { return s != "" && s[0] >= '0' && s[0] <= '9' }

	for _, a := range browserAliases {
		if i, _, ok := find(a[0]); ok {
			version = ""
			if digit(versions[i]) {
				version = versions[i]
			}
			return platform, a[1], version
		}
	}
	if _, _, ok := find("Playstation Vita"); ok {
		return "PlayStation Vita", "Browser", version
	}
	if i, name, ok := find("Kindle Fire", "Silk"); ok {
		browser = "Kindle"
		if name == "Silk" {
			browser = "Silk"
		}
		if version = versions[i]; !digit(version) {
			version = versions[max(0, slices.Index(names, "Version"))]
		}
		return "Kindle Fire", browser, version
	}
	if i, _, ok := find("NintendoBrowser"); ok || platform == "Nintendo 3DS" {
		return platform, "NintendoBrowser", versions[i]
	}
	if i, name, ok := find("Kindle"); ok {
		return name, names[i], versions[i]
	}
	if i, name, ok := find("Opera"); ok {
		if v, _, ok := find("Version"); ok {
			i = v
		}
		return platform, name, versions[i]
	}
	if i, name, ok := find("Puffin"); ok {
		version = versions[i]
		if n := len(version); n > 3 && strings.Trim(version[n-2:], "ABCDEFGHIJKLMNOPQRSTUVWXYZ") == "" {
			flags := map[string]string{"IP": "iPhone", "IT": "iPad", "AP": "Android", "AT": "Android", "WP": "Windows Phone", "WT": "Windows"}
			if p, ok := flags[version[n-2:]]; ok {
				platform = p
			}
			version = version[:n-2]
		}
		return platform, name, version
	}
	if i, name, ok := find("Googlebot", "Applebot", "IEMobile", "Edge", "Midori", "Whale", "Vivaldi", "OculusBrowser", "SamsungBrowser", "Valve Steam Tenfoot", "Chrome", "HeadlessChrome", "SailfishBrowser"); ok {
		return platform, name, versions[i]
	}
	if rv := uaRV.FindStringSubmatch(ua); rv != nil {
		if _, _, ok := find("Trident"); ok {
			return platform, "MSIE", rv[1]
		}
	}
	if browser == "AppleWebKit" {
		switch {
		case platform == "Android":
			browser = "Android Browser"
		case strings.HasPrefix(platform, "BB"):
			platform, browser = "BlackBerry", "BlackBerry Browser"
		case platform == "BlackBerry" || platform == "PlayBook":
			browser = "BlackBerry Browser"
		default:
			i, name, ok := find("Safari", "TizenBrowser")
			if !ok {
				i = len(names) - 1
				name = names[i]
			}
			browser, version = name, versions[i]
		}
		if i, _, ok := find("Version"); ok {
			version = versions[i]
		}
		return
	}
	for _, n := range names {
		if l := strings.ToLower(n); strings.HasPrefix(l, "playstation ") && digit(l[len("playstation "):]) {
			return "PlayStation " + strings.TrimPrefix(l, "playstation "), "NetFront", version
		}
	}
	return
}
