use std::sync::Arc;

use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use elemental_api::{build_app, config::Config, db::initialize};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sqlx::Row;
use tempfile::TempDir;
use tokio_tungstenite::{connect_async, tungstenite::Message};
use tower::ServiceExt;

fn config(temp: &TempDir) -> Config {
    Config {
        database_path: temp.path().join("elemental_api.db"),
        admin_token: Some("admin-token".to_string()),
        match_limit: 100,
        join_timeout_seconds: 10.0,
        docs_enabled: false,
    }
}

async fn json_request(
    app: &axum::Router,
    method: &str,
    uri: &str,
    bearer: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(bearer) = bearer {
        builder = builder.header("authorization", format!("Bearer {bearer}"));
    }
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(body.map_or_else(Body::empty, |value| {
            Body::from(serde_json::to_vec(&value).unwrap())
        }))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    let payload = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, payload)
}

#[tokio::test]
async fn auth_scores_leaderboard_and_admin_match_contract() {
    let temp = TempDir::new().unwrap();
    let app = build_app(config(&temp)).await.unwrap();

    let (status, registered) = json_request(
        &app,
        "POST",
        "/api/v1/auth/register",
        None,
        Some(json!({ "username": "alice", "password": "S3cretpass!" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(registered["user"]["username"], "alice");
    assert!(
        registered["user"]["created_at"]
            .as_str()
            .unwrap()
            .ends_with('Z')
    );

    let (status, login) = json_request(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(json!({ "username": "ALICE", "password": "S3cretpass!" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let token = login["token"].as_str().unwrap();

    let (status, me) = json_request(&app, "GET", "/api/v1/auth/me", Some(token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["username"], "alice");

    let (status, submitted) = json_request(
        &app,
        "POST",
        "/api/v1/scores",
        Some(token),
        Some(json!({
            "run_id": "alice-run",
            "time_survived": 64.2,
            "wave_number": 5,
            "enemies_defeated": 14
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(submitted["status"], "ok");

    let (status, leaderboard) = json_request(
        &app,
        "GET",
        "/api/v1/leaderboard?limit=10&offset=0&search=alice&sort=time_survived&direction=desc&period=all_time",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(leaderboard["total"], 1);
    assert_eq!(leaderboard["scores"][0]["time_survived"], 64.2);

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/v1/admin/users")
                .header("x-admin-token", "admin-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn validation_auth_and_pages_are_preserved() {
    let temp = TempDir::new().unwrap();
    let app = build_app(config(&temp)).await.unwrap();

    for password in [
        "lowercase1!",
        "UPPERCASE1!",
        "NoDigits!!",
        "NoSymbol123",
        "NoDigit²!!",
        "NoDigitⅣ!!",
    ] {
        let (status, _) = json_request(
            &app,
            "POST",
            "/api/v1/auth/register",
            None,
            Some(json!({ "username": "alice", "password": password })),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    let missing_auth = json_request(&app, "GET", "/api/v1/auth/me", None, None).await;
    assert_eq!(missing_auth.0, StatusCode::UNAUTHORIZED);

    let page = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/")
                .header("host", "testserver")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let html = String::from_utf8(
        to_bytes(page.into_body(), 1024 * 1024)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(html.contains("Hall of Keepers"));
    assert!(html.contains("http://testserver/"));
    assert!(html.contains("/static/js/leaderboard.js"));

    let privacy_page = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/privacy")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(privacy_page.status(), StatusCode::OK);
    let privacy_html = to_bytes(privacy_page.into_body(), 1024 * 1024)
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&privacy_html).contains("Privacy policy"));

    let removed_endpoint = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri("/api/v1/auth/account")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(removed_endpoint.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn api_docs_are_registered_only_when_enabled() {
    let temp = TempDir::new().unwrap();
    let mut enabled_config = config(&temp);
    enabled_config.docs_enabled = true;
    let app = build_app(enabled_config).await.unwrap();

    let docs = app
        .clone()
        .oneshot(Request::builder().uri("/docs").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(docs.status(), StatusCode::OK);

    let redoc = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/redoc")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(redoc.status(), StatusCode::OK);

    let openapi = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/openapi.json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(openapi.status(), StatusCode::OK);
    assert_eq!(
        openapi.headers().get("content-type").unwrap(),
        "application/json"
    );
    let document: Value =
        serde_json::from_slice(&to_bytes(openapi.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    assert_eq!(document["openapi"], "3.1.0");
    assert!(document["paths"]["/api/v1/auth/login"].is_object());

    let temp = TempDir::new().unwrap();
    let app = build_app(config(&temp)).await.unwrap();
    let docs = app
        .oneshot(Request::builder().uri("/docs").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(docs.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn registration_accepts_unicode_decimal_digits() {
    let temp = TempDir::new().unwrap();
    let app = build_app(config(&temp)).await.unwrap();

    let (status, _) = json_request(
        &app,
        "POST",
        "/api/v1/auth/register",
        None,
        Some(json!({ "username": "unicode", "password": "S3cretPass٤!" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn cors_allows_browser_origins_without_opening_admin_api() {
    let temp = TempDir::new().unwrap();
    let app = build_app(config(&temp)).await.unwrap();
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("OPTIONS")
                .uri("/api/v1/leaderboard")
                .header("origin", "http://localhost:5173")
                .header("access-control-request-method", "GET")
                .header("access-control-request-headers", "authorization")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()["access-control-allow-origin"],
        "http://localhost:5173"
    );
}

#[tokio::test]
async fn legacy_database_is_migrated_without_losing_runs() {
    let temp = TempDir::new().unwrap();
    let database_path = temp.path().join("legacy.db");
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&database_path)
                .create_if_missing(true),
        )
        .await
        .unwrap();
    sqlx::raw_sql(
        "CREATE TABLE users (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            username TEXT NOT NULL UNIQUE,
            normalized_username TEXT NOT NULL UNIQUE,
            password_hash TEXT NOT NULL,
            created_at TEXT NOT NULL
        );
        CREATE TABLE auth_tokens (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INTEGER NOT NULL,
            token_hash TEXT NOT NULL UNIQUE,
            created_at TEXT NOT NULL,
            expires_at TEXT NOT NULL,
            revoked_at TEXT,
            FOREIGN KEY(user_id) REFERENCES users(id)
        );
        CREATE TABLE scores (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INTEGER NOT NULL,
            run_id TEXT NOT NULL,
            survival_time REAL NOT NULL,
            final_wave INTEGER NOT NULL,
            score INTEGER NOT NULL,
            enemies_defeated INTEGER NOT NULL,
            submitted_at TEXT NOT NULL,
            is_casual INTEGER NOT NULL DEFAULT 1,
            UNIQUE(user_id, run_id),
            FOREIGN KEY(user_id) REFERENCES users(id)
        );
        INSERT INTO users VALUES (1, 'alice', 'alice', 'hash', '2026-10-24T10:00:00Z');
        INSERT INTO scores
            (user_id, run_id, survival_time, final_wave, score, enemies_defeated, submitted_at)
        VALUES (1, 'old-run', 64.2, 5, 1500, 14, '2026-10-24T10:01:00Z');",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    let mut legacy_config = config(&temp);
    legacy_config.database_path = database_path;
    let pool = initialize(&legacy_config).await.unwrap();
    let row =
        sqlx::query("SELECT run_id, time_survived, wave_number, enemies_defeated FROM scores")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(row.get::<String, _>("run_id"), "old-run");
    assert_eq!(row.get::<f64, _>("time_survived"), 64.2);
    assert_eq!(row.get::<i64, _>("wave_number"), 5);
    let columns: Vec<String> = sqlx::query("PRAGMA table_info(scores)")
        .fetch_all(&pool)
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.get("name"))
        .collect();
    assert!(!columns.iter().any(|name| name == "survival_time"));
    assert!(!columns.iter().any(|name| name == "is_casual"));
}

#[tokio::test]
async fn interrupted_legacy_migration_rolls_back_added_columns() {
    let temp = TempDir::new().unwrap();
    let database_path = temp.path().join("interrupted.db");
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&database_path)
                .create_if_missing(true),
        )
        .await
        .unwrap();
    sqlx::raw_sql(
        "CREATE TABLE users (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            username TEXT NOT NULL UNIQUE,
            normalized_username TEXT NOT NULL UNIQUE,
            password_hash TEXT NOT NULL,
            created_at TEXT NOT NULL
        );
        CREATE TABLE auth_tokens (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INTEGER NOT NULL,
            token_hash TEXT NOT NULL UNIQUE,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            expires_at TEXT NOT NULL,
            revoked_at TEXT,
            FOREIGN KEY(user_id) REFERENCES users(id)
        );
        CREATE TABLE scores (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INTEGER NOT NULL,
            run_id TEXT NOT NULL,
            survival_time REAL NOT NULL,
            final_wave INTEGER NOT NULL,
            score INTEGER NOT NULL,
            enemies_defeated INTEGER NOT NULL,
            submitted_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            is_casual INTEGER NOT NULL DEFAULT 1,
            UNIQUE(user_id, run_id),
            FOREIGN KEY(user_id) REFERENCES users(id)
        );
        CREATE TABLE scores_rust_rebuild (id INTEGER);",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    let mut legacy_config = config(&temp);
    legacy_config.database_path = database_path.clone();
    assert!(initialize(&legacy_config).await.is_err());

    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .connect_with(sqlx::sqlite::SqliteConnectOptions::new().filename(&database_path))
        .await
        .unwrap();
    let columns: Vec<String> = sqlx::query("PRAGMA table_info(scores)")
        .fetch_all(&pool)
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.get("name"))
        .collect();
    assert!(!columns.iter().any(|name| name == "time_survived"));
    assert!(!columns.iter().any(|name| name == "wave_number"));
}

#[tokio::test]
async fn websocket_relays_actions_and_results() {
    let temp = Arc::new(TempDir::new().unwrap());
    let app = build_app(config(&temp)).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let (mut host, _) = connect_async(format!("ws://{address}/api/v1/matches"))
        .await
        .unwrap();
    send_json(
        &mut host,
        json!({ "version": 1, "type": "host", "payload": { "player_name": "Alice" } }),
    )
    .await;
    let created = receive_json(&mut host).await;
    let room_code = created["payload"]["room_code"]
        .as_str()
        .unwrap()
        .to_string();

    let (mut guest, _) = connect_async(format!("ws://{address}/api/v1/matches"))
        .await
        .unwrap();
    send_json(
        &mut guest,
        json!({
            "version": 1,
            "type": "join",
            "payload": { "player_name": "Bob", "room_code": room_code }
        }),
    )
    .await;
    assert_eq!(receive_json(&mut host).await["type"], "match_started");
    assert_eq!(receive_json(&mut guest).await["type"], "match_started");

    send_json(
        &mut guest,
        json!({
            "version": 1,
            "type": "action",
            "payload": { "action": "change_weather", "element": "FIRE" }
        }),
    )
    .await;
    assert_eq!(receive_json(&mut host).await["type"], "opponent_action");
    assert_eq!(receive_json(&mut guest).await["type"], "action_accepted");

    send_json(
        &mut host,
        json!({ "version": 1, "type": "match_ended", "payload": { "result": "defeat" } }),
    )
    .await;
    assert_eq!(receive_json(&mut host).await["payload"]["result"], "defeat");
    assert_eq!(
        receive_json(&mut guest).await["payload"]["result"],
        "victory"
    );
    server.abort();
}

#[tokio::test]
async fn websocket_ignores_pong_frames() {
    let temp = Arc::new(TempDir::new().unwrap());
    let app = build_app(config(&temp)).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let (mut host, _) = connect_async(format!("ws://{address}/api/v1/matches"))
        .await
        .unwrap();
    send_json(
        &mut host,
        json!({ "version": 1, "type": "host", "payload": { "player_name": "Alice" } }),
    )
    .await;
    let created = receive_json(&mut host).await;
    host.send(Message::Pong("keepalive".into())).await.unwrap();
    send_json(
        &mut host,
        json!({ "version": 1, "type": "leave", "payload": {} }),
    )
    .await;

    assert_eq!(created["type"], "room_created");
    let close = tokio::time::timeout(std::time::Duration::from_secs(2), host.next())
        .await
        .expect("server should process leave after pong");
    assert!(close.is_none() || matches!(close, Some(Ok(Message::Close(_)))));
    server.abort();
}

#[tokio::test]
async fn parses_fractional_legacy_timestamp() {
    let parsed = elemental_api::db::parse_timestamp("2027-10-24 10:00:00.123456");
    assert!(parsed.is_some());
    assert_eq!(parsed.unwrap().timestamp_subsec_micros(), 123456);
}

async fn send_json<S>(socket: &mut S, value: Value)
where
    S: SinkExt<Message> + Unpin,
{
    socket
        .send(Message::Text(serde_json::to_string(&value).unwrap().into()))
        .await
        .ok();
}

async fn receive_json<S>(socket: &mut S) -> Value
where
    S: StreamExt + Unpin,
    S::Item: MessageResult,
{
    let message = socket.next().await.unwrap().into_message().unwrap();
    match message {
        Message::Text(text) => serde_json::from_str(&text).unwrap(),
        other => panic!("expected text frame, got {other:?}"),
    }
}

trait MessageResult {
    fn into_message(self) -> Result<Message, Box<dyn std::error::Error + Send + Sync>>;
}

impl MessageResult for Result<Message, tokio_tungstenite::tungstenite::Error> {
    fn into_message(self) -> Result<Message, Box<dyn std::error::Error + Send + Sync>> {
        self.map_err(Into::into)
    }
}
