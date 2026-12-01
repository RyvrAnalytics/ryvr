package ingest

import (
	"net/netip"
	"regexp"
	"strings"
)

// Drop reasons, as stored in ingest_drops.
const (
	ReasonBot        = "bot"
	ReasonAIAgent    = "ai_agent"
	ReasonMonitor    = "monitor"
	ReasonAutomation = "automation"
	ReasonRule       = "rule"
	ReasonHostname   = "hostname"
	ReasonSpam       = "referrer_spam"
	ReasonShed       = "shed"
)

// Checked in order; the broad crawler words come last.
var botGroups = []struct {
	reason string
	words  []string
}{
	{ReasonAIAgent, []string{
		"gptbot", "chatgpt-user", "chatgpt-agent", "oai-searchbot", "openai",
		"claudebot", "claude-user", "claude-searchbot", "claude-web", "anthropic-ai",
		"perplexitybot", "perplexity-user", "google-extended", "googleother", "google-cloudvertexbot",
		"gemini-deep-research", "bytespider", "ccbot", "amazonbot", "novaact", "applebot",
		"meta-externalagent", "meta-externalfetcher", "facebookbot", "cohere-ai", "cohere-training-data-crawler",
		"diffbot", "youbot", "mistralai-user", "duckassistbot", "ai2bot", "timpibot", "omgili",
		"imagesiftbot", "petalbot", "kangaroo bot", "webzio", "phindbot", "iaskspider", "manus",
		"firecrawl", "browserbase", "browser-use", "skyvern", "operator", "agentql", "tavily"}},
	{ReasonMonitor, []string{
		"blackbox exporter", "prometheus", "grafana", "synthetic-monitoring", "k6/", "uptimerobot",
		"pingdom", "statuscake", "site24x7", "betteruptime", "better stack", "uptime-kuma", "uptimekuma",
		"datadog", "newrelicpinger", "new relic synthetics", "checkly", "ohdear", "oh dear", "zabbix",
		"nagios", "icinga", "monit/", "freshping", "hetrixtools", "updown.io", "cron-job.org",
		"healthchecks", "elastic-heartbeat", "heartbeat/", "gatus", "kube-probe", "googlehc",
		"elb-healthchecker", "amazon-route53-health-check", "azure traffic manager", "cloudflare-healthchecks",
		"pagespeed", "chrome-lighthouse", "lighthouse", "gtmetrix", "webpagetest", "sitebulb", "dareboost",
		"forge", "envoyer", "stripe/", "twilio", "slackbot", "discordbot", "telegrambot",
		"skypeuripreview", "linkedinbot", "twitterbot", "facebookexternalhit", "pinterestbot", "embedly"}},
	{ReasonAutomation, []string{
		"headlesschrome", "headless", "phantomjs", "puppeteer", "playwright", "selenium", "webdriver",
		"chromedriver", "geckodriver", "cypress", "electron/", "jsdom", "htmlunit", "splash", "zombie",
		"python-requests", "python-urllib", "python-httpx", "aiohttp", "scrapy", "curl/", "wget/",
		"go-http-client", "okhttp", "java/", "apache-httpclient", "libwww-perl", "node-fetch", "axios/",
		"undici", "got (", "guzzlehttp", "symfony httpclient", "ruby", "faraday", "httpie", "postmanruntime",
		"insomnia", "powershell", "winhttp", "reqwest", "dart:io", "nutch", "httrack"}},
	{ReasonBot, []string{
		"bot", "crawl", "spider", "slurp", "scraper", "archiver", "fetcher", "preview", "scanner",
		"checker", "monitor", "validator", "feed", "indexer", "mediapartners", "adsbot", "bingpreview",
		"yandex", "baidu", "sogou", "seznam", "qwant", "ahrefs", "semrush", "mj12", "dotbot", "screaming frog",
		"dataforseo", "serpstat", "barkrowler", "zoominfo", "censys", "shodan", "nmap", "masscan", "nuclei",
		"zgrab", "expanse", "internet-measurement", "leakix"}},
}

var spamReferrers = []string{
	"semalt.com", "buttons-for-website.com", "darodar.com", "ilovevitaly.com", "priceg.com",
	"hulfingtonpost.com", "best-seo-offer.com", "free-social-buttons.com", "get-free-traffic-now.com",
	"social-buttons.com", "trafficmonetize.com", "event-tracking.com", "floating-share-buttons.com",
}

// ClassifyAgent returns why a user agent is not a person, or "".
func ClassifyAgent(userAgent string) string {
	ua := strings.ToLower(strings.TrimSpace(userAgent))
	if ua == "" {
		return ReasonBot
	}
	for _, g := range botGroups {
		for _, w := range g.words {
			if strings.Contains(ua, w) {
				return g.reason
			}
		}
	}
	// Real browsers identify as Mozilla/5.0 (or Opera on very old builds).
	if len(ua) < 25 || !strings.HasPrefix(ua, "mozilla/") && !strings.HasPrefix(ua, "opera/") {
		return ReasonBot
	}
	return ""
}

func IsSpamReferrer(domain string) bool {
	return matchesHost(strings.ToLower(domain), spamReferrers)
}

// Rule is a site owner's exclusion. Regex rules use Go syntax, which has no lookarounds.
type Rule struct{ Field, Operator, Value string }

func (r Rule) Matches(subject string) bool {
	s, v := strings.ToLower(subject), strings.ToLower(r.Value)
	switch r.Operator {
	case "equals":
		return s == v
	case "contains":
		return v != "" && strings.Contains(s, v)
	case "starts_with":
		return v != "" && strings.HasPrefix(s, v)
	case "regex":
		// A bad pattern must never break ingestion.
		re, err := regexp.Compile("(?i)" + r.Value)
		return err == nil && re.MatchString(subject)
	case "cidr":
		ip, err := netip.ParseAddr(subject)
		if err != nil {
			return false
		}
		if p, err := netip.ParsePrefix(r.Value); err == nil {
			return p.Contains(ip)
		}
		one, err := netip.ParseAddr(r.Value)
		return err == nil && one == ip
	}
	return false
}
