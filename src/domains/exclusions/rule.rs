use std::collections::BTreeMap;
use std::net::IpAddr;

use ipnet::IpNet;
use serde::Serialize;

use super::pattern;
use crate::domains::lowercase;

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
    label: "is",
};
const CIDR: OperatorOption = OperatorOption {
    value: "cidr",
    label: "is in range (CIDR)",
};
const TEXT_OPERATORS: &[OperatorOption] = &[
    EQUALS,
    OperatorOption {
        value: "contains",
        label: "contains",
    },
    OperatorOption {
        value: "starts_with",
        label: "starts with",
    },
    OperatorOption {
        value: "regex",
        label: "matches regex",
    },
];

pub fn field_options() -> &'static [FieldOption] {
    &[
        FieldOption {
            value: "ip",
            label: "IP address",
            operators: &[EQUALS, CIDR],
        },
        FieldOption {
            value: "user_agent",
            label: "User agent",
            operators: TEXT_OPERATORS,
        },
        FieldOption {
            value: "path",
            label: "Page path",
            operators: TEXT_OPERATORS,
        },
        FieldOption {
            value: "hostname",
            label: "Hostname",
            operators: TEXT_OPERATORS,
        },
        FieldOption {
            value: "referrer",
            label: "Referrer",
            operators: TEXT_OPERATORS,
        },
        FieldOption {
            value: "country",
            label: "Country code",
            operators: &[EQUALS],
        },
    ]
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
            errors.insert("value", "The value field is required.".into());
        } else if self.value.chars().count() > 500 {
            errors.insert("value", "The value must not be longer than 500 characters.".into());
        }
        if self.note.chars().count() > 200 {
            errors.insert("note", "The note must not be longer than 200 characters.".into());
        }
        let Some(field) = field_options().iter().find(|f| f.value == self.field) else {
            errors.insert("field", "Choose what to match.".into());
            return Err(errors);
        };
        if !field.operators.iter().any(|op| op.value == self.operator) {
            errors.insert("operator", format!("That condition does not apply to {}.", field.label));
            return Err(errors);
        }
        let error = match (self.operator.as_str(), field.value) {
            ("regex", _) if pattern::compile(&self.value).is_none() => {
                Some("This is not a valid regular expression. Lookarounds and backreferences are not supported.")
            }
            ("cidr", _) if prefix(&self.value).is_none() => {
                Some("Enter a range such as 203.0.113.0/24 or 2001:db8::/32.")
            }
            ("equals", "ip") if address(&self.value).is_none() => Some("Enter a single IPv4 or IPv6 address."),
            ("equals", "country") => {
                self.value.make_ascii_uppercase();
                (self.value.len() != 2 || !self.value.bytes().all(|b| b.is_ascii_uppercase()))
                    .then_some("Use a two-letter country code, such as CA.")
            }
            _ => None,
        };
        if let Some(message) = error {
            errors.entry("value").or_insert_with(|| message.into());
        }
        if errors.is_empty() { Ok(()) } else { Err(errors) }
    }

    pub fn matches(&self, subject: &str) -> bool {
        match self.operator.as_str() {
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
