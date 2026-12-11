use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;
use tracing::error;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("{detail}")]
    Public {
        status: StatusCode,
        detail: String,
        authenticate: bool,
    },
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error("password hashing failed")]
    Password,
}

impl ApiError {
    pub fn bad_request(detail: impl Into<String>) -> Self {
        Self::Public {
            status: StatusCode::BAD_REQUEST,
            detail: detail.into(),
            authenticate: false,
        }
    }

    pub fn unauthorized(detail: impl Into<String>) -> Self {
        Self::Public {
            status: StatusCode::UNAUTHORIZED,
            detail: detail.into(),
            authenticate: true,
        }
    }

    pub fn conflict(detail: impl Into<String>) -> Self {
        Self::Public {
            status: StatusCode::CONFLICT,
            detail: detail.into(),
            authenticate: false,
        }
    }

    pub fn service_unavailable(detail: impl Into<String>) -> Self {
        Self::Public {
            status: StatusCode::SERVICE_UNAVAILABLE,
            detail: detail.into(),
            authenticate: false,
        }
    }

    pub fn not_found(detail: impl Into<String>) -> Self {
        Self::Public {
            status: StatusCode::NOT_FOUND,
            detail: detail.into(),
            authenticate: false,
        }
    }

    pub fn unprocessable(detail: impl Into<String>) -> Self {
        Self::Public {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            detail: detail.into(),
            authenticate: false,
        }
    }

    pub fn bad_gateway(detail: impl Into<String>) -> Self {
        Self::Public {
            status: StatusCode::BAD_GATEWAY,
            detail: detail.into(),
            authenticate: false,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, detail, authenticate) = match self {
            Self::Public {
                status,
                detail,
                authenticate,
            } => (status, detail, authenticate),
            Self::Database(error) => {
                error!(error = %error, "Database operation failed");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Internal server error".to_string(),
                    false,
                )
            }
            Self::Password => {
                error!("Password operation failed");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Internal server error".to_string(),
                    false,
                )
            }
        };

        let mut response = (status, Json(json!({ "detail": detail }))).into_response();
        if authenticate {
            response.headers_mut().insert(
                axum::http::header::WWW_AUTHENTICATE,
                "Bearer".parse().expect("valid Bearer challenge"),
            );
        }
        response
    }
}

pub type ApiResult<T> = Result<T, ApiError>;
