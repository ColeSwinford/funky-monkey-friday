use serde::Deserialize;
use std::env;
use std::fmt;
use std::fs;
use std::path::Path;

fn default_sound_directory() -> String {
    "./sounds".to_string()
}

fn default_log_retention_days() -> usize {
    7
}

/// Application settings loaded from `appsettings.json`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct AppSettings {
    #[serde(rename = "GifDirectory")]
    pub gif_directory: String,
    #[serde(rename = "SoundDirectory", default = "default_sound_directory")]
    pub sound_directory: String,
    #[serde(rename = "ConfigFile")]
    pub config_file: String,
    #[serde(rename = "UsersFile")]
    pub users_file: String,
    #[serde(rename = "LogRetentionDays", default = "default_log_retention_days")]
    pub log_retention_days: usize,
    #[serde(rename = "Token", default)]
    pub token: Option<String>,
}

/// Errors encountered while loading or validating application settings.
#[derive(Debug)]
pub enum SettingsError {
    NotFound(String),
    Io(std::io::Error),
    Parse(serde_json::Error),
    MissingToken,
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(path) => write!(f, "'{}' not found", path),
            Self::Io(err) => write!(f, "failed to read settings: {}", err),
            Self::Parse(err) => write!(f, "invalid settings JSON: {}", err),
            Self::MissingToken => write!(
                f,
                "No 'DISCORD_TOKEN' found in environment variables or appsettings.json"
            ),
        }
    }
}

impl std::error::Error for SettingsError {}

impl AppSettings {
    /// Loads `AppSettings` from the specified JSON file path.
    pub fn load_from_path(path: &Path) -> Result<Self, SettingsError> {
        let raw = fs::read_to_string(path).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                SettingsError::NotFound(path.display().to_string())
            } else {
                SettingsError::Io(err)
            }
        })?;
        serde_json::from_str(&raw).map_err(SettingsError::Parse)
    }

    /// Resolves the Discord bot token from `DISCORD_TOKEN` env var or `appsettings.json` fallback.
    /// Returns `(token, used_json_fallback)`.
    pub fn resolve_token(&self) -> Result<(String, bool), SettingsError> {
        let env_token = env::var("DISCORD_TOKEN").ok();
        self.resolve_token_with_env(env_token)
    }

    fn resolve_token_with_env(
        &self,
        env_token: Option<String>,
    ) -> Result<(String, bool), SettingsError> {
        if let Some(token) = env_token {
            let trimmed = token.trim();
            if !trimmed.is_empty() {
                return Ok((trimmed.to_string(), false));
            }
        }

        if let Some(token) = &self.token {
            let trimmed = token.trim();
            if !trimmed.is_empty() {
                return Ok((trimmed.to_string(), true));
            }
        }

        Err(SettingsError::MissingToken)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn loads_valid_appsettings_with_defaults() {
        let mut file = NamedTempFile::new().unwrap();
        writeln!(
            file,
            r#"{{
                "GifDirectory": "FunkyMonkeyGifs",
                "ConfigFile": "config.json",
                "UsersFile": "users.json"
            }}"#
        )
        .unwrap();

        let settings = AppSettings::load_from_path(file.path()).unwrap();
        assert_eq!(settings.gif_directory, "FunkyMonkeyGifs");
        assert_eq!(settings.sound_directory, "./sounds");
        assert_eq!(settings.config_file, "config.json");
        assert_eq!(settings.users_file, "users.json");
        assert_eq!(settings.log_retention_days, 7);
        assert_eq!(settings.token, None);
    }

    #[test]
    fn errors_when_required_field_missing() {
        let mut file = NamedTempFile::new().unwrap();
        writeln!(
            file,
            r#"{{
                "ConfigFile": "config.json",
                "UsersFile": "users.json"
            }}"#
        )
        .unwrap();

        let err = AppSettings::load_from_path(file.path()).unwrap_err();
        assert!(matches!(err, SettingsError::Parse(_)));
    }

    #[test]
    fn resolves_env_token_before_json_fallback() {
        let settings = AppSettings {
            gif_directory: "gifs".into(),
            sound_directory: "sounds".into(),
            config_file: "config.json".into(),
            users_file: "users.json".into(),
            log_retention_days: 7,
            token: Some("json-token".into()),
        };

        let (tok, fallback) = settings
            .resolve_token_with_env(Some("env-token".into()))
            .unwrap();
        assert_eq!(tok, "env-token");
        assert!(!fallback);

        let (tok, fallback) = settings.resolve_token_with_env(Some("  ".into())).unwrap();
        assert_eq!(tok, "json-token");
        assert!(fallback);
    }

    #[test]
    fn errors_when_no_token_available() {
        let settings = AppSettings {
            gif_directory: "gifs".into(),
            sound_directory: "sounds".into(),
            config_file: "config.json".into(),
            users_file: "users.json".into(),
            log_retention_days: 7,
            token: None,
        };

        let err = settings.resolve_token_with_env(None).unwrap_err();
        assert!(matches!(err, SettingsError::MissingToken));
    }
}
