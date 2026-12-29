# RP-Management-Board Lite – Anleitung für KI-Assistenten

- Mit dem Auftraggeber auf Deutsch kommunizieren; UI und Doku sind deutsch (echte Umlaute, Du-Form).
- Stack wie beim großen Board: Node 22, Fastify 5, ESM-JavaScript, `pg`, PostgreSQL 16; Frontend ohne Build und ohne Framework.
- Port 8089, Compose-Projekt `rp-board-lite`. Nie `budget-manager` verwenden (Volumes des großen Boards).
- Commit und Push nur auf Anweisung. Hauptbranch ist `develop`.
- `.env` wird nie committet.
- Offen: Welche Funktionen „Lite“ bekommt, ist noch nicht festgelegt.

## Modellwahl

- **Opus** als Advisor: vor größeren Entscheidungen und vor dem Abschluss um Rat fragen.
- **Sonnet** für Code: Programmieren, Ändern, Fehlersuche, Tests.
- **Haiku** für Text, Doku und Recherche: README, Kommentare, Suche im Netz oder Repo.
- Bei Unteragenten das passende Modell mitgeben (`model`: `opus`, `sonnet`, `haiku`).
