//! Compact HS256 tokens. The header must be exactly {alg: HS256, typ: JWT, kid}; anything else is
//! refused before a key is loaded.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono_tz::Tz;
use hmac::{Hmac, KeyInit, Mac};
use regex::Regex;
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use sha2::Sha256;
use uuid::Uuid;

use super::origins;
use super::store::{self, Key};
use crate::domains::reporting::{DIMENSION_NAMES, now};
use crate::domains::sites::{Site, store as sites};

pub const AUDIENCE: &str = "ryvr:embed";
pub const HARD_TTL: i64 = 3600;
pub const DEFAULT_TTL: i64 = 600;
pub const CLOCK_SKEW: i64 = 60;
const MAX_TOKEN: usize = 4096;
const MAX_SITES: usize = 50;
pub const MAX_ORIGINS: usize = 20;

pub const WIDGETS: &[&str] = &["kpi", "trend", "top_pages", "top_sources", "realtime"];
const PERIODS: &[&str] = &[
    "today",
    "yesterday",
    "24h",
    "7d",
    "30d",
    "month",
    "last_month",
    "90d",
    "12mo",
    "year",
];
const THEMES: &[&str] = &["auto", "light", "dark"];

static TOKEN_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("^[A-Za-z0-9._:-]{8,128}$").expect("constant token id pattern"));

pub fn is_token_id(jti: &str) -> bool {
    TOKEN_ID.is_match(jti)
}

/// City is left out on purpose: embeds show country and region at most.
fn is_dimension(name: &str) -> bool {
    name != "city" && DIMENSION_NAMES.contains(&name)
}

/// Why a token or a request is not accepted.
#[derive(Debug)]
pub struct Refusal {
    pub status: u16,
    pub code: &'static str,
    pub reason: String,
}

pub enum Failure {
    Refused(Refusal),
    Server(laravel::Error),
}

impl From<laravel::Error> for Failure {
    fn from(error: laravel::Error) -> Self {
        Self::Server(error)
    }
}

impl From<Refusal> for Failure {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

pub fn unauthorized(code: &'static str, reason: impl Into<String>) -> Refusal {
    Refusal {
        status: 401,
        code,
        reason: reason.into(),
    }
}

pub fn forbidden(code: &'static str, reason: impl Into<String>) -> Refusal {
    Refusal {
        status: 403,
        code,
        reason: reason.into(),
    }
}

fn invalid(reason: impl Into<String>) -> Refusal {
    unauthorized("invalid_claims", reason)
}

/// Reads an object. Without this, a list of the fields' values would do too.
pub fn object<'de, T: DeserializeOwned, D: Deserializer<'de>>(from: D) -> Result<Option<T>, D::Error> {
    Option::<Map<String, Value>>::deserialize(from)?
        .map(|fields| T::deserialize(Value::Object(fields)).map_err(D::Error::custom))
        .transpose()
}

pub fn read_object<T: DeserializeOwned>(raw: &[u8]) -> Option<T> {
    let fields: Map<String, Value> = serde_json::from_slice(raw).ok()?;
    T::deserialize(Value::Object(fields)).ok()
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Header {
    alg: String,
    typ: String,
    kid: String,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Claims {
    pub iss: Option<String>,
    pub aud: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sub: Option<String>,
    pub iat: Option<i64>,
    pub exp: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nbf: Option<i64>,
    pub jti: Option<String>,
    pub ryvr: Option<Value>,
}

/// What a token may show.
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Scope {
    pub sites: Option<Vec<String>>,
    pub widgets: Option<Vec<String>>,
    pub origins: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "object")]
    pub period: Option<PeriodScope>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "object")]
    pub filters: Option<FilterScope>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct PeriodScope {
    #[serde(skip_serializing_if = "Option::is_none")]
    default: Option<String>,
    allowed: Option<Vec<String>>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct FilterScope {
    #[serde(skip_serializing_if = "Option::is_none")]
    locked: Option<BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    adjustable: Option<Vec<String>>,
}

/// A verified token, limited by its key and by the sites that still exist. Embed queries take their
/// sites only from here.
pub struct Grant {
    pub key: Key,
    pub sites: Vec<Site>,
    pub widgets: Vec<String>,
    pub origins: Vec<String>,
    pub default_period: String,
    pub periods: Vec<String>,
    pub locked: BTreeMap<String, String>,
    pub adjustable: Vec<String>,
    /// Without one, the site's own.
    pub zone: Option<Tz>,
    pub theme: String,
    pub token_id: String,
    pub expires_at: i64,
}

impl Grant {
    pub fn site_ids(&self) -> Vec<String> {
        self.sites.iter().map(|s| s.id.clone()).collect()
    }

    pub fn site(&self, id: &str) -> Option<&Site> {
        self.sites.iter().find(|s| s.id == id)
    }
}

fn mac(secret: &str, input: &str) -> laravel::Result<Hmac<Sha256>> {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes())?;
    mac.update(input.as_bytes());
    Ok(mac)
}

pub fn encode(key: &Key, claims: &Claims) -> laravel::Result<String> {
    let head = serde_json::to_vec(&Header {
        alg: "HS256".into(),
        typ: "JWT".into(),
        kid: key.public_id.clone(),
    })?;
    let body = serde_json::to_vec(claims)?;
    let input = format!("{}.{}", URL_SAFE_NO_PAD.encode(head), URL_SAFE_NO_PAD.encode(body));
    let signature = mac(&key.secret()?, &input)?.finalize().into_bytes();
    Ok(format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

/// Checks a token that was sent for the key in the address.
pub async fn verify(token: &str, expected_key: &str) -> Result<Grant, Failure> {
    if token.is_empty() {
        let reason = r#"An embed token is required. Send it as "Authorization: Bearer <token>"."#;
        return Err(unauthorized("token_missing", reason).into());
    }
    if token.len() > MAX_TOKEN {
        return Err(unauthorized("token_too_large", "The embed token is too large.").into());
    }
    let malformed = || unauthorized("token_malformed", "The embed token is malformed.");
    let mut parts = token.split('.');
    let mut part = || {
        let text = parts.next().filter(|p| !p.is_empty()).ok_or_else(malformed)?;
        let bytes = URL_SAFE_NO_PAD.decode(text).map_err(|_| malformed())?;
        Ok::<_, Refusal>((text, bytes))
    };
    let (head_text, head) = part()?;
    let (body_text, body) = part()?;
    let (_, signature) = part()?;
    if parts.next().is_some() {
        return Err(malformed().into());
    }
    let head = read_object::<Header>(&head)
        .filter(|h| h.alg == "HS256" && h.typ == "JWT" && store::is_public_id(&h.kid))
        .ok_or_else(|| {
            unauthorized(
                "invalid_header",
                r#"The embed token header must be exactly {"alg":"HS256","typ":"JWT","kid":"ek_..."}."#,
            )
        })?;
    if head.kid != expected_key {
        return Err(unauthorized("key_mismatch", "The embed token was signed with a different key.").into());
    }
    let key = store::by_public_id(&head.kid)
        .await?
        .ok_or_else(|| unauthorized("key_not_found", "The embed key does not exist or was revoked."))?;
    if mac(&key.secret()?, &format!("{head_text}.{body_text}"))?
        .verify_slice(&signature)
        .is_err()
    {
        return Err(unauthorized("signature_invalid", "The embed token signature is not valid.").into());
    }
    let claims: Claims = read_object(&body).ok_or_else(|| invalid("The embed token payload is not valid."))?;
    let (token_id, expires_at) = check_times(&claims, &key).await?;
    let scope = claims
        .ryvr
        .and_then(|scope| object::<Scope, _>(scope).ok().flatten())
        .ok_or_else(|| {
            invalid(
                r#"The "ryvr" claim is required, with only: sites, widgets, origins, period, filters, timezone, theme."#,
            )
        })?;
    grant(scope, key, token_id, expires_at).await
}

/// Both differences are taken only after the bounds above them hold, so extreme times cannot wrap.
async fn check_times(c: &Claims, key: &Key) -> Result<(String, i64), Failure> {
    let now = now().timestamp();
    let ttl = key.limits.max_ttl.min(HARD_TTL);
    if c.iss.as_deref() != Some(key.public_id.as_str()) {
        return Err(invalid(r#"The "iss" claim must equal the key id."#).into());
    }
    if c.aud.as_deref() != Some(AUDIENCE) {
        return Err(invalid(format!(r#"The "aud" claim must be "{AUDIENCE}"."#)).into());
    }
    let (Some(iat), Some(exp)) = (c.iat, c.exp) else {
        return Err(invalid(r#"The "iat" and "exp" claims are required (seconds since the epoch)."#).into());
    };
    if exp <= now - CLOCK_SKEW {
        return Err(unauthorized("token_expired", "The embed token has expired.").into());
    }
    if iat > now + CLOCK_SKEW {
        let reason = "The embed token was issued in the future. Check your server clock.";
        return Err(unauthorized("token_not_yet_valid", reason).into());
    }
    if c.nbf.is_some_and(|nbf| nbf > now + CLOCK_SKEW) {
        return Err(unauthorized("token_not_yet_valid", "The embed token is not valid yet.").into());
    }
    if iat < now - HARD_TTL - CLOCK_SKEW {
        return Err(unauthorized("token_expired", "The embed token was issued too long ago.").into());
    }
    if exp <= iat {
        return Err(invalid(r#"The "exp" claim must be after "iat"."#).into());
    }
    if exp.saturating_sub(iat) > ttl {
        let reason = format!("The embed token lives longer than this key allows ({ttl} seconds).");
        return Err(unauthorized("token_lifetime_too_long", reason).into());
    }
    let jti = c
        .jti
        .as_deref()
        .filter(|jti| is_token_id(jti))
        .ok_or_else(|| invalid(r#"The "jti" claim is required: a unique id of 8 to 128 characters."#))?;
    if c.sub.as_ref().is_some_and(|sub| sub.chars().count() > 128) {
        return Err(invalid(r#"The "sub" claim must be a string of at most 128 characters."#).into());
    }
    if store::revoked(jti).await? {
        return Err(unauthorized("token_revoked", "This embed token was revoked.").into());
    }
    Ok((jti.to_owned(), exp))
}

async fn grant(scope: Scope, key: Key, token_id: String, expires_at: i64) -> Result<Grant, Failure> {
    let asked = scope.sites.unwrap_or_default();
    if asked.is_empty() || asked.len() > MAX_SITES {
        return Err(invalid(format!("ryvr.sites must list between 1 and {MAX_SITES} site ids.")).into());
    }
    for id in &asked {
        if Uuid::parse_str(id).is_err() {
            return Err(invalid("ryvr.sites must contain site ids.").into());
        }
        if key.limits.site_ids.as_ref().is_some_and(|ids| !ids.contains(id)) {
            let reason = "The token names a site this embed key may not show.";
            return Err(forbidden("site_not_allowed", reason).into());
        }
    }
    // Archived and deleted sites drop out here; tokens never widen access.
    let mut list = sites::active().await?;
    list.retain(|s| asked.contains(&s.id));
    if list.is_empty() {
        return Err(forbidden("no_sites", "None of the sites in this token can be shown.").into());
    }

    let widgets = unique(scope.widgets.unwrap_or_default());
    if widgets.is_empty() {
        let reason = format!("ryvr.widgets must list at least one of: {}.", WIDGETS.join(", "));
        return Err(invalid(reason).into());
    }
    for w in &widgets {
        if !WIDGETS.contains(&w.as_str()) {
            return Err(invalid(format!("Unknown widget [{w}].")).into());
        }
        if !key.limits.widgets.contains(w) {
            let reason = format!("This embed key does not allow the {w} widget.");
            return Err(forbidden("widget_not_allowed", reason).into());
        }
    }

    let origins = scope.origins.unwrap_or_default();
    if origins.is_empty() || origins.len() > MAX_ORIGINS {
        return Err(invalid(format!(
            "ryvr.origins must list between 1 and {MAX_ORIGINS} origins, such as https://app.example.com."
        ))
        .into());
    }
    for o in &origins {
        if origins::normalize(o).as_ref() != Some(o) {
            return Err(invalid(
                "ryvr.origins must contain origins like https://app.example.com (no paths, no trailing slash).",
            )
            .into());
        }
        if !origins::covers(&key.limits.origins, o) {
            let reason = "The token names an origin this embed key does not allow.";
            return Err(forbidden("origin_not_allowed", reason).into());
        }
    }

    let (default_period, periods) = read_period(scope.period)?;
    let (locked, adjustable) = read_filters(scope.filters.unwrap_or_default())?;
    let zone = scope
        .timezone
        .filter(|z| !z.is_empty())
        .map(|z| z.parse::<Tz>())
        .transpose()
        .map_err(|_| invalid("ryvr.timezone must be an IANA timezone such as Europe/London."))?;
    let theme = scope.theme.filter(|t| !t.is_empty()).unwrap_or_else(|| "auto".into());
    if !THEMES.contains(&theme.as_str()) {
        return Err(invalid(format!("ryvr.theme must be one of: {}.", THEMES.join(", "))).into());
    }
    Ok(Grant {
        key,
        sites: list,
        widgets,
        origins: unique(origins),
        default_period,
        periods,
        locked,
        adjustable,
        zone,
        theme,
        token_id,
        expires_at,
    })
}

fn read_period(scope: Option<PeriodScope>) -> Result<(String, Vec<String>), Refusal> {
    let Some(scope) = scope else {
        return Ok(("30d".into(), ["7d", "30d", "90d"].map(String::from).to_vec()));
    };
    let allowed = unique(scope.allowed.unwrap_or_default());
    let Some(first) = allowed.first() else {
        return Err(invalid("ryvr.period.allowed must list at least one period."));
    };
    if let Some(unknown) = allowed.iter().find(|p| !PERIODS.contains(&p.as_str())) {
        return Err(invalid(format!(
            "Unknown period [{unknown}]. Use: {}.",
            PERIODS.join(", ")
        )));
    }
    let default = scope
        .default
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| allowed.iter().find(|&p| p == "30d").unwrap_or(first).clone());
    if !allowed.contains(&default) {
        return Err(invalid("ryvr.period.default must be one of ryvr.period.allowed."));
    }
    Ok((default, allowed))
}

fn read_filters(scope: FilterScope) -> Result<(BTreeMap<String, String>, Vec<String>), Refusal> {
    let refused = |d: &str| forbidden("filter_not_allowed", format!("Embeds cannot filter on [{d}]."));
    let locked = scope.locked.unwrap_or_default();
    for (d, v) in &locked {
        if !is_dimension(d) {
            return Err(refused(d));
        }
        if v.is_empty() || v.chars().count() > 500 {
            return Err(invalid("Locked filter values must be non-empty strings."));
        }
    }
    let adjustable = unique(scope.adjustable.unwrap_or_default());
    for d in &adjustable {
        if !is_dimension(d) {
            return Err(refused(d));
        }
        if locked.contains_key(d) {
            return Err(invalid(format!(
                "The dimension [{d}] cannot be both locked and adjustable."
            )));
        }
    }
    Ok((locked, adjustable))
}

pub fn unique(values: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(values.len());
    for value in values {
        if !out.contains(&value) {
            out.push(value);
        }
    }
    out
}
