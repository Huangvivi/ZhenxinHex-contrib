//! V3 贡献只读取本局已批准的战报；基础分与事件后的展示分分别保存。

mod events;

use super::Seat;
use events::Combat;
use zhenxin_core::{
    CombatEvidence, Contribution, ContributionQuality, ContributionV3, IngestParticipant,
    MatchDecision, MatchIngestPayload, RatingStatus,
};

const TEAMS: [i32; 2] = [100, 200];
const TEAM_SIZE: usize = 5;
const PLAYER_COUNT: usize = TEAMS.len() * TEAM_SIZE;
const EQUAL_SHARE: f64 = 0.20;

pub(super) fn score(game: &MatchIngestPayload, seats: &mut [Seat<'_>], decision: &MatchDecision) {
    let turrets = match decision.contribution_quality {
        ContributionQuality::Full => true,
        ContributionQuality::WithoutTurrets => false,
        _ => return,
    };
    if decision.status != RatingStatus::Rated || seats.len() != PLAYER_COUNT {
        return;
    }

    // 保持原席位顺序；以原始槽位固定两队的浮点求和顺序和事件索引。
    let mut order: [usize; PLAYER_COUNT] = std::array::from_fn(|i| i);
    order.sort_unstable_by_key(|&i| (seats[i].player.team_id, seats[i].player.participant_id));
    let players: [&IngestParticipant; PLAYER_COUNT] =
        std::array::from_fn(|i| seats[order[i]].player);
    if players
        .iter()
        .enumerate()
        .any(|(i, p)| p.team_id != TEAMS[i / TEAM_SIZE])
    {
        return;
    }

    let control = players
        .iter()
        .all(|p| p.capture.time_ccing_others.is_some_and(|value| value >= 0));
    let combat = crate::capture::verified_timeline(game).map(|timeline| {
        Combat::compute(
            timeline,
            &players,
            game.game_ended_in_surrender == Some(false),
        )
    });
    for (side, team) in players.as_chunks::<TEAM_SIZE>().0.iter().enumerate() {
        let totals = TeamTotals::new(team, turrets, control);
        let average_kp = team.iter().map(|p| totals.kp(p)).sum::<f64>() / TEAM_SIZE as f64;
        let mut contributions: [(Contribution, ContributionV3); TEAM_SIZE] =
            std::array::from_fn(|i| {
                let index = side * TEAM_SIZE + i;
                let evidence = combat.as_ref().map(|c| &c.evidence[index]);
                let (contribution, mut detail) =
                    player_score(team[i], &totals, average_kp, evidence);
                if let Some(evidence) = evidence {
                    detail.event_bonus = event_bonus(evidence);
                    if combat.as_ref().and_then(|c| c.late_first_death) == Some(index) {
                        // 末段首死后无交换团灭；仅标记事件，不判定过错。
                        detail.late_penalty = 0.35;
                    }
                }
                (contribution, detail)
            });
        let average = contributions.iter().map(|(c, _)| c.raw).sum::<f64>() / TEAM_SIZE as f64;
        let mut best = f64::NEG_INFINITY;
        for (c, detail) in &mut contributions {
            detail.base_score = (6.5 + c.raw - average).clamp(1.0, 10.0);
            c.score =
                (detail.base_score + detail.event_bonus - detail.late_penalty).clamp(1.0, 10.0);
            best = best.max(c.score);
        }
        for (i, (mut c, detail)) in contributions.into_iter().enumerate() {
            if c.score == best {
                c.badge = Some(if team[i].win { "MVP" } else { "SVP" }.into());
            }
            c.v3 = Some(detail);
            seats[order[side * TEAM_SIZE + i]].delta.contribution = Some(c);
        }
    }
}

struct TeamTotals {
    kills: f64,
    deaths: f64,
    damage: f64,
    taken: f64,
    gold: f64,
    turrets: f64,
    control: Option<f64>,
}

impl TeamTotals {
    fn new(team: &[&IngestParticipant], turrets: bool, control: bool) -> Self {
        let sum = |field: fn(&IngestParticipant) -> i32| {
            team.iter().map(|p| f64::from(field(p))).sum::<f64>()
        };
        Self {
            kills: sum(|p| p.kills),
            deaths: sum(|p| p.deaths),
            damage: sum(|p| p.total_damage_to_champions),
            taken: sum(|p| p.total_damage_taken),
            gold: sum(|p| p.gold_earned),
            turrets: if turrets {
                sum(|p| p.damage_to_turrets)
            } else {
                0.0
            },
            control: control.then(|| sum(|p| p.capture.time_ccing_others.unwrap_or_default())),
        }
    }

    fn kp(&self, p: &IngestParticipant) -> f64 {
        if self.kills == 0.0 {
            0.0
        } else {
            pos((f64::from(p.kills) + f64::from(p.assists)) / self.kills)
        }
    }
}

fn pos(x: f64) -> f64 {
    x.clamp(0.0, 1.0)
}

fn sat(x: f64) -> f64 {
    x.clamp(-1.0, 1.0)
}

fn q(total: f64, half: f64) -> f64 {
    total / (total + half)
}

fn share(value: i32, total: f64) -> f64 {
    if total == 0.0 {
        EQUAL_SHARE
    } else {
        f64::from(value) / total
    }
}

fn player_score(
    p: &IngestParticipant,
    totals: &TeamTotals,
    average_kp: f64,
    evidence: Option<&CombatEvidence>,
) -> (Contribution, ContributionV3) {
    let kp = totals.kp(p);
    let kill_weight = q(totals.kills, 10.0);
    let death_share = share(p.deaths, totals.deaths);
    let taken_share = share(p.total_damage_taken, totals.taken);
    let adjusted_damage = share(p.total_damage_to_champions, totals.damage)
        - 0.5 * (share(p.gold_earned, totals.gold) - EQUAL_SHARE);
    let activity_share = adjusted_damage.max(taken_share);
    let activity = pos((activity_share - 0.10) / 0.10);
    let kp_relief = pos((kp - 0.60) / 0.15);
    let cc_share = totals
        .control
        .map(|total| share(p.capture.time_ccing_others.unwrap_or_default(), total));

    let participation_raw = kill_weight * sat((kp - average_kp) / 0.20);
    let participation = 0.40 * (participation_raw.min(0.0) + activity * participation_raw.max(0.0));
    let turrets = 0.30
        * q(totals.turrets, 2000.0)
        * pos((share(p.damage_to_turrets, totals.turrets) - EQUAL_SHARE) / 0.30);
    let survival = 0.25 * q(totals.deaths, 10.0) * sat((EQUAL_SHARE - death_share) / 0.12).min(0.0);

    let deaths = f64::from(p.deaths);
    let (risk, effective_death_share) = evidence.map_or((0.0, death_share), |e| {
        (
            pos((e.untraded_deaths as f64 - 2.0) / 5.0_f64.max(0.5 * deaths)),
            (death_share - e.positive_trades as f64 / totals.deaths.max(1.0)).max(0.0),
        )
    });
    let output = 1.35 * q(totals.damage, 40000.0) * sat((adjusted_damage - EQUAL_SHARE) / 0.15);
    let frontline_raw = 1.25 * q(totals.taken, 40000.0) * sat((taken_share - EQUAL_SHARE) / 0.15);
    let frontline = if frontline_raw <= 0.0 {
        frontline_raw
    } else {
        frontline_raw
            * (1.0 - risk * (1.0 - 0.30 * kp_relief))
            * pos((0.40 - effective_death_share) / 0.12)
    };
    let main = output.max(frontline);
    let control = totals.control.zip(cc_share).map_or(0.0, |(total, share)| {
        0.25 * q(total, 30.0) * pos((share - EQUAL_SHARE) / 0.20) * activity
    });
    let low_activity =
        -1.40 * kill_weight * pos((0.45 - kp) / 0.20) * pos((EQUAL_SHARE - activity_share) / 0.08);

    let mut detail = ContributionV3 {
        control,
        low_activity,
        ..Default::default()
    };
    if let Some(e) = evidence {
        let untraded = e.untraded_deaths as f64;
        detail.exchange_relief =
            -(participation + survival).min(0.0) * pos(e.early_trades as f64 / 2.0);
        detail.no_trade_penalty = -0.50
            * risk
            * pos((untraded - 4.0) / 4.0)
            * (1.0 - 0.60 * kp_relief)
            * pos((taken_share - EQUAL_SHARE) / 0.15).max(pos((death_share - EQUAL_SHARE) / 0.10));
        if let Some(share) = cc_share {
            detail.engage = pos(e.positive_trades as f64 / 4.0)
                * pos((taken_share - 0.10) / 0.07)
                * pos((share - 0.15) / 0.20);
        }
        let sustained = pos((kp - 0.75) / 0.15)
            * pos((taken_share - 0.10) / 0.05)
            * pos((0.50 - untraded / deaths.max(1.0)) / 0.30);
        detail.support = (0.75 * sustained - main.max(0.0)).clamp(0.0, 0.60);
        detail.evidence = Some(e.clone());
    }
    let raw = participation
        + main
        + detail.control
        + turrets
        + survival
        + detail.low_activity
        + detail.exchange_relief
        + detail.no_trade_penalty
        + detail.engage.max(detail.support);

    (
        Contribution {
            raw,
            participation,
            output,
            frontline,
            turrets,
            survival,
            ..Default::default()
        },
        detail,
    )
}

fn event_bonus(e: &CombatEvidence) -> f64 {
    0.20 * e.fights as f64 / e.team_fights.max(2) as f64
        + 0.10 * e.pushes as f64 / e.team_pushes.max(2) as f64
}

#[cfg(test)]
mod tests;
