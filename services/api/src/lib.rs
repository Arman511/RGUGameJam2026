use std::{panic::AssertUnwindSafe, sync::Arc, time::Duration};

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use futures_util::FutureExt;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tokio::sync::Mutex;
use tower_http::{
    cors::{AllowOrigin, CorsLayer},
    services::ServeDir,
};
use tracing::{info, warn};

pub mod admin;
pub mod auth;
pub mod config;
pub mod db;
pub mod error;
pub mod leaderboard;
pub mod matches;
pub mod models;
pub mod pages;

use config::Config;
use error::ApiError;
use matches::MatchManager;

const GAME_RELEASES_URL: &str = "https://github.com/Arman511/RGUGameJam2026/releases";
const LATEST_RELEASE_API_URL: &str =
    "https://api.github.com/repos/Arman511/RGUGameJam2026/releases/latest";
const VERSION_CACHE_TTL: Duration = Duration::from_secs(300);

#[derive(Clone)]
pub struct AppState {
    pub config: Config,
    pub db: SqlitePool,
    pub matches: Arc<MatchManager>,
    http: Client,
    version_cache: Arc<Mutex<Option<(std::time::Instant, ReleaseResponse)>>>,
}

#[derive(Clone, Debug, Serialize)]
struct ReleaseResponse {
    version: String,
    release_url: String,
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: Option<String>,
}

pub async fn build_app(config: Config) -> Result<Router, Box<dyn std::error::Error + Send + Sync>> {
    config.ensure_database_parent()?;
    let db = db::initialize(&config).await?;
    let matches = Arc::new(MatchManager::new(
        config.match_limit,
        config.join_timeout_seconds,
    ));
    let state = AppState {
        config: config.clone(),
        db,
        matches,
        http: Client::builder().timeout(Duration::from_secs(3)).build()?,
        version_cache: Arc::new(Mutex::new(None)),
    };

    let app = Router::new()
        .route("/health", get(health))
        .route("/api/v1/version", get(game_version))
        .merge(pages::router())
        .merge(auth::router())
        .merge(admin::router())
        .merge(leaderboard::router())
        .merge(matches::router())
        .nest_service("/static", ServeDir::new(config::static_dir()))
        .layer(middleware::from_fn(log_api_requests))
        .layer(cors_layer())
        .layer(middleware::from_fn(catch_panics))
        .with_state(state);

    if config.docs_enabled {
        info!("Interactive docs disabled during Rust migration");
    }
    Ok(app)
}

async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "status": "ok" }))
}

async fn game_version(State(state): State<AppState>) -> Result<Json<ReleaseResponse>, ApiError> {
    {
        let cache = state.version_cache.lock().await;
        if let Some((stored_at, release)) = cache.as_ref() {
            if stored_at.elapsed() < VERSION_CACHE_TTL {
                return Ok(Json(release.clone()));
            }
        }
    }

    let response = state
        .http
        .get(LATEST_RELEASE_API_URL)
        .header(header::ACCEPT, "application/vnd.github+json")
        .header(header::USER_AGENT, "ElementalKeep-update-check")
        .send()
        .await
        .map_err(|error| {
            warn!(error = %error, "Could not fetch latest game release");
            ApiError::service_unavailable(
                "Latest game release information is temporarily unavailable",
            )
        })?;
    if !response.status().is_success() {
        warn!(status = %response.status(), "GitHub release request failed");
        return Err(ApiError::service_unavailable(
            "Latest game release information is temporarily unavailable",
        ));
    }
    let release: GithubRelease = response.json().await.map_err(|error| {
        warn!(error = %error, "GitHub returned invalid latest release JSON");
        ApiError::bad_gateway("GitHub returned invalid latest release information")
    })?;
    let version = release
        .tag_name
        .filter(|version| !version.is_empty())
        .ok_or_else(|| {
            ApiError::bad_gateway("GitHub returned invalid latest release information")
        })?;
    let release = ReleaseResponse {
        release_url: format!("{GAME_RELEASES_URL}/tag/{}", urlencoding::encode(&version)),
        version,
    };
    *state.version_cache.lock().await = Some((std::time::Instant::now(), release.clone()));
    Ok(Json(release))
}

fn cors_layer() -> CorsLayer {
    CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(|origin: &HeaderValue, _| {
            origin
                .to_str()
                .ok()
                .is_some_and(matches::origin_is_allowed_from_header)
        }))
        .allow_methods([Method::DELETE, Method::GET, Method::POST, Method::OPTIONS])
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            header::HeaderName::from_static("x-admin-token"),
        ])
        .allow_credentials(true)
}

async fn log_api_requests(request: Request, next: Next) -> Response {
    if !request.uri().path().starts_with("/api/") {
        return next.run(request).await;
    }
    let started_at = std::time::Instant::now();
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    let user_agent = request
        .headers()
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .map(sanitized_user_agent)
        .unwrap_or_else(|| "unknown".to_string());
    let client_ip = request
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|address| address.0.ip().to_string())
        .unwrap_or_else(|| "unknown".to_string());
    let response = next.run(request).await;
    info!(
        "API request completed method={} path={} status={} duration_ms={:.2} client_ip={} user_agent={:?}",
        method,
        path,
        response.status().as_u16(),
        started_at.elapsed().as_secs_f64() * 1000.0,
        client_ip,
        user_agent
    );
    response
}

async fn catch_panics(request: Request, next: Next) -> Response {
    match AssertUnwindSafe(next.run(request)).catch_unwind().await {
        Ok(response) => response,
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "detail": "Internal server error" })),
        )
            .into_response(),
    }
}

fn sanitized_user_agent(value: &str) -> String {
    value
        .chars()
        .filter(|character| !character.is_control())
        .take(256)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_request_user_agent() {
        assert_eq!(sanitized_user_agent("Game/1\nbad"), "Game/1bad");
    }
}
