use laravel::db;

pub use crate::domains::reporting::Goal;

impl db::FromRow for Goal {
    fn from_row(row: &db::AnyRow) -> laravel::Result<Self> {
        Ok(Self {
            id: row.try_get::<i64>("id")?.to_string(),
            site: row.try_get("site_id")?,
            name: row.try_get("name")?,
            kind: row.try_get("type")?,
            value: row.try_get("value")?,
        })
    }
}

pub async fn goals(site: &str) -> laravel::Result<Vec<Goal>> {
    db::query!("SELECT * FROM goals WHERE site_id = {site} ORDER BY name COLLATE NOCASE, id")
        .select_as()
        .await
}

pub async fn add_goal(goal: &Goal) -> laravel::Result<()> {
    let res = db::query!(
        "INSERT INTO goals (site_id, name, type, value)
        SELECT id, {goal.name}, {goal.kind}, {goal.value} FROM sites WHERE id = {goal.site} AND archived_at IS NULL"
    )
    .insert()
    .await?;
    laravel::abort_if(res.rows_affected() == 0, 404)
}

pub async fn delete_goal(site: &str, id: &str) -> laravel::Result<()> {
    let count = db::query!(
        "DELETE FROM goals WHERE site_id = {site} AND id = {id} AND EXISTS
        (SELECT 1 FROM sites WHERE sites.id = {site} AND archived_at IS NULL)"
    )
    .delete()
    .await?;
    laravel::abort_if(count == 0, 404)
}
