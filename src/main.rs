mod import;
mod migrate_board;

use std::{io::Read, process::ExitCode, time::Duration};

use axum::{Json, Router, extract::State, http::StatusCode, routing::get, serve::ListenerExt};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    signal::unix::{SignalKind, signal},
};
use tower_http::services::ServeDir;

const PORT: u16 = 3000;

const USAGE: &str = "Aufruf:
  rp-board-lite                                   Server starten
  rp-board-lite import <art> [--apply] < datei    Daten importieren
      art: board (daten.tsv) und danach dateien (dateien.tar) aus scripts/export-board.sh,
           benutzer oder personen (einzelne CSV-Listen)
      Ohne --apply wird nur geprüft und nichts gespeichert.
  rp-board-lite healthcheck";

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        [] => serve().await.map(|()| ExitCode::SUCCESS),
        ["healthcheck"] => healthcheck().await.map(|()| ExitCode::SUCCESS),
        ["import", kind] => run_import(kind, false).await,
        ["import", kind, "--apply"] => run_import(kind, true).await,
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    result.unwrap_or_else(|err| {
        eprintln!("Fehler: {err:#}");
        ExitCode::FAILURE
    })
}

async fn database() -> anyhow::Result<PgPool> {
    let url = std::env::var("DATABASE_URL").map_err(|_| anyhow::anyhow!("DATABASE_URL fehlt"))?;
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .acquire_timeout(Duration::from_secs(5))
        .connect(&url)
        .await?;
    sqlx::migrate!().run(&pool).await?;
    Ok(pool)
}

async fn serve() -> anyhow::Result<()> {
    let pool = database().await?;
    let static_dir = std::env::var("STATIC_DIR").unwrap_or_else(|_| "web".into());
    let app = Router::new()
        .route("/ready", get(ready))
        .fallback_service(ServeDir::new(static_dir).precompressed_br().precompressed_gzip())
        .with_state(pool);
    // Ohne TCP_NODELAY warten kleine Antworten rund 40 ms (Nagle-Algorithmus)
    let listener = TcpListener::bind(("0.0.0.0", PORT)).await?.tap_io(|stream| {
        let _ = stream.set_nodelay(true);
    });
    println!("RP-Management-Board Lite läuft auf Port {PORT}");
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
        })
        .await?;
    Ok(())
}

async fn ready(State(pool): State<PgPool>) -> (StatusCode, Json<Value>) {
    match sqlx::query("SELECT 1").execute(&pool).await {
        Ok(_) => (StatusCode::OK, Json(json!({ "status": "ok" }))),
        Err(err) => {
            eprintln!("Datenbank nicht erreichbar: {err}");
            (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "status": "db_unavailable" })))
        }
    }
}

async fn healthcheck() -> anyhow::Result<()> {
    let check = async {
        let mut stream = TcpStream::connect(("127.0.0.1", PORT)).await?;
        stream.write_all(b"GET /ready HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").await?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await?;
        anyhow::ensure!(answer.starts_with("HTTP/1.1 200"), "nicht bereit");
        Ok(())
    };
    tokio::time::timeout(Duration::from_secs(4), check).await?
}

async fn run_import(kind: &str, apply: bool) -> anyhow::Result<ExitCode> {
    let list = import::Kind::parse(kind);
    anyhow::ensure!(
        list.is_some() || matches!(kind, "board" | "dateien"),
        "Unbekannte Art „{kind}“ (board, dateien, benutzer oder personen)"
    );
    let pool = database().await?;
    let failed = if kind == "dateien" {
        let dir = std::env::var("UPLOAD_DIR").unwrap_or_else(|_| "data/uploads".into());
        let (report, failed) = migrate_board::files(&pool, std::io::stdin().lock(), dir.as_ref(), apply).await?;
        print!("{report}");
        failed
    } else {
        const LIMIT: u64 = 512 * 1024 * 1024;
        let mut input = Vec::new();
        std::io::stdin().take(LIMIT + 1).read_to_end(&mut input)?;
        anyhow::ensure!(input.len() as u64 <= LIMIT, "Die Datei ist größer als 512 MB");
        match list {
            Some(list) => {
                let report = import::run(&pool, list, &input, apply).await?;
                print!("{report}");
                report.has_errors()
            }
            None => {
                print!("{}", migrate_board::database(&pool, &import::decode(&input), apply).await?);
                false
            }
        }
    };
    if apply {
        println!("Gespeichert.");
    } else {
        println!("Nur geprüft, nichts gespeichert. Zum Übernehmen --apply anhängen.");
    }
    Ok(if failed { ExitCode::FAILURE } else { ExitCode::SUCCESS })
}
