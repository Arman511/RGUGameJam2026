use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
pub struct RegisterRequest {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

#[derive(Clone, Debug, Serialize, sqlx::FromRow)]
pub struct UserResponse {
    pub id: i64,
    pub username: String,
    pub created_at: String,
}

#[derive(Debug, Serialize)]
pub struct RegisterResponse {
    pub user: UserResponse,
    pub message: &'static str,
}

#[derive(Debug, Serialize)]
pub struct AuthResponse {
    pub token: String,
    pub user: UserResponse,
    pub expires_at: String,
}

#[derive(Debug, Serialize)]
pub struct MessageResponse {
    pub message: &'static str,
}

#[derive(Debug, Deserialize)]
pub struct RunSubmit {
    pub run_id: String,
    pub time_survived: f64,
    pub wave_number: i64,
    pub enemies_defeated: i64,
}

#[derive(Debug, Serialize)]
pub struct RunSubmittedResponse {
    pub status: &'static str,
    pub run_id: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LeaderboardPeriod {
    LastHour,
    LastDay,
    LastWeek,
    LastMonth,
    LastYear,
    Custom,
    #[default]
    AllTime,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaderboardSort {
    #[default]
    TimeSurvived,
    WaveNumber,
    EnemiesDefeated,
    Username,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortDirection {
    Asc,
    #[default]
    Desc,
}

fn default_limit() -> i64 {
    10
}

#[derive(Debug, Deserialize)]
pub struct LeaderboardQuery {
    #[serde(default = "default_limit")]
    pub limit: i64,
    #[serde(default)]
    pub offset: i64,
    #[serde(default)]
    pub search: String,
    #[serde(default)]
    pub sort: LeaderboardSort,
    #[serde(default)]
    pub direction: SortDirection,
    #[serde(default)]
    pub period: LeaderboardPeriod,
    pub start_date: Option<NaiveDate>,
    pub end_date: Option<NaiveDate>,
}

#[derive(Debug, Serialize)]
pub struct RunResponse {
    pub run_id: String,
    pub username: String,
    pub time_survived: f64,
    pub wave_number: i64,
    pub enemies_defeated: i64,
    pub submitted_at: String,
}

#[derive(Debug, Serialize)]
pub struct LeaderboardResponse {
    pub scores: Vec<RunResponse>,
    pub total: i64,
    pub offset: i64,
    pub limit: i64,
}

#[derive(Debug, Serialize)]
pub struct MatchConfigResponse {
    pub join_timeout_seconds: f64,
}
