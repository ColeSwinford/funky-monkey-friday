use crate::settings::AppSettings;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use tempfile::NamedTempFile;
use tokio::sync::{Mutex, RwLock};
use tracing::{error, info};

/// Daily banana claim reward amount.
pub const DAILY_REWARD: i64 = 100;
/// Cooldown duration for `!daily` in seconds (24 hours).
pub const DAILY_COOLDOWN_SECS: f64 = 86_400.0;

/// Per-guild bot configuration persisted in `config.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct GuildConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hour: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minute: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice_channel_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice_chance: Option<u8>,
    #[serde(flatten)]
    pub extra: HashMap<String, serde_json::Value>,
}

/// Per-user economy state persisted in `users.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct UserData {
    #[serde(default)]
    pub balance: i64,
    #[serde(default)]
    pub last_daily: f64,
}

/// Shared runtime state for the Discord bot.
pub struct BotState {
    pub settings: AppSettings,
    pub config: RwLock<HashMap<String, GuildConfig>>,
    pub users: RwLock<HashMap<String, UserData>>,
    pub sent_cache: Mutex<HashSet<(String, String)>>,
    pub users_dirty: AtomicBool,
    pub tasks_started: AtomicBool,
}

impl BotState {
    /// Initializes `BotState` and ensures `config.json` and `users.json` exist on disk.
    pub fn new(settings: AppSettings) -> std::io::Result<Self> {
        ensure_file_exists(Path::new(&settings.config_file), "{}")?;
        ensure_file_exists(Path::new(&settings.users_file), "{}")?;

        Ok(Self {
            settings,
            config: RwLock::new(HashMap::new()),
            users: RwLock::new(HashMap::new()),
            sent_cache: Mutex::new(HashSet::new()),
            users_dirty: AtomicBool::new(false),
            tasks_started: AtomicBool::new(false),
        })
    }

    /// Loads `config.json` and `users.json` into memory.
    /// On parse failure, logs an error and resets the corrupted map to empty.
    pub async fn load_data(&self) {
        let loaded_config = load_json_map::<GuildConfig>(Path::new(&self.settings.config_file), "Config");
        let loaded_users = load_json_map::<UserData>(Path::new(&self.settings.users_file), "User");

        *self.config.write().await = loaded_config;
        *self.users.write().await = loaded_users;
    }

    /// Atomically persists the guild configuration map to `ConfigFile`.
    pub async fn save_config(&self) -> std::io::Result<()> {
        let snapshot = { self.config.read().await.clone() };
        write_pretty_json_atomic(Path::new(&self.settings.config_file), &snapshot)
    }

    /// Atomically persists the user economy map to `UsersFile`.
    pub async fn save_users(&self) -> std::io::Result<()> {
        let snapshot = { self.users.read().await.clone() };
        write_pretty_json_atomic(Path::new(&self.settings.users_file), &snapshot)
    }

    /// Flushes `users.json` if dirty. Returns `true` if a flush succeeded.
    pub async fn flush_users_if_dirty(&self) -> bool {
        if !self.users_dirty.swap(false, Ordering::AcqRel) {
            return false;
        }

        if let Err(err) = self.save_users().await {
            error!("Failed to save user data: {}", err);
            self.users_dirty.store(true, Ordering::Release);
            return false;
        }

        true
    }

    /// Marks user balances as needing persistence.
    pub fn mark_users_dirty(&self) {
        self.users_dirty.store(true, Ordering::Release);
    }
}

/// Ensures a file exists on disk, creating parent directories and writing `default_content` if missing.
pub fn ensure_file_exists(path: &Path, default_content: &str) -> std::io::Result<()> {
    if !path.exists() {
        info!("Creating missing file: {}", path.display());
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        fs::write(path, default_content)?;
    }
    Ok(())
}

fn load_json_map<T>(path: &Path, label: &str) -> HashMap<String, T>
where
    T: for<'de> Deserialize<'de>,
{
    match fs::read_to_string(path) {
        Ok(contents) => match serde_json::from_str(&contents) {
            Ok(parsed) => parsed,
            Err(err) => {
                error!("{} file corrupted ({}). Resetting.", label, err);
                HashMap::new()
            }
        },
        Err(err) => {
            error!("Failed to read {} file ({}). Resetting.", label, err);
            HashMap::new()
        }
    }
}

fn write_pretty_json_atomic<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    fs::create_dir_all(parent)?;

    let mut buf = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    let mut serializer = serde_json::Serializer::with_formatter(&mut buf, formatter);
    value
        .serialize(&mut serializer)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;

    let mut tmp = NamedTempFile::new_in(parent)?;
    tmp.write_all(&buf)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|err| err.error)?;
    Ok(())
}

/// Outcome of a `!daily` claim attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DailyOutcome {
    Claimed { new_balance: i64 },
    Cooldown { next_claim_ts: i64 },
}

/// Processes a `!daily` claim for `user_id` at timestamp `now_secs`.
pub fn claim_daily(
    users: &mut HashMap<String, UserData>,
    user_id: &str,
    now_secs: f64,
) -> DailyOutcome {
    let entry = users.entry(user_id.to_string()).or_default();

    if now_secs - entry.last_daily < DAILY_COOLDOWN_SECS {
        let next_claim_ts = (entry.last_daily + DAILY_COOLDOWN_SECS) as i64;
        return DailyOutcome::Cooldown { next_claim_ts };
    }

    entry.balance = entry.balance.saturating_add(DAILY_REWARD);
    entry.last_daily = now_secs;

    DailyOutcome::Claimed {
        new_balance: entry.balance,
    }
}

/// Returns the user's current banana balance (defaults to `0`).
pub fn get_balance(users: &HashMap<String, UserData>, user_id: &str) -> i64 {
    users.get(user_id).map(|u| u.balance).unwrap_or(0)
}

/// Outcome of a `!gamble` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GambleOutcome {
    InvalidAmount,
    NonPositiveBet,
    InsufficientFunds { current_bal: i64 },
    Won { bet: i64, new_balance: i64 },
    Lost { bet: i64, new_balance: i64 },
}

/// Resolves a `!gamble` bet using a 0..100 `roll` (`< 50` wins).
pub fn resolve_gamble(
    users: &mut HashMap<String, UserData>,
    user_id: &str,
    amount_str: &str,
    roll: u8,
) -> GambleOutcome {
    let current_bal = get_balance(users, user_id);
    let trimmed = amount_str.trim();

    let bet = if trimmed.eq_ignore_ascii_case("all") {
        current_bal
    } else {
        match trimmed.parse::<i64>() {
            Ok(val) => val,
            Err(_) => return GambleOutcome::InvalidAmount,
        }
    };

    if bet <= 0 {
        return GambleOutcome::NonPositiveBet;
    }
    if bet > current_bal {
        return GambleOutcome::InsufficientFunds { current_bal };
    }

    let entry = users.entry(user_id.to_string()).or_default();
    if roll < 50 {
        entry.balance = entry.balance.saturating_add(bet);
        GambleOutcome::Won {
            bet,
            new_balance: entry.balance,
        }
    } else {
        entry.balance = entry.balance.saturating_sub(bet);
        GambleOutcome::Lost {
            bet,
            new_balance: entry.balance,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn test_settings(dir: &Path) -> AppSettings {
        AppSettings {
            gif_directory: dir.join("gifs").display().to_string(),
            sound_directory: dir.join("sounds").display().to_string(),
            config_file: dir.join("config.json").display().to_string(),
            users_file: dir.join("users.json").display().to_string(),
            log_retention_days: 7,
            token: None,
        }
    }

    #[test]
    fn daily_claim_and_cooldown_behave_like_python() {
        let mut users = HashMap::new();
        assert_eq!(get_balance(&users, "u1"), 0);

        let first = claim_daily(&mut users, "u1", 100_000.0);
        assert_eq!(first, DailyOutcome::Claimed { new_balance: 100 });
        assert_eq!(get_balance(&users, "u1"), 100);

        let early = claim_daily(&mut users, "u1", 100_000.0 + 3600.0);
        assert_eq!(
            early,
            DailyOutcome::Cooldown {
                next_claim_ts: 186_400
            }
        );

        let second = claim_daily(&mut users, "u1", 100_000.0 + DAILY_COOLDOWN_SECS);
        assert_eq!(second, DailyOutcome::Claimed { new_balance: 200 });
    }

    #[test]
    fn gamble_validation_all_win_and_loss() {
        let mut users = HashMap::new();
        users.insert(
            "u1".into(),
            UserData {
                balance: 250,
                last_daily: 0.0,
            },
        );

        assert_eq!(
            resolve_gamble(&mut users, "u1", "abc", 10),
            GambleOutcome::InvalidAmount
        );
        assert_eq!(
            resolve_gamble(&mut users, "u1", "0", 10),
            GambleOutcome::NonPositiveBet
        );
        assert_eq!(
            resolve_gamble(&mut users, "u1", "-5", 10),
            GambleOutcome::NonPositiveBet
        );
        assert_eq!(
            resolve_gamble(&mut users, "u1", "500", 10),
            GambleOutcome::InsufficientFunds { current_bal: 250 }
        );

        assert_eq!(
            resolve_gamble(&mut users, "u1", "50", 49),
            GambleOutcome::Won {
                bet: 50,
                new_balance: 300
            }
        );
        assert_eq!(
            resolve_gamble(&mut users, "u1", "ALL", 50),
            GambleOutcome::Lost {
                bet: 300,
                new_balance: 0
            }
        );
        assert_eq!(
            resolve_gamble(&mut users, "u1", "all", 0),
            GambleOutcome::NonPositiveBet
        );
    }

    #[tokio::test]
    async fn atomic_persistence_and_corrupted_json_recovery() {
        let dir = tempdir().unwrap();
        let settings = test_settings(dir.path());
        let state = BotState::new(settings.clone()).unwrap();

        assert!(Path::new(&settings.config_file).exists());
        assert!(Path::new(&settings.users_file).exists());

        {
            let mut cfg = state.config.write().await;
            cfg.insert(
                "123".into(),
                GuildConfig {
                    channel_id: Some(456),
                    hour: Some(9),
                    minute: Some(30),
                    timezone: Some("US/Eastern".into()),
                    voice_channel_id: Some(789),
                    voice_mode: Some("friday".into()),
                    voice_chance: Some(15),
                    extra: HashMap::new(),
                },
            );
        }
        state.save_config().await.unwrap();

        {
            let mut users = state.users.write().await;
            claim_daily(&mut users, "u1", 100_000.0);
        }
        state.mark_users_dirty();
        assert!(state.flush_users_if_dirty().await);
        assert!(!state.flush_users_if_dirty().await);

        let reloaded = BotState::new(settings.clone()).unwrap();
        reloaded.load_data().await;
        {
            let cfg = reloaded.config.read().await;
            let g = cfg.get("123").unwrap();
            assert_eq!(g.channel_id, Some(456));
            assert_eq!(g.timezone.as_deref(), Some("US/Eastern"));
            assert_eq!(g.voice_chance, Some(15));
        }
        {
            let users = reloaded.users.read().await;
            assert_eq!(get_balance(&users, "u1"), 100);
        }

        // Corrupt users.json and verify load_data resets cleanly
        fs::write(&settings.users_file, "{not valid json").unwrap();
        reloaded.load_data().await;
        assert!(reloaded.users.read().await.is_empty());
    }
}
