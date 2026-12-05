use crate::media::{get_random_monkey_path, get_random_sound_path};
use crate::storage::{BotState, GuildConfig};
use crate::voice::{count_human_listeners, play_sound_and_disconnect, VoiceError};
use chrono::{DateTime, Datelike, Timelike, Utc, Weekday};
use chrono_tz::Tz;
use rand::Rng;
use serenity::builder::{CreateAttachment, CreateMessage};
use serenity::model::id::{ChannelId, GuildId};
use serenity::prelude::Context;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;
use tracing::{error, info, warn};

/// Checks if a guild's scheduled Friday text alert should fire at `utc_now`.
/// Returns `Some((channel_id, YYYY-MM-DD))` on match.
pub fn should_send_friday_alert(cfg: &GuildConfig, utc_now: DateTime<Utc>) -> Option<(u64, String)> {
    let channel_id = cfg.channel_id?;
    let hour = cfg.hour?;
    let minute = cfg.minute?;
    let tz_str = cfg.timezone.as_deref()?;

    let tz = match Tz::from_str(tz_str) {
        Ok(tz) => tz,
        Err(err) => {
            error!("Invalid timezone '{}' in config: {}", tz_str, err);
            return None;
        }
    };

    let local_time = utc_now.with_timezone(&tz);
    if local_time.weekday() == Weekday::Fri
        && local_time.hour() == hour
        && local_time.minute() == minute
    {
        let date_str = local_time.format("%Y-%m-%d").to_string();
        Some((channel_id, date_str))
    } else {
        None
    }
}

/// Checks if a guild is eligible for a voice ambush at `utc_now`.
/// Returns `Some((voice_channel_id, chance_percent))` if eligible.
pub fn should_ambush_today(cfg: &GuildConfig, utc_now: DateTime<Utc>) -> Option<(u64, u8)> {
    let vc_id = cfg.voice_channel_id?;
    let mode = cfg.voice_mode.as_deref().unwrap_or("off");

    if mode == "off" {
        return None;
    }

    if mode == "friday" {
        let tz_str = cfg.timezone.as_deref().unwrap_or("UTC");
        let tz = match Tz::from_str(tz_str) {
            Ok(tz) => tz,
            Err(err) => {
                error!("Invalid timezone '{}' in config: {}", tz_str, err);
                return None;
            }
        };
        if utc_now.with_timezone(&tz).weekday() != Weekday::Fri {
            return None;
        }
    }

    let chance = cfg.voice_chance.unwrap_or(10);
    Some((vc_id, chance))
}

/// Spawns the 60-second Friday text alert background loop.
pub fn spawn_check_monkey_time(ctx: Context, state: Arc<BotState>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        loop {
            interval.tick().await;
            let utc_now = Utc::now();
            let cfg_snapshot = { state.config.read().await.clone() };

            for (guild_id_str, cfg) in cfg_snapshot {
                let Some((channel_id, today_str)) = should_send_friday_alert(&cfg, utc_now) else {
                    continue;
                };

                let cache_key = (guild_id_str.clone(), today_str);
                {
                    let cache = state.sent_cache.lock().await;
                    if cache.contains(&cache_key) {
                        continue;
                    }
                }

                let gif_dir = std::path::Path::new(&state.settings.gif_directory);
                let Some(file_path) = get_random_monkey_path(gif_dir) else {
                    continue;
                };

                let attachment = match CreateAttachment::path(&file_path).await {
                    Ok(att) => att,
                    Err(err) => {
                        error!(
                            "Failed to read GIF '{}' for guild {}: {}",
                            file_path.display(),
                            guild_id_str,
                            err
                        );
                        continue;
                    }
                };

                let channel = ChannelId::new(channel_id);
                let message = CreateMessage::new()
                    .content("@everyone **IT'S FUNKY MONKEY FRIDAY! SEIZE THE DAY!**")
                    .add_file(attachment);

                match channel.send_message(&ctx.http, message).await {
                    Ok(_) => {
                        info!("Alert sent to guild {}", guild_id_str);
                        let mut cache = state.sent_cache.lock().await;
                        cache.insert(cache_key);
                    }
                    Err(err) => {
                        error!("Failed to send alert to guild {}: {}", guild_id_str, err);
                    }
                }
            }
        }
    });
}

/// Spawns the hourly voice channel ambush background loop.
pub fn spawn_random_monkey_noises(ctx: Context, state: Arc<BotState>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(3600));
        loop {
            interval.tick().await;
            let utc_now = Utc::now();
            let cfg_snapshot = { state.config.read().await.clone() };

            for (guild_id_str, cfg) in cfg_snapshot {
                let Some((vc_id, chance)) = should_ambush_today(&cfg, utc_now) else {
                    continue;
                };

                let Ok(guild_id_num) = guild_id_str.parse::<u64>() else {
                    continue;
                };
                let guild_id = GuildId::new(guild_id_num);
                let channel_id = ChannelId::new(vc_id);

                if count_human_listeners(&ctx, guild_id, channel_id) == 0 {
                    continue;
                }

                let roll: u8 = rand::rng().random_range(0..100);
                if roll >= chance {
                    continue;
                }

                let sound_dir = std::path::Path::new(&state.settings.sound_directory);
                let Some(sound_file) = get_random_sound_path(sound_dir) else {
                    warn!("No sound files found for ambush in guild {}", guild_id_str);
                    continue;
                };

                let channel_name = {
                    guild_id
                        .to_guild_cached(&ctx.cache)
                        .and_then(|g| g.channels.get(&channel_id).map(|c| c.name.clone()))
                        .unwrap_or_else(|| vc_id.to_string())
                };

                info!(
                    "Ambush triggered for guild {} in channel '{}'",
                    guild_id_str, channel_name
                );

                match play_sound_and_disconnect(&ctx, guild_id, channel_id, sound_file).await {
                    Ok(()) => {}
                    Err(VoiceError::AlreadyConnected) => {
                        warn!(
                            "Already connected to voice in guild {}, skipping.",
                            guild_id_str
                        );
                    }
                    Err(err) => {
                        error!("Voice ambush error for guild {}: {}", guild_id_str, err);
                    }
                }
            }
        }
    });
}

/// Spawns the 5-minute user balance autosave background loop.
pub fn spawn_autosave_users(state: Arc<BotState>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(300));
        loop {
            interval.tick().await;
            state.flush_users_if_dirty().await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use std::collections::HashMap;

    #[test]
    fn friday_alert_matches_configured_local_time() {
        let cfg = GuildConfig {
            channel_id: Some(999),
            hour: Some(9),
            minute: Some(30),
            timezone: Some("US/Eastern".into()),
            ..Default::default()
        };

        // 2026-12-04 is a Friday; 14:30 UTC == 09:30 EST (UTC-5)
        let friday_utc = Utc.with_ymd_and_hms(2026, 12, 4, 14, 30, 12).unwrap();
        assert_eq!(
            should_send_friday_alert(&cfg, friday_utc),
            Some((999, "2026-12-04".into()))
        );

        // Wrong minute
        let wrong_min = Utc.with_ymd_and_hms(2026, 12, 4, 14, 31, 0).unwrap();
        assert_eq!(should_send_friday_alert(&cfg, wrong_min), None);

        // Thursday in UTC
        let thursday_utc = Utc.with_ymd_and_hms(2026, 12, 3, 14, 30, 0).unwrap();
        assert_eq!(should_send_friday_alert(&cfg, thursday_utc), None);
    }

    #[test]
    fn friday_alert_respects_timezone_day_boundary() {
        let cfg = GuildConfig {
            channel_id: Some(111),
            hour: Some(0),
            minute: Some(15),
            timezone: Some("Asia/Tokyo".into()), // UTC+9
            ..Default::default()
        };

        // Thursday 15:15 UTC == Friday 00:15 JST
        let utc = Utc.with_ymd_and_hms(2026, 12, 3, 15, 15, 0).unwrap();
        assert_eq!(
            should_send_friday_alert(&cfg, utc),
            Some((111, "2026-12-04".into()))
        );
    }

    #[test]
    fn voice_ambush_modes_and_default_chance() {
        let friday_utc = Utc.with_ymd_and_hms(2026, 12, 4, 15, 0, 0).unwrap();
        let thursday_utc = Utc.with_ymd_and_hms(2026, 12, 3, 15, 0, 0).unwrap();

        let off_cfg = GuildConfig {
            voice_channel_id: Some(42),
            voice_mode: Some("off".into()),
            voice_chance: Some(25),
            extra: HashMap::new(),
            ..Default::default()
        };
        assert_eq!(should_ambush_today(&off_cfg, friday_utc), None);

        let friday_cfg = GuildConfig {
            voice_channel_id: Some(42),
            voice_mode: Some("friday".into()),
            timezone: Some("UTC".into()),
            voice_chance: None,
            ..Default::default()
        };
        assert_eq!(should_ambush_today(&friday_cfg, friday_utc), Some((42, 10)));
        assert_eq!(should_ambush_today(&friday_cfg, thursday_utc), None);

        let always_cfg = GuildConfig {
            voice_channel_id: Some(42),
            voice_mode: Some("always".into()),
            voice_chance: Some(50),
            ..Default::default()
        };
        assert_eq!(
            should_ambush_today(&always_cfg, thursday_utc),
            Some((42, 50))
        );
    }
}
