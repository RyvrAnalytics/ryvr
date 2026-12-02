use std::collections::BTreeMap;
use std::sync::LazyLock;

use laravel::http::Request;
use laravel::validation::InvalidInput;
use regex::Regex;
use serde_json::Value;

use super::normalize_host;
use crate::platform::lang::{t, tr};

static DOMAIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i-u)^(https?://)?([a-z0-9.-]+\.[a-z]{2,}|localhost)(:\d+)?/?$").expect("constant domain pattern")
});
static HOSTNAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i-u)^(\*\.)?[a-z0-9.-]+\.[a-z]{2,}$").expect("constant hostname pattern"));

/// Says whether a value names a site, as the form to add one asks.
pub fn is_domain(value: &str) -> bool {
    value.len() <= 255 && DOMAIN.is_match(value.trim())
}

pub fn timezones() -> Vec<&'static str> {
    include_str!("timezones.txt").split_whitespace().collect()
}

pub(crate) struct Form {
    fields: BTreeMap<String, Value>,
    errors: InvalidInput,
}

impl Form {
    pub fn read(request: &Request) -> laravel::Result<Self> {
        Ok(Self {
            fields: request.parse()?,
            errors: InvalidInput::new(),
        })
    }

    pub fn text(&self, key: &str) -> String {
        match self.fields.get(key) {
            Some(Value::String(v)) => v.trim().to_owned(),
            Some(v @ (Value::Number(_) | Value::Bool(_))) => v.to_string(),
            _ => String::new(),
        }
    }

    pub fn boolean(&self, key: &str) -> bool {
        match self.fields.get(key) {
            Some(Value::Bool(v)) => *v,
            Some(Value::Number(v)) => v.as_f64().is_some_and(|n| n != 0.0),
            Some(Value::String(v)) => matches!(v.as_str(), "1" | "on" | "true"),
            _ => false,
        }
    }

    pub fn required(&mut self, key: &str, limit: usize) -> String {
        let v = self.text(key);
        let label = label(key);
        if v.is_empty() {
            self.fail(key, tr("The :label field is required.", &[("label", &label)]));
        } else if v.chars().count() > limit {
            let limit = limit.to_string();
            let message = tr(
                "The :label must not be longer than :limit characters.",
                &[("label", &label), ("limit", &limit)],
            );
            self.fail(key, message);
        }
        v
    }

    pub fn one_of(&mut self, key: &str, choices: &[&str]) -> String {
        let v = self.text(key);
        if !choices.contains(&v.as_str()) {
            self.fail(key, tr("The selected :label is not valid.", &[("label", &label(key))]));
        }
        v
    }

    pub fn timezone(&mut self) -> String {
        let zone = self.text("timezone");
        if zone.parse::<chrono_tz::Tz>().is_err() {
            self.fail("timezone", t("Choose a timezone."));
        }
        zone
    }

    pub fn domain(&mut self) -> String {
        let domain = self.required("domain", 255);
        if !domain.is_empty() && !is_domain(&domain) {
            self.fail("domain", t("Enter a domain such as example.com."));
        }
        normalize_host(&domain)
    }

    pub fn hostnames(&mut self) -> Vec<String> {
        let mut hosts = Vec::new();
        if let Some(Value::Array(items)) = self.fields.get("allowed_hostnames") {
            for raw in items.iter().filter_map(Value::as_str) {
                let host = raw.trim();
                if host.len() > 255 || !HOSTNAME.is_match(host) {
                    if !self.errors.errors().contains_key("allowed_hostnames") {
                        self.errors
                            .add("allowed_hostnames", tr(":host is not a hostname.", &[("host", host)]));
                    }
                } else {
                    hosts.push(normalize_host(host));
                }
            }
        }
        if hosts.len() > 50 {
            self.fail("allowed_hostnames", t("Add at most 50 hostnames."));
        }
        hosts
    }

    pub fn fail(&mut self, key: &str, message: impl Into<String>) {
        if !self.errors.errors().contains_key(key) {
            self.errors.add(key, message);
        }
    }

    pub fn finish(self) -> laravel::Result<()> {
        if self.errors.is_empty() {
            Ok(())
        } else {
            Err(self.errors.into())
        }
    }
}

/// The name of a field inside a message, in the current language.
fn label(key: &str) -> String {
    match key {
        "name" => t("name"),
        "site_name" => t("site name"),
        "workspace" => t("workspace"),
        "domain" => t("domain"),
        "value" => t("value"),
        "role" => t("role"),
        "type" => t("type"),
        "environment" => t("environment"),
        _ => key.replace('_', " "),
    }
}
