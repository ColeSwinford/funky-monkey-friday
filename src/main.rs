mod commands;
mod media;
mod settings;
mod storage;
mod tasks;
mod voice;

use crate::commands::Handler;
use crate::settings::AppSettings;
use crate::storage::BotState;
use serenity::prelude::{Client, GatewayIntents};
use songbird::SerenityInit;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use tracing::{error, info, warn};
use tracing_appender::rolling::{Builder as RollingBuilder, Rotation};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{fmt, EnvFilter};

#[tokio::main]
async fn main() {
    let settings = match AppSettings::load_from_path(Path::new("appsettings.json")) {
        Ok(s) => s,
        Err(err) => {
            eprintln!(
                "CRITICAL: Failed to load 'appsettings.json': {}. Terminating.",
                err
            );
            std::process::exit(1);
        }
    };

    if let Err(err) = fs::create_dir_all("logs") {
        eprintln!("CRITICAL: Failed to create 'logs' directory: {}", err);
        std::process::exit(1);
    }

    let file_appender = match RollingBuilder::new()
        .rotation(Rotation::DAILY)
        .filename_prefix("bot.log")
        .max_log_files(settings.log_retention_days.max(1))
        .build("logs")
    {
        Ok(appender) => appender,
        Err(err) => {
            eprintln!("CRITICAL: Failed to initialize log appender: {}", err);
            std::process::exit(1);
        }
    };
    let (non_blocking_file, _log_guard) = tracing_appender::non_blocking(file_appender);

    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("funky_monkey_friday=info,warn"));

    tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer().with_target(false))
        .with(
            fmt::layer()
                .with_ansi(false)
                .with_target(false)
                .with_writer(non_blocking_file),
        )
        .init();

    let (token, used_json_fallback) = match settings.resolve_token() {
        Ok(res) => res,
        Err(err) => {
            error!("CRITICAL: {}. Terminating.", err);
            std::process::exit(1);
        }
    };

    if used_json_fallback {
        warn!("Loading Token from JSON. Move to Environment Variables for security.");
    }

    let state = match BotState::new(settings) {
        Ok(state) => Arc::new(state),
        Err(err) => {
            error!("CRITICAL: Failed to initialize storage files: {}", err);
            std::process::exit(1);
        }
    };

    let intents = GatewayIntents::GUILDS
        | GatewayIntents::GUILD_MESSAGES
        | GatewayIntents::GUILD_VOICE_STATES
        | GatewayIntents::MESSAGE_CONTENT
        | GatewayIntents::DIRECT_MESSAGES;

    let mut client = match Client::builder(&token, intents)
        .event_handler(Handler {
            state: state.clone(),
        })
        .register_songbird()
        .await
    {
        Ok(client) => client,
        Err(err) => {
            error!("CRITICAL: Error creating Discord client: {}", err);
            std::process::exit(1);
        }
    };

    let shard_manager = client.shard_manager.clone();
    tokio::spawn(async move {
        wait_for_shutdown_signal().await;
        info!("Shutdown signal received, closing shards...");
        shard_manager.shutdown_all().await;
    });

    if let Err(err) = client.start().await {
        error!("CRITICAL: Bot crashed with error: {}", err);
    }

    if state.flush_users_if_dirty().await {
        info!("Shutdown: User data saved.");
    }
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm = signal(SignalKind::terminate()).expect("failed to install SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = sigterm.recv() => {}
        }
    }

    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
