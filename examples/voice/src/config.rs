//! Настройки только из окружения / файлов вне репозитория. Токены и пароли нигде не печатаются.
use anyhow::{bail, Context, Result};
use std::path::PathBuf;

pub struct Mqtt {
    pub host: String,
    pub port: u16,
    pub user: Option<String>,
    pub password: Option<String>,
    pub base: String,
}

pub struct Config {
    pub tokens: Vec<String>,
    pub cache_dir: PathBuf,
    pub cache_max_bytes: u64,
    pub ytdlp: String,
    pub radio_file: Option<PathBuf>,
    pub default_volume: u8,
    pub leave_grace_secs: u64,
    pub mqtt: Option<Mqtt>,
    /// Пусто/нет = любые каналы. В аддоне всегда задан: боты не лезут в боевые каналы.
    pub allowed_channels: Option<std::collections::BTreeSet<u64>>,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        // DISCORD_TOKENS_FILE: по токену на строку (предпочтительно), либо DISCORD_TOKENS через запятую.
        let raw = match std::env::var("DISCORD_TOKENS_FILE") {
            Ok(f) => std::fs::read_to_string(&f).with_context(|| format!("читаю {f}"))?,
            Err(_) => std::env::var("DISCORD_TOKENS").context("задай DISCORD_TOKENS_FILE или DISCORD_TOKENS")?,
        };
        let tokens: Vec<String> = raw.split([',', '\n']).map(str::trim).filter(|t| !t.is_empty()).map(String::from).collect();
        if tokens.is_empty() {
            bail!("токены пусты");
        }
        let get = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let num = |k: &str, d: u64| get(k).and_then(|v| v.parse().ok()).unwrap_or(d);
        Ok(Self {
            tokens,
            cache_dir: get("CACHE_DIR").map_or_else(|| PathBuf::from("cache"), PathBuf::from),
            cache_max_bytes: num("CACHE_MAX_MB", 4096) * 1024 * 1024,
            ytdlp: get("YTDLP_BIN").unwrap_or_else(|| "yt-dlp".into()),
            radio_file: get("RADIO_FILE").map(PathBuf::from),
            default_volume: num("DEFAULT_VOLUME", 5).min(100) as u8,
            leave_grace_secs: num("LEAVE_GRACE_SECS", 15),
            allowed_channels: get("ALLOWED_CHANNELS").map(|v| v.split(',').filter_map(|x| x.trim().parse().ok()).collect()),
            mqtt: get("MQTT_HOST").map(|host| Mqtt {
                host,
                port: num("MQTT_PORT", 1883) as u16,
                user: get("MQTT_USER"),
                password: get("MQTT_PASSWORD"),
                base: get("MQTT_BASE").unwrap_or_else(|| "discord-voice".into()),
            }),
        })
    }

    /// Радио-список: id из `RADIO_FILE` (по одному в строке, `#` — комментарий).
    pub fn radio_ids(&self) -> Vec<String> {
        let Some(f) = &self.radio_file else { return vec![] };
        std::fs::read_to_string(f)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| crate::cache::VideoId::parse(l.split('#').next().unwrap_or("")).map(|v| v.as_str().to_owned()))
            .collect()
    }
}
