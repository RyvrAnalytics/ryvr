use laravel::db::sqlx::{self, Connection, Sqlite, SqliteConnection, pool::PoolConnection};
use laravel::{OrAbort, Result, db};
use std::future::Future;
use std::pin::Pin;
use uuid::Uuid;

const ROWS: i64 = 5000;
const BYTES: i64 = 8 << 20;

type Lease = PoolConnection<Sqlite>;
type Work<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

// A cancelled reset, including runtime shutdown, must never return a FULL connection to the pool.
struct Reset(Option<Lease>);

impl Reset {
    async fn normal(mut self) -> Result<()> {
        if let Some(conn) = &mut self.0 {
            sqlx::query("PRAGMA synchronous = NORMAL").execute(&mut **conn).await?;
        }
        self.0.take();
        Ok(())
    }
}

impl Drop for Reset {
    fn drop(&mut self) {
        if let Some(conn) = &mut self.0 {
            conn.close_on_drop();
        }
    }
}

struct Durable(Option<Lease>);

impl Drop for Durable {
    fn drop(&mut self) {
        if let Some(conn) = self.0.take() {
            let reset = Reset(Some(conn));
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                runtime.spawn(reset.normal());
            }
        }
    }
}

async fn durable<T>(conn: Lease, work: impl for<'a> FnOnce(&'a mut SqliteConnection) -> Work<'a, T>) -> Result<T> {
    let mut guard = Durable(Some(conn));
    let conn = guard.0.as_mut().or_abort(500)?;
    let result = async {
        sqlx::query("PRAGMA synchronous = FULL").execute(&mut **conn).await?;
        let mut tx = conn.begin_with("BEGIN IMMEDIATE").await?;
        match work(&mut tx).await {
            Ok(value) => {
                tx.commit().await?;
                Ok(value)
            }
            Err(e) => {
                tx.rollback().await?;
                Err(e)
            }
        }
    }
    .await;
    Reset(guard.0.take()).normal().await?;
    result
}

pub(super) struct Batch {
    pub end: i64,
    pub token: String,
    pub events: Vec<String>,
    pub drops: std::collections::BTreeMap<super::collector::DropRow, u64>,
    pub count: usize,
}

pub(super) async fn next() -> Result<Option<Batch>> {
    if super::queue_length().await? == 0 {
        return Ok(None);
    }
    let conn = db::default_connection_for::<Sqlite>()?.acquire().await?;
    let checkpoint = durable(conn, |conn| {
        Box::pin(async move {
            if let Some(value) = sqlx::query_scalar::<_, String>("SELECT value FROM settings WHERE name='batch_end'")
                .fetch_optional(&mut *conn)
                .await?
            {
                return Ok(Some(value));
            }
            // Only row ids and byte lengths enter the window, even for a large backlog.
            let end: Option<i64> = sqlx::query_scalar(
                "SELECT max(id) FROM (
            SELECT id, sum(bytes) OVER (ORDER BY id) AS total FROM (
                SELECT id, length(CAST(data AS BLOB)) AS bytes FROM queue ORDER BY id LIMIT ?))
            WHERE total <= ?",
            )
            .bind(ROWS)
            .bind(BYTES)
            .fetch_one(&mut *conn)
            .await?;
            let Some(end) = end else {
                let some: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM queue)")
                    .fetch_one(&mut *conn)
                    .await?;
                if some {
                    return Err(laravel::Error::msg("Queue entry exceeds the batch byte limit"));
                }
                return Ok(None);
            };
            let value = format!("{end}|{}", Uuid::new_v4());
            sqlx::query("INSERT INTO settings(name,value) VALUES ('batch_end',?)")
                .bind(&value)
                .execute(&mut *conn)
                .await?;
            Ok(Some(value))
        })
    })
    .await?;
    let Some(checkpoint) = checkpoint else { return Ok(None) };
    let (end, token) = checkpoint
        .split_once('|')
        .filter(|(_, t)| !t.is_empty())
        .or_abort(500)?;
    let end: i64 = end.parse()?;
    let rows = db::query!("SELECT kind,data FROM queue WHERE id <= {end} ORDER BY id")
        .select()
        .await?;
    let mut batch = Batch {
        end,
        token: token.to_owned(),
        events: Vec::new(),
        drops: Default::default(),
        count: rows.len(),
    };
    for row in rows {
        let data: String = row.try_get("data")?;
        match row.try_get::<String>("kind")?.as_str() {
            "event" => batch.events.push(data),
            "drop" => *batch.drops.entry(serde_json::from_str(&data)?).or_default() += 1,
            _ => return Err(laravel::Error::msg("Unknown queue entry kind")),
        }
    }
    Ok(Some(batch))
}

pub(super) async fn done(batch: &Batch, rejected: &[(usize, String)]) -> Result<()> {
    let checkpoint = format!("{}|{}", batch.end, batch.token);
    let now = super::collector::now().timestamp();
    db::transaction(async |tx| {
        let changed = db::query!(tx, "DELETE FROM settings WHERE name='batch_end' AND value={checkpoint}")
            .delete()
            .await?;
        if changed == 0 {
            return Ok(());
        }
        if !rejected.is_empty() {
            let room = db::query!(tx, "SELECT max(0,10000-count(*)) FROM rejected_events")
                .scalar::<i64>()
                .await?
                .or_abort(500)?;
            for (i, reason) in rejected.iter().take(room as usize) {
                let data = batch.events.get(*i).or_abort(500)?;
                db::query!(
                    tx,
                    "INSERT INTO rejected_events(data,reason,created_at) VALUES ({data},{reason},{now})"
                )
                .insert()
                .await?;
            }
        }
        db::query!(tx, "DELETE FROM queue WHERE id <= {batch.end}")
            .delete()
            .await?;
        Ok(())
    })
    .await
}
