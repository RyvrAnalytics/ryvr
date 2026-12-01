package ingestion

import (
	"regexp"
	"slices"
	"strings"
)

var (
	searchHosts = []string{"google.", "bing.com", "duckduckgo.com", "yahoo.", "yandex.", "baidu.com", "ecosia.org",
		"search.brave.com", "startpage.com", "qwant.com", "naver.com", "seznam.cz", "kagi.com", "search.yahoo.", "sogou.com"}
	socialHosts = []string{"facebook.com", "fb.com", "instagram.com", "twitter.com", "t.co", "x.com", "linkedin.com",
		"lnkd.in", "reddit.com", "pinterest.", "tiktok.com", "youtube.com", "youtu.be", "threads.net", "bsky.app",
		"mastodon.", "news.ycombinator.com", "tumblr.com", "vk.com", "quora.com", "discord.com", "telegram.org",
		"whatsapp.com", "snapchat.com", "medium.com", "producthunt.com"}
	aiHosts = []string{"chatgpt.com", "chat.openai.com", "perplexity.ai", "claude.ai", "gemini.google.com",
		"copilot.microsoft.com", "bard.google.com", "you.com", "poe.com", "phind.com", "chat.mistral.ai",
		"deepseek.com", "meta.ai", "grok.com", "kagi.com/assistant"}
	emailHosts = []string{"mail.google.com", "outlook.live.com", "outlook.office.com", "mail.yahoo.com",
		"mail.proton.me", "app.fastmail.com", "mail.zoho.com"}
	paidMedium = regexp.MustCompile(`^(cpc|ppc|paid|paidsearch|paid_search|cpm|cpv|display|banner|retargeting)`)
)

// Source is where a visit came from.
type Source struct {
	Referrer       string `json:"referrer"`
	ReferrerDomain string `json:"referrer_domain"`
	Channel        string `json:"channel"`
	UTMSource      string `json:"utm_source"`
	UTMMedium      string `json:"utm_medium"`
	UTMCampaign    string `json:"utm_campaign"`
	UTMContent     string `json:"utm_content"`
	UTMTerm        string `json:"utm_term"`
}

// ResolveSource reads the referrer and the page's query. ownHosts count as the site itself.
func ResolveSource(referrer string, query map[string]string, ownHosts []string) Source {
	tag := func(name string) string { return truncate(strings.TrimSpace(query[name]), 200) }
	s := Source{
		UTMSource: tag("utm_source"), UTMMedium: tag("utm_medium"), UTMCampaign: tag("utm_campaign"),
		UTMContent: tag("utm_content"), UTMTerm: tag("utm_term"),
	}
	if s.UTMSource == "" {
		s.UTMSource = tag("ref")
	}

	if parts, ok := splitURL(referrer); ok {
		host := strings.TrimPrefix(strings.ToLower(parts.host), "www.")
		own := slices.ContainsFunc(ownHosts, func(h string) bool { return strings.TrimPrefix(h, "www.") == host })
		if host != "" && !own {
			s.ReferrerDomain = host
			s.Referrer = truncate(referrer, 1024)
		}
	}

	// Ad click ids mark paid traffic even when campaign tags are missing.
	paid := false
	for _, id := range []string{"gclid", "msclkid", "gbraid", "wbraid"} {
		if _, ok := query[id]; ok {
			paid = true
		}
	}
	s.Channel = channel(s.ReferrerDomain, strings.ToLower(s.UTMSource), strings.ToLower(s.UTMMedium), paid)
	return s
}

func channel(domain, source, medium string, paid bool) string {
	in := func(v string, list ...string) bool { return slices.Contains(list, v) }
	switch {
	case paid || paidMedium.MatchString(medium):
		return "Paid"
	case in(medium, "email", "e-mail", "newsletter") || matchesHost(domain, emailHosts):
		return "Email"
	case matchesHost(domain, aiHosts) || matchesHost(source, aiHosts) || in(source, "chatgpt", "chatgpt.com", "perplexity", "claude"):
		return "AI assistants"
	case in(medium, "social", "social-network", "social-media", "sm") || matchesHost(domain, socialHosts):
		return "Social"
	case in(medium, "organic", "seo") || matchesHost(domain, searchHosts):
		return "Search"
	case in(medium, "affiliate", "partner"):
		return "Affiliate"
	case domain != "" || medium == "referral":
		return "Referral"
	case source != "" || medium != "":
		return "Campaign"
	}
	return "Direct"
}

// matchesHost treats an entry ending in "." as a prefix of any label, such as google.co.uk.
func matchesHost(domain string, list []string) bool {
	if domain == "" {
		return false
	}
	for _, e := range list {
		if strings.HasSuffix(e, ".") {
			if strings.HasPrefix(domain, e) || strings.Contains(domain, "."+e) {
				return true
			}
		} else if domain == e || strings.HasSuffix(domain, "."+e) {
			return true
		}
	}
	return false
}

func truncate(s string, n int) string {
	if len(s) <= n {
		return s
	}
	r := []rune(s)
	if len(r) <= n {
		return s
	}
	return string(r[:n])
}
