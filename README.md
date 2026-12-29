# RP-Management-Board Lite

Schlanke Variante des RP-Management-Boards. Stand: Grundgerüst mit Startseite und Statusprüfung, noch kein Login und keine Funktionen.

## Start

```sh
cp .env.example .env   # DB_PASSWORD eintragen
docker compose up -d --build
```

Danach: <http://localhost:8089> (Status: `/ready`)
