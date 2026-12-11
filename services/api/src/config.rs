use std::path::{Path, PathBuf};

const DEFAULT_DATABASE_PATH: &str = ".local/elemental_api.db";
pub const DEFAULT_MATCH_LIMIT: usize = 100;
pub const DEFAULT_JOIN_TIMEOUT_SECONDS: f64 = 120.0;

#[derive(Clone, Debug)]
pub struct Config {
    pub database_path: PathBuf,
    pub admin_token: Option<String>,
    pub match_limit: usize,
    pub join_timeout_seconds: f64,
    pub docs_enabled: bool,
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let database_path = std::env::var_os("ELEMENTAL_API_DB_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(DEFAULT_DATABASE_PATH));
        let admin_token = std::env::var("ELEMENTAL_API_ADMIN_TOKEN")
            .ok()
            .filter(|token| !token.is_empty());
        let match_limit = parse_env(
            "ELEMENTAL_MATCH_LIMIT",
            DEFAULT_MATCH_LIMIT,
            |value| *value >= 1,
            "at least 1",
        )?;
        let join_timeout_seconds = parse_env(
            "ELEMENTAL_MATCH_JOIN_TIMEOUT_SECONDS",
            DEFAULT_JOIN_TIMEOUT_SECONDS,
            |value| value.is_finite() && *value > 0.0,
            "positive",
        )?;

        Ok(Self {
            database_path,
            admin_token,
            match_limit,
            join_timeout_seconds,
            docs_enabled: std::env::var("ELEMENTAL_API_DISABLE_DOCS").as_deref() != Ok("1"),
        })
    }

    pub fn ensure_database_parent(&self) -> std::io::Result<()> {
        if let Some(parent) = self
            .database_path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)?;
        }
        Ok(())
    }

    pub fn database_url(&self) -> String {
        format!("sqlite://{}", self.database_path.display())
    }
}

fn parse_env<T>(
    name: &str,
    default: T,
    is_valid: impl Fn(&T) -> bool,
    valid_description: &str,
) -> Result<T, String>
where
    T: std::str::FromStr,
{
    let value = match std::env::var(name) {
        Ok(value) => value
            .parse::<T>()
            .map_err(|_| format!("{name} must be a valid value that is {valid_description}."))?,
        Err(std::env::VarError::NotPresent) => default,
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err(format!("{name} must contain valid Unicode."));
        }
    };

    if !is_valid(&value) {
        return Err(format!("{name} must be {valid_description}."));
    }
    Ok(value)
}

pub fn static_dir() -> PathBuf {
    if let Some(path) = std::env::var_os("ELEMENTAL_API_STATIC_DIR") {
        return PathBuf::from(path);
    }
    let current_dir = PathBuf::from("static");
    if current_dir.exists() {
        return current_dir;
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("static")
}
