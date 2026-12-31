use serde::{Deserialize, Serialize};

use super::hit_url::{Query, split_url, truncate};
use crate::domains::lowercase;
use crate::domains::sites::host::host_matches;
use crate::domains::text::{decoded_chars, decoded_text};

const SEARCH_HOSTS: &[&str] = &[
    "google.",
    "bing.com",
    "duckduckgo.com",
    "yahoo.",
    "yandex.",
    "baidu.com",
    "ecosia.org",
    "search.brave.com",
    "startpage.com",
    "qwant.com",
    "naver.com",
    "seznam.cz",
    "kagi.com",
    "search.yahoo.",
    "sogou.com",
];
const SOCIAL_HOSTS: &[&str] = &[
    "facebook.com",
    "fb.com",
    "instagram.com",
    "twitter.com",
    "t.co",
    "x.com",
    "linkedin.com",
    "lnkd.in",
    "reddit.com",
    "pinterest.",
    "tiktok.com",
    "youtube.com",
    "youtu.be",
    "threads.net",
    "bsky.app",
    "mastodon.",
    "news.ycombinator.com",
    "tumblr.com",
    "vk.com",
    "quora.com",
    "discord.com",
    "telegram.org",
    "whatsapp.com",
    "snapchat.com",
    "medium.com",
    "producthunt.com",
];
const AI_HOSTS: &[&str] = &[
    "chatgpt.com",
    "chat.openai.com",
    "perplexity.ai",
    "claude.ai",
    "gemini.google.com",
    "copilot.microsoft.com",
    "bard.google.com",
    "you.com",
    "poe.com",
    "phind.com",
    "chat.mistral.ai",
    "deepseek.com",
    "meta.ai",
    "grok.com",
    "kagi.com/assistant",
];
const EMAIL_HOSTS: &[&str] = &[
    "mail.google.com",
    "outlook.live.com",
    "outlook.office.com",
    "mail.yahoo.com",
    "mail.proton.me",
    "app.fastmail.com",
    "mail.zoho.com",
];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub referrer: String,
    pub referrer_domain: String,
    pub channel: String,
    #[serde(with = "tag_text")]
    pub utm_source: Vec<u8>,
    #[serde(with = "tag_text")]
    pub utm_medium: Vec<u8>,
    #[serde(with = "tag_text")]
    pub utm_campaign: Vec<u8>,
    #[serde(with = "tag_text")]
    pub utm_content: Vec<u8>,
    #[serde(with = "tag_text")]
    pub utm_term: Vec<u8>,
}

// Event JSON replaces each undecodable byte. Keep the original bytes until that boundary.
mod tag_text {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&super::decoded_text(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        Ok(String::deserialize(deserializer)?.into_bytes())
    }
}

fn tag(query: &Query, name: &str) -> Vec<u8> {
    let Some(bytes) = query.get(name.as_bytes()) else {
        return Vec::new();
    };
    if let Ok(text) = str::from_utf8(bytes) {
        return truncate(text.trim(), 200).as_bytes().to_vec();
    }
    // Whitespace beyond an invalid byte is internal and must survive trimming.
    let start = bytes
        .utf8_chunks()
        .next()
        .map_or(0, |c| c.valid().len() - c.valid().trim_start().len());
    let bytes = &bytes[start..];
    let trailing = bytes
        .utf8_chunks()
        .last()
        .filter(|c| c.invalid().is_empty())
        .map_or(0, |c| c.valid().len() - c.valid().trim_end().len());
    let bytes = &bytes[..bytes.len() - trailing];
    if bytes.len() > 200 && decoded_chars(bytes).nth(200).is_some() {
        return decoded_chars(bytes).take(200).collect::<String>().into_bytes();
    }
    bytes.to_vec()
}

pub fn resolve_source(referrer: &str, query: &Query, own_hosts: &[impl AsRef<str>]) -> Source {
    let mut source = Source {
        utm_source: tag(query, "utm_source"),
        utm_medium: tag(query, "utm_medium"),
        utm_campaign: tag(query, "utm_campaign"),
        utm_content: tag(query, "utm_content"),
        utm_term: tag(query, "utm_term"),
        ..Source::default()
    };
    if source.utm_source.is_empty() {
        source.utm_source = tag(query, "ref");
    }
    if let Some(parts) = split_url(referrer) {
        let host = lowercase(parts.host);
        let host = host.strip_prefix("www.").unwrap_or(&host);
        let own = own_hosts
            .iter()
            .map(AsRef::as_ref)
            .any(|h| host_matches(h.strip_prefix("www.").unwrap_or(h), host));
        if !host.is_empty() && !own {
            source.referrer_domain = host.to_owned();
            source.referrer = truncate(referrer, 1024).to_owned();
        }
    }
    let paid = ["gclid", "msclkid", "gbraid", "wbraid"]
        .iter()
        .any(|id| query.contains_key(id.as_bytes()));
    source.channel = channel(
        &source.referrer_domain,
        &lowercase(&decoded_text(&source.utm_source)),
        &lowercase(&decoded_text(&source.utm_medium)),
        paid,
    )
    .to_owned();
    source
}

fn channel(domain: &str, source: &str, medium: &str, paid: bool) -> &'static str {
    const PAID_PREFIXES: &[&str] = &["cpc", "ppc", "paid", "cpm", "cpv", "display", "banner", "retargeting"];
    if paid || PAID_PREFIXES.iter().any(|prefix| medium.starts_with(prefix)) {
        "Paid"
    } else if matches!(medium, "email" | "e-mail" | "newsletter") || matches_host(domain, EMAIL_HOSTS) {
        "Email"
    } else if matches_host(domain, AI_HOSTS)
        || matches_host(source, AI_HOSTS)
        || matches!(source, "chatgpt" | "chatgpt.com" | "perplexity" | "claude")
    {
        "AI assistants"
    } else if matches!(medium, "social" | "social-network" | "social-media" | "sm")
        || matches_host(domain, SOCIAL_HOSTS)
    {
        "Social"
    } else if matches!(medium, "organic" | "seo") || matches_host(domain, SEARCH_HOSTS) {
        "Search"
    } else if matches!(medium, "affiliate" | "partner") {
        "Affiliate"
    } else if !domain.is_empty() || medium == "referral" {
        "Referral"
    } else if !source.is_empty() || !medium.is_empty() {
        "Campaign"
    } else {
        "Direct"
    }
}

pub(super) fn matches_host(domain: &str, entries: &[&str]) -> bool {
    let mut suffixes = std::iter::once(domain).chain(domain.match_indices('.').map(|(i, _)| &domain[i + 1..]));
    !domain.is_empty()
        && suffixes.any(|suffix| {
            entries.iter().any(|entry| {
                if entry.ends_with('.') {
                    suffix.starts_with(entry)
                } else {
                    suffix == *entry
                }
            })
        })
}
