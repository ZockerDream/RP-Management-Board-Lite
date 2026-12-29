# RP-Management-Board Lite

Schlanke Variante des RP-Management-Boards: Rust (Axum, SQLx) und PostgreSQL 16.
Stand: Anmeldung im Design V4 (Passwort, 2FA, Sitzungen), Verwaltung von Benutzern, Rollen und Gruppen, Organisationen, Finanzen, Dashboard, Import. Noch keine Oberfläche für die übrigen Daten.

## Start

```sh
cp .env.example .env   # DB_PASSWORD, JWT_SECRET, ENCRYPTION_KEY und ADMIN_* eintragen
docker compose up -d --build
```

Danach: <http://localhost:8089> (Status: `/ready`)

## Anmeldung

- Gibt es noch keinen Admin, legt der Start ihn aus `ADMIN_EMAIL`, `ADMIN_PASSWORD` und `ADMIN_NAME` an.
- Regeln wie im großen Board: 5 Fehlversuche sperren das Konto 15 Minuten, höchstens 10 Versuche je Minute und
  Adresse, Sitzung 14 Tage, abgelaufene und deaktivierte Konten kommen nicht hinein.
- 2FA aus dem großen Board funktioniert (Authenticator-App und Wiederherstellungscodes), wenn `ENCRYPTION_KEY`
  derselbe ist.
- Von außen nur über HTTPS betreiben und `APP_URL=https://…` setzen. Hinter einem Reverse-Proxy zusätzlich
  `TRUST_PROXY=true`, sonst teilen sich alle das Anmelde-Limit.
- **Noch nicht gebaut:** 2FA einrichten, Passwort vergessen, Einladungen, Registrierung, Profil. Auch „2FA ist
  Pflicht“ aus dem großen Board wird deshalb noch nicht erzwungen.

## Administration

Sichtbar für Konten mit der Rolle „Admin“ (auch über eine Gruppe), unter „Administration“:

- **Benutzer:** anlegen (mit Passwort), bearbeiten, sperren, Zugangsablauf, 2FA zurücksetzen, abmelden, löschen,
  CSV-Export. Löschen deaktiviert das Konto und macht die E-Mail-Adresse frei, die Daten bleiben.
- **Rollen und Rechte:** eigene Rollen mit Rechte-Matrix und Standardrolle. Die Systemrollen „Admin“ und „User“ sind
  fest. Rechte für Benutzer, Rollen, Gruppen, Audit, Einstellungen und Backups wirken nur zusammen mit „Admin“.
- **Gruppen:** Mitglieder und Rollen. Die E-Mail-Domain wirkt erst, sobald es die Registrierung gibt.

Der letzte aktive Admin ohne Ablaufdatum (mit direkt zugewiesener Rolle) lässt sich nicht sperren, befristen, herabstufen
oder löschen.

## Organisationen

Sichtbar mit dem Recht `team:read`. Regeln wie im großen Board:

- **Mitglieder** mit Rang und beliebig vielen Gruppen. Hinzugefügt wird per E-Mail ein vorhandenes, aktives Konto.
- **Ränge und Gruppen** mit Rechten je Funktion (Kein Zugriff bis Verwalten), dazu persönliche Rechte je Mitglied.
- **Inhaber** dürfen alles. Alle anderen verwalten nur Ränge und Mitglieder unter dem eigenen Rang und vergeben nie
  mehr, als sie selbst haben. Ohne Mitgliedschaft ist eine Organisation unsichtbar, auch für Admins.
- Der letzte aktive Inhaber kann nicht austreten, herabgestuft oder gelöscht werden. Wird sein Konto gesperrt oder
  deaktiviert, hat die Organisation so lange keinen handlungsfähigen Inhaber.
- Beim Löschen zeigt Lite, was mitgelöscht wird, auch Daten ohne eigene Seite (z. B. nach dem Umzug).

**Noch ohne Wirkung:** Rechte außer „Mitglieder & Ränge“ und „Konten & Buchungen“ greifen erst, wenn der jeweilige Bereich
gebaut ist.
**Noch nicht gebaut:** Einladungen an neue E-Mail-Adressen und Benachrichtigungen. Discord ist abgewählt.

## Finanzen und Dashboard

- **Konten:** persönlich oder einer Organisation zugeordnet, mit eigenen Kategorien. Archivierte Konten lassen sich
  nicht bebuchen. Beim Löschen verschwinden auch Buchungen, Belege und Daueraufträge des Kontos.
- **Transaktionen:** Suche, Filter, CSV-Export, je Buchung bis zu 10 Belege (PDF, PNG, JPEG, höchstens 10 MB).
- **Zinsen** je Konto und **Daueraufträge** (auch mit anderen geteilt, erst nach deren Zustimmung). Die App prüft beim
  Start und danach alle 15 Minuten; nach einer Pause oder dem Umzug holt sie Fälliges selbst nach, nichts doppelt.
- **Dashboard:** Kennzahlen, Cashflow, Kategorien, Prognose, Konten und letzte Buchungen. Module lassen sich
  verschieben, verbreitern und ausblenden. Währungen werden nie zusammengerechnet, sondern einzeln ausgewählt.
- **Nicht in Lite:** Budgets (Limits), Sparziele, Umbuchungen, Screenshot-Buchungen, Berichte, Rechnungen, Kasse,
  Gehaltslauf. „Objektkosten“ aus dem großen Board werden angezeigt, aber nicht gebucht.
- Es gibt noch keine Benachrichtigungen: Anfragen zum Teilen stehen auf der Seite „Daueraufträge“.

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
2. In eine **neue** Lite-Installation, erst prüfen, dann mit `--apply` übernehmen. Der Administrator aus der `.env`
   wird dabei ersetzt (auch wenn du dich mit ihm schon angemeldet hast); danach gilt das Konto aus dem großen Board.
   Sobald in Lite weitere Konten, Rollen, Gruppen, Organisationen, Personen oder Daten angelegt sind, wird der Umzug abgelehnt
   (auch gelöschte Konten zählen).
   ```sh
   docker compose exec -T api rp-board-lite import board < export/daten.tsv
   docker compose exec -T api rp-board-lite import board --apply < export/daten.tsv
   docker compose exec -T api rp-board-lite import dateien --apply < export/dateien.tar
   ```
3. `ENCRYPTION_KEY` aus der `.env` des großen Boards in die `.env` von Lite übernehmen, sonst lassen sich
   2FA-Geheimnisse und Tür-PINs nicht entschlüsseln. Danach `docker compose up -d`.
4. Den Ordner `export/` löschen: Er enthält Passwort-Hashes und medizinische Angaben.

Die Datenbank wird ganz oder gar nicht übernommen; ein Fehler in einer Zeile bricht alles ab.

**Kommt nicht mit:**
- Alles zu abgewählten Funktionen. Der Export nennt die Tabellen mit Daten, die zurückbleiben.
- Schwimm- und Radstrecken, Rechte auf Aktenarten und Doku-Kategorien.
- Die Zuordnung von Buchungen zu Sparzielen und Umbuchungen, Gehaltseinstellungen. Die Buchungen selbst kommen
  alle mit, auch die aus Gehalt, Rechnungen, Kasse und Umbuchungen, damit die Kontostände stimmen.
- Sitzungen, offene Einladungen und Passwort-Links (alle melden sich neu an).

Protokoll und Benachrichtigungen kommen vollständig mit, auch Einträge zu abgewählten Funktionen.

### Lite zurücksetzen (vor dem Umzug, nach dem Ausprobieren)

**Löscht alle Daten und Dateien von Lite unwiderruflich.** Die `.env` und das große Board bleiben unberührt. Im Ordner
von Lite ausführen:

```sh
docker compose down -v && docker compose up -d
```

## Einzelne Listen importieren

```sh
docker compose exec -T api rp-board-lite import personen < personen.csv           # prüfen
docker compose exec -T api rp-board-lite import personen --apply < personen.csv   # übernehmen
```

`personen` (CSV aus den Personenakten) legt an bzw. ändert über die ID; ohne ID werden vorhandene Namen
übersprungen. `benutzer` (CSV aus dem User-Management) legt Konten **ohne Passwort** mit der Standardrolle an; ein Admin setzt es unter „Benutzer“.
Vor einem Umzug nicht benutzen: Der Umzug braucht eine neue Installation.

Eine Upload-Seite folgt mit der Administration.

## Messen

`node scripts/messen.mjs rp-board-lite-api:0.6.0` misst den laufenden Stack (startet dabei die App mehrmals neu).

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
