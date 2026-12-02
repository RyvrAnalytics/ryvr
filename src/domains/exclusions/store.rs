use laravel::db;
use laravel::validation::InvalidInput;
use serde_json::{Value, json};

use super::{Rule, field_options};
use crate::platform::lang::t;

impl db::FromRow for Rule {
    fn from_row(row: &db::AnyRow) -> laravel::Result<Self> {
        Ok(Self {
            id: row.try_get::<i64>("id")?.to_string(),
            field: row.try_get("field")?,
            operator: row.try_get("operator")?,
            value: row.try_get("value")?,
            note: row.try_get("note")?,
            enabled: row.try_get::<i64>("enabled")? != 0,
        })
    }
}

pub async fn applying(site: &str) -> laravel::Result<Vec<Rule>> {
    db::query!("SELECT * FROM exclusion_rules WHERE enabled = 1 AND (site_id IS NULL OR site_id = {site})")
        .select_as()
        .await
}

pub async fn own(site: &str) -> laravel::Result<Vec<Rule>> {
    db::query!("SELECT * FROM exclusion_rules WHERE ifnull(site_id, '') = {site} ORDER BY id")
        .select_as()
        .await
}

pub async fn add(site: &str, mut rule: Rule) -> laravel::Result<()> {
    if let Err(messages) = rule.validate() {
        let mut errors = InvalidInput::new();
        for (field, message) in messages {
            errors.add(field, message);
        }
        return Err(errors.into());
    }
    let res = db::query!(
        "INSERT INTO exclusion_rules (site_id, field, operator, value, note)
        SELECT nullif({site}, ''), {rule.field}, {rule.operator}, {rule.value}, {rule.note}
        WHERE {site} = '' OR EXISTS (SELECT 1 FROM sites WHERE id = {site} AND archived_at IS NULL)"
    )
    .insert()
    .await?;
    laravel::abort_if(res.rows_affected() == 0, 404)
}

pub async fn enable(site: &str, id: &str, enabled: bool) -> laravel::Result<()> {
    let count = db::query!(
        "UPDATE exclusion_rules SET enabled = {enabled} WHERE ifnull(site_id, '') = {site} AND id = {id}
        AND (site_id IS NULL OR EXISTS (SELECT 1 FROM sites WHERE id = {site} AND archived_at IS NULL))"
    )
    .update()
    .await?;
    laravel::abort_if(count == 0, 404)
}

pub async fn delete(site: &str, id: &str) -> laravel::Result<()> {
    let count = db::query!(
        "DELETE FROM exclusion_rules WHERE ifnull(site_id, '') = {site} AND id = {id}
        AND (site_id IS NULL OR EXISTS (SELECT 1 FROM sites WHERE id = {site} AND archived_at IS NULL))"
    )
    .delete()
    .await?;
    laravel::abort_if(count == 0, 404)
}

pub fn show(rules: &[Rule]) -> Vec<Value> {
    rules
        .iter()
        .map(|r| {
            let field = field_options().iter().find(|f| f.value == r.field);
            let op = field_options()
                .iter()
                .flat_map(|f| f.operators)
                .find(|op| op.value == r.operator);
            json!({"id": r.id, "field": r.field, "field_label": field.map_or(r.field.clone(), |f| t(f.label)),
            "operator": r.operator, "operator_label": op.map_or(String::new(), |op| t(op.label)), "value": r.value,
            "note": r.note, "enabled": r.enabled})
        })
        .collect()
}
