use std::collections::HashMap;
use zhenxin_core::{
    BuildingKind, MatchIngestPayload, MatchTimeline, MAX_TIMELINE_BUILDINGS, MAX_TIMELINE_KILLS,
};

/// 仅使用原始对局槽位与 K/D/A 核验，不依赖身份绑定、采集器声明或评分规则。
pub fn verified_timeline(game: &MatchIngestPayload) -> Option<&MatchTimeline> {
    let timeline = game.timeline.as_ref()?;
    let duration_ms = i64::from(game.game_duration) * 1000;
    if duration_ms <= 0
        || timeline.end_ms <= 0
        || timeline.end_ms.abs_diff(duration_ms) > 3000
        || timeline.kills.len() > MAX_TIMELINE_KILLS
        || timeline.buildings.len() > MAX_TIMELINE_BUILDINGS
        || !super::full_teams(game)
    {
        return None;
    }

    let mut slots = HashMap::new();
    for (index, p) in game.participants.iter().enumerate() {
        let c = &p.capture;
        if p.participant_id <= 0
            || slots.insert(p.participant_id, (index, p.team_id)).is_some()
            || ![c.kills, c.deaths, c.assists].iter().all(|q| q.available())
        {
            return None;
        }
    }

    let mut kda = [[0; 3]; 10];
    let mut deaths_at_timestamp = 0u16;
    let mut last = 0;
    for event in &timeline.kills {
        if !(last..=timeline.end_ms).contains(&event.timestamp_ms) {
            return None;
        }
        if event.timestamp_ms != last {
            deaths_at_timestamp = 0;
        }
        last = event.timestamp_ms;

        let &(victim, team) = slots.get(&event.victim_id)?;
        let bit = 1 << victim;
        if deaths_at_timestamp & bit != 0 {
            return None;
        }
        deaths_at_timestamp |= bit;
        kda[victim][1] += 1;
        let mut assists = checked_assists(&slots, event.killer_id, team, &event.assists)?;
        if event.killer_id == 0 {
            // 非玩家击杀只计阵亡，不把附带的协助槽位计入 K/D/A。
            continue;
        }
        let &(killer, killer_team) = slots.get(&event.killer_id)?;
        if killer_team == team {
            return None;
        }
        kda[killer][0] += 1;
        while assists != 0 {
            kda[assists.trailing_zeros() as usize][2] += 1;
            assists &= assists - 1;
        }
    }
    for (p, actual) in game.participants.iter().zip(kda) {
        if actual != [p.kills, p.deaths, p.assists] {
            return None;
        }
    }

    let mut last = 0;
    for event in &timeline.buildings {
        if !(last..=timeline.end_ms).contains(&event.timestamp_ms)
            || !matches!(event.team_id, 100 | 200)
        {
            return None;
        }
        last = event.timestamp_ms;
        if event.killer_id != 0 && slots.get(&event.killer_id)?.1 == event.team_id {
            return None;
        }
        // 小兵拆除可以带助攻，但评分只认有玩家击毁者的推进。
        checked_assists(&slots, event.killer_id, event.team_id, &event.assists)?;
    }
    Some(timeline)
}

fn checked_assists(
    slots: &HashMap<i32, (usize, i32)>,
    killer: i32,
    enemy_team: i32,
    assists: &[i32],
) -> Option<u16> {
    if assists.len() > 5 {
        return None;
    }
    let mut mask = 0;
    for &id in assists {
        let &(index, team) = slots.get(&id)?;
        let bit = 1 << index;
        if id == killer || team == enemy_team || mask & bit != 0 {
            return None;
        }
        mask |= bit;
    }
    Some(mask)
}

pub(super) fn normalize(game: &mut MatchIngestPayload) {
    if verified_timeline(game).is_none() {
        game.timeline = None;
    } else if let Some(timeline) = &mut game.timeline {
        canonicalize(timeline);
    }
}

fn canonicalize(timeline: &mut MatchTimeline) {
    // 先核验时序才归一化。只消除同毫秒顺序和助攻顺序的差异。
    for event in &mut timeline.kills {
        event.assists.sort_unstable();
    }
    timeline
        .kills
        .sort_unstable_by_key(|e| (e.timestamp_ms, e.victim_id));
    for event in &mut timeline.buildings {
        event.assists.sort_unstable();
    }
    timeline.buildings.sort_unstable_by(|a, b| {
        let key = |e: &zhenxin_core::BuildingKill| {
            (
                e.timestamp_ms,
                e.team_id,
                e.killer_id,
                matches!(e.kind, BuildingKind::Inhibitor),
            )
        };
        key(a).cmp(&key(b)).then_with(|| a.assists.cmp(&b.assists))
    });
}

pub(super) fn merge(
    old: &MatchIngestPayload,
    new: &MatchIngestPayload,
    merged: &mut MatchIngestPayload,
) -> Result<bool, &'static str> {
    let before = verified_timeline(old);
    let incoming = verified_timeline(new);
    if let (Some(a), Some(b)) = (before, incoming) {
        if a != b {
            let (mut a, mut b) = (a.clone(), b.clone());
            canonicalize(&mut a);
            canonicalize(&mut b);
            if a != b {
                return Err("时间线证据冲突");
            }
        }
    }
    merged.timeline = before.or(incoming).cloned();
    if let Some(timeline) = &mut merged.timeline {
        canonicalize(timeline);
        if verified_timeline(merged).is_none() {
            return Err("合并后的战报与已核验时间线不一致");
        }
    }
    Ok(before.is_none() && merged.timeline.is_some())
}
