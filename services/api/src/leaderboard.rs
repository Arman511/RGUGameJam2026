use axum::{
    Json, Router,
    extract::{Query, State},
    http::HeaderMap,
    routing::{get, post},
};
use chrono::{Datelike, Days, Months, NaiveDate, Utc};
use sqlx::{QueryBuilder, Row, Sqlite};

use crate::{
    AppState,
    auth::{bearer_token, current_user},
    db::normalize_timestamp,
    error::{ApiError, ApiResult},
    models::{
        LeaderboardPeriod, LeaderboardQuery, LeaderboardResponse, LeaderboardSort, RunResponse,
        RunSubmit, RunSubmittedResponse, SortDirection,
    },
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/leaderboard", get(leaderboard))
        .route("/api/v1/scores", post(submit_run))
}

async fn leaderboard(
    State(state): State<AppState>,
    Query(query): Query<LeaderboardQuery>,
) -> ApiResult<Json<LeaderboardResponse>> {
    validate_query(&query)?;
    let mut count = QueryBuilder::<Sqlite>::new(
        "SELECT COUNT(*) FROM scores s JOIN users u ON u.id = s.user_id WHERE 1=1",
    );
    add_filters(&mut count, &query);
    let total = count
        .build_query_scalar::<i64>()
        .fetch_one(&state.db)
        .await?;

    let mut rows = QueryBuilder::<Sqlite>::new(
        "SELECT s.run_id, u.username, s.time_survived, s.wave_number,
                s.enemies_defeated, s.submitted_at
         FROM scores s JOIN users u ON u.id = s.user_id WHERE 1=1",
    );
    add_filters(&mut rows, &query);
    rows.push(" ORDER BY ");
    match query.sort {
        LeaderboardSort::TimeSurvived => {
            rows.push("s.time_survived")
                .push(sort_keyword(query.direction))
                .push(", s.enemies_defeated DESC, s.wave_number DESC, s.submitted_at DESC");
        }
        LeaderboardSort::WaveNumber => {
            rows.push("s.wave_number")
                .push(sort_keyword(query.direction));
        }
        LeaderboardSort::EnemiesDefeated => {
            rows.push("s.enemies_defeated")
                .push(sort_keyword(query.direction));
        }
        LeaderboardSort::Username => {
            rows.push("u.normalized_username")
                .push(sort_keyword(query.direction));
        }
    }
    rows.push(", s.id ASC LIMIT ")
        .push_bind(query.limit)
        .push(" OFFSET ")
        .push_bind(query.offset);
    let scores = rows
        .build()
        .fetch_all(&state.db)
        .await?
        .into_iter()
        .map(|row| {
            Ok(RunResponse {
                run_id: row.try_get("run_id")?,
                username: row.try_get("username")?,
                time_survived: row.try_get("time_survived")?,
                wave_number: row.try_get("wave_number")?,
                enemies_defeated: row.try_get("enemies_defeated")?,
                submitted_at: normalize_timestamp(row.try_get("submitted_at")?),
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;

    Ok(Json(LeaderboardResponse {
        scores,
        total,
        offset: query.offset,
        limit: query.limit,
    }))
}

async fn submit_run(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<RunSubmit>,
) -> ApiResult<Json<RunSubmittedResponse>> {
    let token = bearer_token(&headers)?;
    let user = current_user(&state, &token).await?;
    validate_run(&payload)?;
    let result = sqlx::query(
        "INSERT INTO scores
            (user_id, run_id, time_survived, wave_number, enemies_defeated)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(user.id)
    .bind(&payload.run_id)
    .bind(payload.time_survived)
    .bind(payload.wave_number)
    .bind(payload.enemies_defeated)
    .execute(&state.db)
    .await
    .map_err(|error| {
        if error
            .as_database_error()
            .and_then(|error| error.code())
            .is_some_and(|code| code == "2067" || code == "1555")
        {
            ApiError::conflict("Run ID already used")
        } else {
            ApiError::Database(error)
        }
    })?;
    let _ = result;
    Ok(Json(RunSubmittedResponse {
        status: "ok",
        run_id: payload.run_id,
    }))
}

fn validate_query(query: &LeaderboardQuery) -> ApiResult<()> {
    if !(1..=100).contains(&query.limit) {
        return Err(ApiError::unprocessable("Limit must be between 1 and 100."));
    }
    if query.offset < 0 {
        return Err(ApiError::unprocessable("Offset must be non-negative."));
    }
    if query.search.chars().count() > 128 {
        return Err(ApiError::unprocessable(
            "Search must be at most 128 characters.",
        ));
    }
    match query.period {
        LeaderboardPeriod::Custom => {
            let (Some(start), Some(end)) = (query.start_date, query.end_date) else {
                return Err(ApiError::unprocessable(
                    "Custom period requires both start_date and end_date.",
                ));
            };
            if start > end {
                return Err(ApiError::unprocessable(
                    "start_date must be on or before end_date.",
                ));
            }
            if end > Utc::now().date_naive() {
                return Err(ApiError::unprocessable("end_date cannot be in the future."));
            }
        }
        _ if query.start_date.is_some() || query.end_date.is_some() => {
            return Err(ApiError::unprocessable(
                "Custom dates can only be used with the custom period.",
            ));
        }
        _ => {}
    }
    Ok(())
}

fn validate_run(payload: &RunSubmit) -> ApiResult<()> {
    if !(1..=128).contains(&payload.run_id.chars().count()) {
        return Err(ApiError::unprocessable(
            "Run ID must be between 1 and 128 characters.",
        ));
    }
    if !payload.time_survived.is_finite() || !(0.0..=86_400.0).contains(&payload.time_survived) {
        return Err(ApiError::unprocessable(
            "Survival time must be between 0 and 86400.",
        ));
    }
    if !(0..=1_000).contains(&payload.wave_number) {
        return Err(ApiError::unprocessable(
            "Wave number must be between 0 and 1000.",
        ));
    }
    if !(0..=100_000).contains(&payload.enemies_defeated) {
        return Err(ApiError::unprocessable(
            "Enemies defeated must be between 0 and 100000.",
        ));
    }
    Ok(())
}

fn add_filters<'args>(builder: &mut QueryBuilder<'args, Sqlite>, query: &'args LeaderboardQuery) {
    let now = Utc::now();
    let period_start = match query.period {
        LeaderboardPeriod::LastHour => Some(now - chrono::Duration::hours(1)),
        LeaderboardPeriod::LastDay => Some(now - Days::new(1)),
        LeaderboardPeriod::LastWeek => Some(now - Days::new(7)),
        LeaderboardPeriod::LastMonth => Some(now - Months::new(1)),
        LeaderboardPeriod::LastYear => Some(now - Months::new(12)),
        _ => None,
    };
    if let Some(start) = period_start {
        builder
            .push(" AND datetime(s.submitted_at) >= datetime(")
            .push_bind(start.to_rfc3339())
            .push(")");
    }
    if query.period == LeaderboardPeriod::Custom {
        let start = query.start_date.expect("validated custom start");
        let end = query.end_date.expect("validated custom end") + Days::new(1);
        builder
            .push(" AND datetime(s.submitted_at) >= datetime(")
            .push_bind(start.to_string())
            .push(") AND datetime(s.submitted_at) < datetime(")
            .push_bind(end.to_string())
            .push(")");
    }

    let search = query.search.trim().to_lowercase();
    if !search.is_empty() {
        let pattern = format!(
            "%{}%",
            search
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        builder
            .push(" AND (LOWER(u.username) LIKE ")
            .push_bind(pattern.clone())
            .push(" ESCAPE '\\' OR LOWER(s.run_id) LIKE ")
            .push_bind(pattern)
            .push(" ESCAPE '\\')");
    }
}

fn sort_keyword(direction: SortDirection) -> &'static str {
    match direction {
        SortDirection::Asc => " ASC",
        SortDirection::Desc => " DESC",
    }
}

#[allow(dead_code)]
fn _future_subtract_months(value: NaiveDate, months: u32) -> NaiveDate {
    let mut month = value.month();
    let mut year = value.year();
    let mut remaining = months;
    while remaining > 0 {
        if month == 1 {
            month = 12;
            year -= 1;
        } else {
            month -= 1;
        }
        remaining -= 1;
    }
    NaiveDate::from_ymd_opt(year, month, value.day().min(days_in_month(year, month)))
        .expect("valid date")
}

#[allow(dead_code)]
fn days_in_month(year: i32, month: u32) -> u32 {
    let next = if month == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(year, month + 1, 1)
    };
    next.and_then(|next| next.pred_opt())
        .map(|date| date.day())
        .expect("valid month")
}
