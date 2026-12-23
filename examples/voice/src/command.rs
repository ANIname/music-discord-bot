//! Команды боту (из MQTT) и их разбор. Чистый код, без сети.
use crate::cache::VideoId;

#[derive(Debug, PartialEq)]
pub enum Cmd {
    Volume(u8),
    Pause(bool),
    Radio(bool),
    Skip,
    Play(VideoId),
    /// id звука; `source_guild` нужен для звуков с другого сервера.
    Soundboard { sound_id: u64, source_guild: Option<u64> },
}

/// `suffix` — часть топика после `<base>/<bot>/`, например `volume/set`.
pub fn parse(suffix: &str, payload: &str) -> Option<Cmd> {
    let p = payload.trim();
    match suffix {
        "volume/set" => p.parse::<f64>().ok().filter(|v| v.is_finite()).map(|v| Cmd::Volume(v.round().clamp(0.0, 100.0) as u8)),
        "pause/set" => on_off(p).map(Cmd::Pause),
        "radio/set" => on_off(p).map(Cmd::Radio),
        "skip/press" => Some(Cmd::Skip),
        "play/set" => VideoId::parse(p).map(Cmd::Play),
        // "<sound_id>" или "<sound_id>@<guild_id>"
        "soundboard/set" => {
            let (a, b) = p.split_once('@').map_or((p, None), |(a, b)| (a, Some(b)));
            let sound_id = a.parse().ok()?;
            let source_guild = match b {
                Some(g) => Some(g.parse().ok()?),
                None => None,
            };
            Some(Cmd::Soundboard { sound_id, source_guild })
        }
        _ => None,
    }
}

fn on_off(p: &str) -> Option<bool> {
    match p.to_ascii_uppercase().as_str() {
        "ON" | "TRUE" | "1" => Some(true),
        "OFF" | "FALSE" | "0" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn volume_clamps_and_rejects_garbage() {
        assert_eq!(parse("volume/set", "42.4"), Some(Cmd::Volume(42)));
        assert_eq!(parse("volume/set", "900"), Some(Cmd::Volume(100)));
        assert_eq!(parse("volume/set", "-5"), Some(Cmd::Volume(0)));
        assert_eq!(parse("volume/set", "NaN"), None);
        assert_eq!(parse("volume/set", "loud"), None);
    }
    #[test]
    fn switches() {
        assert_eq!(parse("pause/set", "ON"), Some(Cmd::Pause(true)));
        assert_eq!(parse("radio/set", "off"), Some(Cmd::Radio(false)));
        assert_eq!(parse("pause/set", "maybe"), None);
        assert_eq!(parse("skip/press", "PRESS"), Some(Cmd::Skip));
    }
    #[test]
    fn play_and_soundboard() {
        assert!(matches!(parse("play/set", "https://youtu.be/dQw4w9WgXcQ"), Some(Cmd::Play(_))));
        assert_eq!(parse("play/set", "--exec"), None);
        assert_eq!(parse("soundboard/set", "123"), Some(Cmd::Soundboard { sound_id: 123, source_guild: None }));
        assert_eq!(parse("soundboard/set", "123@9"), Some(Cmd::Soundboard { sound_id: 123, source_guild: Some(9) }));
        assert_eq!(parse("soundboard/set", "x@9"), None);
        assert_eq!(parse("nope", "1"), None);
    }
}
