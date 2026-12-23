//! Чистая логика пула: какой бот в какой канал. Без сети, легко тестируется.
//!
//! Правила:
//! * в канале есть люди и нет бота: берём свободного бота с наименьшим номером;
//! * в канале нет людей и бот сидит: выходим (если `leave`);
//! * один бот держит один канал на сервер (ограничение Discord: одно голосовое соединение на сервер).
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Join { bot: usize, channel: u64 },
    Leave { bot: usize, channel: u64 },
}

/// `current`: канал -> бот (только этого сервера), `occupancy`: канал -> число людей (боты не считаются),
/// `other_busy`: боты, занятые на других серверах (бот держит один канал на всех).
pub fn plan(
    n_bots: usize,
    current: &BTreeMap<u64, usize>,
    occupancy: &BTreeMap<u64, usize>,
    other_busy: &BTreeSet<usize>,
    leave: bool,
) -> Vec<Action> {
    let mut actions = Vec::new();
    let mut busy: BTreeSet<usize> = current.values().copied().chain(other_busy.iter().copied()).collect();

    if leave {
        for (&channel, &bot) in current {
            if occupancy.get(&channel).copied().unwrap_or(0) == 0 {
                busy.remove(&bot);
                actions.push(Action::Leave { bot, channel });
            }
        }
    }
    // Самые людные каналы первыми: если ботов не хватает, остаются без бота самые пустые.
    let mut wanted: Vec<(u64, usize)> = occupancy
        .iter()
        .filter(|(c, &n)| n > 0 && !current.contains_key(c))
        .map(|(&c, &n)| (c, n))
        .collect();
    wanted.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    for (channel, _) in wanted {
        if let Some(bot) = (0..n_bots).find(|b| !busy.contains(b)) {
            busy.insert(bot);
            actions.push(Action::Join { bot, channel });
        }
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    fn m<T: Copy>(v: &[(u64, T)]) -> BTreeMap<u64, T> {
        v.iter().copied().collect()
    }

    #[test]
    fn joins_free_bot() {
        let a = plan(3, &m(&[]), &m(&[(10, 2)]), &BTreeSet::new(), true);
        assert_eq!(a, vec![Action::Join { bot: 0, channel: 10 }]);
    }
    #[test]
    fn second_channel_gets_next_bot() {
        let a = plan(3, &m(&[(10, 0)]), &m(&[(10, 1), (20, 1)]), &BTreeSet::new(), true);
        assert_eq!(a, vec![Action::Join { bot: 1, channel: 20 }]);
    }
    #[test]
    fn bot_busy_in_other_guild_is_skipped() {
        let other: BTreeSet<usize> = [0].into();
        let a = plan(2, &m(&[]), &m(&[(10, 1)]), &other, true);
        assert_eq!(a, vec![Action::Join { bot: 1, channel: 10 }]);
    }
    #[test]
    fn leaves_only_when_allowed() {
        let cur = m(&[(10, 0)]);
        let occ = m(&[(10, 0)]);
        assert!(plan(2, &cur, &occ, &BTreeSet::new(), false).is_empty());
        assert_eq!(plan(2, &cur, &occ, &BTreeSet::new(), true), vec![Action::Leave { bot: 0, channel: 10 }]);
    }
    #[test]
    fn freed_bot_is_reused_in_same_pass() {
        let a = plan(1, &m(&[(10, 0)]), &m(&[(10, 0), (20, 3)]), &BTreeSet::new(), true);
        assert_eq!(a, vec![Action::Leave { bot: 0, channel: 10 }, Action::Join { bot: 0, channel: 20 }]);
    }
    #[test]
    fn not_enough_bots_busiest_first() {
        let a = plan(1, &m(&[]), &m(&[(10, 1), (20, 5)]), &BTreeSet::new(), true);
        assert_eq!(a, vec![Action::Join { bot: 0, channel: 20 }]);
    }
}
