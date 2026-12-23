//! Флот ботов: общий диспетчер (`Fleet`), актор на каждого бота, обработчик событий serenity.
use crate::{
    cache::{Cache, VideoId},
    command::Cmd,
    player::{Next, PlayerState},
    pool::{self, Action},
    soundboard,
};
use async_trait::async_trait;
use serenity::{
    all::{Cache as SerCache, ChannelId, Context, EventHandler, GuildId, Ready, UserId, VoiceState},
    http::Http,
};
use songbird::{
    input::File as AudioFile,
    tracks::TrackHandle,
    Event, EventContext, EventHandler as VoiceEventHandler, Songbird, TrackEvent,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, Mutex};
use tracing::{info, warn};

const MAX_QUEUE: usize = 50;

pub enum Msg {
    Cmd(Cmd),
    Join { guild: GuildId, channel: ChannelId },
    Leave,
    Humans(usize),
    /// Трек закончился (`ok=false`: ошибка декодера/файла).
    TrackDone { ok: bool, uuid: uuid::Uuid },
    Fetched { id: String, res: Result<PathBuf, String> },
    Wake,
}

pub struct Slot {
    pub name: String,
    pub tx: mpsc::UnboundedSender<Msg>,
    pub manager: Arc<Songbird>,
    pub http: OnceLock<Arc<Http>>,
    pub user_id: OnceLock<UserId>,
}

pub struct Fleet {
    pub slots: Vec<Slot>,
    pub cache: Arc<Cache>,
    pub radio_list: Vec<String>,
    pub grace: Duration,
    pub allowed: Option<BTreeSet<u64>>,
    pub state_tx: mpsc::UnboundedSender<(usize, String)>,
    /// канал -> (бот, сервер)
    assign: Mutex<BTreeMap<u64, (usize, u64)>>,
}

impl Fleet {
    pub fn new(slots: Vec<Slot>, cache: Arc<Cache>, radio_list: Vec<String>, grace: Duration, allowed: Option<BTreeSet<u64>>, state_tx: mpsc::UnboundedSender<(usize, String)>) -> Arc<Self> {
        Arc::new(Self { slots, cache, radio_list, grace, allowed, state_tx, assign: Mutex::default() })
    }

    /// Люди по каналам сервера. Берём из кеша serenity, `.await` внутри нет.
    fn occupancy(&self, cache: &SerCache, guild: GuildId) -> Option<BTreeMap<u64, usize>> {
        let bots: BTreeSet<UserId> = self.slots.iter().filter_map(|s| s.user_id.get().copied()).collect();
        let g = cache.guild(guild)?;
        let mut map = BTreeMap::new();
        for (uid, vs) in &g.voice_states {
            let Some(ch) = vs.channel_id else { continue };
            if self.allowed.as_ref().is_some_and(|a| !a.contains(&ch.get())) {
                continue; // канал вне белого списка: не заходим
            }
            if bots.contains(uid) || vs.member.as_ref().is_some_and(|m| m.user.bot) {
                continue;
            }
            *map.entry(ch.get()).or_insert(0) += 1;
        }
        Some(map)
    }

    /// Привести пул в соответствие с залом. Возвращает true, если остались пустые каналы с ботом (нужна отложенная проверка).
    pub async fn reconcile(&self, cache: &SerCache, guild: GuildId, leave: bool) -> bool {
        let Some(mut occ) = self.occupancy(cache, guild) else { return false };
        let mut asg = self.assign.lock().await;
        let here: BTreeMap<u64, usize> = asg.iter().filter(|(_, (_, g))| *g == guild.get()).map(|(&c, &(b, _))| (c, b)).collect();
        let other: BTreeSet<usize> = asg.iter().filter(|(_, (_, g))| *g != guild.get()).map(|(_, &(b, _))| b).collect();
        for c in here.keys() {
            occ.entry(*c).or_insert(0);
        }
        for a in pool::plan(self.slots.len(), &here, &occ, &other, leave) {
            match a {
                Action::Join { bot, channel } => {
                    asg.insert(channel, (bot, guild.get()));
                    let _ = self.slots[bot].tx.send(Msg::Join { guild, channel: ChannelId::new(channel) });
                }
                Action::Leave { bot, channel } => {
                    asg.remove(&channel);
                    let _ = self.slots[bot].tx.send(Msg::Leave);
                }
            }
        }
        let mut any_empty = false;
        for (ch, &(bot, g)) in asg.iter() {
            if g != guild.get() {
                continue;
            }
            let n = occ.get(ch).copied().unwrap_or(0);
            any_empty |= n == 0;
            let _ = self.slots[bot].tx.send(Msg::Humans(n));
        }
        any_empty
    }

    pub async fn reconcile_with_grace(self: &Arc<Self>, cache: Arc<SerCache>, guild: GuildId) {
        if self.reconcile(&cache, guild, false).await {
            let me = self.clone();
            tokio::spawn(async move {
                tokio::time::sleep(me.grace).await;
                me.reconcile(&cache, guild, true).await;
            });
        }
    }
}

pub struct Handler {
    pub fleet: Arc<Fleet>,
    pub idx: usize,
}

#[async_trait]
impl EventHandler for Handler {
    async fn ready(&self, _: Context, ready: Ready) {
        let _ = self.fleet.slots[self.idx].user_id.set(ready.user.id);
        info!("{} на связи", self.fleet.slots[self.idx].name); // имя слота, не имя/токен бота
    }
    /// Кеш гильдий готов: если люди уже сидят в каналах, сразу занимаем их.
    async fn cache_ready(&self, ctx: Context, guilds: Vec<GuildId>) {
        if self.idx != 0 {
            return; // реконсиляцию ведёт один бот: остальные события дублируют его
        }
        for g in guilds {
            self.fleet.reconcile_with_grace(ctx.cache.clone(), g).await;
        }
    }
    async fn voice_state_update(&self, ctx: Context, _old: Option<VoiceState>, new: VoiceState) {
        // Событие приходит каждому боту сервера; реконсиляция идемпотентна и под мьютексом,
        // но достаточно одного исполнителя.
        if self.idx != 0 {
            return;
        }
        if let Some(g) = new.guild_id {
            self.fleet.reconcile_with_grace(ctx.cache.clone(), g).await;
        }
    }
}

struct Done {
    tx: mpsc::UnboundedSender<Msg>,
    ok: bool,
    uuid: uuid::Uuid,
}
#[async_trait]
impl VoiceEventHandler for Done {
    async fn act(&self, _: &EventContext<'_>) -> Option<Event> {
        let _ = self.tx.send(Msg::TrackDone { ok: self.ok, uuid: self.uuid });
        None
    }
}

struct Actor {
    idx: usize,
    fleet: Arc<Fleet>,
    player: PlayerState,
    at: Option<(GuildId, ChannelId)>,
    humans: usize,
    track: Option<TrackHandle>,
    now: Option<(String, bool)>,
    fetching: bool,
    fails: u32,
    blocked_until: Option<Instant>,
}

pub async fn run_actor(idx: usize, fleet: Arc<Fleet>, mut rx: mpsc::UnboundedReceiver<Msg>, volume: u8) {
    let mut a = Actor { idx, fleet, player: PlayerState::new(volume), at: None, humans: 0, track: None, now: None, fetching: false, fails: 0, blocked_until: None };
    while let Some(m) = rx.recv().await {
        a.handle(m).await;
        a.advance();
        a.report();
    }
}

impl Actor {
    fn slot(&self) -> &Slot {
        &self.fleet.slots[self.idx]
    }

    async fn handle(&mut self, m: Msg) {
        match m {
            Msg::Join { guild, channel } => match self.slot().manager.join(guild, channel).await {
                Ok(call) => {
                    // слушать нечего: меньше трафика
                    let _ = call.lock().await.deafen(true).await;
                    self.at = Some((guild, channel));
                }
                Err(e) => {
                    warn!("{}: не вошёл в канал: {e}", self.slot().name);
                    // вернуть бота в пул: следующая реконсиляция попробует снова
                    self.fleet.assign.lock().await.remove(&channel.get());
                }
            },
            Msg::Leave => {
                self.stop_track();
                if let Some((g, _)) = self.at.take() {
                    let _ = self.slot().manager.remove(g).await;
                }
                self.humans = 0;
            }
            Msg::Humans(n) => {
                self.humans = n;
                if let Some(t) = &self.track {
                    let _ = if n == 0 { t.pause() } else if !self.player.user_paused { t.play() } else { Ok(()) };
                }
            }
            Msg::TrackDone { ok, uuid } => {
                // End и Error могут прийти оба; чужой/повторный сигнал не должен сбросить новый трек.
                if self.track.as_ref().map(|t| t.uuid()) != Some(uuid) {
                    return;
                }
                self.track = None;
                self.now = None;
                if ok {
                    self.fails = 0;
                } else {
                    self.backoff();
                }
            }
            Msg::Fetched { id, res } => {
                self.fetching = false;
                match res {
                    Ok(path) => self.start(&id, path).await,
                    Err(e) => {
                        warn!("{}: не скачал {id}: {e}", self.slot().name);
                        self.backoff();
                    }
                }
            }
            Msg::Wake => {}
            Msg::Cmd(c) => self.command(c).await,
        }
    }

    async fn command(&mut self, c: Cmd) {
        match c {
            Cmd::Volume(v) => {
                self.player.volume = v;
                if let Some(t) = &self.track {
                    let _ = t.set_volume(self.player.volume_f32());
                }
            }
            Cmd::Pause(p) => {
                self.player.user_paused = p;
                if let Some(t) = &self.track {
                    let _ = if p || self.humans == 0 { t.pause() } else { t.play() };
                }
            }
            Cmd::Radio(r) => {
                self.player.radio_enabled = r;
                if !r && self.now.as_ref().is_some_and(|n| n.1) {
                    self.stop_track();
                }
            }
            Cmd::Skip => self.stop_track(),
            Cmd::Play(id) => {
                if self.player.queue.len() >= MAX_QUEUE {
                    warn!("{}: очередь полна ({MAX_QUEUE})", self.slot().name);
                    return;
                }
                self.player.queue.push_back(id.as_str().to_owned());
                if self.now.as_ref().is_some_and(|n| n.1) {
                    self.stop_track(); // запрос важнее радио
                }
            }
            Cmd::Soundboard { sound_id, source_guild } => {
                let (Some((_, ch)), Some(http)) = (self.at, self.slot().http.get().cloned()) else {
                    warn!("{}: Soundboard: бот не в канале", self.slot().name);
                    return;
                };
                let name = self.slot().name.clone();
                tokio::spawn(async move {
                    if let Err(e) = soundboard::play(&http, ch.get(), sound_id, source_guild).await {
                        warn!("{name}: soundboard: {e}");
                    }
                });
            }
        }
    }

    /// Пауза после ошибки растёт 5, 10, 20… до 300 с. Без этого битый трек крутится в бесконечном цикле.
    fn backoff(&mut self) {
        self.fails += 1;
        let secs = (5u64 << self.fails.min(6)).min(300);
        self.blocked_until = Some(Instant::now() + Duration::from_secs(secs));
        let tx = self.slot().tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(secs)).await;
            let _ = tx.send(Msg::Wake);
        });
    }

    fn stop_track(&mut self) {
        if let Some(t) = &self.track {
            let _ = t.stop(); // придёт TrackDone
        }
    }

    fn advance(&mut self) {
        if self.at.is_none() || self.track.is_some() || self.fetching {
            return;
        }
        if self.blocked_until.is_some_and(|t| Instant::now() < t) {
            return;
        }
        let mut pool = self.fleet.cache.cached_ids();
        for id in &self.fleet.radio_list {
            if !pool.contains(id) {
                pool.push(id.clone());
            }
        }
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos() as usize);
        if let Next::Play { id, radio } = self.player.next(self.humans, &pool, seed) {
            let Some(vid) = VideoId::parse(&id) else { return };
            self.fetching = true;
            self.now = Some((id.clone(), radio));
            let (cache, tx) = (self.fleet.cache.clone(), self.slot().tx.clone());
            tokio::spawn(async move {
                let res = cache.get(&vid).await.map_err(|e| format!("{e:#}"));
                let _ = tx.send(Msg::Fetched { id, res });
            });
        }
    }

    async fn start(&mut self, id: &str, path: PathBuf) {
        let Some((guild, _)) = self.at else { self.now = None; return };
        let Some(call) = self.slot().manager.get(guild) else { self.now = None; return };
        let handle = call.lock().await.play_input(AudioFile::new(path).into());
        let _ = handle.set_volume(self.player.volume_f32());
        let tx = self.slot().tx.clone();
        let uuid = handle.uuid();
        let _ = handle.add_event(Event::Track(TrackEvent::End), Done { tx: tx.clone(), ok: true, uuid });
        let _ = handle.add_event(Event::Track(TrackEvent::Error), Done { tx, ok: false, uuid });
        if self.humans == 0 || self.player.user_paused {
            let _ = handle.pause();
        }
        info!("{}: играет {id}", self.slot().name);
        self.track = Some(handle);
    }

    fn report(&self) {
        let mode = match &self.now {
            Some((_, true)) => "radio",
            Some(_) => "queue",
            None => "idle",
        };
        let j = serde_json::json!({
            "volume": self.player.volume,
            "paused": self.player.user_paused,
            "radio": self.player.radio_enabled,
            "mode": mode,
            "track": self.now.as_ref().map(|n| n.0.as_str()).unwrap_or(""),
            "channel": self.at.map(|a| a.1.get().to_string()).unwrap_or_default(),
            "humans": self.humans,
            "queue": self.player.queue.len(),
        });
        let _ = self.fleet.state_tx.send((self.idx, j.to_string()));
    }
}
