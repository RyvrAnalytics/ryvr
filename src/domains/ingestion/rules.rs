use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use crate::domains::exclusions::Rule;
use laravel::{Result, db};
use regex::{Regex, RegexBuilder};

struct Matcher {
    rule: Rule,
    regex: Option<Regex>,
}

type Snapshot = HashMap<String, Vec<Matcher>>;

#[derive(Default)]
pub(super) struct Rules(RwLock<Arc<Snapshot>>);

impl Rules {
    pub async fn reload(&self) -> Result<()> {
        let rows = db::query!(
            "SELECT ifnull(site_id,'') AS site, field, operator, value FROM exclusion_rules WHERE enabled=1 ORDER BY id"
        )
        .select()
        .await?;
        let old = self.0.read().unwrap_or_else(|e| e.into_inner()).clone();
        let mut next = Snapshot::new();
        for row in rows {
            let site: String = row.try_get("site")?;
            let rule = Rule {
                field: row.try_get("field")?,
                operator: row.try_get("operator")?,
                value: row.try_get("value")?,
                ..Rule::default()
            };
            let group = next.entry(site.clone()).or_default();
            let regex = if rule.operator != "regex" {
                None
            } else if let Some(m) = old
                .get(&site)
                .and_then(|v| v.get(group.len()))
                .filter(|m| m.rule == rule)
            {
                m.regex.clone()
            } else {
                RegexBuilder::new(&rule.value)
                    .case_insensitive(true)
                    .size_limit(1 << 20)
                    .dfa_size_limit(1 << 20)
                    .build()
                    .ok()
            };
            group.push(Matcher { rule, regex });
        }
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(next);
        Ok(())
    }

    pub fn excludes(&self, site: &str, fields: &[(&str, &str)]) -> bool {
        let rules = self.0.read().unwrap_or_else(|e| e.into_inner()).clone();
        ["", site].iter().filter_map(|s| rules.get(*s)).flatten().any(|m| {
            let Some((_, text)) = fields.iter().find(|(name, _)| *name == m.rule.field) else {
                return false;
            };
            if m.rule.operator == "regex" {
                m.regex.as_ref().is_some_and(|r| r.is_match(text))
            } else {
                m.rule.matches(text)
            }
        })
    }
}
