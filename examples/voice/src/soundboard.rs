//! Soundboard API (serenity 0.12.5 уже умеет). Бот должен сидеть в голосовом канале;
//! нужны права SPEAK + USE_SOUNDBOARD (и USE_EXTERNAL_SOUNDS для звуков с другого сервера).
use anyhow::Result;
use serenity::{
    all::{ChannelId, CreateAttachment, CreateSoundboard, GuildId, SoundId},
    http::Http,
};
use std::path::Path;

/// Сыграть звук в канале, где сидит бот.
pub async fn play(http: &Http, channel: u64, sound_id: u64, source_guild: Option<u64>) -> Result<()> {
    ChannelId::new(channel).send_soundboard(http, SoundId::new(sound_id), source_guild.map(GuildId::new)).await?;
    Ok(())
}

/// Печать стандартных звуков Discord и звуков сервера.
pub async fn print_sounds(http: &Http, guild: Option<u64>) -> Result<()> {
    println!("— стандартные —");
    for s in http.list_default_soundboard_sounds().await? {
        println!("{}  {}  vol={}  {}", s.id, s.name, s.volume, s.emoji_name.unwrap_or_default());
    }
    if let Some(g) = guild {
        println!("— сервер {g} —");
        for s in GuildId::new(g).get_soundboards(http).await? {
            println!("{}  {}  vol={}  available={}", s.id, s.name, s.volume, s.available);
        }
    }
    Ok(())
}

/// Загрузить звук на сервер (mp3/ogg, лимиты размера и длины см. в документации Discord (в README помечено как непроверенное)).
pub async fn upload(http: &Http, guild: u64, name: &str, file: &Path) -> Result<()> {
    let att = CreateAttachment::path(file).await?;
    let made = GuildId::new(guild).create_soundboard(http, CreateSoundboard::new(name, &att).volume(1.0)).await?;
    println!("создан звук {} ({})", made.name, made.id);
    Ok(())
}
