//! MQTT для Home Assistant: команды в бота, состояние наружу, MQTT discovery.
//! Топики: `<base>/<bot>/<сущность>/<set|press>` — команда, `<base>/<bot>/state` — JSON состояния.
use crate::{bot::{Fleet, Msg}, command, config::Mqtt};
use rumqttc::{AsyncClient, Event, LastWill, MqttOptions, Packet, QoS};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::sync::mpsc;
use tracing::{info, warn};

pub async fn run(cfg: Mqtt, fleet: Arc<Fleet>, mut state_rx: mpsc::UnboundedReceiver<(usize, String)>) {
    let mut opts = MqttOptions::new("discord-voice-fleet", &cfg.host, cfg.port);
    opts.set_keep_alive(Duration::from_secs(30));
    if let (Some(u), Some(p)) = (&cfg.user, &cfg.password) {
        opts.set_credentials(u, p);
    }
    let status = format!("{}/status", cfg.base);
    opts.set_last_will(LastWill::new(&status, "offline", QoS::AtLeastOnce, true));
    let (client, mut ev) = AsyncClient::new(opts, 64);
    let mut last: HashMap<usize, String> = HashMap::new();
    let names: Vec<String> = fleet.slots.iter().map(|s| s.name.clone()).collect();

    loop {
        tokio::select! {
            e = ev.poll() => match e {
                Ok(Event::Incoming(Packet::ConnAck(_))) => {
                    info!("MQTT подключён");
                    let _ = client.subscribe(format!("{}/+/+/+", cfg.base), QoS::AtLeastOnce).await;
                    let _ = client.publish(&status, QoS::AtLeastOnce, true, "online").await;
                    for n in &names { discovery(&client, &cfg.base, n).await; }
                    last.clear(); // после переподключения переопубликовать состояние
                }
                Ok(Event::Incoming(Packet::Publish(p))) => {
                    let payload = String::from_utf8_lossy(&p.payload);
                    let Some(rest) = p.topic.strip_prefix(&format!("{}/", cfg.base)) else { continue };
                    let Some((bot, suffix)) = rest.split_once('/') else { continue };
                    let Some(idx) = names.iter().position(|n| n == bot) else { continue };
                    match command::parse(suffix, &payload) {
                        Some(c) => { let _ = fleet.slots[idx].tx.send(Msg::Cmd(c)); }
                        None if suffix != "state" => warn!("MQTT: не понял команду {bot}/{suffix}"),
                        None => {}
                    }
                }
                Ok(_) => {}
                Err(e) => { warn!("MQTT: {e}; повтор через 5 с"); tokio::time::sleep(Duration::from_secs(5)).await; }
            },
            Some((idx, json)) = state_rx.recv() => {
                if last.get(&idx) != Some(&json) {
                    let _ = client.publish(format!("{}/{}/state", cfg.base, names[idx]), QoS::AtLeastOnce, true, json.clone()).await;
                    last.insert(idx, json);
                }
            }
        }
    }
}

async fn discovery(c: &AsyncClient, base: &str, bot: &str) {
    let dev = serde_json::json!({"identifiers": [format!("discord_voice_{bot}")], "name": format!("Discord {bot}"), "manufacturer": "music-discord-bot"});
    let common = |key: &str, name: &str| {
        serde_json::json!({
            "name": name, "unique_id": format!("discord_voice_{bot}_{key}"), "device": dev,
            "availability_topic": format!("{base}/status"),
        })
    };
    let st = format!("{base}/{bot}/state");
    let mut items: Vec<(&str, &str, serde_json::Value)> = Vec::new();
    let mut add = |comp: &'static str, key: &'static str, name: &str, extra: serde_json::Value| {
        let mut v = common(key, name);
        v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        items.push((comp, key, v));
    };
    add("number", "volume", "Громкость", serde_json::json!({"command_topic": format!("{base}/{bot}/volume/set"), "state_topic": st, "value_template": "{{ value_json.volume }}", "min": 0, "max": 100, "step": 1}));
    add("switch", "pause", "Пауза", serde_json::json!({"command_topic": format!("{base}/{bot}/pause/set"), "state_topic": st, "value_template": "{{ 'ON' if value_json.paused else 'OFF' }}"}));
    add("switch", "radio", "Радио", serde_json::json!({"command_topic": format!("{base}/{bot}/radio/set"), "state_topic": st, "value_template": "{{ 'ON' if value_json.radio else 'OFF' }}"}));
    add("button", "skip", "Пропустить", serde_json::json!({"command_topic": format!("{base}/{bot}/skip/press")}));
    add("text", "play", "Играть (ссылка или id)", serde_json::json!({"command_topic": format!("{base}/{bot}/play/set"), "state_topic": st, "value_template": "{{ value_json.track }}", "pattern": "^[\\w:/.?=&%-]{11,200}$"}));
    add("sensor", "mode", "Режим", serde_json::json!({"state_topic": st, "value_template": "{{ value_json.mode }}", "json_attributes_topic": st}));
    for (comp, key, v) in items {
        let _ = c.publish(format!("homeassistant/{comp}/discord_voice_{bot}_{key}/config"), QoS::AtLeastOnce, true, v.to_string()).await;
    }
}
