//! 从已核验且按时间排序的原始槽位事件计算交换、推进和末段标记。

use super::{PLAYER_COUNT, TEAMS, TEAM_SIZE};
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::ops::Range;
use zhenxin_core::{CombatEvidence, IngestParticipant, MatchTimeline};

#[derive(Debug)]
pub(super) struct Combat {
    pub(super) evidence: [CombatEvidence; PLAYER_COUNT],
    pub(super) late_first_death: Option<usize>,
}

struct Death {
    time: i64,
    victim: usize,
    killer_side: Option<usize>,
    participants: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Window {
    start: i64,
    end: i64,
    side: usize,
    own: usize,
    advantage: usize,
}

impl Combat {
    pub(super) fn compute(
        timeline: &MatchTimeline,
        players: &[&IngestParticipant; PLAYER_COUNT],
        allow_late_penalty: bool,
    ) -> Self {
        let slots: BTreeMap<_, _> = players
            .iter()
            .enumerate()
            .map(|(i, p)| (p.participant_id, i))
            .collect();
        let deaths: Vec<_> = timeline
            .kills
            .iter()
            .map(|event| {
                let killer = slots.get(&event.killer_id).copied();
                Death {
                    time: event.timestamp_ms,
                    victim: slots[&event.victim_id],
                    killer_side: killer.map(side),
                    participants: killer
                        .map_or(0, |killer| player_mask(killer, &event.assists, &slots)),
                }
            })
            .collect();
        let mut kill_times: [Vec<i64>; TEAMS.len()] = Default::default();
        let mut death_times: [Vec<i64>; TEAMS.len()] = Default::default();
        let mut participation_times: [Vec<i64>; PLAYER_COUNT] = Default::default();
        for death in &deaths {
            death_times[side(death.victim)].push(death.time);
            if let Some(team) = death.killer_side {
                kill_times[team].push(death.time);
                for (i, times) in participation_times.iter_mut().enumerate() {
                    if has_player(death.participants, i) {
                        times.push(death.time);
                    }
                }
            }
        }

        let mut evidence = std::array::from_fn(|_| CombatEvidence::default());
        for death in &deaths {
            let team = side(death.victim);
            let time = death.time;
            let e = &mut evidence[death.victim];
            if closed(&kill_times[team], time - 5_000, time + 10_000).is_empty() {
                e.untraded_deaths += 1;
            }
            let before = &death_times[team];
            let earlier = before.partition_point(|&t| t < time);
            if earlier != 0 && before[earlier - 1] >= time - 8_000 {
                continue;
            }
            let (start, end) = (time - 3_000, time + 12_000);
            if closed(&participation_times[death.victim], start, end).len() >= 2 {
                e.early_trades += 1;
                if closed(&kill_times[team], start, end).len()
                    > closed(&kill_times[1 - team], start, end).len()
                {
                    e.positive_trades += 1;
                }
            }
        }

        let windows = select_windows(&deaths, &kill_times);
        let mut pushes = vec![None; windows.len()];
        for event in &timeline.buildings {
            let Some(&killer) = slots.get(&event.killer_id) else {
                continue;
            };
            let team = side(killer);
            if event.team_id != TEAMS[1 - team] {
                continue;
            }
            let time = event.timestamp_ms;
            let before = windows.partition_point(|window| window.end < time);
            if let Some((i, _)) = windows[..before]
                .iter()
                .enumerate()
                .rev()
                .take_while(|(_, window)| window.end >= time - 20_000)
                .find(|(_, window)| window.side == team)
            {
                *pushes[i].get_or_insert(0) |= player_mask(killer, &event.assists, &slots);
            }
        }

        for (window, push) in windows.into_iter().zip(pushes) {
            let start = deaths.partition_point(|death| death.time < window.start);
            let end = deaths.partition_point(|death| death.time <= window.end);
            let first = window.side * TEAM_SIZE;
            for (offset, e) in evidence[first..first + TEAM_SIZE].iter_mut().enumerate() {
                let player = first + offset;
                e.team_fights += 1;
                e.team_pushes += usize::from(push.is_some());
                let fought = deaths[start..end]
                    .iter()
                    .filter(|death| has_player(death.participants, player))
                    .take(2)
                    .count()
                    == 2;
                e.fights += usize::from(fought);
                e.pushes +=
                    usize::from(fought && push.is_some_and(|mask| has_player(mask, player)));
            }
        }

        let late_first_death = if allow_late_penalty {
            let winning_side = usize::from(!players[0].win);
            late_first_death(&deaths, timeline.end_ms, winning_side, |first, last| {
                timeline.buildings.iter().any(|event| {
                    event.timestamp_ms > first
                        && event.timestamp_ms <= last
                        && event.team_id == TEAMS[1 - winning_side]
                        && slots
                            .get(&event.killer_id)
                            .is_some_and(|&i| side(i) == winning_side)
                })
            })
        } else {
            None
        };
        Self {
            evidence,
            late_first_death,
        }
    }
}

fn side(player: usize) -> usize {
    player / TEAM_SIZE
}

fn has_player(mask: u16, player: usize) -> bool {
    mask & (1 << player) != 0
}

fn player_mask(killer: usize, assists: &[i32], slots: &BTreeMap<i32, usize>) -> u16 {
    assists
        .iter()
        .fold(1 << killer, |mask, id| mask | (1 << slots[id]))
}

fn closed(times: &[i64], start: i64, end: i64) -> Range<usize> {
    times.partition_point(|&t| t < start)..times.partition_point(|&t| t <= end)
}

fn select_windows(deaths: &[Death], kill_times: &[Vec<i64>; TEAMS.len()]) -> Vec<Window> {
    let mut candidates: Vec<_> = deaths
        .iter()
        .filter_map(|death| {
            let side = death.killer_side?;
            let end = death.time;
            let start = end - 15_000;
            let own = closed(&kill_times[side], start, end).len();
            let advantage = own.saturating_sub(closed(&kill_times[1 - side], start, end).len());
            (own >= 3 && advantage >= 2).then_some(Window {
                start,
                end,
                side,
                own,
                advantage,
            })
        })
        .collect();
    candidates
        .sort_unstable_by_key(|w| (Reverse(w.advantage), Reverse(w.own), w.end, TEAMS[w.side]));
    let mut selected: BTreeMap<i64, Window> = BTreeMap::new();
    for window in candidates {
        // 已选窗口不重叠；只需检查起点不晚于候选终点的最后一窗。
        if selected
            .range(..=window.end)
            .next_back()
            .is_some_and(|(_, w)| w.end >= window.start)
        {
            continue;
        }
        selected.insert(window.start, window);
    }
    selected.into_values().collect()
}

fn late_first_death(
    deaths: &[Death],
    end: i64,
    winner: usize,
    has_push: impl FnOnce(i64, i64) -> bool,
) -> Option<usize> {
    let split = deaths.len().checked_sub(TEAM_SIZE)?;
    let (earlier, last) = deaths.split_at(split);
    let first = &last[0];
    let fifth = last[TEAM_SIZE - 1].time;
    if first.time < end - 60_000
        || earlier
            .last()
            .is_some_and(|death| death.time >= first.time - 12_000)
        || last[1].time - first.time < 4_000
        || fifth - first.time > 15_000
    {
        return None;
    }
    let mut victims = 0;
    for death in last {
        if death.killer_side != Some(winner)
            || side(death.victim) == winner
            || has_player(victims, death.victim)
        {
            return None;
        }
        victims |= 1 << death.victim;
    }
    has_push(fifth, (fifth + 25_000).min(end)).then_some(first.victim)
}
