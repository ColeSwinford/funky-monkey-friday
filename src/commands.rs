use crate::media::{get_random_monkey_path, get_random_sound_path};
use crate::storage::{
    claim_daily, get_balance, resolve_gamble, BotState, DailyOutcome, GambleOutcome,
};
use crate::tasks::{
    spawn_autosave_users, spawn_check_monkey_time, spawn_random_monkey_noises,
};
use crate::voice::play_sound_and_disconnect;
use chrono::Utc;
use chrono_tz::Tz;
use rand::Rng;
use serenity::async_trait;
use serenity::builder::{CreateAttachment, CreateEmbed, CreateMessage};
use serenity::collector::MessageCollector;
use serenity::gateway::ActivityData;
use serenity::model::channel::{Channel, Message};
use serenity::model::gateway::Ready;
use serenity::model::id::{ChannelId, GuildId};
use serenity::prelude::{Context, EventHandler};
use std::path::Path;
use std::str::FromStr;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tracing::{error, info};

const WIZARD_TIMEOUT: Duration = Duration::from_secs(60);

pub struct Handler {
    pub state: Arc<BotState>,
}

#[async_trait]
impl EventHandler for Handler {
    async fn ready(&self, ctx: Context, ready: Ready) {
        info!("Logged in as {}", ready.user.name);
        self.state.load_data().await;

        ctx.set_activity(Some(ActivityData::playing("playing around")));

        if !self.state.tasks_started.swap(true, Ordering::AcqRel) {
            spawn_check_monkey_time(ctx.clone(), self.state.clone());
            spawn_autosave_users(self.state.clone());
            spawn_random_monkey_noises(ctx, self.state.clone());
        }
    }

    async fn message(&self, ctx: Context, msg: Message) {
        if msg.author.bot {
            return;
        }

        let Some(stripped) = msg.content.strip_prefix('!') else {
            return;
        };

        let mut parts = stripped.splitn(2, char::is_whitespace);
        let Some(cmd) = parts.next().filter(|c| !c.is_empty()) else {
            return;
        };
        let arg = parts.next().map(str::trim).unwrap_or("");

        match cmd {
            "help" => handle_help(&ctx, &msg).await,
            "daily" => handle_daily(&ctx, &msg, &self.state).await,
            "balance" => handle_balance(&ctx, &msg, &self.state).await,
            "gamble" => handle_gamble(&ctx, &msg, &self.state, arg).await,
            "test" | "testvoice" | "voicecfg" | "config" => {
                if !is_admin(&ctx, &msg).await {
                    return;
                }
                match cmd {
                    "test" => handle_test(&ctx, &msg, &self.state).await,
                    "testvoice" => handle_testvoice(&ctx, &msg, &self.state).await,
                    "voicecfg" => handle_voicecfg(&ctx, &msg, &self.state).await,
                    "config" => handle_config(&ctx, &msg, &self.state).await,
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

async fn send_text(ctx: &Context, channel_id: ChannelId, content: impl Into<String>) {
    if let Err(err) = channel_id.say(&ctx.http, content.into()).await {
        error!("Failed to send message to {}: {}", channel_id, err);
    }
}

async fn is_admin(ctx: &Context, msg: &Message) -> bool {
    let Some(guild_id) = msg.guild_id else {
        return false;
    };

    let cached_admin = {
        guild_id.to_guild_cached(&ctx.cache).and_then(|guild| {
            if guild.owner_id == msg.author.id {
                return Some(true);
            }
            guild
                .members
                .get(&msg.author.id)
                .map(|member| guild.member_permissions(member).administrator())
        })
    };

    if let Some(is_admin) = cached_admin {
        return is_admin;
    }

    if let Ok(member) = guild_id.member(&ctx.http, msg.author.id).await {
        let perms = {
            guild_id
                .to_guild_cached(&ctx.cache)
                .map(|guild| {
                    guild.owner_id == msg.author.id
                        || guild.member_permissions(&member).administrator()
                })
        };
        if let Some(is_admin) = perms {
            return is_admin;
        }
        #[allow(deprecated)]
        if let Ok(perms) = member.permissions(&ctx.cache) {
            return perms.administrator();
        }
    }

    false
}

async fn display_name(ctx: &Context, msg: &Message) -> String {
    if let Some(guild_id) = msg.guild_id {
        let cached_nick = {
            guild_id
                .to_guild_cached(&ctx.cache)
                .and_then(|guild| guild.members.get(&msg.author.id).map(|m| m.display_name().to_string()))
        };
        if let Some(name) = cached_nick {
            return name;
        }
    }

    msg.author
        .global_name
        .clone()
        .unwrap_or_else(|| msg.author.name.clone())
}

async fn handle_help(ctx: &Context, msg: &Message) {
    let embed = CreateEmbed::new()
        .title("🍌 Funky Monkey Assistance")
        .description("You're in the ape zone.")
        .color(0xFFD700)
        .field(
            "🎲 **Economy**",
            "`!daily` - Free bananas\n`!balance` - Check stash\n`!gamble <amt>` - Double or nothing",
            false,
        )
        .field(
            "⚙️ **Config (Admin)**",
            "`!config` - Setup Text Alerts\n`!voicecfg` - Setup Voice Ambush\n`!test` - Test Text\n`!testvoice` - Test Voice",
            false,
        );

    let builder = CreateMessage::new().embed(embed);
    if let Err(err) = msg.channel_id.send_message(&ctx.http, builder).await {
        error!("Failed to send !help embed: {}", err);
    }
}

async fn handle_daily(ctx: &Context, msg: &Message, state: &BotState) {
    let user_id = msg.author.id.to_string();
    let now = Utc::now().timestamp() as f64;

    let outcome = {
        let mut users = state.users.write().await;
        claim_daily(&mut users, &user_id, now)
    };

    match outcome {
        DailyOutcome::Cooldown { next_claim_ts } => {
            send_text(
                ctx,
                msg.channel_id,
                format!("🍌 **Hold on!** You can claim again <t:{}:R>.", next_claim_ts),
            )
            .await;
        }
        DailyOutcome::Claimed { new_balance } => {
            state.mark_users_dirty();
            send_text(
                ctx,
                msg.channel_id,
                format!(
                    "🍌 **Fresh Delivery!** You claimed 100 bananas. Balance: **{}**",
                    new_balance
                ),
            )
            .await;
        }
    }
}

async fn handle_balance(ctx: &Context, msg: &Message, state: &BotState) {
    let user_id = msg.author.id.to_string();
    let bal = {
        let users = state.users.read().await;
        get_balance(&users, &user_id)
    };
    let name = display_name(ctx, msg).await;
    send_text(
        ctx,
        msg.channel_id,
        format!("💳 **{}**, you have **{}** bananas.", name, bal),
    )
    .await;
}

async fn handle_gamble(ctx: &Context, msg: &Message, state: &BotState, amount: &str) {
    if amount.is_empty() {
        send_text(ctx, msg.channel_id, "Please enter a valid number or 'all'.").await;
        return;
    }

    let user_id = msg.author.id.to_string();
    let roll: u8 = rand::rng().random_range(0..100);

    let outcome = {
        let mut users = state.users.write().await;
        resolve_gamble(&mut users, &user_id, amount, roll)
    };

    match outcome {
        GambleOutcome::InvalidAmount => {
            send_text(ctx, msg.channel_id, "Please enter a valid number or 'all'.").await;
        }
        GambleOutcome::NonPositiveBet => {
            send_text(ctx, msg.channel_id, "You can't bet nothing.").await;
        }
        GambleOutcome::InsufficientFunds { current_bal } => {
            send_text(
                ctx,
                msg.channel_id,
                format!("🚫 You only have **{}** bananas!", current_bal),
            )
            .await;
        }
        GambleOutcome::Won { bet, new_balance } => {
            state.mark_users_dirty();
            send_text(
                ctx,
                msg.channel_id,
                format!(
                    "🎰 **WINNER!** You won **{}** bananas!\nNew Balance: **{}**",
                    bet, new_balance
                ),
            )
            .await;
        }
        GambleOutcome::Lost { bet, new_balance } => {
            state.mark_users_dirty();
            send_text(
                ctx,
                msg.channel_id,
                format!(
                    "📉 **OUCH.** You lost **{}** bananas.\nNew Balance: **{}**",
                    bet, new_balance
                ),
            )
            .await;
        }
    }
}

async fn handle_test(ctx: &Context, msg: &Message, state: &BotState) {
    let Some(file_path) = get_random_monkey_path(Path::new(&state.settings.gif_directory)) else {
        send_text(ctx, msg.channel_id, "Error: No gifs found.").await;
        return;
    };

    match CreateAttachment::path(&file_path).await {
        Ok(attachment) => {
            let builder = CreateMessage::new()
                .content("**TEST:**")
                .add_file(attachment);
            if let Err(err) = msg.channel_id.send_message(&ctx.http, builder).await {
                error!("Failed to send !test message: {}", err);
            }
        }
        Err(err) => {
            error!("Failed to open GIF '{}': {}", file_path.display(), err);
            send_text(ctx, msg.channel_id, "Error: No gifs found.").await;
        }
    }
}

async fn handle_testvoice(ctx: &Context, msg: &Message, state: &BotState) {
    let Some(guild_id) = msg.guild_id else {
        return;
    };

    let voice_channel_id = {
        guild_id.to_guild_cached(&ctx.cache).and_then(|guild| {
            guild
                .voice_states
                .get(&msg.author.id)
                .and_then(|vs| vs.channel_id)
        })
    };

    let Some(channel_id) = voice_channel_id else {
        send_text(
            ctx,
            msg.channel_id,
            "You must be in a voice channel to test this.",
        )
        .await;
        return;
    };

    let Some(sound_file) = get_random_sound_path(Path::new(&state.settings.sound_directory)) else {
        send_text(
            ctx,
            msg.channel_id,
            "Error: No sound files found in directory.",
        )
        .await;
        return;
    };

    if let Err(err) = play_sound_and_disconnect(ctx, guild_id, channel_id, sound_file).await {
        send_text(ctx, msg.channel_id, err.to_string()).await;
    }
}

async fn await_user_reply(ctx: &Context, msg: &Message) -> Option<Message> {
    MessageCollector::new(ctx)
        .author_id(msg.author.id)
        .channel_id(msg.channel_id)
        .timeout(WIZARD_TIMEOUT)
        .await
}

async fn channel_exists(ctx: &Context, guild_id: GuildId, channel_id: ChannelId) -> bool {
    let in_cache = {
        guild_id
            .to_guild_cached(&ctx.cache)
            .map(|guild| guild.channels.contains_key(&channel_id))
            .unwrap_or(false)
    };
    if in_cache {
        return true;
    }

    match channel_id.to_channel(&ctx.http).await {
        Ok(Channel::Guild(gc)) => gc.guild_id == guild_id,
        _ => false,
    }
}

async fn handle_voicecfg(ctx: &Context, msg: &Message, state: &BotState) {
    let Some(guild_id) = msg.guild_id else {
        return;
    };
    let guild_id_str = guild_id.to_string();

    send_text(
        ctx,
        msg.channel_id,
        "🔊 **Voice Setup**\nPaste the **Voice Channel ID** to haunt (or type 'cancel'):",
    )
    .await;

    let Some(msg_id) = await_user_reply(ctx, msg).await else {
        send_text(ctx, msg.channel_id, "❌ Timed out.").await;
        return;
    };

    if msg_id.content.trim().eq_ignore_ascii_case("cancel") {
        return;
    }

    let Ok(vc_id) = msg_id.content.trim().parse::<u64>() else {
        send_text(ctx, msg.channel_id, "❌ Invalid ID.").await;
        return;
    };

    if !channel_exists(ctx, guild_id, ChannelId::new(vc_id)).await {
        send_text(ctx, msg.channel_id, "❌ Channel not found.").await;
        return;
    }

    send_text(
        ctx,
        msg.channel_id,
        "🗓️ **Select Mode**:\nType `friday`, `always`, or `off`:",
    )
    .await;

    let Some(msg_mode) = await_user_reply(ctx, msg).await else {
        send_text(ctx, msg.channel_id, "❌ Timed out.").await;
        return;
    };

    let mode = msg_mode.content.trim().to_ascii_lowercase();
    if !matches!(mode.as_str(), "friday" | "always" | "off") {
        send_text(ctx, msg.channel_id, "❌ Invalid mode.").await;
        return;
    }

    send_text(
        ctx,
        msg.channel_id,
        "🎲 **Set Chance**:\nEnter trigger percentage per hour (1-100, default is 10):",
    )
    .await;

    let Some(msg_chance) = await_user_reply(ctx, msg).await else {
        send_text(ctx, msg.channel_id, "❌ Timed out.").await;
        return;
    };

    let chance: u8 = match msg_chance.content.trim().parse::<u8>() {
        Ok(val) if (1..=100).contains(&val) => val,
        _ => 10,
    };

    {
        let mut config = state.config.write().await;
        let entry = config.entry(guild_id_str).or_default();
        entry.voice_channel_id = Some(vc_id);
        entry.voice_mode = Some(mode.clone());
        entry.voice_chance = Some(chance);
    }

    if let Err(err) = state.save_config().await {
        error!("Failed to save config: {}", err);
        send_text(ctx, msg.channel_id, format!("Setup cancelled: {}", err)).await;
        return;
    }

    send_text(
        ctx,
        msg.channel_id,
        format!(
            "✅ **Saved!**\nTarget: <#{}>\nMode: `{}`\nChance: {}% per hour (only triggers when users are present).",
            vc_id, mode, chance
        ),
    )
    .await;
}

async fn handle_config(ctx: &Context, msg: &Message, state: &BotState) {
    let Some(guild_id) = msg.guild_id else {
        return;
    };
    let guild_id_str = guild_id.to_string();

    send_text(ctx, msg.channel_id, "Enter alert hour (0-23):").await;
    let Some(msg_h) = await_user_reply(ctx, msg).await else {
        send_text(ctx, msg.channel_id, "Setup cancelled: timed out").await;
        return;
    };
    let Ok(hour) = msg_h.content.trim().parse::<u32>() else {
        send_text(ctx, msg.channel_id, "Setup cancelled: invalid hour").await;
        return;
    };
    if hour > 23 {
        send_text(ctx, msg.channel_id, "Setup cancelled: hour must be 0-23").await;
        return;
    }

    send_text(ctx, msg.channel_id, "Enter alert minute (0-59):").await;
    let Some(msg_m) = await_user_reply(ctx, msg).await else {
        send_text(ctx, msg.channel_id, "Setup cancelled: timed out").await;
        return;
    };
    let Ok(minute) = msg_m.content.trim().parse::<u32>() else {
        send_text(ctx, msg.channel_id, "Setup cancelled: invalid minute").await;
        return;
    };
    if minute > 59 {
        send_text(ctx, msg.channel_id, "Setup cancelled: minute must be 0-59").await;
        return;
    }

    send_text(ctx, msg.channel_id, "Enter timezone (e.g. US/Eastern):").await;
    let Some(msg_tz) = await_user_reply(ctx, msg).await else {
        send_text(ctx, msg.channel_id, "Setup cancelled: timed out").await;
        return;
    };
    let tz_input = msg_tz.content.trim();
    if let Err(err) = Tz::from_str(tz_input) {
        send_text(
            ctx,
            msg.channel_id,
            format!("Setup cancelled: Unknown timezone '{}' ({})", tz_input, err),
        )
        .await;
        return;
    }

    {
        let mut config = state.config.write().await;
        let entry = config.entry(guild_id_str).or_default();
        entry.channel_id = Some(msg.channel_id.get());
        entry.hour = Some(hour);
        entry.minute = Some(minute);
        entry.timezone = Some(tz_input.to_string());
    }

    if let Err(err) = state.save_config().await {
        error!("Failed to save config: {}", err);
        send_text(ctx, msg.channel_id, format!("Setup cancelled: {}", err)).await;
        return;
    }

    send_text(ctx, msg.channel_id, "✅ Text Configuration saved.").await;
}
