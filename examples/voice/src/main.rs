mod bot;
mod cache;
mod command;
mod config;
mod mqtt;
mod player;
mod pool;
mod soundboard;

use anyhow::{Context as _, Result};
use bot::{Fleet, Handler, Slot};
use serenity::{all::GatewayIntents, http::Http, Client};
use songbird::{Songbird, SerenityInit};
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::sync::mpsc;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();
    let cfg = config::Config::from_env()?;
    let args: Vec<String> = std::env::args().skip(1).collect();

    // Разовые команды Soundboard с первым токеном.
    match args.first().map(String::as_str) {
        Some("sounds") => {
            let http = Http::new(&cfg.tokens[0]);
            return soundboard::print_sounds(&http, args.get(1).and_then(|g| g.parse().ok())).await;
        }
        Some("sound-add") if args.len() == 4 => {
            let http = Http::new(&cfg.tokens[0]);
            return soundboard::upload(&http, args[1].parse().context("guild id")?, &args[2], args[3].as_ref()).await;
        }
        Some(x) if x != "run" => anyhow::bail!("команды: run (по умолчанию) | sounds [guild] | sound-add <guild> <имя> <файл>"),
        _ => {}
    }

    let cache = Arc::new(cache::Cache::new(cfg.cache_dir.clone(), cfg.cache_max_bytes, cfg.ytdlp.clone())?);
    let (state_tx, state_rx) = mpsc::unbounded_channel();
    let mut slots = Vec::new();
    let mut rxs = Vec::new();
    for i in 0..cfg.tokens.len() {
        let (tx, rx) = mpsc::unbounded_channel();
        slots.push(Slot { name: format!("bot{}", i + 1), tx, manager: Songbird::serenity(), http: OnceLock::new(), user_id: OnceLock::new() });
        rxs.push(rx);
    }
    let fleet = Fleet::new(slots, cache, cfg.radio_ids(), Duration::from_secs(cfg.leave_grace_secs), state_tx);

    for (idx, token) in cfg.tokens.iter().enumerate() {
        // Только не привилегированные интенты: серверы и голосовые состояния.
        let intents = GatewayIntents::GUILDS | GatewayIntents::GUILD_VOICE_STATES;
        let mut client = Client::builder(token, intents)
            .event_handler(Handler { fleet: fleet.clone(), idx })
            .register_songbird_with(fleet.slots[idx].manager.clone())
            .await
            .with_context(|| format!("клиент bot{}", idx + 1))?;
        let _ = fleet.slots[idx].http.set(client.http.clone());
        tokio::spawn(async move {
            if let Err(e) = client.start().await {
                tracing::error!("клиент {idx} остановился: {e}");
            }
        });
    }
    for (idx, rx) in rxs.into_iter().enumerate() {
        tokio::spawn(bot::run_actor(idx, fleet.clone(), rx, cfg.default_volume));
    }
    if let Some(m) = cfg.mqtt {
        tokio::spawn(mqtt::run(m, fleet.clone(), state_rx));
    }
    tokio::signal::ctrl_c().await?;
    Ok(())
}
