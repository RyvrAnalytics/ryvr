use std::collections::BTreeMap;
use std::net::IpAddr;

use ipnet::IpNet;
use serde::Serialize;
use serde_json::{Value, json};

use super::pattern;
use crate::domains::lowercase;
use crate::domains::text::trim_path;
use crate::platform::lang::{t, tr, translatable};

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct OperatorOption {
    pub value: &'static str,
    pub label: &'static str,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct FieldOption {
    pub value: &'static str,
    pub label: &'static str,
    pub operators: &'static [OperatorOption],
}

const EQUALS: OperatorOption = OperatorOption {
    value: "equals",
    label: translatable("is"),
};
const CIDR: OperatorOption = OperatorOption {
    value: "cidr",
    label: translatable("is in range (CIDR)"),
};
const TEXT_OPERATORS: &[OperatorOption] = &[
    EQUALS,
    OperatorOption {
        value: "contains",
        label: translatable("contains"),
    },
    OperatorOption {
        value: "starts_with",
        label: translatable("starts with"),
    },
    OperatorOption {
        value: "regex",
        label: translatable("matches regex"),
    },
];

const FIELDS: &[FieldOption] = &[
    FieldOption {
        value: "ip",
        label: translatable("IP address"),
        operators: &[EQUALS, CIDR],
    },
    FieldOption {
        value: "user_agent",
        label: translatable("User agent"),
        operators: TEXT_OPERATORS,
    },
    FieldOption {
        value: "path",
        label: translatable("Page path"),
        operators: TEXT_OPERATORS,
    },
    FieldOption {
        value: "hostname",
        label: translatable("Hostname"),
        operators: TEXT_OPERATORS,
    },
    FieldOption {
        value: "referrer",
        label: translatable("Referrer"),
        operators: TEXT_OPERATORS,
    },
    FieldOption {
        value: "country",
        label: translatable("Country code"),
        operators: &[EQUALS],
    },
];

pub fn field_options() -> &'static [FieldOption] {
    FIELDS
}

/// The fields and their conditions, named in the current language, for the forms.
pub fn translated_fields() -> Vec<Value> {
    field_options()
        .iter()
        .map(|field| {
            let operators: Vec<_> = field
                .operators
                .iter()
                .map(|op| json!({"value": op.value, "label": t(op.label)}))
                .collect();
            json!({"value": field.value, "label": t(field.label), "operators": operators})
        })
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rule {
    pub id: String,
    pub field: String,
    pub operator: String,
    pub value: String,
    pub note: String,
    pub enabled: bool,
}

pub type ValidationErrors = BTreeMap<&'static str, String>;

impl Rule {
    pub fn validate(&mut self) -> Result<(), ValidationErrors> {
        for text in [&mut self.field, &mut self.operator, &mut self.value, &mut self.note] {
            *text = text.trim().to_owned();
        }
        let mut errors = ValidationErrors::new();
        if self.value.is_empty() {
            errors.insert("value", t("The value field is required."));
        } else if self.value.chars().count() > 500 {
            errors.insert("value", t("The value must not be longer than 500 characters."));
        }
        if self.note.chars().count() > 200 {
            errors.insert("note", t("The note must not be longer than 200 characters."));
        }
        let Some(field) = field_options().iter().find(|f| f.value == self.field) else {
            errors.insert("field", t("Choose what to match."));
            return Err(errors);
        };
        if !field.operators.iter().any(|op| op.value == self.operator) {
            let message = tr(
                "That condition does not apply to :field.",
                &[("field", &t(field.label))],
            );
            errors.insert("operator", message);
            return Err(errors);
        }
        let error = match (self.operator.as_str(), field.value) {
            ("regex", _) if pattern::compile(&self.value).is_none() => Some(translatable(
                "This is not a valid regular expression. Lookarounds and backreferences are not supported.",
            )),
            ("cidr", _) if prefix(&self.value).is_none() => {
                Some(translatable("Enter a range such as 203.0.113.0/24 or 2001:db8::/32."))
            }
            ("equals", "ip") if address(&self.value).is_none() => {
                Some(translatable("Enter a single IPv4 or IPv6 address."))
            }
            ("equals", "country") => {
                self.value.make_ascii_uppercase();
                (self.value.len() != 2 || !self.value.bytes().all(|b| b.is_ascii_uppercase()))
                    .then_some(translatable("Use a two-letter country code, such as CA."))
            }
            _ => None,
        };
        if let Some(message) = error {
            errors.entry("value").or_insert_with(|| t(message));
        }
        if errors.is_empty() { Ok(()) } else { Err(errors) }
    }

    pub fn matches(&self, subject: &str) -> bool {
        match self.operator.as_str() {
            "equals" if self.field == "path" => lowercase(subject) == lowercase(trim_path(&self.value)),
            "equals" => lowercase(subject) == lowercase(&self.value),
            "contains" => !self.value.is_empty() && lowercase(subject).contains(&lowercase(&self.value)),
            "starts_with" => !self.value.is_empty() && lowercase(subject).starts_with(&lowercase(&self.value)),
            "regex" => pattern::compile(&self.value).is_some_and(|re| re.is_match(subject)),
            "cidr" => address(subject).is_some_and(|(ip, zone)| {
                if let Some(net) = prefix(&self.value) {
                    zone.is_none() && net.contains(&ip)
                } else {
                    address(&self.value) == Some((ip, zone))
                }
            }),
            _ => false,
        }
    }
}

fn address(value: &str) -> Option<(IpAddr, Option<&str>)> {
    let (raw, zone) = value
        .split_once('%')
        .map_or((value, None), |(raw, zone)| (raw, Some(zone)));
    let ip: IpAddr = raw.parse().ok()?;
    (zone.is_none() || (ip.is_ipv6() && zone != Some(""))).then_some((ip, zone))
}

fn prefix(value: &str) -> Option<IpNet> {
    let (raw, bits) = value.rsplit_once('/')?;
    if bits.len() > 1 && bits.starts_with('0') || !bits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    IpNet::new(raw.parse().ok()?, bits.parse().ok()?).ok()
}
