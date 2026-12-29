//! Organisationen (Code und API: `team`): Mitglieder mit Rang und Gruppen, Rechte je Funktion. Adressen und Regeln wie
//! im großen Board (`routes/teams.js`): Inhaber dürfen alles. Alle anderen verwalten nur Mitglieder und Ränge unter dem
//! eigenen Rang und vergeben nie mehr, als sie selbst haben.
//!
//! Jede Änderung läuft in einer Transaktion, die zuerst die Organisation sperrt und danach die handelnde Person lädt.
//! So kann sich zwischen Prüfung und Speichern nichts ändern, und ihre Stufen stammen von vor der Änderung.

use std::{collections::HashMap, net::IpAddr};

use axum::{
    Json, Router,
    extract::{FromRequestParts, Path, State},
    http::{StatusCode, request::Parts},
    routing::{delete, get, patch, post},
};
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgConnection, Postgres, Transaction};
use uuid::Uuid;

use crate::{
    admin::{id_of, ids, invalid, not_found, optional_text, text},
    auth::{ApiError, AppState, Auth, Body, Client, audit_as, body, permissions_of},
    finance, org,
};

type Answer = Result<Json<Value>, ApiError>;
type Levels = HashMap<String, i16>;
type Tx = Transaction<'static, Postgres>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/teams/catalog", get(catalog))
        .route("/teams", get(teams).post(create_team))
        .route("/teams/{id}", patch(update_team).delete(delete_team))
        .route("/teams/{id}/contents", get(contents))
        .route("/teams/{id}/members", post(add_member))
        .route("/teams/{id}/members/{uid}", patch(update_member).delete(remove_member))
        .route("/teams/{id}/members/{uid}/levels", get(member_levels))
        .route("/teams/{id}/ranks", post(create_rank))
        .route("/team-ranks/{id}", patch(update_rank).delete(delete_rank))
        .route("/teams/{id}/groups", post(create_group))
        .route("/team-groups/{id}", delete(delete_group).patch(update_group))
        .route("/teams/{id}/permissions", get(permissions).put(set_permission))
}

/* ---------- Zugriff ---------- */

/// Angemeldete Person mit ihren appweiten Rechten.
pub struct Who {
    pub user: Uuid,
    rights: Vec<String>,
    pub ip: IpAddr,
}

impl FromRequestParts<AppState> for Who {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let client = Client::from_request_parts(parts, state).await?;
        let auth = Auth::from_request_parts(parts, state).await?;
        let rights = permissions_of(&state.pool, auth.user).await?;
        Ok(Self { user: auth.user, rights, ip: client.ip })
    }
}

impl Who {
    pub fn need(&self, right: &str) -> Result<(), ApiError> {
        if self.rights.iter().any(|r| r == right) { Ok(()) } else { Err(forbidden("Keine Berechtigung")) }
    }

    async fn audit(&self, state: &AppState, action: &str, team: Uuid, details: Value) {
        audit_as(&state.pool, self.user, self.ip, action, "team", Some(team), Some(details)).await;
    }
}

pub fn forbidden(message: impl Into<std::borrow::Cow<'static, str>>) -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, "forbidden", message)
}

/// Stellung der handelnden Person in einer Organisation.
struct Actor {
    user: Uuid,
    team: Uuid,
    owner: bool,
    /// Position des eigenen Rangs; ohne Rang steht man unter allen (`None` ist der kleinste Wert).
    position: Option<i32>,
    levels: Levels,
}

impl Actor {
    fn need(&self, level: i16) -> Result<(), ApiError> {
        if self.owner || self.levels.get("members").copied().unwrap_or(0) >= level {
            return Ok(());
        }
        Err(forbidden(if level >= org::MANAGE {
            "Ränge, Gruppen und Rechte darfst du in dieser Organisation nicht verwalten"
        } else {
            "Mitglieder darfst du in dieser Organisation nicht verwalten"
        }))
    }

    fn need_owner(&self) -> Result<(), ApiError> {
        if self.owner { Ok(()) } else { Err(forbidden("Nur Inhaber der Organisation dürfen das")) }
    }

    fn below(&self, position: Option<i32>) -> bool {
        self.owner || position < self.position
    }

    /// Ein Mitglied verwalten: Inhaber jeden, sonst nur Nicht-Inhaber unter dem eigenen Rang.
    fn manages(&self, target: &Member) -> Result<(), ApiError> {
        if self.owner {
            return Ok(());
        }
        if target.user == self.user {
            return Err(forbidden("Deinen eigenen Rang und deine Gruppen ändert jemand über dir"));
        }
        if target.owner || !self.below(target.position) {
            return Err(forbidden("Du kannst nur Mitglieder unter deinem Rang verwalten"));
        }
        Ok(())
    }

    /// Niemand gibt mehr, als er selbst hat: Jede gestiegene Stufe muss innerhalb der eigenen liegen.
    /// Ohne `before` zählt jede Stufe als neu.
    fn within(&self, before: Option<&Levels>, after: &Levels) -> Result<(), ApiError> {
        if self.owner {
            return Ok(());
        }
        for m in org::MODULES {
            let new = after.get(m.key).copied().unwrap_or(0);
            let old = before.and_then(|b| b.get(m.key)).copied().unwrap_or(0);
            if new > old && new > self.levels.get(m.key).copied().unwrap_or(0) {
                return Err(forbidden(format!("Du kannst bei „{}“ nicht mehr vergeben, als du selbst hast", m.label)));
            }
        }
        Ok(())
    }

    /// Rang oder Gruppe zuweisen oder bearbeiten: Sie dürfen nicht mehr bringen, als die handelnde Person hat.
    async fn may_grant(&self, db: &mut PgConnection, column: &'static str, id: Uuid) -> Result<(), ApiError> {
        if self.owner {
            return Ok(());
        }
        self.within(None, &subject_levels(db, column, id).await?)
    }
}

/// Wirksame Stufen eines Mitglieds für alle Funktionen.
async fn levels_of(db: &mut PgConnection, team: Uuid, user: Uuid) -> sqlx::Result<Levels> {
    let keys: Vec<&str> = org::MODULES.iter().map(|m| m.key).collect();
    let rows: Vec<(String, i16)> = sqlx::query_as("SELECT m, team_level($1, $2, m) FROM unnest($3::text[]) AS m")
        .bind(team)
        .bind(user)
        .bind(keys)
        .fetch_all(db)
        .await?;
    Ok(rows.into_iter().collect())
}

/// Eingetragene Stufen eines Rangs, einer Gruppe oder eines Mitglieds. `column` ist immer ein fester Text.
async fn subject_levels(db: &mut PgConnection, column: &'static str, id: Uuid) -> sqlx::Result<Levels> {
    let sql = format!("SELECT module, level FROM team_permissions WHERE {column} = $1 AND scope_id IS NULL");
    let rows: Vec<(String, i16)> = sqlx::query_as(AssertSqlSafe(sql)).bind(id).fetch_all(db).await?;
    Ok(rows.into_iter().collect())
}

fn no_team() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", "Organisation nicht gefunden")
}

/// Sperrt die Organisation bis zum Ende der Transaktion und lädt die handelnde Person. Nichtmitglieder sehen nichts.
async fn enter(state: &AppState, team: Uuid, user: Uuid) -> Result<(Tx, Actor), ApiError> {
    let mut tx = state.pool.begin().await?;
    sqlx::query("SELECT id FROM teams WHERE id = $1 FOR NO KEY UPDATE").bind(team).fetch_optional(&mut *tx).await?;
    let member: Option<(bool, Option<i32>)> = sqlx::query_as(
        "SELECT m.is_owner, r.position FROM team_members m LEFT JOIN team_ranks r ON r.id = m.rank_id \
         WHERE m.team_id = $1 AND m.user_id = $2",
    )
    .bind(team)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?;
    let (owner, position) = member.ok_or_else(no_team)?;
    let levels = levels_of(&mut tx, team, user).await?;
    Ok((tx, Actor { user, team, owner, position, levels }))
}

struct Member {
    user: Uuid,
    owner: bool,
    rank: Option<Uuid>,
    position: Option<i32>,
}

/// Gelöschte Konten bleiben in `team_members` stehen, zählen aber nirgends mehr.
async fn member(db: &mut PgConnection, team: Uuid, user: Uuid) -> Result<Member, ApiError> {
    let row: Option<(bool, Option<Uuid>, Option<i32>)> = sqlx::query_as(
        "SELECT m.is_owner, m.rank_id, r.position FROM team_members m JOIN users u ON u.id = m.user_id AND u.deleted_at IS NULL \
         LEFT JOIN team_ranks r ON r.id = m.rank_id WHERE m.team_id = $1 AND m.user_id = $2",
    )
    .bind(team)
    .bind(user)
    .fetch_optional(db)
    .await?;
    let (owner, rank, position) = row.ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "not_found", "Mitglied nicht gefunden"))?;
    Ok(Member { user, owner, rank, position })
}

async fn rank_position(db: &mut PgConnection, team: Uuid, rank: Uuid) -> Result<i32, ApiError> {
    sqlx::query_scalar("SELECT position FROM team_ranks WHERE id = $1 AND team_id = $2")
        .bind(rank)
        .bind(team)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| invalid("Rang gehört nicht zu dieser Organisation"))
}

/// Mindestens ein Inhaber muss handeln können.
async fn keep_an_owner(db: &mut PgConnection, team: Uuid, without: Uuid) -> Result<(), ApiError> {
    let other: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM team_members m JOIN users u ON u.id = m.user_id \
         WHERE m.team_id = $1 AND m.is_owner AND m.user_id <> $2 AND u.deleted_at IS NULL AND u.status = 'active')",
    )
    .bind(team)
    .bind(without)
    .fetch_one(db)
    .await?;
    if other { Ok(()) } else { Err(invalid("Die Organisation braucht mindestens einen aktiven Inhaber")) }
}

fn taken(err: sqlx::Error, message: &'static str) -> ApiError {
    if err.as_database_error().is_some_and(|e| e.is_unique_violation()) { invalid(message) } else { err.into() }
}

const RANK_TAKEN: &str = "Einen Rang mit diesem Namen gibt es schon";
const GROUP_TAKEN: &str = "Eine Gruppe mit diesem Namen gibt es schon";

fn ok() -> Answer {
    Ok(Json(json!({ "ok": true })))
}

/* ---------- Organisationen ---------- */

async fn catalog(who: Who) -> Answer {
    who.need("team:read")?;
    Ok(Json(org::catalog()))
}

/// Eigene Organisationen. Ränge, Gruppen und Mitglieder sieht nur, wer bei „Mitglieder & Ränge“ mindestens lesen darf.
async fn teams(State(state): State<AppState>, who: Who) -> Answer {
    who.need("team:read")?;
    let keys: Vec<&str> = org::MODULES.iter().map(|m| m.key).collect();
    let text: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(to_jsonb(x)), '[]')::text FROM ( \
           SELECT t.id, t.name, t.status, m.is_owner, m.rank_id, r.name AS rank_name, r.position AS rank_position, \
             (SELECT jsonb_object_agg(k, team_level(t.id, $1, k)) FROM unnest($2::text[]) AS k) AS levels, \
             ARRAY(SELECT group_id FROM team_group_members WHERE team_id = t.id AND user_id = $1) AS group_ids, \
             CASE WHEN s.see THEN (SELECT coalesce(jsonb_agg(to_jsonb(a) ORDER BY a.position DESC), '[]') FROM ( \
               SELECT k.id, k.name, k.position, (SELECT count(*) FROM team_members tm JOIN users u ON u.id = tm.user_id \
                 WHERE tm.rank_id = k.id AND u.deleted_at IS NULL) AS members FROM team_ranks k WHERE k.team_id = t.id) a) ELSE '[]' END AS ranks, \
             CASE WHEN s.see THEN (SELECT coalesce(jsonb_agg(to_jsonb(b) ORDER BY lower(b.name)), '[]') FROM ( \
               SELECT g.id, g.name, g.description, ARRAY(SELECT gm.user_id FROM team_group_members gm JOIN users u ON u.id = gm.user_id \
                 WHERE gm.group_id = g.id AND u.deleted_at IS NULL) AS member_ids FROM team_groups g WHERE g.team_id = t.id) b) ELSE '[]' END AS groups, \
             CASE WHEN s.see THEN (SELECT coalesce(jsonb_agg(to_jsonb(c) ORDER BY c.is_owner DESC, c.rank_position DESC NULLS LAST, lower(c.name)), '[]') FROM ( \
               SELECT u.id, u.name, tm.is_owner, tm.rank_id, k.name AS rank_name, k.position AS rank_position, \
                 ARRAY(SELECT gm.group_id FROM team_group_members gm WHERE gm.team_id = t.id AND gm.user_id = u.id) AS group_ids \
               FROM team_members tm JOIN users u ON u.id = tm.user_id AND u.deleted_at IS NULL LEFT JOIN team_ranks k ON k.id = tm.rank_id \
               WHERE tm.team_id = t.id) c) ELSE '[]' END AS members \
           FROM teams t JOIN team_members m ON m.team_id = t.id AND m.user_id = $1 LEFT JOIN team_ranks r ON r.id = m.rank_id \
           CROSS JOIN LATERAL (SELECT team_level(t.id, $1, 'members') >= 2 AS see) s \
           ORDER BY t.status, lower(t.name), t.id) x",
    )
    .bind(who.user)
    .bind(keys)
    .fetch_one(&state.pool)
    .await?;
    let mut list: Value = serde_json::from_str(&text).map_err(anyhow::Error::from)?;
    let me = who.user.to_string();
    for team in list.as_array_mut().into_iter().flatten() {
        mark_manageable(team, &me);
    }
    Ok(Json(list))
}

/// Hilft der Oberfläche, nur mögliche Knöpfe zu zeigen; geprüft wird beim Speichern erneut.
fn mark_manageable(team: &mut Value, me: &str) {
    let owner = team["is_owner"] == true;
    let own = team["rank_position"].as_i64();
    let may_members = team["levels"]["members"].as_i64().unwrap_or(0) >= i64::from(org::WRITE);
    let may_ranks = team["levels"]["members"].as_i64().unwrap_or(0) >= i64::from(org::MANAGE);
    for rank in team["ranks"].as_array_mut().into_iter().flatten() {
        let below = owner || rank["position"].as_i64() < own;
        rank["manageable"] = json!(below);
        rank["editable"] = json!(below && may_ranks);
    }
    for m in team["members"].as_array_mut().into_iter().flatten() {
        let allowed = owner || (m["id"] != me && m["is_owner"] != true && m["rank_position"].as_i64() < own);
        m["manageable"] = json!(may_members && allowed);
    }
}

async fn create_team(State(state): State<AppState>, who: Who, payload: Body) -> Answer {
    who.need("team:create")?;
    let name = text(&body(payload)?, "name", "Name", 100)?;
    let mut tx = state.pool.begin().await?;
    let id: Uuid = sqlx::query_scalar("INSERT INTO teams (name, owner_id) VALUES ($1, $2) RETURNING id")
        .bind(&name)
        .bind(who.user)
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query("SELECT seed_team_ranks($1)").bind(id).execute(&mut *tx).await?;
    sqlx::query(
        "INSERT INTO team_members (team_id, user_id, is_owner, rank_id) \
         SELECT $1, $2, true, id FROM team_ranks WHERE team_id = $1 ORDER BY position DESC LIMIT 1",
    )
    .bind(id)
    .bind(who.user)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    who.audit(&state, "team.created", id, json!({ "name": name })).await;
    Ok(Json(json!({ "id": id.to_string() })))
}

async fn update_team(State(state): State<AppState>, who: Who, Path(id): Path<String>, payload: Body) -> Answer {
    who.need("team:update")?;
    let (mut tx, actor) = enter(&state, id_of(&id)?, who.user).await?;
    actor.need_owner()?;
    let payload = body(payload)?;
    let name = payload.get("name").map(|_| text(&payload, "name", "Name", 100)).transpose()?;
    let status = payload
        .get("status")
        .map(|v| v.as_str().filter(|s| ["active", "archived"].contains(s)).ok_or_else(|| invalid("Status ist ungültig")))
        .transpose()?;
    sqlx::query("UPDATE teams SET name = coalesce($2, name), status = coalesce($3, status) WHERE id = $1")
        .bind(actor.team)
        .bind(&name)
        .bind(status)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    who.audit(&state, "team.updated", actor.team, json!({ "name": name, "status": status })).await;
    ok()
}

/// Was mit der Organisation gelöscht wird. Vieles davon hat in Lite noch keine Seite (z. B. nach dem Umzug).
async fn contents(State(state): State<AppState>, who: Who, Path(id): Path<String>) -> Answer {
    who.need("team:read")?;
    let (mut tx, actor) = enter(&state, id_of(&id)?, who.user).await?;
    actor.need_owner()?;
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT label, n FROM (VALUES \
           (1, 'Konten samt Buchungen', (SELECT count(*) FROM budgets WHERE team_id = $1)), \
           (2, 'Stundenzettel-Projekte', (SELECT count(*) FROM work_projects WHERE team_id = $1)), \
           (3, 'Termine', (SELECT count(*) FROM calendar_events WHERE team_id = $1)), \
           (4, 'Notizen', (SELECT count(*) FROM notes WHERE team_id = $1)), \
           (5, 'ToDos', (SELECT count(*) FROM todos WHERE team_id = $1)), \
           (6, 'Laufstrecken', (SELECT count(*) FROM sport_routes WHERE team_id = $1)), \
           (7, 'Fahrzeuge', (SELECT count(*) FROM vehicles WHERE team_id = $1)), \
           (8, 'Häuser', (SELECT count(*) FROM properties WHERE team_id = $1)), \
           (9, 'Schlüssel', (SELECT count(*) FROM keys WHERE team_id = $1)), \
           (10, 'Personenakten', (SELECT count(*) FROM person_files WHERE team_id = $1)), \
           (11, 'Akteneinträge', (SELECT count(*) FROM person_file_entries WHERE team_id = $1)), \
           (12, 'Lizenzarten samt Lizenzen', (SELECT count(*) FROM license_types WHERE team_id = $1)), \
           (13, 'Fuhrpark-Fahrzeuge', (SELECT count(*) FROM fleet_vehicles WHERE team_id = $1)), \
           (14, 'Fuhrpark-Gruppen', (SELECT count(*) FROM fleet_groups WHERE team_id = $1)), \
           (15, 'Kontrollrunden', (SELECT count(*) FROM fleet_checks WHERE team_id = $1)) \
         ) AS v(sort, label, n) WHERE n > 0 ORDER BY sort",
    )
    .bind(actor.team)
    .fetch_all(&mut *tx)
    .await?;
    Ok(Json(rows.into_iter().map(|(label, count)| json!({ "label": label, "count": count })).collect()))
}

async fn delete_team(State(state): State<AppState>, who: Who, Path(id): Path<String>) -> Answer {
    who.need("team:delete")?;
    let (mut tx, actor) = enter(&state, id_of(&id)?, who.user).await?;
    actor.need_owner()?;
    let budgets: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM budgets WHERE team_id = $1 FOR UPDATE").bind(actor.team).fetch_all(&mut *tx).await?;
    let files = finance::release_accounts(&mut tx, &budgets).await?;
    let name: String = sqlx::query_scalar("DELETE FROM teams WHERE id = $1 RETURNING name").bind(actor.team).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    finance::remove_files(&files).await;
    who.audit(&state, "team.deleted", actor.team, json!({ "name": name })).await;
    ok()
}

/* ---------- Mitglieder ---------- */

fn optional_id(payload: &Value, name: &str) -> Result<Option<Uuid>, ApiError> {
    match payload.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_str().and_then(|t| Uuid::parse_str(t).ok()).map(Some).ok_or_else(|| invalid("Auswahl ist ungültig")),
    }
}

async fn add_member(State(state): State<AppState>, who: Who, Path(id): Path<String>, payload: Body) -> Answer {
    who.need("team:update")?;
    let (mut tx, actor) = enter(&state, id_of(&id)?, who.user).await?;
    actor.need(org::WRITE)?;
    let payload = body(payload)?;
    let email = text(&payload, "email", "E-Mail", 200)?;
    let rank: Uuid = match optional_id(&payload, "rank_id")? {
        Some(rank) => rank,
        None => sqlx::query_scalar("SELECT id FROM team_ranks WHERE team_id = $1 ORDER BY position LIMIT 1")
            .bind(actor.team)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| invalid("Lege zuerst einen Rang an"))?,
    };
    let position = rank_position(&mut tx, actor.team, rank).await?;
    if !actor.below(Some(position)) {
        return Err(forbidden("Du kannst nur Ränge unter deinem eigenen vergeben"));
    }
    actor.may_grant(&mut tx, "rank_id", rank).await?;
    let user: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = $1::citext AND status = 'active' AND deleted_at IS NULL")
        .bind(&email)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| invalid("Zu dieser E-Mail gibt es kein aktives Konto. Ein Admin muss es zuerst anlegen."))?;
    let added = sqlx::query("INSERT INTO team_members (team_id, user_id, rank_id) VALUES ($1, $2, $3) ON CONFLICT (team_id, user_id) DO NOTHING")
        .bind(actor.team)
        .bind(user)
        .bind(rank)
        .execute(&mut *tx)
        .await?;
    if added.rows_affected() == 0 {
        return Err(invalid("Die Person ist schon Mitglied – ändere stattdessen ihren Rang"));
    }
    tx.commit().await?;
    who.audit(&state, "team.member_added", actor.team, json!({ "user": user.to_string(), "rank": rank.to_string() })).await;
    ok()
}

/// Inhaber, Rang und Gruppen in einem: Scheitert ein Teil, bleibt alles, wie es war.
async fn update_member(State(state): State<AppState>, who: Who, Path((id, uid)): Path<(String, String)>, payload: Body) -> Answer {
    who.need("team:update")?;
    let (mut tx, actor) = enter(&state, id_of(&id)?, who.user).await?;
    let payload = body(payload)?;
    let target = member(&mut tx, actor.team, id_of(&uid)?).await?;
    let mut changed = serde_json::Map::new();

    if let Some(owner) = payload.get("is_owner").and_then(Value::as_bool)
        && owner != target.owner
    {
        actor.need_owner()?;
        if !owner {
            keep_an_owner(&mut tx, actor.team, target.user).await?;
        }
        sqlx::query("UPDATE team_members SET is_owner = $3 WHERE team_id = $1 AND user_id = $2")
            .bind(actor.team)
            .bind(target.user)
            .bind(owner)
            .execute(&mut *tx)
            .await?;
        changed.insert("is_owner".into(), json!(owner));
    }

    if let Some(rank) = optional_id(&payload, "rank_id")?
        && Some(rank) != target.rank
    {
        actor.need(org::WRITE)?;
        actor.manages(&target)?;
        let position = rank_position(&mut tx, actor.team, rank).await?;
        if !actor.below(Some(position)) {
            return Err(forbidden("Du kannst nur Ränge unter deinem eigenen vergeben"));
        }
        actor.may_grant(&mut tx, "rank_id", rank).await?;
        sqlx::query("UPDATE team_members SET rank_id = $3 WHERE team_id = $1 AND user_id = $2")
            .bind(actor.team)
            .bind(target.user)
            .bind(rank)
            .execute(&mut *tx)
            .await?;
        changed.insert("rank".into(), json!(rank.to_string()));
    }

    if let Some(wanted) = ids(&payload, "group_ids")? {
        actor.need(org::WRITE)?;
        actor.manages(&target)?;
        let current: Vec<Uuid> = sqlx::query_scalar("SELECT group_id FROM team_group_members WHERE team_id = $1 AND user_id = $2")
            .bind(actor.team)
            .bind(target.user)
            .fetch_all(&mut *tx)
            .await?;
        let valid: i64 = sqlx::query_scalar("SELECT count(*) FROM team_groups WHERE team_id = $1 AND id = ANY($2)")
            .bind(actor.team)
            .bind(&wanted)
            .fetch_one(&mut *tx)
            .await?;
        if valid != wanted.len() as i64 {
            return Err(invalid("Gruppe gehört nicht zu dieser Organisation"));
        }
        // Hinzufügen und Entfernen verlangen beide, dass die Gruppe nicht mehr darf als man selbst
        for group in wanted.iter().filter(|g| !current.contains(g)).chain(current.iter().filter(|g| !wanted.contains(g))) {
            actor.may_grant(&mut tx, "group_id", *group).await?;
        }
        sqlx::query("DELETE FROM team_group_members WHERE team_id = $1 AND user_id = $2")
            .bind(actor.team)
            .bind(target.user)
            .execute(&mut *tx)
            .await?;
        for group in &wanted {
            sqlx::query("INSERT INTO team_group_members (group_id, team_id, user_id) VALUES ($1, $2, $3)")
                .bind(group)
                .bind(actor.team)
                .bind(target.user)
                .execute(&mut *tx)
                .await?;
        }
        changed.insert("groups".into(), json!(wanted.iter().map(Uuid::to_string).collect::<Vec<_>>()));
    }

    tx.commit().await?;
    if !changed.is_empty() {
        changed.insert("user".into(), json!(target.user.to_string()));
        who.audit(&state, "team.member_updated", actor.team, Value::Object(changed)).await;
    }
    ok()
}

async fn remove_member(State(state): State<AppState>, who: Who, Path((id, uid)): Path<(String, String)>) -> Answer {
    who.need("team:read")?;
    let (mut tx, actor) = enter(&state, id_of(&id)?, who.user).await?;
    let target = member(&mut tx, actor.team, id_of(&uid)?).await?;
    let leaving = target.user == actor.user;
    if !leaving {
        actor.need(org::WRITE)?;
        actor.manages(&target)?;
    }
    if target.owner {
        keep_an_owner(&mut tx, actor.team, target.user).await?;
    }
    sqlx::query("DELETE FROM team_members WHERE team_id = $1 AND user_id = $2")
        .bind(actor.team)
        .bind(target.user)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let action = if leaving { "team.left" } else { "team.member_removed" };
    who.audit(&state, action, actor.team, json!({ "user": target.user.to_string() })).await;
    ok()
}

/// Was ein Mitglied tatsächlich darf, zur Anzeige neben persönlichen Rechten.
async fn member_levels(State(state): State<AppState>, who: Who, Path((id, uid)): Path<(String, String)>) -> Answer {
    who.need("team:read")?;
    let (mut tx, actor) = enter(&state, id_of(&id)?, who.user).await?;
    let user = id_of(&uid)?;
    if user != actor.user {
        actor.need(org::MANAGE)?;
    }
    member(&mut tx, actor.team, user).await?;
    Ok(Json(json!(levels_of(&mut tx, actor.team, user).await?)))
}

/* ---------- Ränge ---------- */

/// Neue Ränge kommen ganz nach unten und haben noch keine Rechte.
async fn create_rank(State(state): State<AppState>, who: Who, Path(id): Path<String>, payload: Body) -> Answer {
    who.need("team:update")?;
    let (mut tx, actor) = enter(&state, id_of(&id)?, who.user).await?;
    actor.need(org::MANAGE)?;
    let name = text(&body(payload)?, "name", "Name", 60)?;
    let rank: Uuid = sqlx::query_scalar(
        "INSERT INTO team_ranks (team_id, name, position) SELECT $1, $2, coalesce(min(position), 20) - 10 FROM team_ranks WHERE team_id = $1 RETURNING id",
    )
    .bind(actor.team)
    .bind(&name)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| taken(e, RANK_TAKEN))?;
    tx.commit().await?;
    who.audit(&state, "team.rank_created", actor.team, json!({ "rank": rank.to_string(), "name": name })).await;
    Ok(Json(json!({ "id": rank.to_string() })))
}

/// Organisation eines Rangs oder einer Gruppe; `table` ist immer ein fester Text.
async fn team_of(state: &AppState, table: &'static str, id: Uuid) -> Result<Uuid, ApiError> {
    let sql = format!("SELECT team_id FROM {table} WHERE id = $1");
    sqlx::query_scalar(AssertSqlSafe(sql)).bind(id).fetch_optional(&state.pool).await?.ok_or_else(not_found)
}

async fn update_rank(State(state): State<AppState>, who: Who, Path(id): Path<String>, payload: Body) -> Answer {
    who.need("team:update")?;
    let rank = id_of(&id)?;
    let (mut tx, actor) = enter(&state, team_of(&state, "team_ranks", rank).await?, who.user).await?;
    actor.need(org::MANAGE)?;
    let position = rank_position(&mut tx, actor.team, rank).await?;
    if !actor.below(Some(position)) {
        return Err(forbidden("Du kannst nur Ränge unter deinem eigenen ändern"));
    }
    let payload = body(payload)?;
    let name = payload.get("name").map(|_| text(&payload, "name", "Name", 60)).transpose()?;
    if let Some(name) = &name {
        sqlx::query("UPDATE team_ranks SET name = $2 WHERE id = $1")
            .bind(rank)
            .bind(name)
            .execute(&mut *tx)
            .await
            .map_err(|e| taken(e, RANK_TAKEN))?;
    }
    let direction = payload.get("move").and_then(Value::as_str);
    if let Some(direction) = direction {
        let (query, limit) = match direction {
            "up" => ("SELECT id, position FROM team_ranks WHERE team_id = $1 AND position > $2 ORDER BY position LIMIT 1", "Das ist schon der höchste Rang"),
            "down" => ("SELECT id, position FROM team_ranks WHERE team_id = $1 AND position < $2 ORDER BY position DESC LIMIT 1", "Das ist schon der niedrigste Rang"),
            _ => return Err(invalid("Richtung ist ungültig")),
        };
        let (other, other_position): (Uuid, i32) =
            sqlx::query_as(query).bind(actor.team).bind(position).fetch_optional(&mut *tx).await?.ok_or_else(|| invalid(limit))?;
        if !actor.below(Some(other_position)) {
            return Err(forbidden("Ein Rang kann nicht auf oder über deinen eigenen steigen"));
        }
        // Die Eindeutigkeit der Positionen wird erst beim Abschluss der Transaktion geprüft
        for (id, position) in [(rank, other_position), (other, position)] {
            sqlx::query("UPDATE team_ranks SET position = $2 WHERE id = $1").bind(id).bind(position).execute(&mut *tx).await?;
        }
    }
    tx.commit().await?;
    who.audit(&state, "team.rank_updated", actor.team, json!({ "rank": rank.to_string(), "name": name, "move": direction })).await;
    ok()
}

async fn delete_rank(State(state): State<AppState>, who: Who, Path(id): Path<String>) -> Answer {
    who.need("team:update")?;
    let rank = id_of(&id)?;
    let (mut tx, actor) = enter(&state, team_of(&state, "team_ranks", rank).await?, who.user).await?;
    actor.need(org::MANAGE)?;
    let position = rank_position(&mut tx, actor.team, rank).await?;
    if !actor.below(Some(position)) {
        return Err(forbidden("Du kannst nur Ränge unter deinem eigenen löschen"));
    }
    let used: i64 = sqlx::query_scalar("SELECT count(*) FROM team_members m JOIN users u ON u.id = m.user_id WHERE m.rank_id = $1 AND u.deleted_at IS NULL")
        .bind(rank)
        .fetch_one(&mut *tx)
        .await?;
    if used > 0 {
        let (who, them) = if used == 1 { ("einem Mitglied".to_owned(), "ihm") } else { (format!("{used} Mitgliedern"), "ihnen") };
        return Err(invalid(format!("Der Rang ist {who} zugewiesen – gib {them} zuerst einen anderen Rang")));
    }
    let name: String = sqlx::query_scalar("DELETE FROM team_ranks WHERE id = $1 RETURNING name").bind(rank).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    who.audit(&state, "team.rank_deleted", actor.team, json!({ "rank": rank.to_string(), "name": name })).await;
    ok()
}

/* ---------- Gruppen ---------- */

async fn create_group(State(state): State<AppState>, who: Who, Path(id): Path<String>, payload: Body) -> Answer {
    who.need("team:update")?;
    let (mut tx, actor) = enter(&state, id_of(&id)?, who.user).await?;
    actor.need(org::MANAGE)?;
    let payload = body(payload)?;
    let name = text(&payload, "name", "Name", 60)?;
    let description = optional_text(&payload, "description", "Beschreibung", 500)?;
    let group: Uuid = sqlx::query_scalar("INSERT INTO team_groups (team_id, name, description) VALUES ($1, $2, $3) RETURNING id")
        .bind(actor.team)
        .bind(&name)
        .bind(&description)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| taken(e, GROUP_TAKEN))?;
    tx.commit().await?;
    who.audit(&state, "team.group_created", actor.team, json!({ "group": group.to_string(), "name": name })).await;
    Ok(Json(json!({ "id": group.to_string() })))
}

/// Gruppe bearbeiten oder löschen darf nur, wer mindestens dasselbe hat wie sie.
async fn enter_group(state: &AppState, who: &Who, id: &str) -> Result<(Tx, Actor, Uuid), ApiError> {
    who.need("team:update")?;
    let group = id_of(id)?;
    let (mut tx, actor) = enter(state, team_of(state, "team_groups", group).await?, who.user).await?;
    actor.need(org::MANAGE)?;
    actor.may_grant(&mut tx, "group_id", group).await?;
    Ok((tx, actor, group))
}

async fn update_group(State(state): State<AppState>, who: Who, Path(id): Path<String>, payload: Body) -> Answer {
    let (mut tx, actor, group) = enter_group(&state, &who, &id).await?;
    let payload = body(payload)?;
    let name = payload.get("name").map(|_| text(&payload, "name", "Name", 60)).transpose()?;
    let description = payload.get("description").map(|_| optional_text(&payload, "description", "Beschreibung", 500)).transpose()?;
    sqlx::query("UPDATE team_groups SET name = coalesce($2, name), description = coalesce($3, description) WHERE id = $1")
        .bind(group)
        .bind(&name)
        .bind(&description)
        .execute(&mut *tx)
        .await
        .map_err(|e| taken(e, GROUP_TAKEN))?;
    tx.commit().await?;
    who.audit(&state, "team.group_updated", actor.team, json!({ "group": group.to_string(), "name": name })).await;
    ok()
}

async fn delete_group(State(state): State<AppState>, who: Who, Path(id): Path<String>) -> Answer {
    let (mut tx, actor, group) = enter_group(&state, &who, &id).await?;
    let name: String = sqlx::query_scalar("DELETE FROM team_groups WHERE id = $1 RETURNING name").bind(group).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    who.audit(&state, "team.group_deleted", actor.team, json!({ "group": group.to_string(), "name": name })).await;
    ok()
}

/* ---------- Rechte ---------- */

async fn permissions(State(state): State<AppState>, who: Who, Path(id): Path<String>) -> Answer {
    who.need("team:read")?;
    let (mut tx, actor) = enter(&state, id_of(&id)?, who.user).await?;
    actor.need(org::MANAGE)?;
    let rows: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(to_jsonb(x)), '[]')::text FROM \
           (SELECT rank_id, group_id, user_id, module, level FROM team_permissions WHERE team_id = $1 AND scope_id IS NULL) x",
    )
    .bind(actor.team)
    .fetch_one(&mut *tx)
    .await?;
    let rows: Value = serde_json::from_str(&rows).map_err(anyhow::Error::from)?;
    Ok(Json(json!({ "rows": rows, "mine": actor.levels, "is_owner": actor.owner })))
}

/// `level: null` entfernt den Eintrag (bei Mitgliedern: „wie Rang und Gruppen“).
async fn set_permission(State(state): State<AppState>, who: Who, Path(id): Path<String>, payload: Body) -> Answer {
    who.need("team:update")?;
    let (mut tx, actor) = enter(&state, id_of(&id)?, who.user).await?;
    actor.need(org::MANAGE)?;
    let payload = body(payload)?;
    let subject = payload.get("subject_id").and_then(Value::as_str).and_then(|t| Uuid::parse_str(t).ok()).ok_or_else(|| invalid("Auswahl ist ungültig"))?;
    let module = payload.get("module").and_then(Value::as_str).and_then(org::module).ok_or_else(|| invalid("Unbekannte Funktion"))?;
    let level: Option<i16> = match payload.get("level") {
        Some(Value::Null) => None,
        other => Some(
            other
                .and_then(Value::as_i64)
                .and_then(|n| i16::try_from(n).ok())
                .filter(|n| module.allows(*n))
                .ok_or_else(|| invalid(format!("Diese Stufe gibt es bei „{}“ nicht", org::label(module.key))))?,
        ),
    };
    let kind = payload.get("subject").and_then(Value::as_str).unwrap_or_default();
    let column = match kind {
        "rank" => {
            let position = rank_position(&mut tx, actor.team, subject).await?;
            if !actor.below(Some(position)) {
                return Err(forbidden("Du kannst nur Rechte für Ränge unter deinem eigenen ändern"));
            }
            "rank_id"
        }
        "group" => {
            let found: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM team_groups WHERE id = $1 AND team_id = $2)")
                .bind(subject)
                .bind(actor.team)
                .fetch_one(&mut *tx)
                .await?;
            if !found {
                return Err(invalid("Gruppe gehört nicht zu dieser Organisation"));
            }
            "group_id"
        }
        "user" => {
            let target = member(&mut tx, actor.team, subject).await?;
            actor.manages(&target)?;
            "user_id"
        }
        _ => return Err(invalid("Auswahl ist ungültig")),
    };

    // Bei Mitgliedern zählt, was wirksam ist: Auch das Entfernen einer Einschränkung kann Rechte erhöhen
    let before = match column {
        "user_id" => levels_of(&mut tx, actor.team, subject).await?,
        _ => subject_levels(&mut tx, column, subject).await?,
    };
    let remove = format!("DELETE FROM team_permissions WHERE team_id = $1 AND {column} = $2 AND module = $3 AND scope_id IS NULL");
    sqlx::query(AssertSqlSafe(remove)).bind(actor.team).bind(subject).bind(module.key).execute(&mut *tx).await?;
    if let Some(level) = level {
        let insert = format!("INSERT INTO team_permissions (team_id, {column}, module, level) VALUES ($1, $2, $3, $4)");
        sqlx::query(AssertSqlSafe(insert)).bind(actor.team).bind(subject).bind(module.key).bind(level).execute(&mut *tx).await?;
    }
    match column {
        "user_id" => actor.within(Some(&before), &levels_of(&mut tx, actor.team, subject).await?)?,
        "rank_id" => actor.within(Some(&before), &subject_levels(&mut tx, column, subject).await?)?,
        // Eine Gruppe, die mehr darf als man selbst, lässt man ganz in Ruhe
        _ => actor.within(None, &subject_levels(&mut tx, column, subject).await?)?,
    }
    tx.commit().await?;
    let details = json!({ "subject": kind, "subject_id": subject.to_string(), "module": module.key, "level": level });
    who.audit(&state, "team.permission_changed", actor.team, details).await;
    ok()
}
