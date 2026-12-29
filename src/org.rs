//! Funktionen und Rechtestufen der Organisationen (im Code `team`), wie `org.js` im großen Board, nur ohne Abgewähltes.
//!
//! Die wirksame Stufe rechnet die Datenbankfunktion `team_level()`: Nichtmitglied 0, Inhaber 4, sonst geht ein
//! persönliches Recht vor, andernfalls gilt das höchste aus Rang und Gruppen.

use serde_json::{Value, json};

pub const WRITE: i16 = 3;
pub const MANAGE: i16 = 4;

pub const LEVEL_LABELS: [&str; 5] = ["Kein Zugriff", "Teilnehmen", "Lesen", "Lesen & Schreiben", "Verwalten"];

pub struct Module {
    pub key: &'static str,
    pub label: &'static str,
    /// Stufe und was sie erlaubt; Stufe 0 („Kein Zugriff“) gibt es immer.
    pub hints: &'static [(i16, &'static str)],
}

/// Muss zu `seed_team_ranks()` in `migrations/` passen (Test unten).
pub const MODULES: &[Module] = &[
    Module { key: "members", label: "Mitglieder & Ränge", hints: &[(2, "Mitgliederliste sehen"), (3, "Mitglieder hinzufügen, entfernen, Ränge und Gruppen zuweisen"), (4, "Ränge, Gruppen und Rechte verwalten")] },
    Module { key: "budget", label: "Konten & Buchungen", hints: &[(2, "Konten und Buchungen sehen"), (3, "Buchen, Konten anlegen und ändern, Daueraufträge"), (4, "Konten löschen")] },
    Module { key: "work", label: "Stundenzettel", hints: &[(1, "Eigene Zeiten auf Projekte der Organisation buchen"), (2, "Zeiten aller Mitglieder sehen"), (3, "Zeiten der Mitglieder bearbeiten, Projekte anlegen"), (4, "Projekte löschen")] },
    Module { key: "calendar", label: "Kalender", hints: &[(2, "Termine sehen"), (3, "Termine anlegen, ändern, löschen")] },
    Module { key: "notes", label: "Notizblock", hints: &[(2, "Notizen lesen"), (3, "Notizen schreiben, ändern, löschen")] },
    Module { key: "todos", label: "ToDos", hints: &[(2, "ToDos sehen"), (3, "ToDos anlegen, abhaken, löschen")] },
    Module { key: "sport", label: "Laufen", hints: &[(2, "Bestenliste sehen, eigene Ergebnisse eintragen"), (3, "Strecken verwalten, fremde Ergebnisse löschen")] },
    Module { key: "vehicle", label: "Fahrzeuge", hints: &[(2, "Fahrzeuge sehen"), (3, "Fahrzeuge anlegen und ändern"), (4, "Fahrzeuge löschen")] },
    Module { key: "property", label: "Häuser", hints: &[(2, "Häuser sehen"), (3, "Häuser anlegen und ändern"), (4, "Häuser löschen")] },
    Module { key: "key", label: "Schlüssel", hints: &[(2, "Schlüssel sehen"), (3, "Schlüssel anlegen, ändern, ausgeben, zurücknehmen"), (4, "Schlüssel löschen")] },
    Module { key: "casefile", label: "Personenakten", hints: &[(2, "Akten lesen"), (3, "Akten anlegen und Einträge schreiben"), (4, "Akten löschen")] },
    Module { key: "license", label: "Lizenzen", hints: &[(2, "Lizenzen sehen"), (3, "Lizenzen ausstellen, ändern, verlängern, sperren"), (4, "Lizenzen löschen, Lizenzarten verwalten")] },
    Module { key: "fleet", label: "Fuhrpark", hints: &[(2, "Fahrzeuge und Kontrollrunden sehen"), (3, "Fahrzeuge und Gruppen pflegen, Runden erfassen"), (4, "Erledigte Runden ändern, löschen")] },
];

pub fn module(key: &str) -> Option<&'static Module> {
    MODULES.iter().find(|m| m.key == key)
}

pub fn label(key: &str) -> &str {
    module(key).map_or(key, |m| m.label)
}

impl Module {
    pub fn allows(&self, level: i16) -> bool {
        level == 0 || self.hints.iter().any(|(l, _)| *l == level)
    }
}

pub fn catalog() -> Value {
    let modules: Vec<Value> = MODULES
        .iter()
        .map(|m| {
            let levels: Vec<i16> = std::iter::once(0).chain(m.hints.iter().map(|(l, _)| *l)).collect();
            let hints: serde_json::Map<String, Value> = m.hints.iter().map(|(l, h)| (l.to_string(), json!(h))).collect();
            json!({ "key": m.key, "label": m.label, "levels": levels, "hints": hints })
        })
        .collect();
    json!({ "modules": modules, "levels": LEVEL_LABELS })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Die Standardränge dürfen nur Funktionen und Stufen verwenden, die der Katalog kennt, und alle Funktionen belegen.
    #[test]
    fn katalog_passt_zur_datenbank() {
        let sql = include_str!("../migrations/0001_init.sql");
        let body = &sql[sql.find("FUNCTION public.seed_team_ranks").unwrap()..];
        let values = &body[body.find("CROSS JOIN (VALUES").unwrap()..body.find(") d(module").unwrap()];
        let mut seen = Vec::new();
        for row in values.split('(').skip(1).filter(|r| r.starts_with('\'')) {
            let parts: Vec<&str> = row.split(')').next().unwrap().split(',').map(str::trim).collect();
            let key = parts[0].trim_matches('\'');
            let found = module(key).unwrap_or_else(|| panic!("{key} fehlt im Katalog"));
            assert!(parts[1..].iter().all(|l| found.allows(l.parse().unwrap())), "{key}: unbekannte Stufe");
            seen.push(key.to_owned());
        }
        assert_eq!(seen, MODULES.iter().map(|m| m.key).collect::<Vec<_>>());
    }
}
