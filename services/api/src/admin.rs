use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::HeaderMap,
    routing::get,
};
use serde::Deserialize;
use subtle::ConstantTimeEq;

use crate::{
    AppState,
    db::normalize_timestamp,
    error::{ApiError, ApiResult},
    models::{MessageResponse, UserResponse},
};

#[derive(Debug, Deserialize)]
struct Pagination {
    #[serde(default)]
    offset: i64,
    #[serde(default = "default_limit")]
    limit: i64,
}

fn default_limit() -> i64 {
    100
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/admin/users", get(list_users))
        .route(
            "/api/v1/admin/users/{user_id}",
            axum::routing::delete(delete_user),
        )
}

async fn list_users(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<Pagination>,
) -> ApiResult<Json<Vec<UserResponse>>> {
    require_admin_token(&state, &headers)?;
    if query.offset < 0 || !(1..=500).contains(&query.limit) {
        return Err(ApiError::unprocessable(
            "Offset must be non-negative and limit must be between 1 and 500.",
        ));
    }
    let rows = sqlx::query_as::<_, (i64, String, String)>(
        "SELECT id, username, created_at FROM users ORDER BY id LIMIT ? OFFSET ?",
    )
    .bind(query.limit)
    .bind(query.offset)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|(id, username, created_at)| UserResponse {
                id,
                username,
                created_at: normalize_timestamp(created_at),
            })
            .collect(),
    ))
}

async fn delete_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_id): Path<i64>,
) -> ApiResult<Json<MessageResponse>> {
    require_admin_token(&state, &headers)?;
    let mut transaction = state.db.begin().await?;
    let exists = sqlx::query_scalar::<_, i64>("SELECT id FROM users WHERE id = ?")
        .bind(user_id)
        .fetch_optional(&mut *transaction)
        .await?;
    if exists.is_none() {
        return Err(ApiError::not_found("User not found"));
    }
    sqlx::query("DELETE FROM auth_tokens WHERE user_id = ?")
        .bind(user_id)
        .execute(&mut *transaction)
        .await?;
    sqlx::query("DELETE FROM scores WHERE user_id = ?")
        .bind(user_id)
        .execute(&mut *transaction)
        .await?;
    sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(user_id)
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(Json(MessageResponse {
        message: "User and associated records deleted",
    }))
}

fn require_admin_token(state: &AppState, headers: &HeaderMap) -> ApiResult<()> {
    let Some(expected) = state.config.admin_token.as_deref() else {
        return Err(ApiError::service_unavailable(
            "Admin endpoints are not configured",
        ));
    };
    let Some(provided) = headers
        .get("X-Admin-Token")
        .and_then(|value| value.to_str().ok())
    else {
        return Err(ApiError::unauthorized("Invalid admin token"));
    };
    if provided.as_bytes().ct_eq(expected.as_bytes()).unwrap_u8() != 1 {
        return Err(ApiError::unauthorized("Invalid admin token"));
    }
    Ok(())
}
