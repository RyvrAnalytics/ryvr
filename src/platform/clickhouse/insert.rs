use super::{Client, Result, Transport};
use std::collections::BTreeMap;

impl<T: Transport> Client<T> {
    /// The table is selected by the caller from schema constants.
    pub async fn insert(&self, table: &'static str, rows: &[String], token: &str) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let query = BTreeMap::from([
            ("query".into(), format!("INSERT INTO {table} FORMAT JSONEachRow")),
            ("async_insert".into(), "0".into()),
            ("insert_deduplication_token".into(), token.into()),
            ("date_time_input_format".into(), "best_effort".into()),
            ("input_format_parallel_parsing".into(), "0".into()),
        ]);
        self.request(query, rows.join("\n"), Some(table)).await.map(|_| ())
    }
}
