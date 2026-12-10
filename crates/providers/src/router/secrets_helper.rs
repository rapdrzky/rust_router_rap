use super::RoutingEngine;
use anyhow::{Result, anyhow};
impl RoutingEngine {
    pub(super) async fn open_stored_secret(
        &self,
        table: &str,
        column: &str,
        id: String,
        stored: &str,
    ) -> Result<String> {
        if stored.is_empty() {
            return Ok(String::new());
        }
        let ctx = format!("{table}.{column}");
        match crypto::secrets::seal_in(&ctx, stored) {
            Ok(sealed) if sealed != stored => {
                let q = format!("UPDATE {table} SET {column} = ? WHERE id = ?");
                let _ = sqlx::query(sqlx::AssertSqlSafe(q))
                    .bind(&sealed)
                    .bind(id)
                    .execute(&*self.pool)
                    .await;
            }
            Ok(_) => {}
            Err(e) => {
                tracing::warn!("seal of {table}.{column} (id={id}) failed: {e}; storage left as-is")
            }
        }
        crypto::secrets::open_in(&ctx, stored).map_err(|e| anyhow!("stored secret unreadable: {e}"))
    }
}
