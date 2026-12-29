//! Startdaten: Rechte, die Systemrollen „Admin“ und „User“ und – nur wenn es keinen Admin gibt – das
//! Administratorkonto aus der `.env`. Entspricht `seed.js` des großen Boards, ohne die abgewählten Funktionen.

use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};

use crate::{config::Admin, security, settings};

const CRUD: &[&str] = &["read", "create", "update", "delete"];
const CRUD_EXPORT: &[&str] = &["read", "create", "update", "delete", "export"];

/// Bereich, Beschriftung in der Rechte-Matrix, Aktionen
const CATALOG: &[(&str, &str, &[&str])] = &[
    ("user", "Benutzer", CRUD_EXPORT),
    ("role", "Rollen", CRUD),
    ("group", "Gruppen", CRUD),
    ("team", "Organisationen", CRUD),
    ("budget", "Konten", CRUD_EXPORT),
    ("transaction", "Transaktionen", CRUD_EXPORT),
    ("recurring", "Daueraufträge", CRUD),
    ("calendar", "Kalender", CRUD),
    ("person", "Personen", CRUD_EXPORT),
    ("casefile", "Personenakten", CRUD),
    ("property", "Häuser", CRUD),
    ("vehicle", "Fahrzeuge", CRUD),
    ("key", "Schlüssel", &["read", "create", "update", "delete", "assign"]),
    ("license", "Lizenzen", CRUD),
    ("fleet", "Fuhrpark", CRUD),
    ("audit", "Audit-Log", &["read", "export"]),
    ("settings", "Einstellungen", &["read", "update"]),
    ("backup", "Backups", &["read", "create", "delete"]),
];

const ADMIN_ONLY: &[&str] = &["admin", "user", "role", "group", "audit", "settings", "backup"];

fn permissions() -> Vec<String> {
    let mut list: Vec<String> = CATALOG
        .iter()
        .flat_map(|(resource, _, actions)| actions.iter().map(move |a| format!("{resource}:{a}")))
        .collect();
    list.push("admin:access".into());
    list
}

/// Für die Rechte-Matrix; `admin_only`-Rechte wirken nur zusammen mit dem Admin-Zugang.
pub fn catalog() -> Value {
    CATALOG
        .iter()
        .map(|(resource, label, actions)| {
            json!({ "resource": resource, "label": label, "actions": actions, "admin_only": ADMIN_ONLY.contains(resource) })
        })
        .collect()
}

async fn sync_role(db: &mut PgConnection, name: &str, description: &str, keys: &[String], default: bool) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO roles (name, description, is_system, is_default) \
         SELECT $1, $2, true, $3 WHERE NOT EXISTS (SELECT 1 FROM roles WHERE name = $1)",
    )
    .bind(name)
    .bind(description)
    .bind(default)
    .execute(&mut *db)
    .await?;
    sqlx::query("DELETE FROM role_permissions WHERE role_id = (SELECT id FROM roles WHERE name = $1)")
        .bind(name)
        .execute(&mut *db)
        .await?;
    sqlx::query(
        "INSERT INTO role_permissions (role_id, permission_id) \
         SELECT r.id, p.id FROM roles r, permissions p WHERE r.name = $1 AND p.key = ANY($2)",
    )
    .bind(name)
    .bind(keys)
    .execute(&mut *db)
    .await?;
    Ok(())
}

/// Läuft bei jedem Start und am Ende eines Umzugs, damit die Systemrollen zu dieser Version passen.
pub async fn roles(db: &mut PgConnection) -> sqlx::Result<()> {
    let all = permissions();
    for key in &all {
        sqlx::query("INSERT INTO permissions (key) VALUES ($1) ON CONFLICT DO NOTHING").bind(key).execute(&mut *db).await?;
    }
    let user: Vec<String> =
        all.iter().filter(|k| !ADMIN_ONLY.contains(&k.split(':').next().unwrap_or_default())).cloned().collect();
    sync_role(db, "Admin", "Voller Zugriff auf alle Funktionen", &all, false).await?;
    sync_role(db, "User", "Standardrolle: eigene Konten, Teams, Kalender, Objekte", &user, true).await
}

pub async fn run(pool: &PgPool, admin: Option<Admin>) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    roles(&mut tx).await?;
    tx.commit().await?;

    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM user_roles ur JOIN roles r ON r.id = ur.role_id WHERE r.name = 'Admin')",
    )
    .fetch_one(pool)
    .await?;
    if exists {
        return Ok(());
    }
    let Some(admin) = admin else {
        eprintln!("Kein Admin vorhanden und ADMIN_EMAIL/ADMIN_PASSWORD nicht gesetzt – niemand kann sich anmelden.");
        return Ok(());
    };
    // Das Passwort steht bewusst in der .env: nur warnen, nicht den Start abbrechen
    let min = settings::number(pool, "security.password_min_length", 10).await?;
    if let Some(problem) = security::password_problem(&admin.password, min.max(0) as usize) {
        eprintln!("Hinweis: ADMIN_PASSWORD ist schwach ({problem}).");
    }
    let hash = security::hash_password(admin.password).await?;
    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO users (email, password_hash, name) VALUES ($1::citext, $2, $3) \
         ON CONFLICT (email) DO UPDATE SET password_hash = EXCLUDED.password_hash, status = 'active', deleted_at = NULL",
    )
    .bind(&admin.email)
    .bind(&hash)
    .bind(&admin.name)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO user_roles (user_id, role_id) \
         SELECT u.id, r.id FROM users u, roles r WHERE u.email = $1::citext AND r.name IN ('Admin', 'User') \
         ON CONFLICT DO NOTHING",
    )
    .bind(&admin.email)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    println!("Initialer Administrator {} angelegt", admin.email);
    Ok(())
}
