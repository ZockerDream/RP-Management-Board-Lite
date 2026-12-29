# RP-Management-Board Lite

Schlanke Variante des RP-Management-Boards: Rust (Axum, SQLx) und PostgreSQL 16.
Stand: Grundgerüst mit Startseite, Statusprüfung und Import. Noch kein Login und keine Oberfläche für die Daten.

## Start

```sh
cp .env.example .env   # DB_PASSWORD eintragen
docker compose up -d --build
```

Danach: <http://localhost:8089> (Status: `/ready`)

## Umzug aus dem großen Board

Übernimmt alle Daten der Funktionen aus `FUNKTIONEN.md`, mit denselben IDs, Tabellen und Spalten.
**Am besten einmal, ganz am Ende:** Solange das große Board benutzt wird, ändern sich dort die Daten, und in Lite
sind sie erst sichtbar, wenn die jeweilige Seite gebaut ist.

1. Auf dem Server des großen Boards (liest nur; Stand muss Migration 043 sein). Das große Board muss dabei laufen,
   aber niemand sollte darin arbeiten: Datenbank und Dateien werden nacheinander geholt. Auf einem anderen Server
   nur `export-board.sh` dorthin kopieren und den Ordner `export/` über eine sichere Verbindung zurückholen.
   ```sh
   sh scripts/export-board.sh export
   ```
2. In die **leere** Lite-Datenbank, erst prüfen, dann mit `--apply` übernehmen:
   ```sh
   docker compose exec -T api rp-board-lite import board < export/daten.tsv
   docker compose exec -T api rp-board-lite import board --apply < export/daten.tsv
   docker compose exec -T api rp-board-lite import dateien --apply < export/dateien.tar
   ```
3. `ENCRYPTION_KEY` aus der `.env` des großen Boards in die `.env` von Lite übernehmen, sonst lassen sich
   2FA-Geheimnisse und Tür-PINs später nicht entschlüsseln.
4. Den Ordner `export/` löschen: Er enthält Passwort-Hashes und medizinische Angaben.

Die Datenbank wird ganz oder gar nicht übernommen; ein Fehler in einer Zeile bricht alles ab.

**Kommt nicht mit:**
- Alles zu abgewählten Funktionen. Der Export nennt die Tabellen mit Daten, die zurückbleiben.
- Schwimm- und Radstrecken, Rechte auf Aktenarten und Doku-Kategorien.
- Die Zuordnung von Buchungen zu Sparzielen und Umbuchungen, Gehaltseinstellungen. Die Buchungen selbst kommen
  alle mit, auch die aus Gehalt, Rechnungen, Kasse und Umbuchungen, damit die Kontostände stimmen.
- Sitzungen, offene Einladungen und Passwort-Links (alle melden sich neu an).

Protokoll und Benachrichtigungen kommen vollständig mit, auch Einträge zu abgewählten Funktionen.

## Einzelne Listen importieren

```sh
docker compose exec -T api rp-board-lite import personen < personen.csv           # prüfen
docker compose exec -T api rp-board-lite import personen --apply < personen.csv   # übernehmen
```

`personen` (CSV aus den Personenakten) legt an bzw. ändert über die ID; ohne ID werden vorhandene Namen
übersprungen. `benutzer` (CSV aus dem User-Management) legt Konten **ohne Passwort** an.
Vor einem Umzug nicht benutzen: Der Umzug braucht eine leere Datenbank.

Eine Upload-Seite folgt mit dem Login.

## Messen

`node scripts/messen.mjs rp-board-lite-api:0.2.0` misst den laufenden Stack (startet dabei die App mehrmals neu).

Grundgerüst am 2026-12-29 auf demselben Rechner, ohne Komprimierung, 64 gleichzeitige Verbindungen:

| | Node 22 | Rust |
|---|---|---|
| Image | 369 MB | 18 MB |
| Arbeitsspeicher der App, Leerlauf / Last | 31 / 64 MiB | 3 / 9 MiB |
| `/ready` (mit Datenbankabfrage), Anfragen/s | 6.600 | 7.500 |
| Statische Datei, Anfragen/s | 2.900 | 4.900 |
| Start bis bereit | 0,6–0,8 s | 0,6 s |

PostgreSQL braucht zusätzlich rund 35–56 MiB.

Node ist ohne Anfrage-Protokoll gemessen. Der Lasterzeuger ist selbst ein Node-Skript auf demselben Rechner, die Anfragen/s sind deshalb nur ein Richtwert.

## Tests

Auf dem Rechner ist kein C-Compiler nötig, die Tests laufen im Container:

```sh
docker run --rm -v "$PWD":/src -w /src -e CARGO_TARGET_DIR=/tmp/target rust:1.100-alpine \
  sh -c 'apk add -q musl-dev && cargo test --locked'
```
