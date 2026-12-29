//! Finanzen (Code und API: `budgets` = Konten): Konten mit Kategorien, Buchungen mit Belegen und CSV, Daueraufträge
//! und Dashboard. Adressen und Regeln wie im großen Board (`routes/finance.js`), ohne die abgewählten Funktionen.
//!
//! Ein persönliches Konto sieht nur sein Inhaber, ein Organisationskonto richtet sich nach `team_level(…, 'budget')`:
//! 2 lesen, 3 buchen, 4 löschen. Geldbeträge gehen als Text in die Datenbank und als Text zurück.

use std::{collections::HashMap, path::PathBuf};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, patch, post, put},
};
use chrono::NaiveDate;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{AssertSqlSafe, PgConnection, PgPool};
use uuid::Uuid;

use crate::{
    admin::{csv_cell, id_of, invalid, not_found, optional_text, text},
    auth::{ApiError, AppState, Body, audit_as, body},
    calc::{self, Entry, Frequency, Period},
    jobs,
    teams::{Who, forbidden},
};

type Answer = Result<Json<Value>, ApiError>;
type Params = Query<HashMap<String, String>>;

const MAX_UPLOAD: usize = 10 * 1024 * 1024;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/budgets", get(accounts).post(create_account))
        .route("/budgets/{id}", patch(update_account).delete(delete_account))
        .route("/budgets/{id}/categories", post(create_category))
        .route("/categories/{id}", patch(update_category).delete(delete_category))
        .route("/transactions", get(transactions).post(create_transaction))
        .route("/transactions/export.csv", get(export))
        .route("/transactions/{id}", patch(update_transaction).delete(delete_transaction))
        .route("/transactions/{id}/attachments", get(attachments).post(upload).layer(DefaultBodyLimit::max(MAX_UPLOAD)))
        .route("/attachments/{id}", get(download).delete(delete_attachment))
        .route("/recurring", get(recurring).post(create_recurring))
        .route("/recurring/share-candidates", get(share_candidates))
        .route("/recurring/{id}", patch(update_recurring).delete(delete_recurring))
        .route("/recurring/{id}/accept", post(accept_share))
        .route("/recurring/{id}/decline", post(decline_share))
        .route("/recurring/{id}/revoke-share", post(revoke_share))
        .route("/dashboard", get(dashboard))
        .route("/me/dashboard", put(save_layout))
}

/* ---------- Zugriff ---------- */

/// Stufe der Person `$1` auf dem Konto `b`.
const LEVEL: &str = "CASE WHEN b.type = 'solo' THEN CASE WHEN b.owner_user_id = $1 THEN 4 ELSE 0 END \
    ELSE team_level(b.team_id, $1, 'budget') END";

/// Konten, die die Person `$1` mindestens lesen darf.
const VISIBLE: &str = "(SELECT b.id FROM budgets b WHERE (b.type = 'solo' AND b.owner_user_id = $1) \
    OR (b.type = 'shared' AND team_level(b.team_id, $1, 'budget') >= 2))";

const READ: i32 = 2;
const WRITE: i32 = 3;
const MANAGE: i32 = 4;

struct Account {
    id: Uuid,
    solo: bool,
    owner: Option<Uuid>,
    currency: String,
    archived: bool,
}

/// Lädt ein Konto und prüft die Stufe. Die Zeile bleibt bis zum Ende der Transaktion gesperrt.
/// Ohne Leserecht gibt es das Konto nicht.
async fn account(db: &mut PgConnection, user: Uuid, id: Uuid, need: i32) -> Result<Account, ApiError> {
    let sql = format!(
        "SELECT b.type = 'solo', b.owner_user_id, b.currency, b.archived, ({LEVEL})::int FROM budgets b \
         WHERE b.id = $2 FOR NO KEY UPDATE"
    );
    let row: Option<(bool, Option<Uuid>, String, bool, i32)> =
        sqlx::query_as(AssertSqlSafe(sql)).bind(user).bind(id).fetch_optional(db).await?;
    let (solo, owner, currency, archived, level) = row.filter(|r| r.4 >= READ).ok_or_else(no_account)?;
    if level < need {
        return Err(forbidden(if need >= MANAGE {
            "Konten dieser Organisation darfst du nicht löschen"
        } else {
            "Nur Leserechte auf diesem Konto"
        }));
    }
    Ok(Account { id, solo, owner, currency, archived })
}

/// Buchen darf man nur auf offenen Konten.
async fn writable(db: &mut PgConnection, user: Uuid, id: Uuid) -> Result<Account, ApiError> {
    let account = account(db, user, id, WRITE).await?;
    if account.archived {
        return Err(invalid("Konto ist archiviert"));
    }
    Ok(account)
}

fn no_account() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", "Konto nicht gefunden")
}

async fn audit(state: &AppState, who: &Who, action: &str, entity: &str, id: Uuid, details: Option<Value>) {
    audit_as(&state.pool, who.user, who.ip, action, entity, Some(id), details).await;
}

fn ok() -> Answer {
    Ok(Json(json!({ "ok": true })))
}

fn id_answer(id: Uuid) -> Answer {
    Ok(Json(json!({ "id": id.to_string() })))
}

/// Die Datenbank baut die Antwort selbst zusammen; `$1` ist immer die angemeldete Person.
async fn json_of(pool: &PgPool, sql: String, user: Uuid) -> Answer {
    let text: String = sqlx::query_scalar(AssertSqlSafe(sql)).bind(user).fetch_one(pool).await?;
    parse(&text).map(Json)
}

fn parse(text: &str) -> Result<Value, ApiError> {
    serde_json::from_str(text).map_err(|e| anyhow::Error::from(e).into())
}

pub async fn today(pool: &PgPool, tz: &str) -> sqlx::Result<NaiveDate> {
    let text: String = sqlx::query_scalar("SELECT (now() AT TIME ZONE $1)::date::text").bind(tz).fetch_one(pool).await?;
    calc::date(&text).ok_or_else(|| sqlx::Error::Protocol(format!("Datum „{text}“ unlesbar")))
}

/* ---------- Eingaben ---------- */

/// Positiver Betrag mit höchstens zwei Nachkommastellen, auch mit Komma.
fn amount(payload: &Value, name: &str) -> Result<String, ApiError> {
    let value = match payload.get(name) {
        Some(Value::String(s)) => s.trim().replace(',', "."),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    let (whole, fraction) = value.split_once('.').map_or((value.as_str(), None), |(w, f)| (w, Some(f)));
    let digits = |s: &str, max: usize| !s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole, 12) || !fraction.is_none_or(|f| digits(f, 2)) {
        return Err(invalid("Ungültiger Betrag"));
    }
    if calc::cents(&value).is_none_or(|c| c <= 0) {
        return Err(invalid("Der Betrag muss größer als 0 sein"));
    }
    Ok(value)
}

fn day(value: &str, label: &str) -> Result<NaiveDate, ApiError> {
    calc::date(value).ok_or_else(|| invalid(format!("{label}: ungültiges Datum")))
}

fn day_field(payload: &Value, name: &str, label: &str) -> Result<NaiveDate, ApiError> {
    day(payload.get(name).and_then(Value::as_str).unwrap_or_default(), label)
}

fn one_of<'a>(payload: &Value, name: &str, allowed: &[&'a str], label: &str) -> Result<&'a str, ApiError> {
    let value = payload.get(name).and_then(Value::as_str).unwrap_or_default();
    allowed.iter().find(|a| **a == value).copied().ok_or_else(|| invalid(format!("{label} ist ungültig")))
}

/// Fehlt, `null` oder leer: keine Auswahl.
fn chosen(payload: &Value, name: &str) -> Result<Option<Uuid>, ApiError> {
    match payload.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.is_empty() => Ok(None),
        Some(value) => value.as_str().and_then(|t| Uuid::parse_str(t).ok()).map(Some).ok_or_else(|| invalid("Auswahl ist ungültig")),
    }
}

fn currency(value: &str) -> Result<String, ApiError> {
    if value.len() == 3 && value.bytes().all(|b| b.is_ascii_uppercase()) {
        Ok(value.to_owned())
    } else {
        Err(invalid("Währung ist ungültig"))
    }
}

/// Satz und Zeitraum oder beides leer.
fn interest(rate: Option<&Value>, period: Option<&str>) -> Result<Option<(String, String)>, ApiError> {
    let rate = match rate {
        Some(Value::String(s)) => s.trim().replace(',', "."),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    if rate.is_empty() {
        return Ok(None);
    }
    let units = rate.split_once('.').is_none_or(|(_, f)| f.len() <= 4).then(|| calc::rate_units(&rate)).flatten();
    if units.is_none_or(|u| u <= 0 || u > 1_000_000) {
        return Err(invalid("Zinssatz: größer als 0 und höchstens 100, bis zu vier Nachkommastellen"));
    }
    let period = period.filter(|p| Period::parse(p).is_some()).ok_or_else(|| invalid("Zinsen brauchen einen Zeitraum"))?;
    Ok(Some((rate, period.to_owned())))
}

/* ---------- Konten ---------- */

/// Konten samt Stand bis heute, Kategorien und Zinsangaben in einer Abfrage.
async fn account_list(state: &AppState, user: Uuid, only: Option<&[Uuid]>) -> Result<Vec<Value>, ApiError> {
    let today = today(&state.pool, &state.config.tz).await?;
    let sql = format!(
        "SELECT coalesce(jsonb_agg(x.data ORDER BY x.archived, x.shared, lower(x.name), x.name), '[]')::text FROM ( \
           SELECT b.archived, b.type <> 'solo' AS shared, b.name, jsonb_build_object( \
             'id', b.id, 'name', b.name, 'type', b.type, 'team_id', b.team_id, 'team_name', t.name, 'currency', b.currency, \
             'archived', b.archived, 'level', ({LEVEL}), 'interest_rate', b.interest_rate::text, \
             'interest_period', b.interest_period, 'interest_since', b.interest_since, \
             'income', s.income::text, 'expenses', s.expenses::text, 'balance', (s.income - s.expenses)::text, \
             'interest_total', s.interest::text, 'interest_last_on', s.interest_last, \
             'categories', coalesce((SELECT jsonb_agg(jsonb_build_object('id', c.id, 'name', c.name, 'color', c.color) ORDER BY c.name) \
                 FROM categories c WHERE c.budget_id = b.id), '[]')) AS data \
           FROM budgets b LEFT JOIN teams t ON t.id = b.team_id \
           CROSS JOIN LATERAL (SELECT \
               coalesce(sum(amount) FILTER (WHERE type = 'income'), 0.00) AS income, \
               coalesce(sum(amount) FILTER (WHERE type = 'expense'), 0.00) AS expenses, \
               coalesce(sum(amount) FILTER (WHERE source = 'interest'), 0.00) AS interest, \
               max(booked_at) FILTER (WHERE source = 'interest') AS interest_last \
             FROM transactions WHERE budget_id = b.id AND booked_at <= $2::date) s \
           WHERE b.id IN {VISIBLE} AND ($3::uuid[] IS NULL OR b.id = ANY($3))) x"
    );
    let text: String = sqlx::query_scalar(AssertSqlSafe(sql))
        .bind(user)
        .bind(today.to_string())
        .bind(only)
        .fetch_one(&state.pool)
        .await?;
    let Value::Array(mut list) = parse(&text)? else { return Ok(Vec::new()) };
    for item in &mut list {
        let next = item["interest_period"].as_str().and_then(Period::parse).zip(item["interest_since"].as_str().and_then(calc::date));
        item["interest_next_on"] = json!(next.map(|(period, since)| calc::next_credit(today, since, period).to_string()));
    }
    Ok(list)
}

async fn accounts(State(state): State<AppState>, who: Who) -> Answer {
    who.need("budget:read")?;
    Ok(Json(Value::Array(account_list(&state, who.user, None).await?)))
}

const DEFAULT_CATEGORIES: [(&str, &str); 8] = [
    ("Wohnen", "#6366f1"),
    ("Lebensmittel", "#10b981"),
    ("Mobilität", "#0ea5e9"),
    ("Freizeit", "#f59e0b"),
    ("Versicherung", "#8b5cf6"),
    ("Gesundheit", "#ef4444"),
    ("Einkommen", "#14b8a6"),
    ("Sonstiges", "#64748b"),
];

/// Sperrt die Person, damit zwei gleichzeitige Anfragen das Kontolimit nicht gemeinsam überschreiten.
async fn lock_user(db: &mut PgConnection, user: Uuid) -> sqlx::Result<()> {
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR NO KEY UPDATE").bind(user).execute(db).await?;
    Ok(())
}

async fn create_account(State(state): State<AppState>, who: Who, payload: Body) -> Answer {
    who.need("budget:create")?;
    let payload = body(payload)?;
    let name = text(&payload, "name", "Name", 100)?;
    let kind = one_of(&payload, "type", &["solo", "shared"], "Typ")?;
    let interest = interest(payload.get("interest_rate"), payload.get("interest_period").and_then(Value::as_str))?;
    let mut tx = state.pool.begin().await?;
    let team = if kind == "shared" {
        let team = chosen(&payload, "team_id")?.ok_or_else(|| invalid("Organisation erforderlich"))?;
        let level: i32 = sqlx::query_scalar("SELECT team_level($1, $2, 'budget')::int").bind(team).bind(who.user).fetch_one(&mut *tx).await?;
        if level < WRITE {
            return Err(forbidden("Für Konten dieser Organisation fehlt dir das Recht „Lesen & Schreiben“"));
        }
        Some(team)
    } else {
        lock_user(&mut tx, who.user).await?;
        // Grenze aus Benutzer oder Rollen; eine Rolle ohne Grenze hebt die der anderen auf
        let full: Option<i32> = sqlx::query_scalar(
            "SELECT l.max FROM (SELECT coalesce(u.max_budgets, (SELECT CASE WHEN bool_or(r.max_budgets IS NULL) THEN NULL \
               ELSE max(r.max_budgets) END FROM roles r WHERE r.id IN (SELECT role_id FROM user_roles WHERE user_id = u.id \
               UNION SELECT gr.role_id FROM group_roles gr JOIN group_members gm ON gm.group_id = gr.group_id \
               WHERE gm.user_id = u.id))) AS max FROM users u WHERE u.id = $1) l \
             WHERE l.max > 0 AND (SELECT count(*) FROM budgets WHERE owner_user_id = $1 AND NOT archived) >= l.max",
        )
        .bind(who.user)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(max) = full {
            return Err(invalid(format!("Kontolimit erreicht ({max})")));
        }
        None
    };
    let own_currency: String = sqlx::query_scalar("SELECT currency FROM users WHERE id = $1").bind(who.user).fetch_one(&mut *tx).await?;
    let currency = match payload.get("currency").and_then(Value::as_str) {
        Some(value) => currency(value)?,
        None => own_currency,
    };
    let (rate, period) = interest.unzip();
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO budgets (name, type, owner_user_id, team_id, currency, interest_rate, interest_period, interest_since) \
         VALUES ($1, $2, $3, $4, $5, $6::numeric, $7, CASE WHEN $7 IS NOT NULL THEN (now() AT TIME ZONE $8)::date END) \
         RETURNING id",
    )
    .bind(name)
    .bind(kind)
    .bind(team.is_none().then_some(who.user))
    .bind(team)
    .bind(currency)
    .bind(rate)
    .bind(period)
    .bind(&state.config.tz)
    .fetch_one(&mut *tx)
    .await?;
    for (name, color) in DEFAULT_CATEGORIES {
        sqlx::query("INSERT INTO categories (budget_id, name, color) VALUES ($1, $2, $3)")
            .bind(id)
            .bind(name)
            .bind(color)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    audit(&state, &who, "budget.created", "budget", id, None).await;
    id_answer(id)
}

async fn update_account(State(state): State<AppState>, who: Who, Path(id): Path<String>, payload: Body) -> Answer {
    who.need("budget:update")?;
    let payload = body(payload)?;
    let mut tx = state.pool.begin().await?;
    // Auch archivierte Konten, sonst ließen sie sich nie wiederherstellen
    let found = account(&mut tx, who.user, id_of(&id)?, WRITE).await?;
    let name = payload.get("name").map(|_| text(&payload, "name", "Name", 100)).transpose()?;
    let currency = payload.get("currency").and_then(Value::as_str).map(currency).transpose()?;
    let archived = payload.get("archived").and_then(Value::as_bool);
    sqlx::query(
        "UPDATE budgets SET name = coalesce($2, name), currency = coalesce($3, currency), \
         archived = coalesce($4, archived), updated_at = now() WHERE id = $1",
    )
    .bind(found.id)
    .bind(name)
    .bind(currency)
    .bind(archived)
    .execute(&mut *tx)
    .await?;
    let mut changed = None;
    if payload.get("interest_rate").is_some() || payload.get("interest_period").is_some() {
        let (old_rate, old_period): (Option<String>, Option<String>) =
            sqlx::query_as("SELECT interest_rate::text, interest_period FROM budgets WHERE id = $1").bind(found.id).fetch_one(&mut *tx).await?;
        let old_rate_value = old_rate.map(Value::String);
        let rate = payload.get("interest_rate").or(old_rate_value.as_ref());
        let period = match payload.get("interest_period") {
            Some(value) => value.as_str(),
            None => old_period.as_deref(),
        };
        let new = interest(rate, period)?;
        let (rate, period) = new.clone().unzip();
        // Ein neuer Satz gilt für alles noch nicht Gutgeschriebene, der erste Tag mit Zinsen bleibt
        let differs: bool = sqlx::query_scalar(
            "SELECT interest_rate IS DISTINCT FROM $2::numeric OR interest_period IS DISTINCT FROM $3 FROM budgets WHERE id = $1",
        )
        .bind(found.id)
        .bind(&rate)
        .bind(&period)
        .fetch_one(&mut *tx)
        .await?;
        if differs {
            sqlx::query(
                "UPDATE budgets SET interest_rate = $2::numeric, interest_period = $3, interest_since = \
                 CASE WHEN $3 IS NULL THEN NULL ELSE coalesce(interest_since, (now() AT TIME ZONE $4)::date) END WHERE id = $1",
            )
            .bind(found.id)
            .bind(&rate)
            .bind(&period)
            .bind(&state.config.tz)
            .execute(&mut *tx)
            .await?;
            changed = Some(json!({ "rate": rate, "period": period }));
        }
    }
    tx.commit().await?;
    if let Some(details) = changed {
        audit(&state, &who, "budget.interest_changed", "budget", found.id, Some(details)).await;
    }
    ok()
}

/// Macht Konten löschbar: Objektkosten lösen, Teilungen beenden. Liefert die Dateien der Belege, die mit den
/// Buchungen verschwinden; erst nach dem Speichern löschen.
pub async fn release_accounts(db: &mut PgConnection, ids: &[Uuid]) -> sqlx::Result<Vec<String>> {
    for table in ["properties", "vehicles", "keys"] {
        sqlx::query(AssertSqlSafe(format!(
            "UPDATE {table} SET cost_amount = NULL, cost_interval = NULL, cost_category_id = NULL, cost_recurring_id = NULL \
             WHERE cost_budget_id = ANY($1)"
        )))
        .bind(ids)
        .execute(&mut *db)
        .await?;
    }
    sqlx::query(
        "UPDATE recurring_rules SET recipient_status = 'revoked', recipient_budget_id = NULL WHERE recipient_budget_id = ANY($1)",
    )
    .bind(ids)
    .execute(&mut *db)
    .await?;
    sqlx::query_scalar(
        "SELECT a.storage_key FROM attachments a JOIN transactions t ON t.id = a.transaction_id WHERE t.budget_id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(db)
    .await
}

async fn delete_account(State(state): State<AppState>, who: Who, Path(id): Path<String>) -> Answer {
    who.need("budget:delete")?;
    let mut tx = state.pool.begin().await?;
    let found = account(&mut tx, who.user, id_of(&id)?, MANAGE).await?;
    let files = release_accounts(&mut tx, &[found.id]).await?;
    let name: String = sqlx::query_scalar("DELETE FROM budgets WHERE id = $1 RETURNING name").bind(found.id).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    remove_files(&files).await;
    audit(&state, &who, "budget.deleted", "budget", found.id, Some(json!({ "name": name }))).await;
    ok()
}

/* ---------- Kategorien ---------- */

fn color(payload: &Value) -> Result<Option<String>, ApiError> {
    match payload.get("color").and_then(Value::as_str).filter(|c| !c.is_empty()) {
        None => Ok(None),
        Some(c) if c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit()) => Ok(Some(c.to_owned())),
        Some(_) => Err(invalid("Farbe ist ungültig")),
    }
}

fn category_taken(err: sqlx::Error) -> ApiError {
    if err.as_database_error().is_some_and(|e| e.is_unique_violation()) { invalid("Kategorie existiert bereits") } else { err.into() }
}

async fn create_category(State(state): State<AppState>, who: Who, Path(id): Path<String>, payload: Body) -> Answer {
    who.need("budget:update")?;
    let payload = body(payload)?;
    let mut tx = state.pool.begin().await?;
    let found = writable(&mut tx, who.user, id_of(&id)?).await?;
    let new: Uuid = sqlx::query_scalar("INSERT INTO categories (budget_id, name, color) VALUES ($1, $2, $3) RETURNING id")
        .bind(found.id)
        .bind(text(&payload, "name", "Name", 60)?)
        .bind(color(&payload)?)
        .fetch_one(&mut *tx)
        .await
        .map_err(category_taken)?;
    tx.commit().await?;
    id_answer(new)
}

async fn category_account(db: &mut PgConnection, category: Uuid) -> Result<Uuid, ApiError> {
    sqlx::query_scalar("SELECT budget_id FROM categories WHERE id = $1").bind(category).fetch_optional(db).await?.ok_or_else(not_found)
}

async fn update_category(State(state): State<AppState>, who: Who, Path(id): Path<String>, payload: Body) -> Answer {
    who.need("budget:update")?;
    let payload = body(payload)?;
    let id = id_of(&id)?;
    let mut tx = state.pool.begin().await?;
    let budget = category_account(&mut tx, id).await?;
    writable(&mut tx, who.user, budget).await?;
    let name = payload.get("name").map(|_| text(&payload, "name", "Name", 60)).transpose()?;
    sqlx::query("UPDATE categories SET name = coalesce($2, name), color = coalesce($3, color) WHERE id = $1")
        .bind(id)
        .bind(name)
        .bind(color(&payload)?)
        .execute(&mut *tx)
        .await
        .map_err(category_taken)?;
    tx.commit().await?;
    ok()
}

async fn delete_category(State(state): State<AppState>, who: Who, Path(id): Path<String>) -> Answer {
    who.need("budget:update")?;
    let id = id_of(&id)?;
    let mut tx = state.pool.begin().await?;
    let budget = category_account(&mut tx, id).await?;
    writable(&mut tx, who.user, budget).await?;
    sqlx::query("DELETE FROM categories WHERE id = $1").bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    ok()
}

/* ---------- Buchungen ---------- */

struct Filter {
    budget: Option<Uuid>,
    scope: Option<String>,
    kind: Option<String>,
    category: Option<Uuid>,
    from: Option<String>,
    to: Option<String>,
    search: Option<String>,
}

/// `$1` Person, `$2`–`$8` Filter; Liste, Summen und Export benutzen dieselbe Bedingung.
fn filtered() -> String {
    format!(
        "FROM transactions t JOIN budgets b ON b.id = t.budget_id \
         LEFT JOIN categories c ON c.id = t.category_id LEFT JOIN users u ON u.id = t.created_by \
         WHERE t.budget_id IN {VISIBLE} AND ($2::uuid IS NULL OR t.budget_id = $2) AND ($3::text IS NULL OR b.type = $3) \
         AND ($4::text IS NULL OR t.type = $4) AND ($5::uuid IS NULL OR t.category_id = $5) \
         AND ($6::text IS NULL OR t.booked_at >= $6::date) AND ($7::text IS NULL OR t.booked_at <= $7::date) \
         AND ($8::text IS NULL OR t.title ILIKE $8 OR t.note ILIKE $8 OR EXISTS (SELECT 1 FROM unnest(t.tags) g WHERE g ILIKE $8))"
    )
}

impl Filter {
    fn read(query: &HashMap<String, String>) -> Result<Self, ApiError> {
        let value = |name: &str| query.get(name).map(|v| v.trim()).filter(|v| !v.is_empty());
        let id = |name: &str| value(name).map(|v| Uuid::parse_str(v).map_err(|_| invalid("Auswahl ist ungültig"))).transpose();
        let date = |name: &str| value(name).map(|v| day(v, "Zeitraum").map(|d| d.to_string())).transpose();
        let pick = |name: &str, allowed: &[&str]| match value(name) {
            None | Some("all") => Ok(None),
            Some(v) if allowed.contains(&v) => Ok(Some(v.to_owned())),
            Some(_) => Err(invalid("Filter ist ungültig")),
        };
        let search = value("q").map(|q| {
            let escaped: String = q.chars().take(100).flat_map(|c| matches!(c, '%' | '_' | '\\').then_some('\\').into_iter().chain([c])).collect();
            format!("%{escaped}%")
        });
        Ok(Self {
            budget: id("budget_id")?,
            scope: pick("scope", &["solo", "shared"])?,
            kind: pick("type", &["income", "expense", "deposit"])?,
            category: id("category_id")?,
            from: date("from")?,
            to: date("to")?,
            search,
        })
    }
}

macro_rules! bind_filter {
    ($query:expr, $user:expr, $f:expr) => {
        $query.bind($user).bind($f.budget).bind(&$f.scope).bind(&$f.kind).bind($f.category).bind(&$f.from).bind(&$f.to).bind(&$f.search)
    };
}

async fn transactions(State(state): State<AppState>, who: Who, Query(query): Params) -> Answer {
    who.need("transaction:read")?;
    let filter = Filter::read(&query)?;
    let number = |name: &str, default: i64, max: i64| query.get(name).and_then(|v| v.parse().ok()).unwrap_or(default).clamp(0, max);
    let (limit, offset) = (number("limit", 50, 500), number("offset", 0, 1_000_000_000));
    let from = filtered();
    let items_sql = format!(
        "SELECT coalesce(jsonb_agg(x.data), '[]')::text FROM (SELECT jsonb_build_object( \
           'id', t.id, 'budget_id', t.budget_id, 'budget_name', b.name, 'budget_type', b.type, 'currency', b.currency, \
           'category_id', t.category_id, 'category_name', c.name, 'type', t.type, 'income_kind', t.income_kind, \
           'amount', t.amount::text, 'booked_at', t.booked_at, 'title', t.title, 'note', t.note, 'tags', t.tags, \
           'source', t.source, 'created_by_name', u.name, 'level', ({LEVEL}), 'archived', b.archived, \
           'attachments', (SELECT count(*) FROM attachments a WHERE a.transaction_id = t.id)) AS data \
         {from} ORDER BY t.booked_at DESC, t.created_at DESC, t.id LIMIT $9 OFFSET $10) x"
    );
    let items: String =
        bind_filter!(sqlx::query_scalar(AssertSqlSafe(items_sql)), who.user, filter).bind(limit).bind(offset).fetch_one(&state.pool).await?;
    // Summen je Währung, umgerechnet wird nichts
    let totals_sql = format!(
        "SELECT coalesce(jsonb_agg(x ORDER BY x.currency), '[]')::text FROM (SELECT b.currency, count(*) AS count, \
           coalesce(sum(t.amount) FILTER (WHERE t.type = 'income'), 0.00)::text AS income, \
           coalesce(sum(t.amount) FILTER (WHERE t.type = 'expense'), 0.00)::text AS expense {from} GROUP BY b.currency) x"
    );
    let totals: String = bind_filter!(sqlx::query_scalar(AssertSqlSafe(totals_sql)), who.user, filter).fetch_one(&state.pool).await?;
    let totals = parse(&totals)?;
    let count: i64 = totals.as_array().into_iter().flatten().filter_map(|t| t["count"].as_i64()).sum();
    Ok(Json(json!({ "items": parse(&items)?, "total": count, "totals": totals })))
}

async fn export(State(state): State<AppState>, who: Who, Query(query): Params) -> Result<Response, ApiError> {
    who.need("transaction:export")?;
    let filter = Filter::read(&query)?;
    let sql = format!(
        "SELECT ARRAY[t.booked_at::text, b.name, coalesce(c.name, ''), t.type, t.income_kind, t.amount::text, b.currency, \
           t.title, t.note, array_to_string(t.tags, ',')] {} ORDER BY t.booked_at DESC, t.created_at DESC LIMIT 50000",
        filtered()
    );
    let rows: Vec<Vec<String>> = bind_filter!(sqlx::query_scalar(AssertSqlSafe(sql)), who.user, filter).fetch_all(&state.pool).await?;
    let mut out = String::from("\u{feff}booked_at;budget;category;type;income_kind;amount;currency;title;note;tags\r\n");
    let count = rows.len();
    for row in rows {
        out.push_str(&row.iter().map(|c| csv_cell(c)).collect::<Vec<_>>().join(";"));
        out.push_str("\r\n");
    }
    audit_as(&state.pool, who.user, who.ip, "transactions.exported", "transaction", None, Some(json!({ "rows": count }))).await;
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
            (header::CONTENT_DISPOSITION, "attachment; filename=\"transaktionen.csv\""),
        ],
        out,
    )
        .into_response())
}

struct Booking {
    category: Option<Uuid>,
    kind: String,
    amount: String,
    date: String,
    title: String,
    note: String,
    tags: Vec<String>,
    salary: bool,
}

impl Booking {
    fn read(payload: &Value) -> Result<Self, ApiError> {
        let tags = match payload.get("tags") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(list)) if list.len() <= 10 => list
                .iter()
                .map(|t| t.as_str().map(str::trim).filter(|t| !t.is_empty() && t.chars().count() <= 30).map(str::to_owned))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| invalid("Schlagwörter: je 1 bis 30 Zeichen"))?,
            Some(_) => return Err(invalid("Höchstens 10 Schlagwörter")),
        };
        Ok(Self {
            category: chosen(payload, "category_id")?,
            kind: payload.get("type").and_then(Value::as_str).unwrap_or_default().to_owned(),
            amount: amount(payload, "amount")?,
            date: day_field(payload, "booked_at", "Datum")?.to_string(),
            title: optional_text(payload, "title", "Text", 200)?,
            note: optional_text(payload, "note", "Notiz", 2000)?,
            tags,
            salary: payload.get("income_kind").and_then(Value::as_str) == Some("salary"),
        })
    }

    fn income_kind(&self) -> &'static str {
        if self.salary && self.kind == "income" { "salary" } else { "other" }
    }
}

async fn check_category(db: &mut PgConnection, category: Option<Uuid>, budget: Uuid) -> Result<(), ApiError> {
    let Some(category) = category else { return Ok(()) };
    let fits: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM categories WHERE id = $1 AND budget_id = $2)")
        .bind(category)
        .bind(budget)
        .fetch_one(db)
        .await?;
    if fits { Ok(()) } else { Err(invalid("Kategorie gehört nicht zum Konto")) }
}

async fn create_transaction(State(state): State<AppState>, who: Who, payload: Body) -> Answer {
    who.need("transaction:create")?;
    let payload = body(payload)?;
    let budget = chosen(&payload, "budget_id")?.ok_or_else(|| invalid("Konto erforderlich"))?;
    let new = Booking::read(&payload)?;
    one_of(&payload, "type", &["income", "expense"], "Art")?;
    let mut tx = state.pool.begin().await?;
    writable(&mut tx, who.user, budget).await?;
    check_category(&mut tx, new.category, budget).await?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO transactions (budget_id, category_id, created_by, type, amount, booked_at, title, note, tags, income_kind) \
         VALUES ($1, $2, $3, $4, $5::numeric, $6::date, $7, $8, $9, $10) RETURNING id",
    )
    .bind(budget)
    .bind(new.category)
    .bind(who.user)
    .bind(&new.kind)
    .bind(&new.amount)
    .bind(&new.date)
    .bind(&new.title)
    .bind(&new.note)
    .bind(&new.tags)
    .bind(new.income_kind())
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    audit(&state, &who, "transaction.created", "transaction", id, None).await;
    id_answer(id)
}

/// Konto und Herkunft einer Buchung; wer das Konto nicht lesen darf, erfährt nichts.
async fn booking_of(db: &mut PgConnection, id: Uuid) -> Result<(Uuid, String), ApiError> {
    sqlx::query_as("SELECT budget_id, source FROM transactions WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or_else(not_found)
}

/// Nur die mitgeschickten Felder ändern sich.
async fn update_transaction(State(state): State<AppState>, who: Who, Path(id): Path<String>, payload: Body) -> Answer {
    who.need("transaction:update")?;
    let payload = body(payload)?;
    let id = id_of(&id)?;
    let mut tx = state.pool.begin().await?;
    let (budget, source) = booking_of(&mut tx, id).await?;
    writable(&mut tx, who.user, budget).await?;
    match source.as_str() {
        "payroll" => return Err(invalid("Automatische Gehaltsbuchungen können nicht geändert werden")),
        "interest" => return Err(invalid("Zinsgutschriften lassen sich nicht ändern, nur löschen")),
        "transfer" => return Err(invalid("Umbuchungen aus dem großen Board lassen sich nicht ändern")),
        _ => {}
    }
    let old: String = sqlx::query_scalar(
        "SELECT jsonb_build_object('category_id', category_id, 'type', type, 'amount', amount::text, 'booked_at', booked_at, \
           'title', title, 'note', note, 'tags', tags, 'income_kind', income_kind)::text FROM transactions WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    let mut merged = parse(&old)?;
    let previous_kind = merged["type"].as_str().unwrap_or_default().to_owned();
    for (key, value) in payload.as_object().into_iter().flatten() {
        if let Some(slot) = merged.get_mut(key) {
            *slot = value.clone();
        }
    }
    let new = Booking::read(&merged)?;
    // Eine Einzahlung aus dem großen Board bleibt eine, neu entsteht keine
    if new.kind != previous_kind {
        one_of(&merged, "type", &["income", "expense"], "Art")?;
    }
    check_category(&mut tx, new.category, budget).await?;
    sqlx::query(
        "UPDATE transactions SET category_id = $2, type = $3, amount = $4::numeric, booked_at = $5::date, title = $6, \
         note = $7, tags = $8, income_kind = $9 WHERE id = $1",
    )
    .bind(id)
    .bind(new.category)
    .bind(&new.kind)
    .bind(&new.amount)
    .bind(&new.date)
    .bind(&new.title)
    .bind(&new.note)
    .bind(&new.tags)
    .bind(new.income_kind())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    ok()
}

async fn delete_transaction(State(state): State<AppState>, who: Who, Path(id): Path<String>) -> Answer {
    who.need("transaction:delete")?;
    let id = id_of(&id)?;
    let mut tx = state.pool.begin().await?;
    let (budget, source) = booking_of(&mut tx, id).await?;
    writable(&mut tx, who.user, budget).await?;
    match source.as_str() {
        "payroll" => return Err(invalid("Automatische Gehaltsbuchungen können nicht gelöscht werden")),
        "transfer" => return Err(invalid("Umbuchungen aus dem großen Board lassen sich nicht löschen")),
        _ => {}
    }
    let files: Vec<String> =
        sqlx::query_scalar("SELECT storage_key FROM attachments WHERE transaction_id = $1").bind(id).fetch_all(&mut *tx).await?;
    sqlx::query("DELETE FROM transactions WHERE id = $1").bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    remove_files(&files).await;
    audit(&state, &who, "transaction.deleted", "transaction", id, None).await;
    ok()
}

/* ---------- Belege ---------- */

fn upload_dir() -> PathBuf {
    std::env::var("UPLOAD_DIR").unwrap_or_else(|_| "data/uploads".into()).into()
}

/// Nur der Dateiname zählt, nie ein Pfad.
fn file_path(key: &str) -> Option<PathBuf> {
    (!key.is_empty() && !key.contains(['/', '\\']) && key != "." && key != "..").then(|| upload_dir().join(key))
}

pub async fn remove_files(keys: &[String]) {
    for path in keys.iter().filter_map(|k| file_path(k)) {
        if let Err(err) = tokio::fs::remove_file(&path).await
            && err.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("Datei {} nicht gelöscht: {err}", path.display());
        }
    }
}

/// Typ aus dem Inhalt; der Browser darf nichts anderes behaupten.
fn sniff(content: &[u8]) -> Option<&'static str> {
    [("application/pdf", &b"%PDF"[..]), ("image/png", &[0x89, 0x50, 0x4e, 0x47]), ("image/jpeg", &[0xff, 0xd8, 0xff])]
        .into_iter()
        .find_map(|(mime, magic)| content.starts_with(magic).then_some(mime))
}

async fn attachments(State(state): State<AppState>, who: Who, Path(id): Path<String>) -> Answer {
    who.need("transaction:read")?;
    let id = id_of(&id)?;
    let mut tx = state.pool.begin().await?;
    let budget: Uuid =
        sqlx::query_scalar("SELECT budget_id FROM transactions WHERE id = $1").bind(id).fetch_optional(&mut *tx).await?.ok_or_else(not_found)?;
    account(&mut tx, who.user, budget, READ).await?;
    let list: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(jsonb_build_object('id', id, 'name', original_name, 'mime', mime, 'size', size) \
         ORDER BY original_name), '[]')::text FROM attachments WHERE transaction_id = $1",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    parse(&list).map(Json)
}

/// Die Datei ist der Körper der Anfrage, der Name steht in `?name=`.
async fn upload(State(state): State<AppState>, who: Who, Path(id): Path<String>, Query(query): Params, content: Bytes) -> Answer {
    who.need("transaction:update")?;
    let id = id_of(&id)?;
    let mime = sniff(&content).ok_or_else(|| invalid("Nur PDF, PNG und JPEG erlaubt"))?;
    let name: String = query
        .get("name")
        .map_or("datei", String::as_str)
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_alphanumeric() || "._- ".contains(c) { c } else { '_' })
        .take(120)
        .collect();
    let mut tx = state.pool.begin().await?;
    let (budget, _) = booking_of(&mut tx, id).await?;
    writable(&mut tx, who.user, budget).await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM attachments WHERE transaction_id = $1").bind(id).fetch_one(&mut *tx).await?;
    if count >= 10 {
        return Err(invalid("Höchstens 10 Belege je Buchung"));
    }
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|e| anyhow::anyhow!("Zufall nicht verfügbar: {e}"))?;
    let key = uuid::Builder::from_random_bytes(random).into_uuid().to_string();
    let hash: String = Sha256::digest(&content).iter().map(|b| format!("{b:02x}")).collect();
    let path = upload_dir().join(&key);
    tokio::fs::create_dir_all(upload_dir()).await.map_err(anyhow::Error::from)?;
    let stored = async {
        tokio::fs::write(&path, &content).await?;
        let new: Uuid = sqlx::query_scalar(
            "INSERT INTO attachments (transaction_id, storage_key, original_name, mime, size, sha256) \
             VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
        )
        .bind(id)
        .bind(&key)
        .bind(&name)
        .bind(mime)
        .bind(content.len() as i32)
        .bind(&hash)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        anyhow::Ok(new)
    }
    .await;
    if stored.is_err() {
        remove_files(std::slice::from_ref(&key)).await;
    }
    id_answer(stored?)
}

/// Beleg samt Konto der Buchung.
async fn attachment(db: &mut PgConnection, id: Uuid) -> Result<(Uuid, String, String, String), ApiError> {
    sqlx::query_as(
        "SELECT t.budget_id, a.storage_key, a.original_name, a.mime FROM attachments a \
         JOIN transactions t ON t.id = a.transaction_id WHERE a.id = $1",
    )
    .bind(id)
    .fetch_optional(db)
    .await?
    .ok_or_else(not_found)
}

async fn download(State(state): State<AppState>, who: Who, Path(id): Path<String>) -> Result<Response, ApiError> {
    who.need("transaction:read")?;
    let mut tx = state.pool.begin().await?;
    let (budget, key, name, mime) = attachment(&mut tx, id_of(&id)?).await?;
    account(&mut tx, who.user, budget, READ).await?;
    drop(tx);
    let content = tokio::fs::read(file_path(&key).ok_or_else(not_found)?).await.map_err(|_| not_found())?;
    let encoded: String = name
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"._-".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") })
        .collect();
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, mime.parse().map_err(|_| not_found())?);
    headers.insert(header::CONTENT_DISPOSITION, format!("attachment; filename*=UTF-8''{encoded}").parse().map_err(|_| not_found())?);
    Ok((headers, content).into_response())
}

async fn delete_attachment(State(state): State<AppState>, who: Who, Path(id): Path<String>) -> Answer {
    who.need("transaction:update")?;
    let id = id_of(&id)?;
    let mut tx = state.pool.begin().await?;
    let (budget, key, ..) = attachment(&mut tx, id).await?;
    writable(&mut tx, who.user, budget).await?;
    sqlx::query("DELETE FROM attachments WHERE id = $1").bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    remove_files(&[key]).await;
    ok()
}

/* ---------- Daueraufträge ---------- */

async fn recurring(State(state): State<AppState>, who: Who) -> Answer {
    who.need("recurring:read")?;
    let sql = format!(
        "SELECT coalesce(jsonb_agg(x.data ORDER BY x.active DESC, x.next_run, x.name), '[]')::text FROM ( \
           SELECT r.active, r.next_run, r.name, jsonb_build_object( \
             'id', r.id, 'name', r.name, 'budget_id', r.budget_id, 'budget_name', b.name, 'currency', b.currency, \
             'category_id', r.category_id, 'category_name', c.name, 'type', r.type, 'income_kind', r.income_kind, \
             'amount', r.amount::text, 'frequency', r.frequency, 'interval', r.\"interval\", 'start_date', r.start_date, \
             'end_date', r.end_date, 'next_run', r.next_run, 'active', r.active, 'source', r.source, \
             'level', ({LEVEL}), 'archived', b.archived, 'creator_name', creator.name, 'mine', r.created_by = $1, \
             'recipient_name', recipient.name, 'recipient_status', r.recipient_status, \
             'is_recipient', coalesce(r.recipient_user_id = $1, false)) AS data \
           FROM recurring_rules r JOIN budgets b ON b.id = r.budget_id LEFT JOIN categories c ON c.id = r.category_id \
           LEFT JOIN users creator ON creator.id = r.created_by LEFT JOIN users recipient ON recipient.id = r.recipient_user_id \
           WHERE r.budget_id IN {VISIBLE} \
             OR (r.recipient_user_id = $1 AND r.recipient_status IN ('pending', 'accepted'))) x"
    );
    json_of(&state.pool, sql, who.user).await
}

/// Wer mit mir in einer Organisation ist. Nur Namen, keine E-Mail-Adressen.
async fn share_candidates(State(state): State<AppState>, who: Who) -> Answer {
    who.need("recurring:create")?;
    let sql = "SELECT coalesce(jsonb_agg(jsonb_build_object('id', u.id, 'name', u.name) ORDER BY u.name), '[]')::text FROM users u \
               WHERE u.id <> $1 AND u.status = 'active' AND u.deleted_at IS NULL AND EXISTS (SELECT 1 FROM team_members mine \
                 JOIN team_members peer ON peer.team_id = mine.team_id WHERE mine.user_id = $1 AND peer.user_id = u.id)";
    json_of(&state.pool, sql.into(), who.user).await
}

struct Rule {
    name: String,
    category: Option<Uuid>,
    kind: &'static str,
    amount: String,
    frequency: &'static str,
    interval: i32,
    start: NaiveDate,
    end: Option<NaiveDate>,
    active: bool,
    income_kind: &'static str,
}

impl Rule {
    fn read(payload: &Value) -> Result<Self, ApiError> {
        let kind = one_of(payload, "type", &["income", "expense"], "Art")?;
        let interval = payload.get("interval").and_then(Value::as_i64).unwrap_or(1);
        if !(1..=3650).contains(&interval) {
            return Err(invalid("Abstand: 1 bis 3650"));
        }
        let start = day_field(payload, "start_date", "Beginn")?;
        let end = match payload.get("end_date") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if s.is_empty() => None,
            Some(value) => Some(day(value.as_str().unwrap_or_default(), "Ende")?),
        };
        if end.is_some_and(|e| e < start) {
            return Err(invalid("Das Ende liegt vor dem Beginn"));
        }
        Ok(Self {
            name: text(payload, "name", "Name", 100)?,
            category: chosen(payload, "category_id")?,
            kind,
            amount: amount(payload, "amount")?,
            frequency: one_of(payload, "frequency", &["daily", "weekly", "monthly", "yearly", "custom"], "Rhythmus")?,
            interval: interval as i32,
            start,
            end,
            active: payload.get("active").and_then(Value::as_bool).unwrap_or(true),
            income_kind: if kind == "income" && payload.get("income_kind").and_then(Value::as_str) == Some("salary") { "salary" } else { "other" },
        })
    }
}

/// Weiter zurück bucht Lite beim Anlegen nichts nach.
async fn not_too_old(state: &AppState, start: NaiveDate) -> Result<(), ApiError> {
    let today = today(&state.pool, &state.config.tz).await?;
    if (today - start).num_days() > 3660 { Err(invalid("Der Beginn liegt mehr als 10 Jahre zurück")) } else { Ok(()) }
}

async fn create_recurring(State(state): State<AppState>, who: Who, payload: Body) -> Answer {
    who.need("recurring:create")?;
    let payload = body(payload)?;
    let budget = chosen(&payload, "budget_id")?.ok_or_else(|| invalid("Konto erforderlich"))?;
    let recipient = chosen(&payload, "recipient_user_id")?;
    let rule = Rule::read(&payload)?;
    not_too_old(&state, rule.start).await?;
    let mut tx = state.pool.begin().await?;
    let found = writable(&mut tx, who.user, budget).await?;
    check_category(&mut tx, rule.category, budget).await?;
    if let Some(recipient) = recipient {
        if !found.solo || found.owner != Some(who.user) {
            return Err(invalid("Geteilte Daueraufträge brauchen dein persönliches Konto"));
        }
        let peer: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM team_members mine JOIN team_members peer ON peer.team_id = mine.team_id \
             JOIN users u ON u.id = peer.user_id WHERE mine.user_id = $1 AND peer.user_id = $2 AND peer.user_id <> $1 \
             AND u.status = 'active' AND u.deleted_at IS NULL)",
        )
        .bind(who.user)
        .bind(recipient)
        .fetch_one(&mut *tx)
        .await?;
        if !peer {
            return Err(invalid("Der zweite Nutzer muss mit dir in einer Organisation sein"));
        }
    }
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO recurring_rules (name, budget_id, category_id, created_by, type, amount, frequency, \"interval\", \
           start_date, end_date, next_run, active, income_kind, recipient_user_id, recipient_status) \
         VALUES ($1, $2, $3, $4, $5, $6::numeric, $7, $8, $9::date, $10::date, $9::date, $11, $12, $13, \
           CASE WHEN $13::uuid IS NOT NULL THEN 'pending' END) RETURNING id",
    )
    .bind(&rule.name)
    .bind(budget)
    .bind(rule.category)
    .bind(who.user)
    .bind(rule.kind)
    .bind(&rule.amount)
    .bind(rule.frequency)
    .bind(rule.interval)
    .bind(rule.start.to_string())
    .bind(rule.end.map(|d| d.to_string()))
    .bind(rule.active)
    .bind(rule.income_kind)
    .bind(recipient)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    // Fälliges sofort buchen, nicht erst beim nächsten Lauf
    jobs::book_rule(&state.pool, id, today(&state.pool, &state.config.tz).await?).await?;
    audit(&state, &who, "recurring.created", "recurring", id, None).await;
    id_answer(id)
}

/// Konto eines Dauerauftrags, gesperrt bis zum Ende der Transaktion, und seine Herkunft.
async fn rule_of(db: &mut PgConnection, user: Uuid, id: Uuid) -> Result<(Account, String), ApiError> {
    let (budget, source): (Uuid, String) = sqlx::query_as("SELECT budget_id, source FROM recurring_rules WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *db)
        .await?
        .ok_or_else(not_found)?;
    Ok((writable(db, user, budget).await?, source))
}

async fn update_recurring(State(state): State<AppState>, who: Who, Path(id): Path<String>, payload: Body) -> Answer {
    who.need("recurring:update")?;
    let payload = body(payload)?;
    let id = id_of(&id)?;
    let mut tx = state.pool.begin().await?;
    let (found, source) = rule_of(&mut tx, who.user, id).await?;
    if source == "asset" {
        return Err(invalid("Objektkosten aus dem großen Board lassen sich nur löschen"));
    }
    let old: String = sqlx::query_scalar(
        "SELECT jsonb_build_object('name', name, 'category_id', category_id, 'type', type, 'amount', amount::text, \
           'frequency', frequency, 'interval', \"interval\", 'start_date', start_date, 'end_date', end_date, \
           'active', active, 'income_kind', income_kind, 'next_run', next_run, 'recipient_status', recipient_status)::text \
         FROM recurring_rules WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    let old = parse(&old)?;
    let mut merged = old.clone();
    for (key, value) in payload.as_object().into_iter().flatten() {
        if key != "next_run" && key != "recipient_status" && merged.get(key).is_some() {
            merged[key.as_str()] = value.clone();
        }
    }
    let rule = Rule::read(&merged)?;
    check_category(&mut tx, rule.category, found.id).await?;
    let previous = Rule::read(&old)?;
    let next_run = old["next_run"].as_str().and_then(calc::date).ok_or_else(not_found)?;
    let rescheduled = (rule.start, rule.frequency, rule.interval) != (previous.start, previous.frequency, previous.interval);
    let next_run = if !rescheduled {
        next_run
    } else {
        not_too_old(&state, rule.start).await?;
        // Noch nie gelaufen: der neue Beginn gilt. Sonst ab dem bisher nächsten Termin, damit nichts doppelt bucht.
        let from = if next_run == previous.start { rule.start } else { next_run };
        let frequency = Frequency::parse(rule.frequency).ok_or_else(not_found)?;
        let n = calc::first_index(rule.start, frequency, rule.interval as u32, from);
        calc::occurrence(rule.start, frequency, rule.interval as u32, n).ok_or_else(|| invalid("Termin liegt zu weit in der Zukunft"))?
    };
    // Geänderte Bedingungen muss die zweite Person neu bestätigen
    let terms = (rule.kind, calc::cents(&rule.amount), rule.frequency, rule.interval, rule.start, rule.end)
        != (previous.kind, calc::cents(&previous.amount), previous.frequency, previous.interval, previous.start, previous.end);
    let ask_again = terms && matches!(old["recipient_status"].as_str(), Some("pending" | "accepted"));
    sqlx::query(
        "UPDATE recurring_rules SET name = $2, category_id = $3, type = $4, amount = $5::numeric, frequency = $6, \
           \"interval\" = $7, start_date = $8::date, end_date = $9::date, next_run = $10::date, active = $11, income_kind = $12, \
           recipient_status = CASE WHEN $13 THEN 'pending' ELSE recipient_status END, \
           recipient_budget_id = CASE WHEN $13 THEN NULL ELSE recipient_budget_id END WHERE id = $1",
    )
    .bind(id)
    .bind(&rule.name)
    .bind(rule.category)
    .bind(rule.kind)
    .bind(&rule.amount)
    .bind(rule.frequency)
    .bind(rule.interval)
    .bind(rule.start.to_string())
    .bind(rule.end.map(|d| d.to_string()))
    .bind(next_run.to_string())
    .bind(rule.active)
    .bind(rule.income_kind)
    .bind(ask_again)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    jobs::book_rule(&state.pool, id, today(&state.pool, &state.config.tz).await?).await?;
    ok()
}

async fn delete_recurring(State(state): State<AppState>, who: Who, Path(id): Path<String>) -> Answer {
    who.need("recurring:delete")?;
    let id = id_of(&id)?;
    let mut tx = state.pool.begin().await?;
    rule_of(&mut tx, who.user, id).await?;
    for table in ["properties", "vehicles", "keys"] {
        sqlx::query(AssertSqlSafe(format!(
            "UPDATE {table} SET cost_tracking = false, cost_recurring_id = NULL WHERE cost_recurring_id = $1"
        )))
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query("DELETE FROM recurring_rules WHERE id = $1").bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    audit(&state, &who, "recurring.deleted", "recurring", id, None).await;
    ok()
}

async fn accept_share(State(state): State<AppState>, who: Who, Path(id): Path<String>, payload: Body) -> Answer {
    who.need("recurring:read")?;
    let payload = body(payload)?;
    let budget = chosen(&payload, "budget_id")?.ok_or_else(|| invalid("Konto erforderlich"))?;
    let id = id_of(&id)?;
    let mut tx = state.pool.begin().await?;
    let (source, name): (Uuid, String) = sqlx::query_as(
        "SELECT budget_id, name FROM recurring_rules WHERE id = $1 AND recipient_user_id = $2 AND recipient_status = 'pending' \
         FOR UPDATE",
    )
    .bind(id)
    .bind(who.user)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(not_found)?;
    let found = writable(&mut tx, who.user, budget).await?;
    if !found.solo || found.owner != Some(who.user) {
        return Err(invalid("Wähle ein persönliches Konto"));
    }
    let source_currency: String = sqlx::query_scalar("SELECT currency FROM budgets WHERE id = $1").bind(source).fetch_one(&mut *tx).await?;
    if source_currency != found.currency {
        return Err(invalid("Beide Konten müssen dieselbe Währung haben"));
    }
    sqlx::query("UPDATE recurring_rules SET recipient_budget_id = $2, recipient_status = 'accepted' WHERE id = $1")
        .bind(id)
        .bind(budget)
        .execute(&mut *tx)
        .await?;
    // Bisherige Ausführungen nachtragen
    sqlx::query(
        "INSERT INTO transactions (budget_id, created_by, type, amount, booked_at, title, source, recurring_id, income_kind) \
         SELECT $2, created_by, type, amount, booked_at, $4, 'recurring', recurring_id, income_kind FROM transactions \
         WHERE recurring_id = $1 AND budget_id = $3 AND source = 'recurring' ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(budget)
    .bind(source)
    .bind(name)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    ok()
}

async fn decline_share(State(state): State<AppState>, who: Who, Path(id): Path<String>) -> Answer {
    who.need("recurring:read")?;
    let done = sqlx::query(
        "UPDATE recurring_rules SET recipient_status = 'declined' WHERE id = $1 AND recipient_user_id = $2 \
         AND recipient_status = 'pending'",
    )
    .bind(id_of(&id)?)
    .bind(who.user)
    .execute(&state.pool)
    .await?;
    if done.rows_affected() == 0 {
        return Err(not_found());
    }
    ok()
}

async fn revoke_share(State(state): State<AppState>, who: Who, Path(id): Path<String>) -> Answer {
    who.need("recurring:update")?;
    let id = id_of(&id)?;
    let mut tx = state.pool.begin().await?;
    rule_of(&mut tx, who.user, id).await?;
    let done = sqlx::query(
        "UPDATE recurring_rules SET recipient_status = 'revoked', recipient_budget_id = NULL WHERE id = $1 AND created_by = $2 \
         AND recipient_user_id IS NOT NULL AND recipient_status IN ('pending', 'accepted')",
    )
    .bind(id)
    .bind(who.user)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Err(not_found());
    }
    tx.commit().await?;
    ok()
}

/* ---------- Dashboard ---------- */

/// Liefert nur die verlangten Module. Beträge verschiedener Währungen werden nie zusammengezählt.
async fn dashboard(State(state): State<AppState>, who: Who, Query(query): Params) -> Answer {
    who.need("budget:read")?;
    let today = today(&state.pool, &state.config.tz).await?;
    let filter = Filter::read(&query)?;
    let wanted: Vec<&str> = query.get("modules").map(|m| m.split(',').collect()).unwrap_or_default();
    let view = query.get("view").map_or("month", String::as_str);
    // Das Dashboard zeigt nur den echten Stand: Zukünftiges zählt noch nicht
    let clamp = |value: &Option<String>| value.as_deref().and_then(calc::date).unwrap_or(today).min(today);
    let to = clamp(&filter.to);
    let from = filter.from.as_deref().and_then(calc::date).unwrap_or(to);
    let (week_start, own_currency): (i32, String) =
        sqlx::query_as("SELECT week_start, currency FROM users WHERE id = $1").bind(who.user).fetch_one(&state.pool).await?;
    let week_start = u32::from(week_start != 0);

    let sql = format!(
        "SELECT id, currency FROM budgets WHERE id IN {VISIBLE} AND ($2::text IS NULL OR type = $2) ORDER BY currency"
    );
    let all: Vec<(Uuid, String)> = sqlx::query_as(AssertSqlSafe(sql)).bind(who.user).bind(&filter.scope).fetch_all(&state.pool).await?;
    let mut currencies: Vec<&str> = all.iter().map(|(_, c)| c.as_str()).collect();
    currencies.dedup();
    let currency = query
        .get("currency")
        .map(String::as_str)
        .filter(|c| currencies.contains(c))
        .or_else(|| currencies.contains(&own_currency.as_str()).then_some(own_currency.as_str()))
        .or_else(|| currencies.first().copied())
        .unwrap_or(&own_currency)
        .to_owned();
    let ids: Vec<Uuid> = all.iter().filter(|(_, c)| *c == currency).map(|(id, _)| *id).collect();

    let mut out = json!({ "today": today.to_string(), "currency": currency, "currencies": currencies });
    let pool = &state.pool;
    let text_of = |sql: &'static str| sqlx::query_scalar::<_, String>(sql).bind(&ids);
    if wanted.contains(&"kpis") {
        let row = text_of(
            "SELECT jsonb_build_object( \
               'income', coalesce(sum(amount) FILTER (WHERE type = 'income' AND booked_at BETWEEN $2::date AND $3::date), 0.00)::text, \
               'expense', coalesce(sum(amount) FILTER (WHERE type = 'expense' AND booked_at BETWEEN $2::date AND $3::date), 0.00)::text, \
               'saldo', coalesce(sum(CASE type WHEN 'income' THEN amount WHEN 'expense' THEN -amount ELSE 0 END), 0.00)::text)::text \
             FROM transactions WHERE budget_id = ANY($1) AND booked_at <= $4::date",
        )
        .bind(from.to_string())
        .bind(to.to_string())
        .bind(today.to_string())
        .fetch_one(pool)
        .await?;
        out["kpis"] = parse(&row)?;
    }
    if wanted.contains(&"categories") {
        let rows = text_of(
            "SELECT coalesce(jsonb_agg(x ORDER BY x.sum DESC), '[]')::text FROM (SELECT coalesce(c.name, 'Ohne Kategorie') AS name, \
               coalesce(c.color, '#94a3b8') AS color, sum(t.amount) AS sum, sum(t.amount)::text AS total FROM transactions t \
               LEFT JOIN categories c ON c.id = t.category_id WHERE t.budget_id = ANY($1) AND t.type = 'expense' \
               AND t.booked_at BETWEEN $2::date AND $3::date GROUP BY 1, 2) x",
        )
        .bind(from.to_string())
        .bind(to.to_string())
        .fetch_one(pool)
        .await?;
        out["categories"] = parse(&rows)?;
    }
    if wanted.contains(&"cashflow") {
        // Immer bis heute: 14 Tage, 8 Wochen oder 6 Monate
        let (first, step, count) = match view {
            "day" => (calc::plus(today, -13), "1 day", 14),
            "week" => (calc::plus(calc::week_of(today, week_start).0, -49), "7 days", 8),
            _ => {
                let month = chrono::Datelike::with_day(&today, 1).unwrap_or(today);
                (month - chrono::Months::new(5), "1 month", 6)
            }
        };
        let rows = text_of(
            "SELECT jsonb_agg(x ORDER BY x.bucket)::text FROM (SELECT s.b::date AS bucket, \
               coalesce(sum(t.amount) FILTER (WHERE t.type = 'income'), 0.00)::text AS income, \
               coalesce(sum(t.amount) FILTER (WHERE t.type = 'expense'), 0.00)::text AS expense \
             FROM generate_series(0, $4 - 1) n CROSS JOIN LATERAL (SELECT $2::date + n * $3::interval AS b) s \
             LEFT JOIN transactions t ON t.budget_id = ANY($1) AND t.booked_at >= s.b AND t.booked_at < s.b + $3::interval \
               AND t.booked_at <= $5::date GROUP BY s.b) x",
        )
        .bind(first.to_string())
        .bind(step)
        .bind(count)
        .bind(today.to_string())
        .fetch_one(pool)
        .await?;
        out["cashflow"] = parse(&rows)?;
    }
    if wanted.contains(&"transactions") {
        let rows = text_of(
            "SELECT coalesce(jsonb_agg(x.data), '[]')::text FROM (SELECT jsonb_build_object('title', t.title, 'type', t.type, \
               'amount', t.amount::text, 'booked_at', t.booked_at, 'category_name', c.name, 'budget_name', b.name) AS data \
             FROM transactions t JOIN budgets b ON b.id = t.budget_id LEFT JOIN categories c ON c.id = t.category_id \
             WHERE t.budget_id = ANY($1) AND t.booked_at <= $2::date ORDER BY t.booked_at DESC, t.created_at DESC LIMIT 6) x",
        )
        .bind(today.to_string())
        .fetch_one(pool)
        .await?;
        out["transactions"] = parse(&rows)?;
    }
    if wanted.contains(&"accounts") {
        let list = account_list(&state, who.user, Some(&ids)).await?;
        out["accounts"] = list.into_iter().filter(|a| a["archived"] == false).collect();
    }
    if wanted.contains(&"forecast") {
        out["forecast"] = forecast(pool, &ids, today, week_start).await?;
    }
    Ok(Json(out))
}

async fn forecast(pool: &PgPool, ids: &[Uuid], today: NaiveDate, week_start: u32) -> Result<Value, ApiError> {
    let current = calc::week_of(today, week_start).0;
    let last = calc::plus(current, 13);
    let entry = |(date, kind, amount): (String, String, String)| {
        Some(Entry { date: calc::date(&date)?, income: kind == "income", amount: calc::cents(&amount)? })
    };
    let booked: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT booked_at::text, type, sum(amount)::text FROM transactions WHERE budget_id = ANY($1) \
         AND type IN ('income', 'expense') AND booked_at BETWEEN $2::date AND $3::date GROUP BY 1, 2",
    )
    .bind(ids)
    .bind(current.to_string())
    .bind(last.to_string())
    .fetch_all(pool)
    .await?;
    let booked: Vec<Entry> = booked.into_iter().filter_map(entry).collect();
    // Geteilte Daueraufträge buchen auch beim Empfänger: jede sichtbare Seite zählt
    let rules: Vec<(String, String, Option<String>, String, i32, String, String, i32)> = sqlx::query_as(
        "SELECT start_date::text, next_run::text, end_date::text, frequency, \"interval\", type, amount::text, \
           (budget_id = ANY($1))::int + coalesce((recipient_status = 'accepted' AND recipient_budget_id = ANY($1))::int, 0) \
         FROM recurring_rules WHERE active AND source = 'manual' \
           AND (budget_id = ANY($1) OR (recipient_status = 'accepted' AND recipient_budget_id = ANY($1)))",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    let mut planned = Vec::new();
    for (start, next, end, frequency, interval, kind, amount, copies) in rules {
        let (Some(start), Some(next), Some(frequency), Some(amount)) =
            (calc::date(&start), calc::date(&next), Frequency::parse(&frequency), calc::cents(&amount))
        else {
            continue;
        };
        let to = end.as_deref().and_then(calc::date).map_or(last, |e| e.min(last));
        for date in calc::occurrences(start, frequency, interval as u32, next.max(current), to, 20) {
            planned.extend((0..copies).map(|_| Entry { date, income: kind == "income", amount }));
        }
    }
    let first: Option<String> = sqlx::query_scalar(
        "SELECT min(booked_at)::text FROM transactions WHERE budget_id = ANY($1) AND type IN ('income', 'expense') \
         AND booked_at < $2::date",
    )
    .bind(ids)
    .bind(current.to_string())
    .fetch_one(pool)
    .await?;
    let weeks = calc::history_weeks(first.as_deref().and_then(calc::date), current, week_start);
    // Erfahrungswert ohne Daueraufträge und ohne das Gehalt aus dem großen Board, das hier nicht mehr gebucht wird
    let (income, expense): (String, String) = sqlx::query_as(
        "SELECT coalesce(sum(amount) FILTER (WHERE type = 'income'), 0)::text, \
           coalesce(sum(amount) FILTER (WHERE type = 'expense'), 0)::text FROM transactions \
         WHERE budget_id = ANY($1) AND recurring_id IS NULL AND source <> 'payroll' AND booked_at >= $2::date AND booked_at < $3::date",
    )
    .bind(ids)
    .bind(calc::plus(current, -7 * weeks).to_string())
    .bind(current.to_string())
    .fetch_one(pool)
    .await?;
    let history = (calc::cents(&income).unwrap_or(0), calc::cents(&expense).unwrap_or(0));
    let parts = |p: calc::Parts| {
        json!({ "booked": calc::money(p.booked), "planned": calc::money(p.planned), "recurring": calc::money(p.recurring),
                "estimate": calc::money(p.estimate), "total": calc::money(p.total()) })
    };
    let list: Vec<Value> = calc::forecast(today, week_start, &booked, &planned, weeks, history)
        .into_iter()
        .map(|w| {
            json!({ "start": w.start.to_string(), "end": w.end.to_string(), "estimate_days": w.estimate_days,
                    "income": parts(w.income), "expense": parts(w.expense), "balance": calc::money(w.income.total() - w.expense.total()) })
        })
        .collect();
    Ok(json!({ "history_weeks": weeks, "weeks": list }))
}

/* ---------- Anordnung des Dashboards ---------- */

/// Alle Module des großen Boards: Lite bewahrt die Anordnung auch für die, die noch nicht gebaut sind.
const MODULES: [&str; 13] = [
    "kpis", "forecast", "cashflow", "categories", "budgets", "transactions", "timer", "accounts", "goals", "todos", "fleet",
    "upcoming", "music",
];

fn layout(value: &Value) -> Option<Value> {
    if value.is_null() {
        return Some(Value::Null);
    }
    let list = |name: &str| -> Option<Vec<&str>> {
        let items = value.get(name)?.as_array()?;
        let mut out = Vec::new();
        for item in items {
            let id = item.as_str().filter(|id| MODULES.contains(id) && !out.contains(id))?;
            out.push(id);
        }
        Some(out)
    };
    let (order, hidden) = (list("order")?, list("hidden")?);
    let spans = value.get("spans")?.as_object()?;
    let valid = spans.iter().all(|(id, span)| MODULES.contains(&id.as_str()) && matches!(span.as_i64(), Some(4 | 6 | 8 | 12)));
    valid.then(|| json!({ "order": order, "hidden": hidden, "spans": spans }))
}

async fn save_layout(State(state): State<AppState>, who: Who, payload: Body) -> Answer {
    let payload = body(payload)?;
    let layout = payload.get("dashboard").and_then(layout).ok_or_else(|| invalid("Anordnung ist ungültig"))?;
    // Nur diese eine Angabe, die übrigen Darstellungs-Einstellungen aus dem großen Board bleiben
    sqlx::query("UPDATE users SET ui_prefs = jsonb_set(coalesce(ui_prefs, '{}'), '{dashboard}', $2::jsonb) WHERE id = $1")
        .bind(who.user)
        .bind(layout.to_string())
        .execute(&state.pool)
        .await?;
    ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn betraege_und_zinsen_werden_geprueft() {
        let pay = |v: Value| amount(&json!({ "a": v }), "a").ok();
        assert_eq!(pay(json!("12,50")), Some("12.50".into()));
        assert_eq!(pay(json!(3)), Some("3".into()));
        for bad in [json!("0"), json!("-1"), json!("1.234"), json!("1e3"), json!("1234567890123"), json!(null)] {
            assert_eq!(pay(bad.clone()), None, "{bad}");
        }
        assert!(interest(Some(&json!("1,5")), Some("monthly")).is_ok_and(|i| i.is_some()));
        assert!(interest(Some(&json!("")), None).is_ok_and(|i| i.is_none()));
        for bad in ["0", "101", "1.23456", "-1"] {
            assert!(interest(Some(&json!(bad)), Some("monthly")).is_err(), "{bad}");
        }
        assert!(interest(Some(&json!("2")), None).is_err());
    }

    #[test]
    fn anordnung() {
        assert!(layout(&json!({ "order": ["kpis", "todos"], "hidden": ["music"], "spans": { "kpis": 12 } })).is_some());
        assert!(layout(&Value::Null).is_some());
        assert!(layout(&json!({ "order": ["kpis", "kpis"], "hidden": [], "spans": {} })).is_none());
        assert!(layout(&json!({ "order": ["x"], "hidden": [], "spans": {} })).is_none());
        assert!(layout(&json!({ "order": [], "hidden": [], "spans": { "kpis": 5 } })).is_none());
    }
}
