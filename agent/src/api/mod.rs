//! REST + WebSocket API. Each feature module contributes its own routes.
mod system;

use crate::state::Shared;
use axum::{http::StatusCode, response::IntoResponse, Json, Router};
use serde_json::json;

pub fn routes() -> Router<Shared> {
    Router::new()
        .merge(system::routes())
        .merge(crate::shell::routes())
        .merge(crate::fs::routes())
        .merge(crate::sysmon::routes())
        .merge(crate::actions::routes())
        .merge(crate::desktop::routes())
}

/// Routes that authenticate themselves (health check, action webhooks with their own token).
pub fn public_routes() -> Router<Shared> {
    Router::new().merge(system::public_routes()).merge(crate::actions::public_routes())
}

/// JSON error helper used across modules.
pub struct ApiError(pub StatusCode, pub String);

impl IntoResponse for ApiError {
    fn into_response(self) -> axum::response::Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl<E: std::fmt::Display> From<E> for ApiError {
    fn from(e: E) -> Self {
        ApiError(StatusCode::BAD_REQUEST, e.to_string())
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

pub fn bad(msg: impl Into<String>) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg.into())
}
pub fn not_found(msg: impl Into<String>) -> ApiError {
    ApiError(StatusCode::NOT_FOUND, msg.into())
}
pub fn stepup() -> ApiError {
    ApiError(StatusCode::FORBIDDEN, "stepup required".into())
}
