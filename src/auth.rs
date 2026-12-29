//! Anmeldung, 2FA, Sitzungen und „wer bin ich“. Ablauf und Adressen wie im großen Board (`routes/auth.js`).

use std::{
    borrow::Cow,
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::{ConnectInfo, FromRequestParts, State, rejection::JsonRejection},
    http::{HeaderMap, Method, StatusCode, header, request::Parts},
    response::{AppendHeaders, IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use sqlx::{PgPool, Row, postgres::PgRow};
use uuid::Uuid;

use crate::{config::Config, security, settings};

const COOKIE: &str = "bm_refresh";
const ACCESS_TTL: u64 = 900;
const MFA_TTL: u64 = 300;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub config: Arc<Config>,
    limiter: Arc<Mutex<HashMap<(IpAddr, &'static str), (Instant, u32)>>>,
}

impl AppState {
    pub fn new(pool: PgPool, config: Config) -> Self {
        Self { pool, config: Arc::new(config), limiter: Arc::default() }
    }

    /// Höchstens 10 Versuche je Minute und Adresse, wie im großen Board.
    fn limit(&self, ip: IpAddr, route: &'static str) -> Result<(), ApiError> {
        const WINDOW: Duration = Duration::from_secs(60);
        let mut map = self.limiter.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if map.len() > 1000 {
            map.retain(|_, (start, _)| now.duration_since(*start) < WINDOW);
        }
        let entry = map.entry((ip, route)).or_insert((now, 0));
        if now.duration_since(entry.0) >= WINDOW {
            *entry = (now, 0);
        }
        entry.1 += 1;
        if entry.1 > 10 {
            return Err(ApiError::new(StatusCode::TOO_MANY_REQUESTS, "rate_limited", "Zu viele Versuche – bitte eine Minute warten"));
        }
        Ok(())
    }
}

/* ---------- Fehler ---------- */

pub struct ApiError(StatusCode, &'static str, Cow<'static, str>);

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<Cow<'static, str>>) -> Self {
        Self(status, code, message.into())
    }

    const fn fixed(status: StatusCode, code: &'static str, message: &'static str) -> Self {
        Self(status, code, Cow::Borrowed(message))
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1, "message": self.2 }))).into_response()
    }
}

fn internal(err: impl std::fmt::Display) -> ApiError {
    eprintln!("Serverfehler: {err}");
    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Interner Fehler")
}

impl From<sqlx::Error> for ApiError {
    fn from(err: sqlx::Error) -> Self {
        // Fehler, die aus der Eingabe folgen, als verständliche Meldung statt als Serverfehler
        let message = match err.as_database_error().and_then(|e| e.code()).as_deref() {
            Some("23505") => "Das gibt es schon (E-Mail-Adresse oder Name ist vergeben)",
            Some("23503") => "Die ausgewählte Rolle, Gruppe oder der Benutzer existiert nicht mehr",
            Some("22007" | "22008") => "Ungültiges Datum",
            _ => return internal(err),
        };
        Self::new(StatusCode::BAD_REQUEST, "invalid_request", message)
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(err: anyhow::Error) -> Self {
        internal(err)
    }
}

const BAD_CREDENTIALS: ApiError = ApiError::fixed(StatusCode::UNAUTHORIZED, "invalid_credentials", "E-Mail oder Passwort falsch");
const NO_SESSION: ApiError = ApiError::fixed(StatusCode::UNAUTHORIZED, "no_session", "Sitzung ungültig");
const UNAUTHENTICATED: ApiError = ApiError::fixed(StatusCode::UNAUTHORIZED, "token_expired", "Sitzung abgelaufen");

/* ---------- Angaben zur Anfrage ---------- */

/// Adresse und Browser des Besuchers.
pub struct Client {
    pub ip: IpAddr,
    agent: String,
}

impl FromRequestParts<AppState> for Client {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let ConnectInfo(addr) =
            ConnectInfo::<SocketAddr>::from_request_parts(parts, state).await.map_err(|e| internal(e.body_text()))?;
        let mut ip = addr.ip();
        // Nur der letzte Eintrag stammt vom eigenen Proxy, alles davor kann der Besucher erfinden
        if state.config.trust_proxy
            && let Some(forwarded) = parts.headers.get_all("x-forwarded-for").iter().next_back().and_then(|v| v.to_str().ok())
            && let Some(last) = forwarded.rsplit(',').next().and_then(|a| a.trim().parse().ok())
        {
            ip = last;
        }
        let agent = header_text(&parts.headers, header::USER_AGENT.as_str()).unwrap_or_default();
        Ok(Self { ip, agent: agent.chars().take(250).collect() })
    }
}

fn header_text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

fn refresh_cookie(headers: &HeaderMap) -> Option<&str> {
    header_text(headers, header::COOKIE.as_str())?
        .split(';')
        .filter_map(|part| part.trim().split_once('='))
        .find_map(|(name, value)| (name == COOKIE && !value.is_empty()).then_some(value))
}

fn set_cookie(config: &Config, value: &str, max_age: i64) -> String {
    let secure = if config.secure_cookies { "; Secure" } else { "" };
    format!("{COOKIE}={value}; Path=/api/auth; HttpOnly; SameSite=Strict; Max-Age={max_age}{secure}")
}

pub type Body = Result<Json<Value>, JsonRejection>;

fn field<'a>(body: &'a Value, name: &str, max: usize) -> Result<&'a str, ApiError> {
    body.get(name)
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty() && v.len() <= max)
        .ok_or(ApiError::new(StatusCode::BAD_REQUEST, "invalid_request", "Eingabe unvollständig"))
}

pub fn body(body: Body) -> Result<Value, ApiError> {
    body.map(|Json(v)| v).map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_request", "Ungültige Anfrage"))
}

/* ---------- Konto und Sitzung ---------- */

struct User {
    id: Uuid,
    name: String,
    password_hash: Option<String>,
    totp_enabled: bool,
    totp_secret_enc: Option<String>,
    status: String,
    locked: bool,
    expired: bool,
}

/// `$1` ist der Suchwert, `$2` die Zeitzone für den Zugangsablauf (gültig bis einschließlich Ablaufdatum).
const USER_COLUMNS: &str = "SELECT id, name, password_hash, totp_enabled, totp_secret_enc, status, \
    coalesce(locked_until > now(), false) AS locked, \
    coalesce(expires_at < (now() AT TIME ZONE $2)::date, false) AS expired \
    FROM users WHERE deleted_at IS NULL AND ";

impl User {
    fn read(row: PgRow) -> sqlx::Result<Self> {
        Ok(Self {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
            password_hash: row.try_get("password_hash")?,
            totp_enabled: row.try_get("totp_enabled")?,
            totp_secret_enc: row.try_get("totp_secret_enc")?,
            status: row.try_get("status")?,
            locked: row.try_get("locked")?,
            expired: row.try_get("expired")?,
        })
    }
}

/// Ein Eintrag im Audit-Log. Ein Fehler dabei bricht die eigentliche Aktion nicht ab.
pub async fn audit_as(pool: &PgPool, user: Uuid, ip: IpAddr, action: &str, entity: &str, id: Option<Uuid>, details: Option<Value>) {
    let result = sqlx::query(
        "INSERT INTO audit_log (user_id, user_name, action, entity, entity_id, ip, details) \
         SELECT id, name, $2, $3, $4, $5, $6::jsonb FROM users WHERE id = $1",
    )
    .bind(user)
    .bind(action)
    .bind(entity)
    .bind(id.map(|i| i.to_string()))
    .bind(ip.to_string())
    .bind(details.map(|d| d.to_string()))
    .execute(pool)
    .await;
    if let Err(err) = result {
        eprintln!("Audit-Log: {err}");
    }
}

async fn audit(pool: &PgPool, user: &User, client: &Client, action: &str, details: Option<Value>) {
    let result = sqlx::query(
        "INSERT INTO audit_log (user_id, user_name, action, entity, entity_id, ip, details) \
         VALUES ($1, $2, $3, 'user', $4, $5, $6::text::jsonb)",
    )
    .bind(user.id)
    .bind(&user.name)
    .bind(action)
    .bind(user.id.to_string())
    .bind(client.ip.to_string())
    .bind(details.map(|d| d.to_string()))
    .execute(pool)
    .await;
    if let Err(err) = result {
        eprintln!("Audit-Log: {err}");
    }
}

async fn login_failed(state: &AppState, user: &User, client: &Client) -> Result<(), ApiError> {
    let max = settings::number(&state.pool, "security.max_failed_logins", 5).await?;
    let minutes = settings::number(&state.pool, "security.lockout_minutes", 15).await?;
    let failed: i32 = sqlx::query_scalar(
        "UPDATE users SET failed_logins = failed_logins + 1, \
           locked_until = CASE WHEN failed_logins + 1 >= $2 THEN now() + make_interval(mins => $3) ELSE locked_until END \
         WHERE id = $1 RETURNING failed_logins",
    )
    .bind(user.id)
    .bind(max)
    .bind(minutes)
    .fetch_one(&state.pool)
    .await?;
    audit(&state.pool, user, client, "login.failed", Some(json!({ "failed": failed }))).await;
    Ok(())
}

async fn start_session(state: &AppState, user: &User, client: &Client) -> Result<Response, ApiError> {
    let days = settings::number(&state.pool, "security.session_days", 14).await?;
    let refresh = security::random_token()?;
    let session: Uuid = sqlx::query_scalar(
        "INSERT INTO sessions (user_id, refresh_hash, user_agent, ip, expires_at) \
         VALUES ($1, $2, $3, $4, now() + make_interval(days => $5)) RETURNING id",
    )
    .bind(user.id)
    .bind(security::sha256_hex(&refresh))
    .bind(&client.agent)
    .bind(client.ip.to_string())
    .bind(days)
    .fetch_one(&state.pool)
    .await?;
    sqlx::query("UPDATE users SET last_login_at = now(), failed_logins = 0, locked_until = NULL WHERE id = $1")
        .bind(user.id)
        .execute(&state.pool)
        .await?;
    Ok(tokens(state, user.id, session, &refresh, days))
}

fn tokens(state: &AppState, user: Uuid, session: Uuid, refresh: &str, days: i32) -> Response {
    let token = security::sign(&state.config.jwt_secret, "access", &user.to_string(), &session.to_string(), ACCESS_TTL);
    (
        AppendHeaders([(header::SET_COOKIE, set_cookie(&state.config, refresh, i64::from(days) * 86400))]),
        Json(json!({ "access_token": token, "expires_in": ACCESS_TTL })),
    )
        .into_response()
}

/* ---------- Adressen ---------- */

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/auth/config", get(public_config))
        .route("/auth/login", post(login))
        .route("/auth/2fa/login", post(second_factor))
        .route("/auth/refresh", post(refresh))
        .route("/auth/logout", post(logout))
        .route("/me", get(me))
        .fallback(async || ApiError::new(StatusCode::NOT_FOUND, "not_found", "Nicht gefunden"))
}

async fn public_config(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({
        // Registrieren kommt später; bis dahin auch dann nicht anbieten, wenn der Umzug es eingeschaltet mitbringt
        "registration": false,
        "app_name": settings::text(&state.pool, "general.app_name", "RP-Management-Board").await?,
        "maintenance": settings::flag(&state.pool, "general.maintenance").await?,
    })))
}

async fn login(State(state): State<AppState>, client: Client, payload: Body) -> Result<Response, ApiError> {
    state.limit(client.ip, "login")?;
    let payload = body(payload)?;
    let email = field(&payload, "email", 200)?.trim();
    let password = field(&payload, "password", 200)?.to_owned();
    let user = sqlx::query(sqlx::AssertSqlSafe(format!("{USER_COLUMNS}email = $1::citext")))
        .bind(email)
        .bind(&state.config.tz)
        .fetch_optional(&state.pool)
        .await?
        .map(User::read)
        .transpose()?;
    let Some(user) = user.filter(|u| u.password_hash.is_some()) else {
        security::verify_password(password, None).await?;
        return Err(BAD_CREDENTIALS);
    };
    if user.locked {
        return Err(ApiError::new(StatusCode::LOCKED, "locked", "Konto vorübergehend gesperrt – bitte später erneut versuchen"));
    }
    if !security::verify_password(password, user.password_hash.clone()).await? {
        login_failed(&state, &user, &client).await?;
        return Err(BAD_CREDENTIALS);
    }
    if user.status != "active" {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "inactive", "Konto ist nicht aktiv"));
    }
    if user.expired {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "expired", "Konto ist abgelaufen"));
    }
    if user.totp_enabled {
        let token = security::sign(&state.config.jwt_secret, "mfa", &user.id.to_string(), "-", MFA_TTL);
        return Ok(Json(json!({ "mfa_required": true, "mfa_token": token })).into_response());
    }
    let response = start_session(&state, &user, &client).await?;
    audit(&state.pool, &user, &client, "login", None).await;
    Ok(response)
}

async fn second_factor(State(state): State<AppState>, client: Client, payload: Body) -> Result<Response, ApiError> {
    state.limit(client.ip, "2fa")?;
    let payload = body(payload)?;
    let token = field(&payload, "mfa_token", 500)?;
    let code = field(&payload, "code", 20)?;
    let id = security::verify(&state.config.jwt_secret, "mfa", token)
        .and_then(|(user, _)| Uuid::parse_str(&user).ok())
        .ok_or(ApiError::new(StatusCode::UNAUTHORIZED, "mfa_expired", "Anmeldung abgelaufen, bitte neu starten"))?;
    let user = sqlx::query(sqlx::AssertSqlSafe(format!("{USER_COLUMNS}id = $1 AND status = 'active'")))
        .bind(id)
        .bind(&state.config.tz)
        .fetch_optional(&state.pool)
        .await?
        .map(User::read)
        .transpose()?
        .filter(|u| u.totp_enabled)
        .ok_or(ApiError::new(StatusCode::UNAUTHORIZED, "invalid", "Ungültig"))?;
    if user.expired {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "expired", "Konto ist abgelaufen"));
    }
    if user.locked {
        return Err(ApiError::new(StatusCode::LOCKED, "locked", "Konto vorübergehend gesperrt"));
    }
    let secret = user.totp_secret_enc.as_deref().and_then(|s| security::decrypt(&state.config.encryption_key, s));
    if secret.is_none() {
        eprintln!("2FA-Geheimnis nicht lesbar: ENCRYPTION_KEY muss der des großen Boards sein.");
    }
    let mut ok = secret.is_some_and(|s| security::totp_valid(&s, code, security::unix_now()));
    if !ok {
        // Ein Wiederherstellungscode gilt genau einmal
        ok = sqlx::query(
            "UPDATE recovery_codes SET used_at = now() WHERE user_id = $1 AND code_hash = $2 AND used_at IS NULL",
        )
        .bind(user.id)
        .bind(security::sha256_hex(&code.trim().to_lowercase()))
        .execute(&state.pool)
        .await?
        .rows_affected()
            > 0;
    }
    if !ok {
        login_failed(&state, &user, &client).await?;
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "invalid_code", "Code ungültig"));
    }
    let response = start_session(&state, &user, &client).await?;
    audit(&state.pool, &user, &client, "login", Some(json!({ "mfa": true }))).await;
    Ok(response)
}

// Ohne Limit: Jedes Neuladen ruft das auf, und das Token ist nicht erratbar
async fn refresh(State(state): State<AppState>, client: Client, headers: HeaderMap) -> Result<Response, ApiError> {
    let old = refresh_cookie(&headers).ok_or(NO_SESSION)?;
    let next = security::random_token()?;
    // Ein Schritt: Von zwei gleichzeitigen Anfragen gewinnt genau eine. Die andere löscht das Cookie nicht,
    // sonst wäre auch die gewonnene Sitzung weg.
    let row: Option<(Uuid, Uuid)> = sqlx::query_as(
        "UPDATE sessions s SET refresh_hash = $2, last_seen_at = now(), ip = $3 FROM users u \
         WHERE s.refresh_hash = $1 AND s.revoked_at IS NULL AND s.expires_at > now() AND u.id = s.user_id \
           AND u.status = 'active' AND u.deleted_at IS NULL \
           AND NOT coalesce(u.expires_at < (now() AT TIME ZONE $4)::date, false) \
         RETURNING s.user_id, s.id",
    )
    .bind(security::sha256_hex(old))
    .bind(security::sha256_hex(&next))
    .bind(client.ip.to_string())
    .bind(&state.config.tz)
    .fetch_optional(&state.pool)
    .await?;
    let (user, session) = row.ok_or(NO_SESSION)?;
    let days = settings::number(&state.pool, "security.session_days", 14).await?;
    Ok(tokens(&state, user, session, &next, days))
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Result<Response, ApiError> {
    if let Some(token) = refresh_cookie(&headers) {
        sqlx::query("UPDATE sessions SET revoked_at = now() WHERE refresh_hash = $1")
            .bind(security::sha256_hex(token))
            .execute(&state.pool)
            .await?;
    }
    Ok((AppendHeaders([(header::SET_COOKIE, set_cookie(&state.config, "", 0))]), Json(json!({ "ok": true }))).into_response())
}

/// Angemeldeter Benutzer. Jede geschützte Adresse nimmt diesen Parameter; er prüft Token, Sitzung und Konto.
pub struct Auth {
    pub user: Uuid,
}

impl FromRequestParts<AppState> for Auth {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let (user, session) = header_text(&parts.headers, header::AUTHORIZATION.as_str())
            .and_then(|h| h.strip_prefix("Bearer "))
            .and_then(|t| security::verify(&state.config.jwt_secret, "access", t))
            .and_then(|(u, s)| Some((Uuid::parse_str(&u).ok()?, Uuid::parse_str(&s).ok()?)))
            .ok_or(UNAUTHENTICATED)?;
        let active: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM sessions s JOIN users u ON u.id = s.user_id \
             WHERE s.id = $1 AND u.id = $2 AND s.revoked_at IS NULL AND s.expires_at > now() \
               AND u.status = 'active' AND u.deleted_at IS NULL \
               AND NOT coalesce(u.expires_at < (now() AT TIME ZONE $3)::date, false))",
        )
        .bind(session)
        .bind(user)
        .bind(&state.config.tz)
        .fetch_one(&state.pool)
        .await?;
        if !active {
            return Err(ApiError::new(StatusCode::UNAUTHORIZED, "session_revoked", "Sitzung beendet"));
        }
        // Im Wartungsmodus darf nur noch die Administration etwas ändern
        if !matches!(parts.method, Method::GET | Method::HEAD)
            && settings::flag(&state.pool, "general.maintenance").await?
            && !permissions_of(&state.pool, user).await?.iter().any(|p| p == "admin:access")
        {
            let message = settings::text(&state.pool, "general.maintenance_message", "Wartungsarbeiten – bitte später erneut versuchen.").await?;
            return Err(ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "maintenance", message));
        }
        Ok(Self { user })
    }
}

/// Rollen eines Benutzers: direkt zugewiesen oder über eine Gruppe.
const ROLE_IDS: &str = "SELECT role_id FROM user_roles WHERE user_id = $1 \
    UNION SELECT gr.role_id FROM group_roles gr JOIN group_members gm ON gm.group_id = gr.group_id WHERE gm.user_id = $1";

/// Rechte eines Benutzers, bei jeder Anfrage frisch: Eine entzogene Rolle wirkt sofort.
pub async fn permissions_of(pool: &PgPool, user: Uuid) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT DISTINCT p.key FROM permissions p JOIN role_permissions rp ON rp.permission_id = p.id \
         WHERE rp.role_id IN ({ROLE_IDS}) ORDER BY 1"
    )))
    .bind(user)
    .fetch_all(pool)
    .await
}

async fn me(State(state): State<AppState>, auth: Auth) -> Result<Json<Value>, ApiError> {
    let user: String = sqlx::query_scalar(
        "SELECT jsonb_build_object('id', id, 'email', email::text, 'name', name, 'locale', locale, 'currency', currency, \
           'timezone', timezone, 'week_start', week_start, 'theme', theme, 'accent', accent, \
           'totp_enabled', totp_enabled, 'last_login_at', last_login_at, 'dashboard', ui_prefs->'dashboard')::text FROM users WHERE id = $1",
    )
    .bind(auth.user)
    .fetch_one(&state.pool)
    .await?;
    let permissions = permissions_of(&state.pool, auth.user).await?;
    let roles: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT name FROM roles WHERE id IN ({ROLE_IDS}) ORDER BY name"
    )))
    .bind(auth.user)
    .fetch_all(&state.pool)
    .await?;
    let user: Value = serde_json::from_str(&user).map_err(internal)?;
    Ok(Json(json!({ "user": user, "permissions": permissions, "roles": roles })))
}
