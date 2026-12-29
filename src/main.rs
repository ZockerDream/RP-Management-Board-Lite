mod admin;
mod auth;
mod calc;
mod config;
mod finance;
mod import;
mod jobs;
mod migrate_board;
mod org;
mod security;
mod seed;
mod settings;
mod teams;

use std::{io::Read, net::SocketAddr, process::ExitCode, time::Duration};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderName, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::Response,
    routing::get,
    serve::ListenerExt,
};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    signal::unix::{SignalKind, signal},
};
use tower_http::services::ServeDir;

use crate::auth::AppState;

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
    let config = config::Config::from_env()?;
    let pool = database().await?;
    seed::run(&pool, config::Admin::from_env()).await?;
    jobs::spawn(pool.clone(), config.tz.clone());
    let static_dir = std::env::var("STATIC_DIR").unwrap_or_else(|_| "web".into());
    let app = Router::new()
        .route("/ready", get(ready))
        .nest("/api", auth::routes().merge(admin::routes()).merge(teams::routes()).merge(finance::routes()).layer(middleware::from_fn(no_store)))
        .fallback_service(ServeDir::new(static_dir).precompressed_br().precompressed_gzip())
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn(security_headers))
        .with_state(AppState::new(pool.clone(), config));
    // Ohne TCP_NODELAY warten kleine Antworten rund 40 ms (Nagle-Algorithmus)
    let listener = TcpListener::bind(("0.0.0.0", PORT)).await?.tap_io(|stream| {
        let _ = stream.set_nodelay(true);
    });
    println!("RP-Management-Board Lite läuft auf Port {PORT}");
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async move {
            tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
        })
        .await?;
    Ok(())
}

/// Nur eigene Dateien, keine Skripte oder Stile im HTML, nicht einbettbar.
async fn security_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    for (name, value) in [
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'self'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'self'; form-action 'self'",
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::REFERRER_POLICY, "strict-origin-when-cross-origin"),
        (HeaderName::from_static("permissions-policy"), "camera=(), microphone=(), geolocation=()"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    // Seiten und Skripte vor jeder Nutzung nachfragen, sonst mischt der Browser nach einem Update Alt und Neu
    headers.entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("no-cache"));
    response
}

/// Antworten der API nie zwischenspeichern, weder im Browser noch in einem Proxy davor.
async fn no_store(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn ready(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    match sqlx::query("SELECT 1").execute(&state.pool).await {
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
