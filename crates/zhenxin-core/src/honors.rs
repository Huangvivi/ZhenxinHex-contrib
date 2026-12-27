use crate::{FieldQuality, IngestParticipant};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HonorKind {
    Gold,
    Farm,
    Kills,
    Assists,
    DamageTaken,
    Control,
    Healing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchHonor {
    pub kind: HonorKind,
    pub value: i64,
    pub tied: bool,
}

const HONOR_KINDS: [HonorKind; 7] = [
    HonorKind::Gold,
    HonorKind::Farm,
    HonorKind::Kills,
    HonorKind::Assists,
    HonorKind::DamageTaken,
    HonorKind::Control,
    HonorKind::Healing,
];

/// 从完整 5v5 战报评出全场第一，按参赛槽位返回，单个玩家的荣誉按类别排列。
/// 每个项目都需要十人的可用数据。最高值为正时，所有并列者均获该荣誉。
pub fn match_honors(participants: &[IngestParticipant]) -> HashMap<i32, Vec<MatchHonor>> {
    let mut honors = HashMap::new();
    let mut slots = HashSet::with_capacity(10);
    if participants.len() != 10
        || participants.iter().filter(|p| p.team_id == 100).count() != 5
        || participants.iter().filter(|p| p.team_id == 200).count() != 5
        || !participants
            .iter()
            .all(|p| p.participant_id > 0 && slots.insert(p.participant_id))
    {
        return honors;
    }

    for kind in HONOR_KINDS {
        let mut values = [0; 10];
        let complete = participants
            .iter()
            .zip(&mut values)
            .all(|(participant, value)| {
                honor_value(participant, kind).is_some_and(|stat| {
                    *value = stat;
                    true
                })
            });
        if !complete {
            continue;
        }
        let best = values.iter().copied().max().unwrap_or(0);
        if best == 0 {
            continue;
        }
        let tied = values.iter().filter(|&&value| value == best).count() > 1;
        for (participant, value) in participants.iter().zip(values) {
            if value == best {
                honors
                    .entry(participant.participant_id)
                    .or_insert_with(Vec::new)
                    .push(MatchHonor { kind, value, tied });
            }
        }
    }
    honors
}

fn honor_value(p: &IngestParticipant, kind: HonorKind) -> Option<i64> {
    let c = &p.capture;
    let (quality, value) = match kind {
        HonorKind::Gold => (c.gold_earned, p.gold_earned),
        HonorKind::Farm => {
            return Some(
                nonnegative(c.total_minions_killed, p.total_minions_killed)?
                    + nonnegative(c.neutral_minions_killed, p.neutral_minions_killed)?,
            );
        }
        HonorKind::Kills => (c.kills, p.kills),
        HonorKind::Assists => (c.assists, p.assists),
        HonorKind::DamageTaken => (c.total_damage_taken, p.total_damage_taken),
        HonorKind::Control => return c.time_ccing_others.filter(|&v| v >= 0).map(i64::from),
        HonorKind::Healing => (c.total_heal, p.total_heal),
    };
    nonnegative(quality, value)
}

fn nonnegative(quality: FieldQuality, value: i32) -> Option<i64> {
    (quality.available() && value >= 0).then_some(i64::from(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game() -> Vec<IngestParticipant> {
        (1..=10)
            .map(|slot| IngestParticipant {
                participant_id: slot * 10,
                team_id: if slot <= 5 { 100 } else { 200 },
                ..Default::default()
            })
            .collect()
    }

    #[test]
    fn compares_all_slots_and_keeps_ties_in_category_order() {
        let mut game = game();
        for participant in &mut game {
            participant.capture.time_ccing_others = Some(0);
        }
        game[0].gold_earned = 10;
        game[0].total_minions_killed = i32::MAX;
        game[0].neutral_minions_killed = i32::MAX;
        game[0].kills = 4;
        game[0].assists = 3;
        game[0].total_damage_taken = 12;
        game[0].capture.time_ccing_others = Some(31);
        game[0].total_heal = 7;
        game[9].gold_earned = 10;
        game[9].kills = 5;
        game[9].capture.total_time_crowd_control_dealt = Some(300);
        game[9].capture.total_heals_on_teammates = Some(500);
        game.reverse();

        let honors = match_honors(&game);
        assert_eq!(honors.len(), 2);
        let details = |id| {
            honors
                .get(&id)
                .unwrap()
                .iter()
                .map(|h| (h.kind, h.value, h.tied))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            details(10),
            [
                (HonorKind::Gold, 10, true),
                (HonorKind::Farm, i64::from(i32::MAX) * 2, false),
                (HonorKind::Assists, 3, false),
                (HonorKind::DamageTaken, 12, false),
                (HonorKind::Control, 31, false),
                (HonorKind::Healing, 7, false),
            ]
        );
        assert_eq!(
            details(100),
            [(HonorKind::Gold, 10, true), (HonorKind::Kills, 5, false)]
        );
    }

    #[test]
    fn invalid_statistics_skip_only_the_affected_category() {
        let mut game = game();
        game[0].gold_earned = 100;
        game[0].kills = 10;
        game[0].total_minions_killed = 20;
        game[0].assists = 4;
        game[0].capture.time_ccing_others = Some(30);
        game[0].total_heal = 40;
        game[1].capture.gold_earned = FieldQuality::Missing;
        game[2].kills = -1;
        game[3].capture.neutral_minions_killed = FieldQuality::Conflict;
        game[4].capture.total_heal = FieldQuality::Conflict;
        assert_eq!(
            match_honors(&game),
            HashMap::from([(
                10,
                vec![MatchHonor {
                    kind: HonorKind::Assists,
                    value: 4,
                    tied: false
                }]
            )])
        );
        game[0].assists = 0;
        assert!(match_honors(&game).is_empty());
    }

    #[test]
    fn rejects_incomplete_teams_and_invalid_slots_even_with_positive_stats() {
        let mut valid = game();
        valid[0].gold_earned = 100;
        assert!(match_honors(&valid[..9]).is_empty());
        let mut invalid = valid.clone();
        invalid[9].team_id = 100;
        assert!(match_honors(&invalid).is_empty());
        invalid[9].team_id = 300;
        assert!(match_honors(&invalid).is_empty());
        for slot in [0, -1, valid[0].participant_id] {
            let mut invalid = valid.clone();
            invalid[9].participant_id = slot;
            assert!(match_honors(&invalid).is_empty());
        }
        valid.push(IngestParticipant {
            participant_id: 110,
            team_id: 200,
            ..Default::default()
        });
        assert!(match_honors(&valid).is_empty());
    }
}
