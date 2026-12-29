# RP-Management-Board Lite – Anleitung für KI-Assistenten

- Mit dem Auftraggeber auf Deutsch kommunizieren; UI und Doku sind deutsch (echte Umlaute, Du-Form).
- Stack: Rust (Axum, SQLx) und PostgreSQL 16 (Entscheidung des Auftraggebers vom 2026-12-29: maximales Tempo bei minimalen Ressourcen, DB bleibt PostgreSQL); Frontend Vanilla-JavaScript ohne Framework, statische Dateien werden beim Image-Bau komprimiert.
- Migrationen in `migrations/`, laufen beim Start. Tests im Rust-Container (siehe README), auf dem Host fehlt ein C-Compiler.
- **Schema wie im großen Board** (gleiche Tabellen- und Spaltennamen, `teams` statt „organisations“), nur ohne Abgewähltes: `scripts/schema-lite.sql`. So bleibt der Umzug eine 1:1-Kopie; keine Spalten umbenennen.
- Umzug: `scripts/export-board.sh` und `src/migrate_board.rs`; neue Tabellen dort an beiden Stellen eintragen. CSV-Listen: `src/import.rs`. Nie ohne Login als Web-Endpunkt anbieten.
- **Beim Login beachten:** Der Umzug verlangt eine leere Datenbank (auch `users`, `roles`, `permissions`, `settings`). Legt die App beim Start Admin oder Rollen an, muss der Import genau diese Startdaten ersetzen dürfen.
- Passwörter sind Argon2id-Hashes des großen Boards; `totp_secret_enc` und `door_pin_enc` brauchen dessen `ENCRYPTION_KEY` (Format in `apps/api/src/security.js`).
- Port 8089, Compose-Projekt `rp-board-lite`. Nie `budget-manager` verwenden (Volumes des großen Boards).
- Commit und Push nur auf Anweisung. Hauptbranch ist `develop`.
- `.env` wird nie committet.
- Funktionsumfang: `FUNKTIONEN.md` (vom Auftraggeber abgehakt). Als Nächstes: Login, Benutzer, Rollen, Design V4.

## Modellwahl

- **Opus** als Advisor: vor größeren Entscheidungen und vor dem Abschluss um Rat fragen.
- **Sonnet** für Code: Programmieren, Ändern, Fehlersuche, Tests.
- **Haiku** für Text, Doku und Recherche: README, Kommentare, Suche im Netz oder Repo.
- Bei Unteragenten das passende Modell mitgeben (`model`: `opus`, `sonnet`, `haiku`).
