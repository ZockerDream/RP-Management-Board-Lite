//! Servereinstellungen aus der Tabelle `settings`. Die Vorgaben stehen nur hier, nicht in der Datenbank:
//! So bleibt die Tabelle leer, bis jemand etwas ändert oder der Umzug sie füllt.

use serde_json::Value;
use sqlx::PgPool;

async fn get(pool: &PgPool, key: &str) -> sqlx::Result<Option<Value>> {
    let text: Option<String> = sqlx::query_scalar("SELECT value::text FROM settings WHERE key = $1")
        .bind(key)
        .fetch_optional(pool)
        .await?;
    Ok(text.and_then(|t| serde_json::from_str(&t).ok()))
}

pub async fn number(pool: &PgPool, key: &str, default: i32) -> sqlx::Result<i32> {
    Ok(get(pool, key).await?.and_then(|v| v.as_i64()).and_then(|n| i32::try_from(n).ok()).unwrap_or(default))
}

pub async fn flag(pool: &PgPool, key: &str) -> sqlx::Result<bool> {
    Ok(get(pool, key).await?.and_then(|v| v.as_bool()).unwrap_or(false))
}

pub async fn text(pool: &PgPool, key: &str, default: &str) -> sqlx::Result<String> {
    Ok(get(pool, key).await?.and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_else(|| default.to_owned()))
}
