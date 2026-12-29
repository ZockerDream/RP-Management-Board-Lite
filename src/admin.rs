//! Administration: Benutzer, Rollen und appweite Gruppen. Adressen und Regeln wie im großen Board (`routes/admin.js`).
//!
//! Jede Adresse verlangt den Parameter `Admin` (Recht „admin:access“ und IP-Liste) und prüft danach ihr eigenes Recht.
//! „admin:access“ hat nur die Systemrolle „Admin“; eigene Rollen können es nicht vergeben.

use std::{collections::HashMap, net::IpAddr};

use axum::{
    Json, Router,
    extract::{FromRequestParts, Path, Query, State},
    http::{StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
    routing::{get, patch, post, put},
};
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgConnection, PgPool};
use uuid::Uuid;

use crate::{
    auth::{ApiError, AppState, Auth, Body, Client, audit_as, body, permissions_of},
    import::valid_email,
    security, seed, settings,
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/admin/users", get(users).post(create_user))
        .route("/admin/users/export.csv", get(export_users))
        .route("/admin/users/{id}", patch(update_user).delete(delete_user))
        .route("/admin/users/{id}/reset-2fa", post(reset_2fa))
        .route("/admin/users/{id}/revoke-sessions", post(revoke_sessions))
        .route("/admin/roles", get(roles).post(create_role))
        .route("/admin/roles/{id}", put(update_role).delete(delete_role))
        .route("/admin/groups", get(groups).post(create_group))
        .route("/admin/groups/{id}", put(update_group).delete(delete_group))
}

/* ---------- Zugriff ---------- */

pub struct Admin {
    user: Uuid,
    rights: Vec<String>,
    ip: IpAddr,
}

impl FromRequestParts<AppState> for Admin {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let client = Client::from_request_parts(parts, state).await?;
        let auth = Auth::from_request_parts(parts, state).await?;
        let rights = permissions_of(&state.pool, auth.user).await?;
        let admin = Self { user: auth.user, rights, ip: client.ip };
        admin.need("admin:access")?;
        let list = settings::text(&state.pool, "security.admin_ip_allowlist", "").await?;
        if !ip_allowed(admin.ip, &list) {
            return Err(ApiError::new(StatusCode::FORBIDDEN, "forbidden", "IP nicht für Admin-Zugriff freigegeben"));
        }
        Ok(admin)
    }
}

impl Admin {
    fn need(&self, right: &str) -> Result<(), ApiError> {
        if self.rights.iter().any(|r| r == right) {
            Ok(())
        } else {
            Err(ApiError::new(StatusCode::FORBIDDEN, "forbidden", "Keine Berechtigung"))
        }
    }

    async fn audit(&self, pool: &PgPool, action: &str, entity: &str, id: Option<Uuid>) {
        audit_as(pool, self.user, self.ip, action, entity, id, None).await;
    }
}

/// Wie im großen Board: einzelne Adressen oder Anfang mit `.*`, leer bedeutet alle.
fn ip_allowed(ip: IpAddr, list: &str) -> bool {
    let ip = ip.to_canonical().to_string();
    let mut items = list.split([' ', ',', '\n', '\t', '\r']).filter(|i| !i.is_empty()).peekable();
    items.peek().is_none()
        || items.any(|i| i == ip || i.strip_suffix('*').is_some_and(|start| start.ends_with('.') && ip.starts_with(start)))
}

/* ---------- Eingaben ---------- */

pub fn invalid(message: impl Into<std::borrow::Cow<'static, str>>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "invalid_request", message)
}

pub fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", "Nicht gefunden")
}

pub fn id_of(text: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(text).map_err(|_| not_found())
}

pub fn text(body: &Value, name: &str, label: &'static str, max: usize) -> Result<String, ApiError> {
    let value = body.get(name).and_then(Value::as_str).map(str::trim).unwrap_or_default();
    if value.is_empty() || value.chars().count() > max {
        return Err(invalid(format!("{label}: bitte 1 bis {max} Zeichen")));
    }
    Ok(value.to_owned())
}

pub fn optional_text(body: &Value, name: &str, label: &'static str, max: usize) -> Result<String, ApiError> {
    let value = body.get(name).and_then(Value::as_str).map(str::trim).unwrap_or_default();
    if value.chars().count() > max {
        return Err(invalid(format!("{label}: höchstens {max} Zeichen")));
    }
    Ok(value.to_owned())
}

fn email_of(body: &Value) -> Result<String, ApiError> {
    let email = text(body, "email", "E-Mail", 200)?;
    if !valid_email(&email) {
        return Err(invalid("E-Mail ist keine gültige Adresse"));
    }
    Ok(email)
}

pub fn ids(body: &Value, name: &str) -> Result<Option<Vec<Uuid>>, ApiError> {
    let Some(list) = body.get(name) else { return Ok(None) };
    let list = list.as_array().ok_or_else(|| invalid("Auswahl ist ungültig"))?;
    let mut out = Vec::new();
    for item in list {
        let id = item.as_str().and_then(|t| Uuid::parse_str(t).ok()).ok_or_else(|| invalid("Auswahl ist ungültig"))?;
        if !out.contains(&id) {
            out.push(id);
        }
    }
    Ok(Some(out))
}

/// `None`: Feld fehlt (bleibt), `Some(None)`: leeren.
fn date(body: &Value, name: &str) -> Result<Option<Option<String>>, ApiError> {
    match body.get(name) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(t)) if t.is_empty() => Ok(Some(None)),
        Some(Value::String(t))
            if t.len() == 10 && t.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() }) =>
        {
            Ok(Some(Some(t.clone())))
        }
        _ => Err(invalid("Ablaufdatum ist ungültig")),
    }
}

fn count(body: &Value, name: &str) -> Result<Option<Option<i32>>, ApiError> {
    match body.get(name) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(value) => value
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .filter(|n| *n >= 0)
            .map(|n| Some(Some(n)))
            .ok_or_else(|| invalid("Max. Konten muss 0 oder größer sein")),
    }
}

async fn new_password(pool: &PgPool, password: &str) -> Result<String, ApiError> {
    let min = settings::number(pool, "security.password_min_length", 10).await?;
    if let Some(problem) = security::password_problem(password, min.max(0) as usize) {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "weak_password", problem));
    }
    Ok(security::hash_password(password.to_owned()).await?)
}

/// Liefert eine Abfrage als JSON-Liste; die Sortierung steht in der Abfrage selbst.
async fn json_list(pool: &PgPool, query: &str, filter: Option<String>) -> Result<Value, ApiError> {
    let sql = format!("SELECT coalesce(jsonb_agg(to_jsonb(x)), '[]')::text FROM ({query}) x");
    let mut statement = sqlx::query_scalar::<_, String>(AssertSqlSafe(sql));
    if let Some(filter) = filter {
        statement = statement.bind(filter);
    }
    let text = statement.fetch_one(pool).await?;
    serde_json::from_str(&text).map_err(|e| anyhow::Error::from(e).into())
}

/* ---------- Benutzer ---------- */

async fn users(State(state): State<AppState>, admin: Admin, Query(query): Query<HashMap<String, String>>) -> Result<Json<Value>, ApiError> {
    admin.need("user:read")?;
    let search = query.get("q").map(|q| q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")).unwrap_or_default();
    let list = json_list(
        &state.pool,
        "SELECT u.id, u.name, u.email::text AS email, u.status, u.totp_enabled, u.last_login_at, u.expires_at, u.max_budgets, u.no_person, \
           coalesce(u.locked_until > now(), false) AS temporarily_locked, \
           ARRAY(SELECT role_id FROM user_roles WHERE user_id = u.id) AS role_ids, \
           ARRAY(SELECT r.name FROM user_roles ur JOIN roles r ON r.id = ur.role_id WHERE ur.user_id = u.id ORDER BY r.name) AS roles, \
           ARRAY(SELECT group_id FROM group_members WHERE user_id = u.id) AS group_ids, \
           ARRAY(SELECT g.name FROM group_members gm JOIN groups g ON g.id = gm.group_id WHERE gm.user_id = u.id ORDER BY g.name) AS groups \
         FROM users u WHERE u.deleted_at IS NULL AND (u.name ILIKE '%' || $1 || '%' OR u.email::text ILIKE '%' || $1 || '%') \
         ORDER BY lower(u.name), u.id",
        Some(search),
    )
    .await?;
    Ok(Json(list))
}

async fn set_roles(db: &mut PgConnection, user: Uuid, roles: &[Uuid]) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM user_roles WHERE user_id = $1").bind(user).execute(&mut *db).await?;
    for role in roles {
        sqlx::query("INSERT INTO user_roles (user_id, role_id) VALUES ($1, $2)").bind(user).bind(role).execute(&mut *db).await?;
    }
    Ok(())
}

/// Bestehende Mitgliedschaften bleiben unverändert, damit z. B. „Gruppenleiter“ nicht verloren geht.
async fn set_groups(db: &mut PgConnection, user: Uuid, groups: &[Uuid]) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM group_members WHERE user_id = $1 AND NOT (group_id = ANY($2))")
        .bind(user)
        .bind(groups)
        .execute(&mut *db)
        .await?;
    for group in groups {
        sqlx::query("INSERT INTO group_members (group_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
            .bind(group)
            .bind(user)
            .execute(&mut *db)
            .await?;
    }
    Ok(())
}

async fn create_user(State(state): State<AppState>, admin: Admin, payload: Body) -> Result<Json<Value>, ApiError> {
    admin.need("user:create")?;
    let payload = body(payload)?;
    let name = text(&payload, "name", "Name", 100)?;
    let email = email_of(&payload)?;
    let roles = ids(&payload, "role_ids")?.unwrap_or_default();
    let groups = ids(&payload, "group_ids")?.unwrap_or_default();
    let expires = date(&payload, "expires_at")?.flatten();
    let max_budgets = count(&payload, "max_budgets")?.flatten();
    let no_person = payload.get("no_person").and_then(Value::as_bool).unwrap_or(false);
    let password = payload.get("password").and_then(Value::as_str).unwrap_or_default();
    // Vor der Transaktion, damit keine Datenbankverbindung auf Argon2 wartet
    let hash = new_password(&state.pool, password).await?;

    let mut tx = state.pool.begin().await?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, name, expires_at, max_budgets, no_person) \
         VALUES ($1::citext, $2, $3, $4::text::date, $5, $6) RETURNING id",
    )
    .bind(&email)
    .bind(&hash)
    .bind(&name)
    .bind(&expires)
    .bind(max_budgets)
    .bind(no_person)
    .fetch_one(&mut *tx)
    .await?;
    if roles.is_empty() {
        sqlx::query("INSERT INTO user_roles (user_id, role_id) SELECT $1, id FROM roles WHERE is_default")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    } else {
        set_roles(&mut tx, id, &roles).await?;
    }
    set_groups(&mut tx, id, &groups).await?;
    tx.commit().await?;
    admin.audit(&state.pool, "user.created", "user", Some(id)).await;
    Ok(Json(json!({ "id": id.to_string() })))
}

/// Sperrt die Zeile der Rolle „Admin“: Änderungen an Konten laufen so nacheinander, und zwei Administratoren
/// können sich nicht gleichzeitig gegenseitig aussperren.
async fn lock_admins(db: &mut PgConnection) -> sqlx::Result<()> {
    sqlx::query("SELECT id FROM roles WHERE name = 'Admin' FOR UPDATE").fetch_all(db).await?;
    Ok(())
}

/// Aktive Administratoren mit direkter Rolle: (überhaupt noch gültig, ohne Ablaufdatum).
async fn admins_left(db: &mut PgConnection, tz: &str) -> sqlx::Result<(bool, bool)> {
    sqlx::query_as(
        "SELECT coalesce(bool_or(NOT coalesce(u.expires_at < (now() AT TIME ZONE $1)::date, false)), false), \
                coalesce(bool_or(u.expires_at IS NULL), false) \
         FROM users u JOIN user_roles ur ON ur.user_id = u.id JOIN roles r ON r.id = ur.role_id \
         WHERE r.name = 'Admin' AND u.status = 'active' AND u.deleted_at IS NULL",
    )
    .bind(tz)
    .fetch_one(db)
    .await
}

/// Nach der Änderung muss noch jemand als Administrator hineinkommen, und zwar nicht nur bis zu einem Stichtag,
/// sonst wird sie verworfen. `had_permanent`: Stand vor der Änderung, damit ein umgezogenes Board, dessen Admin
/// schon befristet ist, bearbeitbar bleibt.
async fn keep_an_admin(db: &mut PgConnection, tz: &str, had_permanent: bool) -> Result<(), ApiError> {
    let (valid, permanent) = admins_left(db, tz).await?;
    if !valid {
        Err(invalid("Der letzte aktive Administrator kann nicht geändert werden"))
    } else if had_permanent && !permanent {
        Err(invalid("Der letzte Administrator ohne Ablaufdatum kann nicht geändert oder befristet werden"))
    } else {
        Ok(())
    }
}

async fn revoke(db: &mut PgConnection, user: Uuid) -> sqlx::Result<()> {
    sqlx::query("UPDATE sessions SET revoked_at = now() WHERE user_id = $1 AND revoked_at IS NULL").bind(user).execute(db).await?;
    Ok(())
}

async fn update_user(State(state): State<AppState>, admin: Admin, Path(id): Path<String>, payload: Body) -> Result<Json<Value>, ApiError> {
    admin.need("user:update")?;
    let id = id_of(&id)?;
    let payload = body(payload)?;
    let name = payload.get("name").map(|_| text(&payload, "name", "Name", 100)).transpose()?;
    let email = payload.get("email").map(|_| email_of(&payload)).transpose()?;
    let status = payload.get("status").map(|v| v.as_str().filter(|s| ["active", "locked", "disabled"].contains(s)).ok_or_else(|| invalid("Status ist ungültig"))).transpose()?;
    let expires = date(&payload, "expires_at")?;
    let max_budgets = count(&payload, "max_budgets")?;
    let no_person = payload.get("no_person").and_then(Value::as_bool);
    let roles = ids(&payload, "role_ids")?;
    let groups = ids(&payload, "group_ids")?;
    let hash = match payload.get("password").and_then(Value::as_str).filter(|p| !p.is_empty()) {
        Some(password) => Some(new_password(&state.pool, password).await?),
        None => None,
    };

    let mut tx = state.pool.begin().await?;
    lock_admins(&mut tx).await?;
    let had_permanent = admins_left(&mut tx, &state.config.tz).await?.1;
    let found = sqlx::query(
        "UPDATE users SET name = coalesce($2, name), email = coalesce($3::citext, email), status = coalesce($4, status), \
           expires_at = CASE WHEN $5 THEN $6::text::date ELSE expires_at END, \
           max_budgets = CASE WHEN $7 THEN $8 ELSE max_budgets END, \
           no_person = coalesce($9, no_person), updated_at = now() \
         WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(id)
    .bind(name)
    .bind(email)
    .bind(status)
    .bind(expires.is_some())
    .bind(expires.flatten())
    .bind(max_budgets.is_some())
    .bind(max_budgets.flatten())
    .bind(no_person)
    .execute(&mut *tx)
    .await?;
    if found.rows_affected() == 0 {
        return Err(not_found());
    }
    if status == Some("active") {
        sqlx::query("UPDATE users SET failed_logins = 0, locked_until = NULL WHERE id = $1").bind(id).execute(&mut *tx).await?;
    } else if status.is_some() {
        revoke(&mut tx, id).await?;
    }
    if let Some(roles) = roles {
        set_roles(&mut tx, id, &roles).await?;
    }
    if let Some(groups) = groups {
        set_groups(&mut tx, id, &groups).await?;
    }
    if let Some(hash) = hash {
        sqlx::query("UPDATE users SET password_hash = $2, password_changed_at = now(), failed_logins = 0, locked_until = NULL WHERE id = $1")
            .bind(id)
            .bind(hash)
            .execute(&mut *tx)
            .await?;
        revoke(&mut tx, id).await?;
    }
    keep_an_admin(&mut tx, &state.config.tz, had_permanent).await?;
    tx.commit().await?;
    admin.audit(&state.pool, "user.updated", "user", Some(id)).await;
    Ok(Json(json!({ "ok": true })))
}

/// Organisationen, die ohne dieses Konto keinen aktiven Inhaber mehr hätten. Erst sperren, dann prüfen,
/// damit nicht gleichzeitig der zweite Inhaber geht.
async fn sole_owner_of(db: &mut PgConnection, user: Uuid) -> sqlx::Result<Vec<String>> {
    sqlx::query("SELECT id FROM teams WHERE id IN (SELECT team_id FROM team_members WHERE user_id = $1 AND is_owner) ORDER BY id FOR NO KEY UPDATE")
        .bind(user)
        .fetch_all(&mut *db)
        .await?;
    sqlx::query_scalar(
        "SELECT t.name FROM teams t JOIN team_members m ON m.team_id = t.id AND m.user_id = $1 AND m.is_owner \
         WHERE NOT EXISTS (SELECT 1 FROM team_members o JOIN users u ON u.id = o.user_id \
           WHERE o.team_id = t.id AND o.is_owner AND o.user_id <> $1 AND u.deleted_at IS NULL AND u.status = 'active') \
         ORDER BY lower(t.name)",
    )
    .bind(user)
    .fetch_all(db)
    .await
}

/// Wie im großen Board: Das Konto wird deaktiviert und unkenntlich gemacht, seine Daten bleiben erhalten.
async fn delete_user(State(state): State<AppState>, admin: Admin, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    admin.need("user:delete")?;
    let id = id_of(&id)?;
    if id == admin.user {
        return Err(invalid("Du kannst dich nicht selbst löschen"));
    }
    let mut tx = state.pool.begin().await?;
    lock_admins(&mut tx).await?;
    let had_permanent = admins_left(&mut tx, &state.config.tz).await?.1;
    let orphaned = sole_owner_of(&mut tx, id).await?;
    if !orphaned.is_empty() {
        return Err(invalid(format!(
            "Das Konto ist alleiniger Inhaber von: {}. Zuerst muss dort ein weiterer Inhaber bestimmt werden; bis dahin kannst du das Konto deaktivieren.",
            orphaned.join(", ")
        )));
    }
    let found = sqlx::query(
        "UPDATE users SET deleted_at = now(), status = 'disabled', email = ('deleted-' || id::text || '@invalid')::citext, \
           background_key = NULL WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    if found.rows_affected() == 0 {
        return Err(not_found());
    }
    revoke(&mut tx, id).await?;
    keep_an_admin(&mut tx, &state.config.tz, had_permanent).await?;
    tx.commit().await?;
    admin.audit(&state.pool, "user.deleted", "user", Some(id)).await;
    Ok(Json(json!({ "ok": true })))
}

async fn existing_user(pool: &PgPool, id: &str) -> Result<Uuid, ApiError> {
    let id = id_of(id)?;
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users WHERE id = $1 AND deleted_at IS NULL)")
        .bind(id)
        .fetch_one(pool)
        .await?;
    if exists { Ok(id) } else { Err(not_found()) }
}

async fn reset_2fa(State(state): State<AppState>, admin: Admin, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    admin.need("user:update")?;
    let id = existing_user(&state.pool, &id).await?;
    let mut tx = state.pool.begin().await?;
    sqlx::query("UPDATE users SET totp_enabled = false, totp_secret_enc = NULL WHERE id = $1").bind(id).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM recovery_codes WHERE user_id = $1").bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    admin.audit(&state.pool, "user.2fa_reset", "user", Some(id)).await;
    Ok(Json(json!({ "ok": true })))
}

async fn revoke_sessions(State(state): State<AppState>, admin: Admin, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    admin.need("user:update")?;
    let id = existing_user(&state.pool, &id).await?;
    let mut db = state.pool.acquire().await?;
    revoke(&mut db, id).await?;
    drop(db);
    admin.audit(&state.pool, "user.sessions_revoked", "user", Some(id)).await;
    Ok(Json(json!({ "ok": true })))
}

/// Zelle für Excel und Co.: in Anführungszeichen, und nichts, was als Formel ausgeführt würde.
pub fn csv_cell(value: &str) -> String {
    let guard = if value.starts_with(['=', '+', '-', '@', '\t', '\r']) { "'" } else { "" };
    format!("\"{guard}{}\"", value.replace('"', "\"\""))
}

async fn export_users(State(state): State<AppState>, admin: Admin) -> Result<Response, ApiError> {
    admin.need("user:export")?;
    let rows: Vec<(String, String, String, bool, Option<String>, String)> = sqlx::query_as(
        "SELECT name, email::text, status, totp_enabled, \
           to_char(last_login_at AT TIME ZONE $1, 'DD.MM.YYYY HH24:MI'), to_char(created_at AT TIME ZONE $1, 'DD.MM.YYYY HH24:MI') \
         FROM users WHERE deleted_at IS NULL ORDER BY lower(name)",
    )
    .bind(&state.config.tz)
    .fetch_all(&state.pool)
    .await?;
    // BOM und Semikolon, damit Excel Umlaute und Spalten erkennt
    let mut out = String::from("\u{feff}name;email;status;totp_enabled;last_login_at;created_at\r\n");
    for (name, email, status, totp, login, created) in rows {
        let cells = [name, email, status, totp.to_string(), login.unwrap_or_default(), created];
        out.push_str(&cells.map(|c| csv_cell(&c)).join(";"));
        out.push_str("\r\n");
    }
    admin.audit(&state.pool, "users.exported", "user", None).await;
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
            (header::CONTENT_DISPOSITION, "attachment; filename=\"benutzer.csv\""),
        ],
        out,
    )
        .into_response())
}

/* ---------- Rollen ---------- */

async fn roles(State(state): State<AppState>, admin: Admin) -> Result<Json<Value>, ApiError> {
    admin.need("role:read")?;
    let roles = json_list(
        &state.pool,
        "SELECT r.id, r.name, r.description, r.is_system, r.is_default, r.max_budgets, \
           ARRAY(SELECT p.key FROM role_permissions rp JOIN permissions p ON p.id = rp.permission_id WHERE rp.role_id = r.id ORDER BY p.key) AS permissions, \
           (SELECT count(*) FROM user_roles ur JOIN users u ON u.id = ur.user_id WHERE ur.role_id = r.id AND u.deleted_at IS NULL) AS users \
         FROM roles r ORDER BY r.is_system DESC, lower(r.name)",
        None,
    )
    .await?;
    Ok(Json(json!({ "catalog": seed::catalog(), "roles": roles })))
}

struct Role {
    name: String,
    description: String,
    max_budgets: Option<i32>,
    is_default: bool,
    permissions: Vec<String>,
}

fn role_of(payload: &Value) -> Result<Role, ApiError> {
    Ok(Role {
        name: text(payload, "name", "Name", 60)?,
        description: optional_text(payload, "description", "Beschreibung", 300)?,
        max_budgets: count(payload, "max_budgets")?.flatten(),
        is_default: payload.get("is_default").and_then(Value::as_bool).unwrap_or(false),
        permissions: payload
            .get("permissions")
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default(),
    })
}

/// Ohne Standardrolle bekämen neue Konten gar keine Rechte.
async fn keep_a_default(db: &mut PgConnection) -> sqlx::Result<()> {
    sqlx::query("UPDATE roles SET is_default = true WHERE name = 'User' AND NOT EXISTS (SELECT 1 FROM roles WHERE is_default)")
        .execute(db)
        .await?;
    Ok(())
}

async fn write_role(db: &mut PgConnection, id: Uuid, role: &Role) -> sqlx::Result<()> {
    if role.is_default {
        sqlx::query("UPDATE roles SET is_default = (id = $1)").bind(id).execute(&mut *db).await?;
    } else {
        sqlx::query("UPDATE roles SET is_default = false WHERE id = $1").bind(id).execute(&mut *db).await?;
    }
    sqlx::query("DELETE FROM role_permissions WHERE role_id = $1").bind(id).execute(&mut *db).await?;
    // „admin:access“ bleibt der Systemrolle vorbehalten, egal was der Browser schickt
    sqlx::query(
        "INSERT INTO role_permissions (role_id, permission_id) \
         SELECT $1, id FROM permissions WHERE key = ANY($2) AND key <> 'admin:access'",
    )
    .bind(id)
    .bind(&role.permissions)
    .execute(&mut *db)
    .await?;
    keep_a_default(db).await
}

async fn create_role(State(state): State<AppState>, admin: Admin, payload: Body) -> Result<Json<Value>, ApiError> {
    admin.need("role:create")?;
    let role = role_of(&body(payload)?)?;
    let mut tx = state.pool.begin().await?;
    let id: Uuid = sqlx::query_scalar("INSERT INTO roles (name, description, max_budgets) VALUES ($1, $2, $3) RETURNING id")
        .bind(&role.name)
        .bind(&role.description)
        .bind(role.max_budgets)
        .fetch_one(&mut *tx)
        .await?;
    write_role(&mut tx, id, &role).await?;
    tx.commit().await?;
    admin.audit(&state.pool, "role.created", "role", Some(id)).await;
    Ok(Json(json!({ "id": id.to_string() })))
}

async fn own_role(db: &mut PgConnection, id: Uuid) -> Result<(), ApiError> {
    let system: Option<bool> = sqlx::query_scalar("SELECT is_system FROM roles WHERE id = $1 FOR UPDATE").bind(id).fetch_optional(db).await?;
    match system {
        None => Err(not_found()),
        Some(true) => Err(ApiError::new(StatusCode::FORBIDDEN, "forbidden", "Systemrollen sind unveränderlich")),
        Some(false) => Ok(()),
    }
}

async fn update_role(State(state): State<AppState>, admin: Admin, Path(id): Path<String>, payload: Body) -> Result<Json<Value>, ApiError> {
    admin.need("role:update")?;
    let id = id_of(&id)?;
    let role = role_of(&body(payload)?)?;
    let mut tx = state.pool.begin().await?;
    own_role(&mut tx, id).await?;
    // data_scope bleibt, wie er ist: Lite wertet ihn nicht aus
    sqlx::query("UPDATE roles SET name = $2, description = $3, max_budgets = $4 WHERE id = $1")
        .bind(id)
        .bind(&role.name)
        .bind(&role.description)
        .bind(role.max_budgets)
        .execute(&mut *tx)
        .await?;
    write_role(&mut tx, id, &role).await?;
    tx.commit().await?;
    admin.audit(&state.pool, "role.updated", "role", Some(id)).await;
    Ok(Json(json!({ "ok": true })))
}

async fn delete_role(State(state): State<AppState>, admin: Admin, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    admin.need("role:delete")?;
    let id = id_of(&id)?;
    let mut tx = state.pool.begin().await?;
    own_role(&mut tx, id).await?;
    sqlx::query("DELETE FROM roles WHERE id = $1").bind(id).execute(&mut *tx).await?;
    keep_a_default(&mut tx).await?;
    tx.commit().await?;
    admin.audit(&state.pool, "role.deleted", "role", Some(id)).await;
    Ok(Json(json!({ "ok": true })))
}

/* ---------- Appweite Gruppen ---------- */

async fn groups(State(state): State<AppState>, admin: Admin) -> Result<Json<Value>, ApiError> {
    admin.need("group:read")?;
    let list = json_list(
        &state.pool,
        "SELECT g.id, g.name, g.description, g.auto_domain, \
           ARRAY(SELECT u.id FROM group_members gm JOIN users u ON u.id = gm.user_id WHERE gm.group_id = g.id AND u.deleted_at IS NULL) AS member_ids, \
           ARRAY(SELECT u.name FROM group_members gm JOIN users u ON u.id = gm.user_id WHERE gm.group_id = g.id AND u.deleted_at IS NULL ORDER BY lower(u.name)) AS members, \
           ARRAY(SELECT role_id FROM group_roles WHERE group_id = g.id) AS role_ids, \
           ARRAY(SELECT r.name FROM group_roles gr JOIN roles r ON r.id = gr.role_id WHERE gr.group_id = g.id ORDER BY r.name) AS roles \
         FROM groups g ORDER BY lower(g.name)",
        None,
    )
    .await?;
    Ok(Json(list))
}

struct Group {
    name: String,
    description: String,
    auto_domain: Option<String>,
    roles: Vec<Uuid>,
    members: Option<Vec<Uuid>>,
}

fn group_of(payload: &Value) -> Result<Group, ApiError> {
    let domain = optional_text(payload, "auto_domain", "E-Mail-Domain", 100)?;
    let domain = domain.trim_start_matches('@').to_lowercase();
    Ok(Group {
        name: text(payload, "name", "Name", 80)?,
        description: optional_text(payload, "description", "Beschreibung", 300)?,
        auto_domain: (!domain.is_empty()).then_some(domain),
        roles: ids(payload, "role_ids")?.unwrap_or_default(),
        members: ids(payload, "member_ids")?,
    })
}

async fn write_group(db: &mut PgConnection, id: Uuid, group: &Group) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM group_roles WHERE group_id = $1").bind(id).execute(&mut *db).await?;
    for role in &group.roles {
        sqlx::query("INSERT INTO group_roles (group_id, role_id) VALUES ($1, $2)").bind(id).bind(role).execute(&mut *db).await?;
    }
    if let Some(members) = &group.members {
        sqlx::query("DELETE FROM group_members WHERE group_id = $1 AND NOT (user_id = ANY($2))")
            .bind(id)
            .bind(members)
            .execute(&mut *db)
            .await?;
        for user in members {
            sqlx::query("INSERT INTO group_members (group_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
                .bind(id)
                .bind(user)
                .execute(&mut *db)
                .await?;
        }
    }
    Ok(())
}

async fn create_group(State(state): State<AppState>, admin: Admin, payload: Body) -> Result<Json<Value>, ApiError> {
    admin.need("group:create")?;
    let group = group_of(&body(payload)?)?;
    let mut tx = state.pool.begin().await?;
    let id: Uuid = sqlx::query_scalar("INSERT INTO groups (name, description, auto_domain) VALUES ($1, $2, $3) RETURNING id")
        .bind(&group.name)
        .bind(&group.description)
        .bind(&group.auto_domain)
        .fetch_one(&mut *tx)
        .await?;
    write_group(&mut tx, id, &group).await?;
    tx.commit().await?;
    admin.audit(&state.pool, "group.created", "group", Some(id)).await;
    Ok(Json(json!({ "id": id.to_string() })))
}

async fn update_group(State(state): State<AppState>, admin: Admin, Path(id): Path<String>, payload: Body) -> Result<Json<Value>, ApiError> {
    admin.need("group:update")?;
    let id = id_of(&id)?;
    let group = group_of(&body(payload)?)?;
    let mut tx = state.pool.begin().await?;
    let found = sqlx::query("UPDATE groups SET name = $2, description = $3, auto_domain = $4 WHERE id = $1")
        .bind(id)
        .bind(&group.name)
        .bind(&group.description)
        .bind(&group.auto_domain)
        .execute(&mut *tx)
        .await?;
    if found.rows_affected() == 0 {
        return Err(not_found());
    }
    write_group(&mut tx, id, &group).await?;
    tx.commit().await?;
    admin.audit(&state.pool, "group.updated", "group", Some(id)).await;
    Ok(Json(json!({ "ok": true })))
}

async fn delete_group(State(state): State<AppState>, admin: Admin, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    admin.need("group:delete")?;
    let id = id_of(&id)?;
    let found = sqlx::query("DELETE FROM groups WHERE id = $1").bind(id).execute(&state.pool).await?;
    if found.rows_affected() == 0 {
        return Err(not_found());
    }
    admin.audit(&state.pool, "group.deleted", "group", Some(id)).await;
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_ip_liste() {
        let ip: IpAddr = "::ffff:10.1.2.3".parse().unwrap();
        assert!(ip_allowed(ip, ""));
        assert!(ip_allowed(ip, "192.168.0.1, 10.1.2.3"));
        assert!(ip_allowed(ip, "10.1.*"));
        assert!(!ip_allowed(ip, "10.1.2.30"));
        assert!(!ip_allowed(ip, "10.1*"));
    }

    #[test]
    fn csv_ohne_formeln() {
        assert_eq!(csv_cell("=1+1"), "\"'=1+1\"");
        assert_eq!(csv_cell("A \"B\""), "\"A \"\"B\"\"\"");
    }
}
