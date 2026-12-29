//! Import einzelner Listen: CSV-Exporte des großen Boards (Benutzer, Personen). Der Umzug steht in `migrate_board`.
//! Alles läuft in einer Transaktion; ohne `apply` wird sie zurückgerollt, die Prüfung zeigt also das echte Ergebnis.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fmt,
};

use anyhow::{Context, bail};
use chrono::NaiveDate;
use serde_json::{Map, Value, json};
use sqlx::{AssertSqlSafe, PgConnection, PgPool, types::Json};
use uuid::Uuid;

const MAX_ROWS: usize = 10_000;
const MAX_PROBLEMS: usize = 200;

#[derive(Clone, Copy)]
pub enum Kind {
    Users,
    People,
}

impl Kind {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "benutzer" => Some(Self::Users),
            "personen" => Some(Self::People),
            _ => None,
        }
    }
}

#[derive(Default)]
struct Counts {
    created: usize,
    updated: usize,
    unchanged: usize,
    skipped: usize,
    errors: usize,
}

#[derive(Default)]
pub struct Report {
    sections: Vec<(&'static str, Counts)>,
    problems: Vec<String>,
}

impl Report {
    pub fn has_errors(&self) -> bool {
        self.sections.iter().any(|(_, c)| c.errors > 0)
    }

    fn section(&mut self, name: &'static str) -> &mut Counts {
        if self.sections.last().is_none_or(|(last, _)| *last != name) {
            self.sections.push((name, Counts::default()));
        }
        &mut self.sections.last_mut().expect("eben angelegt").1
    }

    fn note(&mut self, text: String) {
        if self.problems.len() < MAX_PROBLEMS {
            self.problems.push(text);
        }
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (name, c) in &self.sections {
            writeln!(
                f,
                "{name}: {} neu, {} geändert, {} unverändert, {} übersprungen, {} fehlerhaft",
                c.created, c.updated, c.unchanged, c.skipped, c.errors
            )?;
        }
        for problem in &self.problems {
            writeln!(f, "  {problem}")?;
        }
        Ok(())
    }
}

pub async fn run(pool: &PgPool, kind: Kind, input: &[u8], apply: bool) -> anyhow::Result<Report> {
    let text = decode(input);
    let mut tx = pool.begin().await?;
    let mut report = Report::default();
    match kind {
        Kind::Users => users_csv(&mut tx, &text, &mut report).await?,
        Kind::People => people_csv(&mut tx, &text, &mut report).await?,
    }
    if apply {
        tx.commit().await?;
    } else {
        tx.rollback().await?;
    }
    Ok(report)
}

// ---- CSV ------------------------------------------------------------------

/// UTF-8 (mit oder ohne BOM), sonst Windows-1252, wie Excel es speichert.
pub fn decode(input: &[u8]) -> Cow<'_, str> {
    match std::str::from_utf8(input) {
        Ok(text) => Cow::Borrowed(text.strip_prefix('\u{feff}').unwrap_or(text)),
        Err(_) => encoding_rs::WINDOWS_1252.decode(input).0,
    }
}

/// Trennzeichen aus der Kopfzeile: das häufigste von ; , und Tab außerhalb von Anführungszeichen.
fn delimiter(text: &str) -> u8 {
    let mut counts = [(b';', 0), (b',', 0), (b'\t', 0)];
    let mut quoted = false;
    for c in text.bytes() {
        if c == b'"' {
            quoted = !quoted;
        } else if !quoted && (c == b'\n' || c == b'\r') {
            break;
        } else if !quoted && let Some(entry) = counts.iter_mut().find(|(d, _)| *d == c) {
            entry.1 += 1;
        }
    }
    let mut best = counts[0];
    for entry in counts {
        if entry.1 > best.1 {
            best = entry;
        }
    }
    best.0
}

/// Zeile, in der ein Anführungszeichen geöffnet, aber nie geschlossen wird.
fn unclosed_quote(text: &str, delimiter: u8) -> Option<usize> {
    let bytes = text.as_bytes();
    let (mut line, mut opened, mut field_start, mut i) = (1, None, true, 0);
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'\n' {
            line += 1;
        }
        if opened.is_some() {
            if c == b'"' {
                if bytes.get(i + 1) == Some(&b'"') {
                    i += 1;
                } else {
                    opened = None;
                }
            }
        } else if c == b'"' && field_start {
            opened = Some(line);
            field_start = false;
        } else {
            field_start = c == delimiter || c == b'\n' || c == b'\r';
        }
        i += 1;
    }
    opened
}

/// Der Export stellt vor =, +, - und @ ein ' (Schutz vor CSV-Injection); beim Import fällt es wieder weg.
fn unguard(cell: &str) -> &str {
    match cell.strip_prefix('\'') {
        Some(rest) if rest.starts_with(['=', '+', '-', '@', '\t', '\r']) => rest,
        _ => cell,
    }
}

fn normalize(header: &str) -> String {
    header.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric() || "äöüß".contains(*c)).collect()
}

struct Row {
    line: u64,
    cells: HashMap<&'static str, String>,
}

struct Table {
    rows: Vec<Row>,
    ignored: Vec<String>,
}

fn read_csv(text: &str, headers: &[(&'static str, &[&str])]) -> anyhow::Result<Table> {
    let delimiter = delimiter(text);
    if let Some(line) = unclosed_quote(text, delimiter) {
        bail!("Zeile {line}: Ein Anführungszeichen wird nicht geschlossen");
    }
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());
    let mut records = reader.records();
    let head = records.next().context("Die Datei ist leer")??;
    let mut columns: Vec<(usize, &'static str)> = Vec::new();
    let mut ignored = Vec::new();
    for (index, cell) in head.iter().enumerate() {
        let name = normalize(cell);
        match headers.iter().find(|(_, names)| names.contains(&name.as_str())) {
            Some((key, _)) if columns.iter().all(|(_, k)| k != key) => columns.push((index, key)),
            _ if !cell.trim().is_empty() => ignored.push(cell.trim().to_owned()),
            _ => {}
        }
    }
    if columns.iter().all(|(_, k)| *k != "name") {
        bail!("In der ersten Zeile fehlt die Spalte „Name“");
    }
    let mut rows = Vec::new();
    for record in records {
        let record = record?;
        if record.iter().all(|c| c.trim().is_empty()) {
            continue;
        }
        let cells = columns
            .iter()
            .map(|(index, key)| (*key, unguard(record.get(*index).unwrap_or("").trim()).to_owned()))
            .collect();
        rows.push(Row { line: record.position().map_or(0, |p| p.line()), cells });
        if rows.len() > MAX_ROWS {
            bail!("Höchstens {MAX_ROWS} Zeilen pro Datei");
        }
    }
    Ok(Table { rows, ignored })
}

pub fn valid_email(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else { return false };
    !local.is_empty()
        && !email.chars().any(char::is_whitespace)
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
}

fn date(raw: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(raw, "%Y-%m-%d")
        .or_else(|_| NaiveDate::parse_from_str(raw, "%d.%m.%Y"))
        .ok()
}

// ---- Personen -------------------------------------------------------------

const PEOPLE_HEADERS: &[(&str, &[&str])] = &[
    ("id", &["id"]),
    ("name", &["name"]),
    ("kind", &["art", "kind", "typ"]),
    ("function", &["funktion", "function"]),
    ("phone", &["telefon", "phone", "tel"]),
    ("email", &["email", "mail"]),
    ("active", &["aktiv", "active"]),
    ("note", &["notiz", "note", "notizen", "bemerkung"]),
    ("birth_date", &["geburtsdatum", "geboren", "birthdate", "birthday"]),
    ("gender", &["geschlecht", "gender"]),
    ("address", &["adresse", "anschrift", "address"]),
    ("nationality", &["staatsangehörigkeit", "nationalität", "nationality"]),
    ("height_cm", &["größe", "groesse", "height", "größecm"]),
    ("features", &["merkmale", "besonderemerkmale", "features"]),
    ("aliases", &["alias", "aliase", "aliasnamen", "aliases"]),
];

const PEOPLE_COLUMNS: &str =
    "name, kind, function, phone, email, active, note, birth_date, gender, address, nationality, height_cm, features, aliases";

/// Übersetzt eine Zeile in Feldwerte. Fehlende Spalten fehlen auch im Ergebnis und bleiben so unverändert.
fn person_values(row: &Row) -> Result<Map<String, Value>, String> {
    let limits = [
        ("name", "Name", 100), ("function", "Funktion", 100), ("phone", "Telefon", 40), ("note", "Notiz", 2000),
        ("gender", "Geschlecht", 30), ("address", "Adresse", 300), ("nationality", "Staatsangehörigkeit", 60),
        ("features", "Merkmale", 1000), ("aliases", "Alias", 300),
    ];
    let mut values = Map::new();
    for (&key, raw) in &row.cells {
        let value = match key {
            "id" => continue,
            "kind" if raw.is_empty() => continue,
            "kind" => match normalize(raw).as_str() {
                "mitarbeiter" | "mitarbeiterin" | "employee" => json!("employee"),
                "extern" | "externe" | "external" => json!("external"),
                "familie" | "family" => json!("family"),
                _ => return Err(format!("Art „{raw}“ ist unbekannt (Mitarbeiter, Extern oder Familie)")),
            },
            "active" if raw.is_empty() => continue,
            "active" => match raw.to_lowercase().as_str() {
                "ja" | "j" | "yes" | "y" | "true" | "wahr" | "1" | "x" | "aktiv" | "active" => json!(true),
                "nein" | "n" | "no" | "false" | "falsch" | "0" | "inaktiv" | "inactive" => json!(false),
                _ => return Err(format!("Aktiv „{raw}“ ist weder ja noch nein")),
            },
            "birth_date" if raw.is_empty() => Value::Null,
            "birth_date" => json!(date(raw).ok_or_else(|| format!("Geburtsdatum „{raw}“ ist ungültig"))?.to_string()),
            "height_cm" if raw.is_empty() => Value::Null,
            "height_cm" => {
                let number = raw.to_lowercase().trim_end_matches("cm").trim().parse::<u16>().ok();
                json!(number
                    .filter(|n| (30..=260).contains(n))
                    .ok_or_else(|| format!("Größe „{raw}“ ist keine Zahl zwischen 30 und 260"))?)
            }
            "email" if !raw.is_empty() && !valid_email(raw) => return Err(format!("E-Mail „{raw}“ ist ungültig")),
            _ => {
                if let Some((_, label, max)) = limits.iter().find(|(k, _, _)| *k == key)
                    && raw.chars().count() > *max
                {
                    return Err(format!("{label} ist länger als {max} Zeichen"));
                }
                json!(raw)
            }
        };
        values.insert(key.to_owned(), value);
    }
    if values.get("name").and_then(Value::as_str).is_none_or(str::is_empty) {
        return Err("Name fehlt".into());
    }
    Ok(values)
}

async fn people_csv(db: &mut PgConnection, text: &str, report: &mut Report) -> anyhow::Result<()> {
    let table = read_csv(text, PEOPLE_HEADERS)?;
    if !table.ignored.is_empty() {
        report.note(format!("Nicht erkannte Spalten: {}", table.ignored.join(", ")));
    }
    let names: Vec<String> = sqlx::query_scalar("SELECT lower(btrim(name)) FROM people").fetch_all(&mut *db).await?;
    let names: HashSet<String> = names.into_iter().collect();
    let mut seen_ids = HashSet::new();
    let mut seen_names = HashSet::new();
    let insert = format!(
        "INSERT INTO people (id, {PEOPLE_COLUMNS}) SELECT coalesce(id, gen_random_uuid()), {PEOPLE_COLUMNS} \
         FROM jsonb_populate_record(NULL::people, $1)"
    );
    let update = format!(
        "UPDATE people p SET ({PEOPLE_COLUMNS}) = (SELECT {PEOPLE_COLUMNS} FROM jsonb_populate_record(p, $2)) \
         WHERE p.id = $1 AND p IS DISTINCT FROM jsonb_populate_record(p, $2)"
    );
    let counts_name = "Personen";
    report.section(counts_name);
    for row in &table.rows {
        let line = row.line;
        let id = row.cells.get("id").map(String::as_str).unwrap_or("");
        let id = match (id.is_empty(), Uuid::parse_str(id)) {
            (true, _) => None,
            (false, Ok(id)) => Some(id),
            (false, Err(_)) => {
                report.section(counts_name).errors += 1;
                report.note(format!("Zeile {line}: ID „{id}“ ist ungültig"));
                continue;
            }
        };
        let mut values = match person_values(row) {
            Ok(values) => values,
            Err(message) => {
                report.section(counts_name).errors += 1;
                report.note(format!("Zeile {line}: {message}"));
                continue;
            }
        };
        let exists = match id {
            Some(id) => {
                if !seen_ids.insert(id) {
                    report.section(counts_name).errors += 1;
                    report.note(format!("Zeile {line}: Die ID steht mehrfach in der Datei"));
                    continue;
                }
                sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM people WHERE id = $1)")
                    .bind(id)
                    .fetch_one(&mut *db)
                    .await?
            }
            None => false,
        };
        if let (Some(id), true) = (id, exists) {
            let done = sqlx::query(AssertSqlSafe(update.clone())).bind(id).bind(Json(&values)).execute(&mut *db).await?;
            let counts = report.section(counts_name);
            if done.rows_affected() == 0 { counts.unchanged += 1 } else { counts.updated += 1 }
            continue;
        }
        if id.is_none() {
            let name = values["name"].as_str().unwrap_or_default().trim().to_lowercase();
            if names.contains(&name) || !seen_names.insert(name) {
                report.section(counts_name).skipped += 1;
                report.note(format!("Zeile {line}: Eine Person mit diesem Namen gibt es schon"));
                continue;
            }
        }
        for (key, default) in [
            ("kind", json!("employee")), ("function", json!("")), ("phone", json!("")), ("email", json!("")),
            ("active", json!(true)), ("note", json!("")), ("gender", json!("")), ("address", json!("")),
            ("nationality", json!("")), ("features", json!("")), ("aliases", json!("")),
        ] {
            values.entry(key).or_insert(default);
        }
        if let Some(id) = id {
            values.insert("id".into(), json!(id.to_string()));
        }
        sqlx::query(AssertSqlSafe(insert.clone())).bind(Json(&values)).execute(&mut *db).await?;
        report.section(counts_name).created += 1;
    }
    Ok(())
}

// ---- Benutzer -------------------------------------------------------------

const USER_HEADERS: &[(&str, &[&str])] =
    &[("name", &["name"]), ("email", &["email", "mail"]), ("status", &["status"])];

async fn users_csv(db: &mut PgConnection, text: &str, report: &mut Report) -> anyhow::Result<()> {
    let table = read_csv(text, USER_HEADERS)?;
    let section = "Benutzer";
    report.section(section);
    report.note("CSV enthält keine Passwörter: Neu angelegte Benutzer können sich erst nach einem Passwort-Reset anmelden.".into());
    for row in &table.rows {
        let get = |key| row.cells.get(key).map(String::as_str).unwrap_or("");
        let (name, email) = (get("name"), get("email").to_lowercase());
        let status = match get("status") {
            "" => "active",
            other => other,
        };
        let problem = if name.is_empty() || name.chars().count() > 100 {
            Some("Name fehlt oder ist länger als 100 Zeichen".to_owned())
        } else if !valid_email(&email) {
            Some(format!("E-Mail „{email}“ ist ungültig"))
        } else if !["active", "locked", "invited", "disabled"].contains(&status) {
            Some(format!("Status „{status}“ ist unbekannt"))
        } else {
            None
        };
        if let Some(message) = problem {
            report.section(section).errors += 1;
            report.note(format!("Zeile {}: {message}", row.line));
            continue;
        }
        // Neue Konten bekommen wie in der Administration die Standardrolle; vorhandene bleiben unverändert
        let created: i64 = sqlx::query_scalar(
            "WITH new AS (INSERT INTO users (name, email, status) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING RETURNING id), \
             role AS (INSERT INTO user_roles (user_id, role_id) SELECT new.id, r.id FROM new, roles r WHERE r.is_default) \
             SELECT count(*) FROM new",
        )
        .bind(name)
        .bind(&email)
        .bind(status)
        .fetch_one(&mut *db)
        .await?;
        let counts = report.section(section);
        if created == 0 { counts.skipped += 1 } else { counts.created += 1 }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_board_export_format() {
        let csv = "ID;Name;Art;Telefon;Aktiv;Geburtsdatum;Größe\r\n;\"Muster; Max\";Extern;'+49 1;nein;31.12.1990;180 cm\r\n";
        let text = decode(format!("\u{feff}{csv}").as_bytes()).into_owned();
        let table = read_csv(&text, PEOPLE_HEADERS).unwrap();
        let values = person_values(&table.rows[0]).unwrap();
        assert_eq!(values["name"], "Muster; Max");
        assert_eq!(values["kind"], "external");
        assert_eq!(values["phone"], "+49 1");
        assert_eq!(values["active"], false);
        assert_eq!(values["birth_date"], "1990-12-31");
        assert_eq!(values["height_cm"], 180);
    }

    #[test]
    fn keeps_line_numbers_across_quoted_line_breaks() {
        let table = read_csv("Name,Notiz\nA,\"eins\nzwei\"\nB,x\n", PEOPLE_HEADERS).unwrap();
        assert_eq!(table.rows.iter().map(|r| r.line).collect::<Vec<_>>(), [2, 4]);
    }

    #[test]
    fn rejects_broken_files_and_values() {
        assert!(read_csv("Name\n\"offen\n", PEOPLE_HEADERS).is_err());
        assert!(read_csv("Vorname\nA\n", PEOPLE_HEADERS).is_err());
        let table = read_csv("Name;Geburtsdatum\nA;31.02.2000\n", PEOPLE_HEADERS).unwrap();
        assert!(person_values(&table.rows[0]).is_err());
    }

    #[test]
    fn decodes_windows_1252() {
        assert_eq!(decode(b"J\xfcrgen"), "Jürgen");
    }

    #[test]
    fn verifies_password_hashes_of_the_full_board() {
        use argon2::{Argon2, PasswordVerifier, password_hash::phc::PasswordHash};
        let hash = include_str!("../tests/node-argon2.txt").trim();
        let parsed = PasswordHash::new(hash).unwrap();
        assert!(Argon2::default().verify_password(b"Testpasswort-123", &parsed).is_ok());
        assert!(Argon2::default().verify_password(b"falsch", &parsed).is_err());
    }
}
