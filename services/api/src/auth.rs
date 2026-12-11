use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use axum::{
    Json, Router,
    extract::State,
    http::HeaderMap,
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{Duration, SecondsFormat, Utc};
use sha2::{Digest, Sha256};
use sqlx::Row;
use unicode_categories::UnicodeCategories;

use crate::{
    AppState,
    db::{normalize_timestamp, parse_timestamp},
    error::{ApiError, ApiResult},
    models::{
        AuthResponse, LoginRequest, MessageResponse, RegisterRequest, RegisterResponse,
        UserResponse,
    },
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/auth/register", post(register))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/me", get(me))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/auth/logout_all", post(logout_all))
}

async fn register(
    State(state): State<AppState>,
    Json(payload): Json<RegisterRequest>,
) -> ApiResult<Json<RegisterResponse>> {
    let username = payload.username.trim().to_string();
    validate_username(&username)?;
    validate_password(&payload.password)?;

    let existing =
        sqlx::query_scalar::<_, i64>("SELECT 1 FROM users WHERE normalized_username = ? LIMIT 1")
            .bind(username.to_lowercase())
            .fetch_optional(&state.db)
            .await?;
    if existing.is_some() {
        return Err(ApiError::conflict("Username already exists"));
    }

    let password_hash = hash_password(&payload.password).await?;
    let result = sqlx::query(
        "INSERT INTO users (username, normalized_username, password_hash) VALUES (?, ?, ?)",
    )
    .bind(&username)
    .bind(username.to_lowercase())
    .bind(password_hash)
    .execute(&state.db)
    .await
    .map_err(|error| {
        if is_unique_violation(&error) {
            ApiError::conflict("Username already exists")
        } else {
            ApiError::Database(error)
        }
    })?;
    let user = get_user_by_id(&state, result.last_insert_rowid()).await?;
    Ok(Json(RegisterResponse {
        user,
        message: "registered",
    }))
}

async fn login(
    State(state): State<AppState>,
    Json(payload): Json<LoginRequest>,
) -> ApiResult<Json<AuthResponse>> {
    let username = payload.username.trim();
    validate_login_input(username, &payload.password)?;
    let row = sqlx::query(
        "SELECT id, username, password_hash, created_at
         FROM users
         WHERE normalized_username = ?",
    )
    .bind(username.to_lowercase())
    .fetch_optional(&state.db)
    .await?;
    let Some(row) = row else {
        return Err(ApiError::unauthorized("Invalid credentials"));
    };
    let stored_hash: String = row.try_get("password_hash")?;
    if !verify_password(&payload.password, &stored_hash).await {
        return Err(ApiError::unauthorized("Invalid credentials"));
    }

    sqlx::query(
        "DELETE FROM auth_tokens
         WHERE datetime(expires_at) <= datetime('now') OR revoked_at IS NOT NULL",
    )
    .execute(&state.db)
    .await?;

    let token = generate_token();
    let expires_at = Utc::now() + Duration::days(365);
    let expires_at_text = expires_at.to_rfc3339_opts(SecondsFormat::Secs, true);
    let user_id: i64 = row.try_get("id")?;
    sqlx::query("INSERT INTO auth_tokens (user_id, token_hash, expires_at) VALUES (?, ?, ?)")
        .bind(user_id)
        .bind(token_hash(&token))
        .bind(&expires_at_text)
        .execute(&state.db)
        .await?;

    Ok(Json(AuthResponse {
        token,
        user: UserResponse {
            id: user_id,
            username: row.try_get("username")?,
            created_at: normalize_timestamp(row.try_get("created_at")?),
        },
        expires_at: expires_at_text,
    }))
}

async fn me(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<Json<UserResponse>> {
    let token = bearer_token(&headers)?;
    current_user(&state, &token).await.map(Json)
}

async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<MessageResponse>> {
    let token = bearer_token(&headers)?;
    let user = current_user(&state, &token).await?;
    sqlx::query(
        "UPDATE auth_tokens
         SET revoked_at = ?
         WHERE user_id = ? AND token_hash = ?",
    )
    .bind(Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true))
    .bind(user.id)
    .bind(token_hash(&token))
    .execute(&state.db)
    .await?;
    Ok(Json(MessageResponse {
        message: "logged out",
    }))
}

async fn logout_all(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<MessageResponse>> {
    let token = bearer_token(&headers)?;
    let user = current_user(&state, &token).await?;
    sqlx::query(
        "UPDATE auth_tokens
         SET revoked_at = ?
         WHERE user_id = ?",
    )
    .bind(Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true))
    .bind(user.id)
    .execute(&state.db)
    .await?;
    Ok(Json(MessageResponse {
        message: "logged out all sessions",
    }))
}

pub async fn current_user(state: &AppState, token: &str) -> ApiResult<UserResponse> {
    let row = sqlx::query(
        "SELECT u.id, u.username, u.created_at, t.expires_at, t.revoked_at
         FROM auth_tokens t
         JOIN users u ON u.id = t.user_id
         WHERE t.token_hash = ?",
    )
    .bind(token_hash(token))
    .fetch_optional(&state.db)
    .await?;
    let Some(row) = row else {
        return Err(ApiError::unauthorized("Invalid or revoked token"));
    };
    if row.try_get::<Option<String>, _>("revoked_at")?.is_some() {
        return Err(ApiError::unauthorized("Invalid or revoked token"));
    }
    let expires_at: String = row.try_get("expires_at")?;
    if parse_timestamp(&expires_at).is_none_or(|expires_at| expires_at <= Utc::now()) {
        return Err(ApiError::unauthorized("Token expired"));
    }
    Ok(UserResponse {
        id: row.try_get("id")?,
        username: row.try_get("username")?,
        created_at: normalize_timestamp(row.try_get("created_at")?),
    })
}

pub fn bearer_token(headers: &HeaderMap) -> ApiResult<String> {
    let value = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| ApiError::unauthorized("Missing bearer token"))?;
    let Some((scheme, token)) = value.split_once(char::is_whitespace) else {
        return Err(ApiError::unauthorized("Missing bearer token"));
    };
    if !scheme.eq_ignore_ascii_case("bearer") || token.trim().is_empty() {
        return Err(ApiError::unauthorized("Missing bearer token"));
    }
    Ok(token.trim().to_string())
}

async fn get_user_by_id(state: &AppState, user_id: i64) -> ApiResult<UserResponse> {
    let row = sqlx::query("SELECT id, username, created_at FROM users WHERE id = ?")
        .bind(user_id)
        .fetch_one(&state.db)
        .await?;
    Ok(UserResponse {
        id: row.try_get("id")?,
        username: row.try_get("username")?,
        created_at: normalize_timestamp(row.try_get("created_at")?),
    })
}

fn validate_username(username: &str) -> ApiResult<()> {
    let length = username.chars().count();
    if !(3..=32).contains(&length) {
        return Err(ApiError::unprocessable(
            "Username must be between 3 and 32 characters.",
        ));
    }
    Ok(())
}

fn validate_login_input(username: &str, password: &str) -> ApiResult<()> {
    validate_username(username)?;
    if !(8..=128).contains(&password.chars().count()) {
        return Err(ApiError::unprocessable(
            "Password must be between 8 and 128 characters.",
        ));
    }
    Ok(())
}

fn validate_password(password: &str) -> ApiResult<()> {
    if !(8..=128).contains(&password.chars().count()) {
        return Err(ApiError::unprocessable(
            "Password must be between 8 and 128 characters.",
        ));
    }
    let requirements = [
        (
            password.chars().any(char::is_uppercase),
            "an uppercase letter",
        ),
        (
            password.chars().any(char::is_lowercase),
            "a lowercase letter",
        ),
        (
            password
                .chars()
                .any(|character| character.is_number_decimal_digit()),
            "a number",
        ),
        (
            password
                .chars()
                .any(|character| !character.is_alphanumeric() && !character.is_whitespace()),
            "a symbol",
        ),
    ];
    let missing: Vec<_> = requirements
        .into_iter()
        .filter_map(|(satisfied, description)| (!satisfied).then_some(description))
        .collect();
    if !missing.is_empty() {
        return Err(ApiError::unprocessable(format!(
            "Password must include {}.",
            missing.join(", ")
        )));
    }
    Ok(())
}

async fn hash_password(password: &str) -> ApiResult<String> {
    let password = password.as_bytes().to_vec();
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(&password)
            .map(|hash| hash.to_string())
            .map_err(|_| ApiError::Password)
    })
    .await
    .map_err(|_| ApiError::Password)?
}

async fn verify_password(password: &str, password_hash: &str) -> bool {
    let password = password.as_bytes().to_vec();
    let password_hash = password_hash.to_string();
    tokio::task::spawn_blocking(move || {
        let Ok(parsed) = PasswordHash::new(&password_hash) else {
            return false;
        };
        Argon2::default()
            .verify_password(&password, &parsed)
            .is_ok()
    })
    .await
    .unwrap_or(false)
}

fn generate_token() -> String {
    let bytes: [u8; 32] = rand::random();
    URL_SAFE_NO_PAD.encode(bytes)
}

fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn is_unique_violation(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .and_then(|error| error.code())
        .is_some_and(|code| code == "2067" || code == "1555")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_password_complexity() {
        assert!(validate_password("S3cretpass!").is_ok());
        assert!(validate_password("lowercase1!").is_err());
        assert!(validate_password("UPPERCASE1!").is_err());
        assert!(validate_password("NoDigits!!").is_err());
        assert!(validate_password("NoSymbol123").is_err());
    }

    #[test]
    fn token_hash_is_sha256_hex() {
        assert_eq!(token_hash("token").len(), 64);
    }
}
