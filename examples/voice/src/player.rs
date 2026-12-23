//! Чистый автомат плеера: очередь, радио, пауза по команде. Без звука и сети.
use std::collections::VecDeque;

#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    /// Играть трек из очереди (`radio=false`) или радио.
    Play { id: String, radio: bool },
    /// Нечего играть: пусто, нет людей, пауза или радио выключено.
    Idle,
}

#[derive(Debug)]
pub struct PlayerState {
    pub queue: VecDeque<String>,
    /// Бота поставили на паузу командой: радио тоже молчит, пока не снимут.
    pub user_paused: bool,
    pub radio_enabled: bool,
    /// 0..=100
    pub volume: u8,
    last_radio: Option<String>,
}

impl PlayerState {
    pub fn new(volume: u8) -> Self {
        Self { queue: VecDeque::new(), user_paused: false, radio_enabled: true, volume: volume.min(100), last_radio: None }
    }

    /// Решить, что играть дальше. `seed` — любое случайное число (передаём снаружи ради тестов).
    pub fn next(&mut self, humans: usize, radio_pool: &[String], seed: usize) -> Next {
        if humans == 0 || self.user_paused {
            return Next::Idle;
        }
        if let Some(id) = self.queue.pop_front() {
            return Next::Play { id, radio: false };
        }
        if !self.radio_enabled {
            return Next::Idle;
        }
        match pick_radio(radio_pool, self.last_radio.as_deref(), seed) {
            Some(id) => {
                self.last_radio = Some(id.clone());
                Next::Play { id, radio: true }
            }
            None => Next::Idle,
        }
    }

    pub fn volume_f32(&self) -> f32 {
        f32::from(self.volume) / 100.0
    }
}

/// Случайный трек, но не тот же, что только что играл (если есть выбор).
pub fn pick_radio(pool: &[String], last: Option<&str>, seed: usize) -> Option<String> {
    let candidates: Vec<&String> = pool.iter().filter(|t| Some(t.as_str()) != last).collect();
    let list: Vec<&String> = if candidates.is_empty() { pool.iter().collect() } else { candidates };
    if list.is_empty() {
        None
    } else {
        Some(list[seed % list.len()].clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pool() -> Vec<String> {
        vec!["aaaaaaaaaaa".into(), "bbbbbbbbbbb".into()]
    }
    #[test]
    fn queue_beats_radio() {
        let mut s = PlayerState::new(5);
        s.queue.push_back("qqqqqqqqqqq".into());
        assert_eq!(s.next(1, &pool(), 0), Next::Play { id: "qqqqqqqqqqq".into(), radio: false });
        assert!(matches!(s.next(1, &pool(), 0), Next::Play { radio: true, .. }));
    }
    #[test]
    fn nobody_in_channel_is_idle() {
        let mut s = PlayerState::new(5);
        assert_eq!(s.next(0, &pool(), 0), Next::Idle);
    }
    #[test]
    fn user_pause_silences_radio_and_queue() {
        let mut s = PlayerState::new(5);
        s.user_paused = true;
        s.queue.push_back("qqqqqqqqqqq".into());
        assert_eq!(s.next(2, &pool(), 0), Next::Idle);
        assert_eq!(s.queue.len(), 1);
    }
    #[test]
    fn radio_does_not_repeat_back_to_back() {
        let mut s = PlayerState::new(5);
        let a = s.next(1, &pool(), 0);
        let b = s.next(1, &pool(), 0);
        assert_ne!(a, b);
    }
    #[test]
    fn empty_pool_is_idle_and_single_track_repeats() {
        let mut s = PlayerState::new(5);
        assert_eq!(s.next(1, &[], 3), Next::Idle);
        let one = vec!["aaaaaaaaaaa".to_string()];
        assert!(matches!(s.next(1, &one, 3), Next::Play { .. }));
        assert!(matches!(s.next(1, &one, 3), Next::Play { .. }));
    }
    #[test]
    fn volume_is_clamped() {
        assert_eq!(PlayerState::new(250).volume, 100);
    }
}
