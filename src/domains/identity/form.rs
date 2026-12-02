use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};

use laravel::http::Request;
use serde_json::Value;

use super::password;
use crate::domains::sites::forms;
use crate::platform::lang::t;

/// What account forms need beyond the usual fields.
pub(super) struct Form {
    form: forms::Form,
    fields: BTreeMap<String, Value>,
}

impl Deref for Form {
    type Target = forms::Form;

    fn deref(&self) -> &forms::Form {
        &self.form
    }
}

impl DerefMut for Form {
    fn deref_mut(&mut self) -> &mut forms::Form {
        &mut self.form
    }
}

impl Form {
    pub fn read(request: &Request) -> laravel::Result<Self> {
        Ok(Self {
            form: forms::Form::read(request)?,
            fields: request.parse()?,
        })
    }

    pub fn finish(self) -> laravel::Result<()> {
        self.form.finish()
    }

    /// A value as it was typed, for passwords.
    pub fn raw(&self, key: &str) -> String {
        match self.fields.get(key) {
            Some(Value::String(v)) => v.clone(),
            Some(v @ (Value::Number(_) | Value::Bool(_))) => v.to_string(),
            _ => String::new(),
        }
    }

    pub fn list(&self, key: &str) -> Vec<String> {
        match self.fields.get(key) {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(Value::as_str)
                .map(|v| v.trim().to_owned())
                .collect(),
            _ => Vec::new(),
        }
    }

    pub fn email(&mut self) -> String {
        let email = clean_email(&self.text("email"));
        if email.is_none() {
            self.fail("email", t("Enter a valid email address."));
        }
        email.unwrap_or_default()
    }

    pub fn new_password(&mut self) -> String {
        let chosen = self.raw("password");
        if let Some(problem) = password::problem(&chosen) {
            self.fail("password", problem);
        } else if chosen != self.raw("password_confirmation") {
            self.fail("password", t("The passwords do not match."));
        }
        chosen
    }
}

/// A plain address in lower case.
pub(super) fn clean_email(text: &str) -> Option<String> {
    let text = text.trim();
    let (local, domain) = text.split_once('@')?;
    (text.len() <= 255 && dot_atom(local) && dot_atom(domain)).then(|| text.to_lowercase())
}

fn dot_atom(text: &str) -> bool {
    let allowed = |c: char| {
        c.is_ascii_alphanumeric()
            || "!#$%&'*+-/=?^_`{|}~".contains(c)
            || !c.is_ascii() && !c.is_control() && !c.is_whitespace()
    };
    text.split('.')
        .all(|part| !part.is_empty() && part.chars().all(allowed))
}

#[cfg(test)]
mod tests {
    use super::clean_email;

    #[test]
    fn addresses_are_plain() {
        assert_eq!(clean_email(" Ada@Example.COM ").as_deref(), Some("ada@example.com"));
        // Only looks like sam.
        assert_eq!(clean_email("ſam@example.com").as_deref(), Some("ſam@example.com"));
        for bad in [
            "",
            "ada",
            "@example.com",
            "ada@",
            "a b@example.com",
            "Ada <a@example.com>",
            "a..b@example.com",
            "a@b@c",
            "a@b,c",
        ] {
            assert_eq!(clean_email(bad), None, "{bad}");
        }
    }
}
