use std::{collections::HashSet, path::Path};

use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
};

use crate::config::Config;

pub async fn initialize(config: &Config) -> Result<SqlitePool, sqlx::Error> {
    config.ensure_database_parent().map_err(sqlx::Error::Io)?;
    let options = if config.database_path == Path::new(":memory:") {
        SqliteConnectOptions::new()
            .filename(":memory:")
            .create_if_missing(true)
    } else {
        SqliteConnectOptions::new()
            .filename(&config.database_path)
            .create_if_missing(true)
    }
    .foreign_keys(true)
    .journal_mode(SqliteJournalMode::Wal)
    .busy_timeout(std::time::Duration::from_secs(5));

    let max_connections = if config.database_path == Path::new(":memory:") {
        1
    } else {
        8
    };
    let pool = SqlitePoolOptions::new()
        .max_connections(max_connections)
        .connect_with(options)
        .await?;
    migrate(&pool).await?;
    Ok(pool)
}

async fn migrate(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS users (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            username TEXT NOT NULL UNIQUE,
            normalized_username TEXT NOT NULL UNIQUE,
            password_hash TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        )",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS auth_tokens (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INTEGER NOT NULL,
            token_hash TEXT NOT NULL UNIQUE,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            expires_at TEXT NOT NULL,
            revoked_at TEXT,
            FOREIGN KEY(user_id) REFERENCES users(id)
        )",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS scores (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INTEGER NOT NULL,
            run_id TEXT NOT NULL,
            time_survived REAL NOT NULL,
            wave_number INTEGER NOT NULL,
            enemies_defeated INTEGER NOT NULL,
            submitted_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY(user_id) REFERENCES users(id),
            UNIQUE(user_id, run_id)
        )",
    )
    .execute(pool)
    .await?;

    migrate_legacy_scores(pool).await?;
    for statement in [
        "CREATE INDEX IF NOT EXISTS ix_auth_tokens_user_id ON auth_tokens(user_id)",
        "CREATE INDEX IF NOT EXISTS ix_auth_tokens_expires_at ON auth_tokens(expires_at)",
        "CREATE INDEX IF NOT EXISTS ix_auth_tokens_revoked_at ON auth_tokens(revoked_at)",
        "CREATE INDEX IF NOT EXISTS ix_scores_leaderboard_rank
            ON scores(time_survived, enemies_defeated, wave_number, submitted_at)",
    ] {
        sqlx::query(statement).execute(pool).await?;
    }
    Ok(())
}

async fn migrate_legacy_scores(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let columns = score_columns(&mut transaction).await?;
    if !columns.contains("time_survived") {
        sqlx::query("ALTER TABLE scores ADD COLUMN time_survived REAL NOT NULL DEFAULT 0")
            .execute(&mut *transaction)
            .await?;
        if columns.contains("survival_time") {
            sqlx::query("UPDATE scores SET time_survived = survival_time")
                .execute(&mut *transaction)
                .await?;
        }
    }

    let columns = score_columns(&mut transaction).await?;
    if !columns.contains("wave_number") {
        sqlx::query("ALTER TABLE scores ADD COLUMN wave_number INTEGER NOT NULL DEFAULT 0")
            .execute(&mut *transaction)
            .await?;
        if columns.contains("final_wave") {
            sqlx::query("UPDATE scores SET wave_number = final_wave")
                .execute(&mut *transaction)
                .await?;
        }
    }

    let columns = score_columns(&mut transaction).await?;
    if ["score", "survival_time", "final_wave", "is_casual"]
        .iter()
        .all(|column| !columns.contains(*column))
    {
        transaction.commit().await?;
        return Ok(());
    }

    sqlx::query(
        "CREATE TABLE scores_rust_rebuild (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INTEGER NOT NULL,
            run_id TEXT NOT NULL,
            time_survived REAL NOT NULL,
            wave_number INTEGER NOT NULL,
            enemies_defeated INTEGER NOT NULL,
            submitted_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY(user_id) REFERENCES users(id),
            UNIQUE(user_id, run_id)
        )",
    )
    .execute(&mut *transaction)
    .await?;
    sqlx::query(
        "INSERT INTO scores_rust_rebuild
            (id, user_id, run_id, time_survived, wave_number, enemies_defeated, submitted_at)
         SELECT id, user_id, run_id, time_survived, wave_number,
                enemies_defeated, submitted_at
         FROM scores",
    )
    .execute(&mut *transaction)
    .await?;
    sqlx::query("DROP TABLE scores")
        .execute(&mut *transaction)
        .await?;
    sqlx::query("ALTER TABLE scores_rust_rebuild RENAME TO scores")
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(())
}

async fn score_columns(
    connection: &mut sqlx::SqliteConnection,
) -> Result<HashSet<String>, sqlx::Error> {
    let rows = sqlx::query("PRAGMA table_info(scores)")
        .fetch_all(connection)
        .await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| row.try_get::<String, _>("name").ok())
        .collect())
}

pub fn normalize_timestamp(value: String) -> String {
    value
        .parse::<chrono::DateTime<chrono::Utc>>()
        .map(|timestamp| timestamp.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_else(|_| {
            chrono::NaiveDateTime::parse_from_str(&value, "%Y-%m-%d %H:%M:%S%.f")
                .map(|timestamp| {
                    chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(
                        timestamp,
                        chrono::Utc,
                    )
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
                })
                .unwrap_or(value)
        })
}

pub fn parse_timestamp(value: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    value
        .parse::<chrono::DateTime<chrono::Utc>>()
        .ok()
        .or_else(|| {
            chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f")
                .ok()
                .map(|timestamp| {
                    chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(
                        timestamp,
                        chrono::Utc,
                    )
                })
        })
}
