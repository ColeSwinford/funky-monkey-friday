use async_trait::async_trait;
use serenity::model::id::{ChannelId, GuildId};
use serenity::prelude::Context;
use songbird::events::{Event, EventContext, EventHandler as VoiceEventHandler, TrackEvent};
use songbird::input::File as AudioFile;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
use tracing::{error, warn};

const MAX_PLAYBACK_WAIT: Duration = Duration::from_secs(300);

#[derive(Debug)]
pub enum VoiceError {
    NoSongbirdManager,
    AlreadyConnected,
    JoinFailed(String),
    PlaybackFailed(String),
}

impl fmt::Display for VoiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSongbirdManager => write!(f, "Songbird voice client is not initialized."),
            Self::AlreadyConnected => write!(f, "Already connected to a voice channel."),
            Self::JoinFailed(err) => write!(f, "Voice connection failed: {}", err),
            Self::PlaybackFailed(err) => write!(f, "Playback failed: {}", err),
        }
    }
}

impl std::error::Error for VoiceError {}

struct TrackEndNotifier {
    notify: Arc<Notify>,
}

#[async_trait]
impl VoiceEventHandler for TrackEndNotifier {
    async fn act(&self, ctx: &EventContext<'_>) -> Option<Event> {
        if let EventContext::Track(track_list) = ctx {
            for (state, _) in *track_list {
                if let songbird::tracks::PlayMode::Errored(err) = &state.playing {
                    error!("Voice track error: {:?}", err);
                }
            }
        }
        self.notify.notify_one();
        None
    }
}

/// Counts non-bot users currently connected to `channel_id` in `guild_id`.
pub fn count_human_listeners(ctx: &Context, guild_id: GuildId, channel_id: ChannelId) -> usize {
    let Some(guild) = guild_id.to_guild_cached(&ctx.cache) else {
        return 0;
    };

    guild
        .voice_states
        .iter()
        .filter(|(_, vs)| vs.channel_id == Some(channel_id))
        .filter(|(user_id, vs)| {
            if let Some(member) = &vs.member {
                !member.user.bot
            } else if let Some(member) = guild.members.get(user_id) {
                !member.user.bot
            } else {
                true
            }
        })
        .count()
}

/// Joins `channel_id`, plays `sound_path` until completion, and disconnects cleanly.
pub async fn play_sound_and_disconnect(
    ctx: &Context,
    guild_id: GuildId,
    channel_id: ChannelId,
    sound_path: PathBuf,
) -> Result<(), VoiceError> {
    let manager = songbird::get(ctx)
        .await
        .ok_or(VoiceError::NoSongbirdManager)?;

    if let Some(existing) = manager.get(guild_id) {
        let call = existing.lock().await;
        if call.current_connection().is_some() {
            return Err(VoiceError::AlreadyConnected);
        }
    }

    let handler_lock = manager
        .join(guild_id, channel_id)
        .await
        .map_err(|err| VoiceError::JoinFailed(err.to_string()))?;

    let notify = Arc::new(Notify::new());
    let playback_result: Result<(), VoiceError> = async {
        let source = AudioFile::new(sound_path);
        let track_handle = {
            let mut handler = handler_lock.lock().await;
            handler.play_input(source.into())
        };

        track_handle
            .add_event(
                Event::Track(TrackEvent::End),
                TrackEndNotifier {
                    notify: notify.clone(),
                },
            )
            .map_err(|err| VoiceError::PlaybackFailed(err.to_string()))?;

        if tokio::time::timeout(MAX_PLAYBACK_WAIT, notify.notified())
            .await
            .is_err()
        {
            warn!(
                "Voice playback timed out after {:?} in guild {}",
                MAX_PLAYBACK_WAIT, guild_id
            );
        }

        Ok(())
    }
    .await;

    if let Err(err) = manager.remove(guild_id).await {
        warn!("Failed to disconnect voice in guild {}: {}", guild_id, err);
    }

    playback_result
}
