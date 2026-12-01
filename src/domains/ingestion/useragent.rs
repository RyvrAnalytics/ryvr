//! Browser detection follows Jesse G. Donat's algorithm (see NOTICE).

use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};

use crate::domains::lowercase;
use crate::domains::text::decoded_text;

macro_rules! patterns {
    ($($name:ident = $pattern:literal;)+) => {$(
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pattern).expect("valid user-agent pattern"));
    )+};
}

patterns! {
    UA_PARENS = r"\((.*?)\)";
    UA_PLATFORM = r"(?im)(BB[0-9]+;|Android|Adr|Symbian|Sailfish|CrOS|Fuchsia|Tizen|iPhone|iPad|iPod|Linux|(?:Open|Net|Free)BSD|Macintosh|Windows(?: Phone)?|Silk|linux-gnu|BlackBerry|PlayBook|X11|(?:New )?Nintendo (?:WiiU?|3?DS|Switch)|Xbox(?: One)?)(?: [^;]*)?(?:;|$)";
    UA_ANDROID = r"(?i)(Android)[:/ ]";
    UA_BROWSER = r"(?i)(.)?(Camino|Kindle(?: Fire)?|Firefox|Iceweasel|IceCat|Safari|MSIE|Trident|AppleWebKit|TizenBrowser|(?:Headless)?Chrome|YaBrowser|Vivaldi|IEMobile|Opera|OPR|Silk|Midori|(?-i:Edge)|EdgA?|CriOS|UCBrowser|Puffin|OculusBrowser|SamsungBrowser|SailfishBrowser|XiaoMi/MiuiBrowser|YaApp_Android|Whale|Applebot|Facebot|Googlebot|YandexBot|bingbot|Lynx|Version|Valve Steam Tenfoot|Mastodon|NintendoBrowser|PLAYSTATION (?:[0-9]|Vita)+)\)?;?(?:[:/ ]([0-9A-Z.]+)|/[A-Z]*)";
    UA_CONTACT = r"(?i)([A-Z0-9\-]+)[/ ]([0-9A-Z.]+)[\t\n\f\r ]*\(\+(?:https?:|[a-z0-9._-]+@[a-z0-9._-]+)";
    UA_SIMPLE = r"(?i)^([A-Z0-9\-]+)(?:[/ :]([0-9A-Z.]+))?";
    UA_ROBOT = r"(?i)[(;][\t\n\f\r ]*([^(/;]+)(?:[:/ ]v?([0-9A-Z.]+)[^;)\t\n\f\r ]*)?;?(?:[\t\n\f\r ]*robot;)?[\t\n\f\r ]*\+(?:https?:|[a-z0-9._-]+@[a-z0-9._-]+)";
    UA_RV = r"(?i)rv:([0-9A-Z.]+)";
    OS_WINDOWS = r"Windows NT ([0-9.]+)";
    OS_MAC = r"Mac OS X ([0-9_]+)";
    OS_ANDROID = r"Android ([0-9.]+)";
    OS_IOS = r"(?:iPhone|CPU) OS ([0-9_]+)";
}

const PLATFORM_PRIORITY: &[&str] = &[
    "Xbox One",
    "Xbox",
    "Windows Phone",
    "Tizen",
    "Android",
    "FreeBSD",
    "NetBSD",
    "OpenBSD",
    "CrOS",
    "Fuchsia",
    "X11",
    "Sailfish",
];
const ALIASES: &[(&str, &str)] = &[
    ("OPR", "Opera"),
    ("Facebot", "iMessageBot"),
    ("UCBrowser", "UC Browser"),
    ("YaBrowser", "Yandex"),
    ("YaApp_Android", "Yandex"),
    ("Iceweasel", "Firefox"),
    ("Icecat", "Firefox"),
    ("CriOS", "Chrome"),
    ("Edg", "Edge"),
    ("EdgA", "Edge"),
    ("XiaoMi/MiuiBrowser", "MiuiBrowser"),
];

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Client {
    pub browser: String,
    pub browser_version: String,
    pub os: String,
    pub os_version: String,
    pub device: String,
}

pub fn parse_user_agent(user_agent: impl AsRef<[u8]>, width: i64) -> Client {
    let text = decoded_text(user_agent.as_ref());
    let ua = text.as_ref();
    let mut platform = detect_platform(ua).to_owned();
    let (browser, version) = detect_browser(ua, &mut platform);
    let browser = [
        ("Edg/", "Edge"),
        ("OPR/", "Opera"),
        ("SamsungBrowser/", "Samsung Internet"),
        ("Brave", "Brave"),
    ]
    .into_iter()
    .find(|(marker, _)| ua.contains(marker))
    .map_or(browser, |(_, name)| name);
    let os = match platform.as_str() {
        "Macintosh" => "macOS",
        "iPhone" | "iPod" => "iOS",
        "iPad" => "iPadOS",
        "Chrome OS" | "CrOS" => "ChromeOS",
        "" => "Unknown",
        other => other,
    };
    Client {
        browser: if browser.is_empty() { "Unknown" } else { browser }.into(),
        browser_version: first(version, '.').into(),
        os: os.into(),
        os_version: os_version(ua),
        device: device(ua, &platform, width).into(),
    }
}

fn first(text: &str, separator: char) -> &str {
    text.split_once(separator).map_or(text, |(prefix, _)| prefix)
}

fn device(ua: &str, platform: &str, width: i64) -> &'static str {
    let mobile = ua.contains("Mobile");
    if platform == "iPad" || ua.contains("Tablet") || (platform == "Android" && !mobile) {
        "tablet"
    } else if matches!(platform, "iPhone" | "iPod")
        || mobile
        || (platform == "Macintosh" && (1..768).contains(&width) && ua.contains("Safari") && !ua.contains("Chrome"))
    {
        "mobile"
    } else {
        "desktop"
    }
}

fn group<'a>(captures: &Captures<'a>, index: usize) -> &'a str {
    captures.get(index).map_or("", |m| m.as_str())
}

fn os_version(ua: &str) -> String {
    if let Some(m) = OS_WINDOWS.captures(ua) {
        return match group(&m, 1) {
            "10.0" => "10/11",
            "6.3" => "8.1",
            "6.2" => "8",
            "6.1" => "7",
            other => other,
        }
        .into();
    }
    if let Some(m) = OS_MAC.captures(ua) {
        return group(&m, 1).split('_').take(2).collect::<Vec<_>>().join(".");
    }
    for (pattern, separator) in [(&*OS_ANDROID, '.'), (&*OS_IOS, '_')] {
        if let Some(m) = pattern.captures(ua) {
            return first(group(&m, 1), separator).into();
        }
    }
    String::new()
}

fn detect_platform(ua: &str) -> &str {
    let mut found = Vec::new();
    if let Some(comment) = UA_PARENS.captures(ua) {
        for m in UA_PLATFORM.captures_iter(group(&comment, 1)) {
            let name = group(&m, 1);
            if !found.contains(&name) {
                found.push(name);
            }
        }
    }
    let platform = if found.len() > 1 {
        PLATFORM_PRIORITY
            .iter()
            .find(|name| found.contains(name))
            .copied()
            .unwrap_or(found[0])
    } else {
        found.first().copied().unwrap_or("")
    };
    match platform {
        "linux-gnu" | "X11" => "Linux",
        "CrOS" => "Chrome OS",
        "Adr" => "Android",
        "" => UA_ANDROID.captures(ua).map_or("", |m| group(&m, 1)),
        other => other,
    }
}

struct Token<'a> {
    name: &'a str,
    lower: String,
    version: &'a str,
}

fn numeric(version: &str) -> bool {
    version.as_bytes().first().is_some_and(u8::is_ascii_digit)
}

fn detect_browser<'a>(ua: &'a str, platform: &mut String) -> (&'a str, &'a str) {
    let mut matches = UA_BROWSER.captures_iter(ua).peekable();
    let first_match = matches.peek();
    if first_match.is_none() {
        if let Some(m) = UA_CONTACT.captures(ua) {
            return (group(&m, 1), group(&m, 2));
        }
        if !lowercase(ua).starts_with("mozilla")
            && let Some(m) = UA_SIMPLE.captures(ua)
        {
            return (group(&m, 1), group(&m, 2));
        }
    }
    if first_match.is_none_or(|m| !group(m, 1).is_empty())
        && let Some(m) = UA_ROBOT.captures(ua)
    {
        return (group(&m, 1).trim(), group(&m, 2));
    }

    let tokens: Vec<_> = matches
        .map(|m| Token {
            name: group(&m, 2),
            lower: lowercase(group(&m, 2)),
            version: group(&m, 3),
        })
        .collect();
    let Some(first) = tokens.first() else {
        return ("", "");
    };
    let find = |names: &[&'static str]| {
        names.iter().find_map(|&name| {
            tokens
                .iter()
                .find(|token| token.lower.eq_ignore_ascii_case(name))
                .map(|token| (token, name))
        })
    };

    for &(alias, name) in ALIASES {
        if let Some((token, _)) = find(&[alias]) {
            return (name, if numeric(token.version) { token.version } else { "" });
        }
    }
    if find(&["Playstation Vita"]).is_some() {
        *platform = "PlayStation Vita".into();
        return ("Browser", first.version);
    }
    if let Some((token, name)) = find(&["Kindle Fire", "Silk"]) {
        *platform = "Kindle Fire".into();
        let version = if numeric(token.version) {
            token.version
        } else {
            tokens.iter().find(|t| t.name == "Version").unwrap_or(first).version
        };
        return (if name == "Silk" { "Silk" } else { "Kindle" }, version);
    }
    if let Some((token, _)) = find(&["NintendoBrowser"]) {
        return ("NintendoBrowser", token.version);
    }
    if platform == "Nintendo 3DS" {
        return ("NintendoBrowser", first.version);
    }
    if let Some((token, _)) = find(&["Kindle"]) {
        *platform = "Kindle".into();
        return (token.name, token.version);
    }
    if let Some((token, name)) = find(&["Opera"]) {
        return (name, find(&["Version"]).map_or(token.version, |(v, _)| v.version));
    }
    if let Some((token, name)) = find(&["Puffin"]) {
        let mut version = token.version;
        if version.len() > 3
            && let Some((number, flag)) = version.split_at_checked(version.len() - 2)
            && flag.bytes().all(|b| b.is_ascii_uppercase())
        {
            let os = match flag {
                "IP" => Some("iPhone"),
                "IT" => Some("iPad"),
                "AP" | "AT" => Some("Android"),
                "WP" => Some("Windows Phone"),
                "WT" => Some("Windows"),
                _ => None,
            };
            if let Some(os) = os {
                *platform = os.into();
            }
            version = number;
        }
        return (name, version);
    }
    if let Some((token, name)) = find(&[
        "Googlebot",
        "Applebot",
        "IEMobile",
        "Edge",
        "Midori",
        "Whale",
        "Vivaldi",
        "OculusBrowser",
        "SamsungBrowser",
        "Valve Steam Tenfoot",
        "Chrome",
        "HeadlessChrome",
        "SailfishBrowser",
    ]) {
        return (name, token.version);
    }
    if find(&["Trident"]).is_some()
        && let Some(m) = UA_RV.captures(ua)
    {
        return ("MSIE", group(&m, 1));
    }
    if first.name == "AppleWebKit" {
        let (browser, version) = match platform.as_str() {
            "Android" => ("Android Browser", first.version),
            p if p.starts_with("BB") => {
                *platform = "BlackBerry".into();
                ("BlackBerry Browser", first.version)
            }
            "BlackBerry" | "PlayBook" => ("BlackBerry Browser", first.version),
            _ => match find(&["Safari", "TizenBrowser"]) {
                Some((token, name)) => (name, token.version),
                None => {
                    let last = tokens.last().unwrap_or(first);
                    (last.name, last.version)
                }
            },
        };
        return (browser, find(&["Version"]).map_or(version, |(v, _)| v.version));
    }
    for token in &tokens {
        if let Some(model) = token.lower.strip_prefix("playstation ")
            && numeric(model)
        {
            *platform = format!("PlayStation {model}");
            return ("NetFront", first.version);
        }
    }
    (first.name, first.version)
}
