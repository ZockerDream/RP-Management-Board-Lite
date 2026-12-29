//! Kompletter Umzug aus dem großen Board: erst die Datenbank (`daten.tsv`), dann die Dateien (`dateien.tar`),
//! beides aus `scripts/export-board.sh`. Die Datenbank wird ganz oder gar nicht übernommen.

use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    io::Read,
    path::Path,
};

use anyhow::{Context, bail};
use sha2::{Digest, Sha256};
use sqlx::{AssertSqlSafe, PgPool};

/// Diese Tabellen füllt Lite schon selbst (Startdaten aus `seed.rs`, Anmeldungen im Audit-Log).
const BOOTSTRAP: &[&str] =
    &["users", "permissions", "roles", "role_permissions", "user_roles", "people", "audit_log"];

/// Wahr, solange höchstens der Administrator aus der `.env`, seine Person und die Systemrollen existieren.
const ONLY_BOOTSTRAP: &str = "SELECT (SELECT count(*) FROM users) <= 1 \
    AND NOT EXISTS (SELECT 1 FROM users u WHERE NOT EXISTS \
        (SELECT 1 FROM user_roles ur JOIN roles r ON r.id = ur.role_id WHERE ur.user_id = u.id AND r.name = 'Admin')) \
    AND NOT EXISTS (SELECT 1 FROM people WHERE user_id IS NULL) \
    AND NOT EXISTS (SELECT 1 FROM roles WHERE NOT is_system OR name NOT IN ('Admin', 'User'))";

/// Reihenfolge ist wichtig: Verweise zeigen immer auf weiter oben Stehendes (wie in export-board.sh).
const TABLES: &[&str] = &[
    "users", "permissions", "roles", "role_permissions", "user_roles", "groups", "group_members", "group_roles",
    "recovery_codes", "teams", "team_ranks", "team_members", "team_groups", "team_group_members", "team_permissions",
    "budgets", "categories", "recurring_rules", "transactions", "attachments", "interest_payments", "work_projects",
    "work_entries", "work_timers", "people", "person_files", "person_file_entries", "license_types", "licenses",
    "properties", "vehicles", "vehicle_images", "keys", "key_assignments", "fleet_groups", "fleet_vehicles",
    "fleet_checks", "fleet_check_items", "calendar_events", "note_tags", "notes", "note_tag_links", "todos",
    "sport_routes", "sport_scores", "notification_prefs", "notifications", "settings", "audit_log", "bug_reports",
    "bug_report_comments",
];

pub async fn database(pool: &PgPool, text: &str, apply: bool) -> anyhow::Result<String> {
    let mut lines = text.lines().filter(|l| !l.is_empty());
    let first = lines.next().context("Die Datei ist leer")?;
    if first != "#format\t{\"format\":\"rp-board-export\",\"version\":2}" {
        bail!("Das ist keine daten.tsv aus scripts/export-board.sh (Version 2)");
    }
    if !text.trim_end().ends_with("#end\t{}") {
        bail!("Die Datei ist abgeschnitten (das Ende fehlt)");
    }

    let mut tx = pool.begin().await?;
    for table in TABLES.iter().filter(|t| !BOOTSTRAP.contains(t)) {
        let filled: bool = sqlx::query_scalar(AssertSqlSafe(format!("SELECT EXISTS (SELECT 1 FROM {table})")))
            .fetch_one(&mut *tx)
            .await?;
        if filled {
            bail!("Die Lite-Datenbank ist nicht leer (Tabelle „{table}“). Der Umzug geht nur in eine leere Datenbank.");
        }
    }
    if !sqlx::query_scalar::<_, bool>(ONLY_BOOTSTRAP).fetch_one(&mut *tx).await? {
        bail!("Die Lite-Datenbank enthält schon eigene Konten, Personen oder Rollen. Der Umzug geht nur in eine neue Installation.");
    }
    // Startdaten ersetzen: innerhalb der Transaktion, bei Prüfung oder Fehler bleibt alles wie es war
    let replaced: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users)").fetch_one(&mut *tx).await?;
    for table in ["audit_log", "sessions", "people", "users", "role_permissions", "roles", "permissions"] {
        sqlx::query(AssertSqlSafe(format!("DELETE FROM {table}"))).execute(&mut *tx).await?;
    }
    // Die Trigger würden zu jedem Konto eine zweite Person anlegen; die Personen kommen aus dem Export
    sqlx::query("ALTER TABLE users DISABLE TRIGGER USER").execute(&mut *tx).await?;

    let mut inserts: HashMap<&str, String> = HashMap::new();
    let mut counts = vec![0usize; TABLES.len()];
    let mut position = 0;
    let mut omitted = "{}";
    for (number, line) in lines.enumerate() {
        let number = number + 2;
        let (table, json) = line.split_once('\t').with_context(|| format!("Zeile {number} ist beschädigt"))?;
        match table {
            "#omitted" => omitted = json,
            "#end" => {}
            _ => {
                let index = TABLES
                    .iter()
                    .position(|t| *t == table)
                    .with_context(|| format!("Zeile {number}: unbekannte Tabelle „{table}“"))?;
                if index < position {
                    bail!("Zeile {number}: Die Tabellen stehen in falscher Reihenfolge");
                }
                position = index;
                let table = TABLES[index];
                if !inserts.contains_key(table) {
                    let columns: String = sqlx::query_scalar(
                        "SELECT string_agg(quote_ident(column_name), ', ' ORDER BY ordinal_position) \
                         FROM information_schema.columns WHERE table_schema = 'public' AND table_name = $1",
                    )
                    .bind(table)
                    .fetch_one(&mut *tx)
                    .await?;
                    inserts.insert(
                        table,
                        format!(
                            "INSERT INTO {table} ({columns}) OVERRIDING SYSTEM VALUE \
                             SELECT {columns} FROM jsonb_populate_record(NULL::public.{table}, $1::text::jsonb)"
                        ),
                    );
                }
                // Die Zeile geht als Text an PostgreSQL, damit Geldbeträge nie zu Gleitkommazahlen werden
                sqlx::query(AssertSqlSafe(inserts[table].clone()))
                    .bind(json)
                    .execute(&mut *tx)
                    .await
                    .with_context(|| format!("Zeile {number} ({table})"))?;
                counts[index] += 1;
            }
        }
    }
    sqlx::query("ALTER TABLE users ENABLE TRIGGER USER").execute(&mut *tx).await?;
    // Laufende Nummern hinter die übernommenen setzen
    for table in ["audit_log", "bug_reports"] {
        sqlx::query(AssertSqlSafe(format!(
            "SELECT setval(pg_get_serial_sequence('{table}', 'id'), coalesce(max(id), 0) + 1, false) FROM {table}"
        )))
        .execute(&mut *tx)
        .await?;
    }
    // Systemrollen auf den Stand dieser Version bringen
    crate::seed::roles(&mut tx).await?;
    if apply {
        tx.commit().await?;
    } else {
        tx.rollback().await?;
    }

    let mut report = String::new();
    for (table, count) in TABLES.iter().zip(&counts) {
        if *count > 0 {
            writeln!(report, "{table}: {count}")?;
        }
    }
    writeln!(report, "Zusammen {} Datensätze.", counts.iter().sum::<usize>())?;
    if replaced {
        writeln!(report, "Der Administrator aus der .env wird dabei ersetzt: Anmelden mit dem Konto aus dem großen Board.")?;
    }
    if omitted != "{}" {
        writeln!(report, "Bleibt im großen Board (abgewählte Funktionen): {omitted}")?;
    }
    Ok(report)
}

/// Schreibt nur Dateien, auf die die Datenbank verweist; alles andere im Archiv wird abgelehnt.
pub async fn files(pool: &PgPool, input: impl Read, dir: &Path, apply: bool) -> anyhow::Result<(String, bool)> {
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT storage_key, sha256 FROM attachments \
         UNION ALL SELECT storage_key, sha256 FROM vehicle_images \
         UNION ALL SELECT photo_key, NULL FROM people WHERE photo_key IS NOT NULL \
         UNION ALL SELECT background_key, NULL FROM users WHERE background_key IS NOT NULL",
    )
    .fetch_all(pool)
    .await?;
    if rows.is_empty() {
        bail!("Die Datenbank verweist auf keine Datei. Wurde zuerst „board --apply“ ausgeführt?");
    }
    let mut missing: BTreeMap<String, Option<String>> = rows.into_iter().collect();
    let (mut written, mut rejected) = (0, Vec::new());
    let mut archive = tar::Archive::new(input);
    for entry in archive.entries()? {
        let mut entry = entry?;
        let name = entry.path()?.to_string_lossy().into_owned();
        let plain = !name.contains(['/', '\\']) && name != "." && name != "..";
        let Some(expected) = missing.get(&name).filter(|_| plain && entry.header().entry_type().is_file()) else {
            rejected.push(format!("{name}: wird von keinem Datensatz verwendet"));
            continue;
        };
        let mut content = Vec::new();
        entry.read_to_end(&mut content)?;
        if let Some(expected) = expected {
            let actual: String = Sha256::digest(&content).iter().map(|b| format!("{b:02x}")).collect();
            if !actual.eq_ignore_ascii_case(expected) {
                rejected.push(format!("{name}: Prüfsumme stimmt nicht"));
                continue;
            }
        }
        if apply {
            std::fs::write(dir.join(&name), &content).with_context(|| format!("{name} lässt sich nicht speichern"))?;
        }
        missing.remove(&name);
        written += 1;
    }
    let mut report = format!("{written} Dateien in Ordnung, {} fehlen, {} abgelehnt\n", missing.len(), rejected.len());
    for name in missing.keys().take(50) {
        writeln!(report, "  fehlt: {name}")?;
    }
    for text in rejected.iter().take(50) {
        writeln!(report, "  abgelehnt: {text}")?;
    }
    Ok((report, !missing.is_empty() || !rejected.is_empty()))
}
