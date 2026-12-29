# RP-Management-Board Lite – Anleitung für KI-Assistenten

- Mit dem Auftraggeber auf Deutsch kommunizieren; UI und Doku sind deutsch (echte Umlaute, Du-Form).
- Stack: Rust (Axum, SQLx) und PostgreSQL 16 (Entscheidung des Auftraggebers vom 2026-12-29: maximales Tempo bei minimalen Ressourcen, DB bleibt PostgreSQL); Frontend Vanilla-JavaScript ohne Framework, statische Dateien werden beim Image-Bau komprimiert.
- Migrationen in `migrations/`, laufen beim Start. Tests im Rust-Container (siehe README), auf dem Host fehlt ein C-Compiler.
- **Schema wie im großen Board** (gleiche Tabellen- und Spaltennamen, `teams` statt „organisations“), nur ohne Abgewähltes: `scripts/schema-lite.sql`. So bleibt der Umzug eine 1:1-Kopie; keine Spalten umbenennen.
- Umzug: `scripts/export-board.sh` und `src/migrate_board.rs`; neue Tabellen dort an beiden Stellen eintragen. CSV-Listen: `src/import.rs`. Nie ohne Login als Web-Endpunkt anbieten.
- **Startdaten und Umzug:** Beim Start entstehen Rechte, Systemrollen und der Admin aus der `.env` (`src/seed.rs`). Der Umzug ersetzt genau diese Startdaten (`migrate_board.rs`: `BOOTSTRAP`, `ONLY_BOOTSTRAP`). Sobald Lite weitere Daten selbst anlegen kann, diese Prüfung mitdenken. Einstellungs-Vorgaben stehen im Code, nicht in `settings`.
- Anmeldung: `src/auth.rs` (Adressen wie im großen Board), `src/security.rs`. Geschützte Adressen nehmen den Parameter `Auth`. Administration: `src/admin.rs`, Parameter `Admin` (prüft „admin:access“ und IP-Liste), das Einzelrecht mit `admin.need(..)`.
- Organisationen: `src/teams.rs`, Funktionen und Stufen in `src/org.rs`. Jede Änderung beginnt mit `enter()` (sperrt die Organisation, lädt die handelnde Person in derselben Transaktion). Neue Bereiche prüfen Rechte mit der DB-Funktion `team_level()`.
- Finanzen: `src/finance.rs` (Zugriff immer über `account()` mit Stufe), Rechnen und Termine in `src/calc.rs` (Geld in Cent, nie Gleitkomma), Daueraufträge und Zinsen in `src/jobs.rs` (läuft nur bei `serve`). Wer Konten löscht, ruft vorher `release_accounts()`.
- Oberfläche: `web/js/app.js` (Router, `AREAS`), Seiten z. B. in `web/js/teams.js` und `web/js/admin.js` (`PAGES`), Bausteine in `web/js/dom.js` (`h()` statt `innerHTML` für Benutzerdaten). Keine `style`-Attribute, die CSP verbietet sie.
- Testkonten nur in Wegwerf-Stacks anlegen, nie auf 8089: Sonst wird der Umzug abgelehnt.
- Passwörter sind Argon2id-Hashes des großen Boards; `totp_secret_enc` und `door_pin_enc` brauchen dessen `ENCRYPTION_KEY` (Format in `apps/api/src/security.js`).
- Port 8089, Compose-Projekt `rp-board-lite`. Nie `budget-manager` verwenden (Volumes des großen Boards).
- Commit und Push nur auf Anweisung. Hauptbranch ist `develop`.
- `.env` wird nie committet.
- Funktionsumfang: `FUNKTIONEN.md` (vom Auftraggeber abgehakt). Login, Design V4, Benutzer, Rollen, Gruppen, Organisationen, Finanzen und Dashboard stehen; als Nächstes: Objekte, Fuhrpark, Personenakten und Lizenzen.

## Modellwahl

- **Opus** als Advisor: vor größeren Entscheidungen und vor dem Abschluss um Rat fragen.
- **Sonnet** für Code: Programmieren, Ändern, Fehlersuche, Tests.
- **Haiku** für Text, Doku und Recherche: README, Kommentare, Suche im Netz oder Repo.
- Bei Unteragenten das passende Modell mitgeben (`model`: `opus`, `sonnet`, `haiku`).
