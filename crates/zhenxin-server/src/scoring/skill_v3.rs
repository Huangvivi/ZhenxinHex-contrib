//! 第五版能力与独立连胜。调用方只对通过资格校验的完整 5v5 结算。

use super::skill::{initial, predict};
use super::Seat;
use std::collections::HashMap;
use zhenxin_core::{
    ConfidenceLevel, MatchPrediction, PlayerRating, ScoringConfig, SettlementV3, SkillEvent,
};

#[cfg(test)]
mod tests;

const TEAM_SIZE: usize = 5;
const INITIAL_MU: f64 = 25.0;
const MAX_SIGMA: f64 = INITIAL_MU / 3.0;
const MAX_BASE: f64 = 40.0;
const MAX_ADJUSTMENT: f64 = 0.30;

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

fn personal_residuals(scores: [f64; TEAM_SIZE]) -> [f64; TEAM_SIZE] {
    // 先减共同偏移，不改变公式，同时让完全同分精确归零并保留极小分差。
    let relative = scores.map(|score| score - scores[0]);
    let average = mean(&relative);
    let z = relative.map(|score| ((score - average) / 1.25).clamp(-1.0, 1.0));
    let average_z = mean(&z);
    let centered = z.map(|value| value - average_z);
    let scale = centered
        .iter()
        .fold(1.0_f64, |max, value| max.max(value.abs()));
    centered.map(|value| value / scale)
}

// 每队已按 subjectId 排序，数组下标就是余数相同时的稳定次序。
fn allocate(magnitudes: [f64; TEAM_SIZE], pool: i32) -> [i32; TEAM_SIZE] {
    let mut points = magnitudes.map(|value| value.floor() as i32);
    let remainders: [f64; TEAM_SIZE] =
        std::array::from_fn(|i| magnitudes[i] - f64::from(points[i]));
    let mut order: [usize; TEAM_SIZE] = std::array::from_fn(|i| i);
    order.sort_unstable_by(|&a, &b| {
        remainders[b]
            .total_cmp(&remainders[a])
            .then_with(|| a.cmp(&b))
    });
    let remaining = pool - points.iter().sum::<i32>();
    debug_assert!((0..=TEAM_SIZE as i32).contains(&remaining));
    for &i in order.iter().take(remaining as usize) {
        points[i] += 1;
    }
    points
}

fn record_streak(rating: &mut PlayerRating, win: bool) -> usize {
    if !win {
        rating.current_streak = 0;
        return 0;
    }
    rating.current_streak += 1;
    rating.best_streak = rating.best_streak.max(rating.current_streak);
    let bonus = match rating.current_streak {
        0..=2 => 0,
        3..=4 => 2,
        5..=6 => 4,
        _ => 6,
    };
    rating.streak_points += bonus;
    bonus
}

pub(super) fn settle(
    seats: &mut [Seat<'_>],
    ratings: &mut HashMap<String, PlayerRating>,
    config: &ScoringConfig,
) -> MatchPrediction {
    // 只排序索引，既与分组预测的求和顺序一致，也不改变调用方的座位顺序。
    debug_assert_eq!(seats.len(), 2 * TEAM_SIZE);
    let mut order: Vec<_> = (0..seats.len()).collect();
    order.sort_unstable_by(|&a, &b| {
        seats[a]
            .player
            .team_id
            .cmp(&seats[b].player.team_id)
            .then_with(|| seats[a].delta.subject_id.cmp(&seats[b].delta.subject_id))
    });
    let prior: Vec<_> = order
        .iter()
        .map(|&i| {
            ratings
                .get(&seats[i].delta.subject_id)
                .cloned()
                .unwrap_or_else(|| initial(config))
        })
        .collect();
    let (blue, red) = prior.split_at(TEAM_SIZE);
    let skill = |r: &PlayerRating| (r.mu, r.sigma);
    let (p, c) = predict(blue.iter().map(skill), red.iter().map(skill), config);
    let residual = f64::from(seats[order[0]].player.win) - p;
    let variance = |r: &PlayerRating| r.sigma.powi(2) + config.tau.powi(2);
    let average_u = prior.iter().map(variance).sum::<f64>() / prior.len() as f64;
    let base = (0.75 * config.display_scale * average_u / c * residual.abs()).min(MAX_BASE);
    let pool = (TEAM_SIZE as f64 * base).round() as i32;
    let outcome_info = p * (1.0 - p) / (c * c);

    let base_score = |i: usize| {
        seats[i]
            .delta
            .contribution
            .as_ref()?
            .v3
            .as_ref()
            .map(|v3| v3.base_score)
    };
    // 不混用两种贡献口径；任何座位缺少 V3 基础贡献时，双方一起退化。
    let scores: Option<Vec<_>> = order.iter().map(|&i| base_score(i)).collect();
    for (side, (team, frozen)) in order
        .as_chunks::<TEAM_SIZE>()
        .0
        .iter()
        .zip([blue, red])
        .enumerate()
    {
        let win = seats[team[0]].player.win;
        let sign = if win { 1 } else { -1 };
        let s = f64::from(sign);
        let a = scores.as_ref().map_or([0.0; TEAM_SIZE], |scores| {
            personal_residuals(std::array::from_fn(|i| scores[side * TEAM_SIZE + i]))
        });
        let adjustments = a.map(|value| s * MAX_ADJUSTMENT * value);
        let points = allocate(
            adjustments.map(|adjustment| base * (1.0 + adjustment)),
            pool,
        );
        let outcome_residual = if side == 0 { residual } else { -residual };

        for (i, (&seat, before)) in team.iter().zip(frozen).enumerate() {
            let delta = &mut seats[seat].delta;
            let movement = points[i] * sign;
            let mut after = before.clone();
            after.mu += f64::from(movement) / config.display_scale;
            after.sigma = (1.0 / (1.0 / variance(before) + outcome_info))
                .clamp(config.sigma_min.powi(2), MAX_SIGMA.powi(2))
                .sqrt();
            after.display_score = (f64::from(config.display_base)
                + config.display_scale * (after.mu - INITIAL_MU))
                .round() as i32;
            after.last_delta = movement;
            after.games_count += 1;
            after.wins += usize::from(win);
            after.losses += usize::from(!win);
            after.confidence = match after.games_count {
                0..=4 => ConfidenceLevel::Provisional,
                5..=9 => ConfidenceLevel::Settling,
                _ => ConfidenceLevel::Established,
            };
            after.above_expected += usize::from(a[i] > 0.0);
            let bonus = record_streak(&mut after, win);

            delta.score_before = Some(before.display_score);
            delta.score_after = Some(after.display_score);
            delta.delta = Some(movement);
            delta.event = Some(SkillEvent {
                mu_before: before.mu,
                sigma_before: before.sigma,
                mu_after: after.mu,
                sigma_after: after.sigma,
                personal_residual: a[i],
                outcome_residual,
                // 调幅作用于绝对值；解释字段记录相对有符号基准 sB 的未取整差值。
                personal_delta: s * base * adjustments[i],
                outcome_delta: s * base,
                v3: Some(SettlementV3 {
                    common_base: base,
                    team_pool: pool,
                    adjustment: adjustments[i],
                    streak: after.current_streak,
                    streak_bonus: bonus,
                }),
            });
            ratings.insert(delta.subject_id.clone(), after);
        }
    }

    let trust = |side: &[PlayerRating]| {
        side.iter().map(|r| r.history_confidence).sum::<f64>() / TEAM_SIZE as f64
    };
    MatchPrediction {
        blue_win_probability: p,
        history_confidence: trust(blue).min(trust(red)),
        balance_factor: ((0.25 - (p - 0.5).abs()) / 0.20).clamp(0.0, 1.0),
        repeat_factor: 1.0,
        outcome_weight: 1.0,
        personal_weight: 0.0,
    }
}
