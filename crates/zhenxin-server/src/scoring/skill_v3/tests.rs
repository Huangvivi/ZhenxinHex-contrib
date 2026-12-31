use super::*;
use crate::scoring::{replay, GameInput, ReplayOutput};
use zhenxin_core::{
    Contribution, ContributionQuality, ContributionV3, IngestParticipant, MatchIngestPayload,
    ParticipantRatingDelta, RatingStatus,
};

const SCORES: [f64; TEAM_SIZE] = [9.0, 7.0, 7.0, 7.0, 5.0];

fn players(blue_wins: bool) -> [IngestParticipant; 10] {
    std::array::from_fn(|i| {
        let blue = i < TEAM_SIZE;
        IngestParticipant {
            participant_id: i as i32 + 1,
            team_id: if blue { 100 } else { 200 },
            puuid: format!("fixture-account-{i}"),
            win: blue == blue_wins,
            kills: 4,
            deaths: 4,
            assists: 6,
            gold_earned: 12_000,
            total_damage_to_champions: 20_000,
            total_damage_taken: 20_000,
            ..Default::default()
        }
    })
}

fn seats<'a>(players: &'a [IngestParticipant; 10], scores: &[f64; TEAM_SIZE]) -> Vec<Seat<'a>> {
    players
        .iter()
        .enumerate()
        .map(|(i, player)| Seat {
            player,
            delta: ParticipantRatingDelta {
                participant_id: player.participant_id,
                subject_id: format!("subject-{i}"),
                contribution: Some(Contribution {
                    score: scores[i % TEAM_SIZE],
                    v3: Some(ContributionV3 {
                        base_score: scores[i % TEAM_SIZE],
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            },
        })
        .collect()
}

fn event<'a>(seat: &'a Seat<'_>) -> &'a SkillEvent {
    seat.delta.event.as_ref().unwrap()
}

fn detail<'a>(seat: &'a Seat<'_>) -> &'a SettlementV3 {
    event(seat).v3.as_ref().unwrap()
}

fn near(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-12, "{actual} != {expected}");
}

fn movements(seats: &[Seat<'_>]) -> Vec<i32> {
    seats.iter().map(|seat| seat.delta.delta.unwrap()).collect()
}

#[test]
fn symmetric_prior_has_exact_pool_movements_and_explanation() {
    let players = players(true);
    let mut seats = seats(&players, &SCORES);
    let mut ratings = HashMap::new();
    let prediction = settle(&mut seats, &mut ratings, &ScoringConfig::v3());
    let sigma: f64 = 25.0 / 3.0;
    let u = sigma.powi(2) + 0.083_f64.powi(2);
    let c2 = 10.0 * (u + (25.0_f64 / 6.0).powi(2));
    let base = 15.0 * u / c2.sqrt();
    let posterior_sigma = (1.0 / (1.0 / u + 0.25 / c2)).sqrt();

    assert_eq!(prediction.blue_win_probability, 0.5);
    assert_eq!(prediction.outcome_weight, 1.0);
    assert_eq!(prediction.personal_weight, 0.0);
    assert_eq!(
        movements(&seats),
        [46, 36, 35, 35, 25, -25, -36, -35, -35, -46]
    );
    for (i, seat) in seats.iter().enumerate() {
        let sign = if i < TEAM_SIZE { 1.0 } else { -1.0 };
        let a = [1.0, 0.0, 0.0, 0.0, -1.0][i % TEAM_SIZE];
        let movement = seat.delta.delta.unwrap();
        let e = event(seat);
        let v3 = detail(seat);
        near(v3.common_base, base);
        assert_eq!(v3.team_pool, 177);
        near(v3.adjustment, sign * 0.30 * a);
        near(e.personal_residual, a);
        near(e.personal_delta, base * 0.30 * a);
        near(e.outcome_delta, sign * base);
        near(e.outcome_residual, 0.5 * sign);
        near(e.mu_before, 25.0);
        near(e.sigma_before, sigma);
        near(e.mu_after, 25.0 + f64::from(movement) / 40.0);
        near(e.sigma_after, posterior_sigma);
        let rating = &ratings[&seat.delta.subject_id];
        assert_eq!(rating.last_delta, movement);
        assert_eq!(rating.display_score, 1500 + movement);
        assert_eq!(seat.delta.score_before, Some(1500));
        assert_eq!(seat.delta.score_after, Some(rating.display_score));
        assert_eq!(rating.games_count, 1);
        assert_eq!(rating.confidence, ConfidenceLevel::Provisional);
    }
}

#[test]
fn caps_upset_at_forty_with_maximum_fifty_two_point_movement() {
    for blue_wins in [false, true] {
        let config = ScoringConfig::v3();
        let players = players(blue_wins);
        let mut seats = seats(&players, &SCORES);
        let mut ratings: HashMap<_, _> = seats
            .iter()
            .map(|seat| {
                let mut rating = initial(&config);
                rating.mu = if seat.player.win { 5.0 } else { 45.0 };
                (seat.delta.subject_id.clone(), rating)
            })
            .collect();
        let prediction = settle(&mut seats, &mut ratings, &config);
        let base = detail(&seats[0]).common_base;
        assert_eq!(base, 40.0);
        assert_eq!(detail(&seats[0]).team_pool, 200);
        assert_eq!(prediction.blue_win_probability < 0.5, blue_wins);
        for (i, seat) in seats.iter().enumerate() {
            let expected = if seat.player.win {
                [52, 40, 40, 40, 28]
            } else {
                [-28, -40, -40, -40, -52]
            };
            assert_eq!(seat.delta.delta, Some(expected[i % TEAM_SIZE]));
        }
    }
}

#[test]
fn a_zero_pool_still_counts_a_win_and_advances_streak() {
    let config = ScoringConfig::v3();
    let players = players(true);
    let mut seats = seats(&players, &SCORES);
    let mut ratings: HashMap<_, _> = seats
        .iter()
        .map(|seat| {
            let rating = PlayerRating {
                mu: if seat.player.win { 45.0 } else { 5.0 },
                sigma: 2.0,
                current_streak: 2,
                best_streak: 2,
                ..initial(&config)
            };
            (seat.delta.subject_id.clone(), rating)
        })
        .collect();
    settle(&mut seats, &mut ratings, &config);
    assert_eq!(movements(&seats), [0; 10]);
    for seat in &seats {
        let v3 = detail(seat);
        let won = seat.player.win;
        assert_eq!(v3.team_pool, 0);
        assert!(v3.common_base > 0.0);
        assert_eq!(
            (v3.streak, v3.streak_bonus),
            if won { (3, 2) } else { (0, 0) }
        );
        let r = &ratings[&seat.delta.subject_id];
        assert_eq!(
            (r.games_count, r.wins, r.losses),
            (1, usize::from(won), usize::from(!won))
        );
    }
}

#[test]
fn frozen_uneven_priors_match_shared_prediction_and_bound_sigma() {
    let config = ScoringConfig::v3();
    let players = players(false);
    let mut seats = seats(&players, &SCORES);
    let means = [24.0, 25.0, 25.0, 25.0, 25.0, 27.0, 25.5, 27.5, 25.0, 30.0];
    let sigmas = [2.0, 2.2, 4.0, 5.0, 6.0, 7.0, 8.0, MAX_SIGMA, 6.0, 7.5];
    let mut ratings: HashMap<_, _> = seats
        .iter()
        .enumerate()
        .map(|(i, seat)| {
            let rating = PlayerRating {
                mu: means[i],
                sigma: sigmas[i],
                history_confidence: if i < TEAM_SIZE { 0.25 } else { 0.50 },
                ..initial(&config)
            };
            (seat.delta.subject_id.clone(), rating)
        })
        .collect();
    let skill = |i| (means[i], sigmas[i]);
    let (p, c) = predict((0..5).map(skill), (5..10).map(skill), &config);
    let us = sigmas.map(|sigma| sigma.powi(2) + 0.083_f64.powi(2));
    let expected_b = 30.0 * us.iter().sum::<f64>() / 10.0 / c * p;
    let prediction = settle(&mut seats, &mut ratings, &config);
    assert_eq!(prediction.blue_win_probability, p);
    assert_eq!(prediction.history_confidence, 0.25);
    for (i, e) in seats.iter().map(event).enumerate() {
        assert_eq!(e.mu_before, means[i]);
        assert_eq!(e.sigma_before, sigmas[i]);
        let variance = 1.0 / (1.0 / us[i] + p * (1.0 - p) / c.powi(2));
        near(e.sigma_after, variance.clamp(4.0, MAX_SIGMA.powi(2)).sqrt());
        near(e.v3.as_ref().unwrap().common_base, expected_b);
    }
    assert_eq!(event(&seats[0]).sigma_after, 2.0);
}

#[test]
fn exact_ties_use_subject_order_and_tiny_score_differences_survive() {
    let same = 6.6_f64;
    assert_eq!(personal_residuals([same; TEAM_SIZE]), [0.0; TEAM_SIZE]);
    let difference = f64::from_bits(same.to_bits() + 1);
    let a = personal_residuals([difference, same, same, same, same]);
    assert!(a[0] > 0.0);
    assert!(a[1..].iter().all(|&v| v < 0.0));
    near(a.iter().sum(), 0.0);

    let config = ScoringConfig::v3();
    let players = players(true);
    let mut seats = seats(&players, &[same; TEAM_SIZE]);
    // participantId 最小的座位拥有最大的 subjectId，不能在余数相等时先分到 1 分。
    seats[0].delta.subject_id = "subject-z".into();
    seats[5].delta.subject_id = "subject-zz".into();
    settle(&mut seats, &mut HashMap::new(), &config);
    assert_eq!(
        movements(&seats),
        [35, 36, 36, 35, 35, -35, -36, -36, -35, -35]
    );
    assert!(seats
        .iter()
        .all(|seat| event(seat).personal_residual == 0.0));
}

#[test]
fn saturated_z_is_recentered_and_scaled_back_to_unit_range() {
    let a = personal_residuals([10.0, 10.0, 10.0, 10.0, 1.0]);
    for value in &a[..4] {
        near(*value, 0.25);
    }
    assert_eq!(a[4], -1.0);
    near(a.iter().sum(), 0.0);
    assert_eq!(allocate([0.0; TEAM_SIZE], 0), [0; TEAM_SIZE]);
    assert_eq!(allocate([0.5; TEAM_SIZE], 3), [1, 1, 1, 0, 0]);
    assert_eq!(allocate([0.99; TEAM_SIZE], 5), [1; TEAM_SIZE]);
}

#[test]
fn finals_badges_and_streak_history_never_change_skill_but_missing_base_degrades_both_teams() {
    let config = ScoringConfig::v3();
    let players = players(true);
    let mut original = seats(&players, &SCORES);
    let mut revised = seats(&players, &SCORES);
    let mut missing = seats(&players, &SCORES);
    let mut ratings = HashMap::new();
    let mut streak_ratings = HashMap::new();
    for (i, s) in revised.iter_mut().enumerate() {
        let c = s.delta.contribution.as_mut().unwrap();
        c.score = 10.0 - c.score;
        c.badge = Some(if i % TEAM_SIZE == 4 { "MVP" } else { "SVP" }.into());
        let v3 = c.v3.as_mut().unwrap();
        v3.event_bonus = 0.3;
        v3.late_penalty = 0.35;
        streak_ratings.insert(
            s.delta.subject_id.clone(),
            PlayerRating {
                current_streak: 6,
                best_streak: 8,
                streak_points: 24,
                ..initial(&config)
            },
        );
    }
    missing[0].delta.contribution.as_mut().unwrap().v3 = None;
    let p = settle(&mut original, &mut ratings, &config);
    assert_eq!(settle(&mut revised, &mut streak_ratings, &config), p);
    assert_eq!(settle(&mut missing, &mut HashMap::new(), &config), p);
    assert_eq!(movements(&original), movements(&revised));
    assert_eq!(
        movements(&missing),
        [36, 36, 35, 35, 35, -36, -36, -35, -35, -35]
    );
    for ((orig, revised), missing) in original.iter().zip(&revised).zip(&missing) {
        let baseline = event(orig);
        let changed = event(revised);
        assert_eq!(changed.mu_after, baseline.mu_after);
        assert_eq!(changed.sigma_after, baseline.sigma_after);
        assert_eq!(changed.personal_residual, baseline.personal_residual);
        assert_eq!(
            detail(revised).streak_bonus,
            if revised.player.win { 6 } else { 0 }
        );
        assert_eq!(event(missing).sigma_after, baseline.sigma_after);
        assert_eq!(event(missing).personal_residual, 0.0);
        assert_eq!(event(missing).personal_delta, 0.0);
    }
}

#[test]
fn largest_remainders_conserve_both_pools_under_seat_permutations() {
    let config = ScoringConfig::v3();
    for n in 0..80 {
        let players = players(n % 2 == 0);
        let scores = std::array::from_fn(|i| 1.0 + ((n + i * i * 13) % 91) as f64 / 10.0);
        let mut left = seats(&players, &scores);
        let mut right = seats(&players, &scores);
        let mut left_ratings = HashMap::new();
        for (i, s) in left.iter().enumerate() {
            let rating = PlayerRating {
                mu: 25.0 + ((n + i * 13) % 51) as f64 / 2.0,
                sigma: 2.0 + ((n + i * 97) % 64) as f64 / 10.0,
                ..initial(&config)
            };
            left_ratings.insert(s.delta.subject_id.clone(), rating);
        }
        let mut right_ratings = left_ratings.clone();
        right.reverse();
        right.rotate_left(n % 10);
        let seat_order: Vec<_> = right.iter().map(|s| s.player.participant_id).collect();
        assert_eq!(
            settle(&mut left, &mut left_ratings, &config),
            settle(&mut right, &mut right_ratings, &config),
        );
        assert!(right.iter().map(|s| s.player.participant_id).eq(seat_order));
        right.sort_by_key(|s| s.player.participant_id);
        assert_eq!(left_ratings, right_ratings);
        assert!(left.iter().zip(&right).all(|(a, b)| a.delta == b.delta));
        let pool = detail(&left[0]).team_pool;
        for team in left.as_chunks::<TEAM_SIZE>().0 {
            let sign = if team[0].player.win { 1 } else { -1 };
            assert_eq!(movements(team).iter().sum::<i32>(), sign * pool);
            near(team.iter().map(|s| event(s).personal_residual).sum(), 0.0);
            for seat in team {
                let delta = seat.delta.delta.unwrap() * sign;
                let v3 = detail(seat);
                let ideal = v3.common_base * (1.0 + v3.adjustment);
                assert_eq!(v3.team_pool, pool);
                assert!((0..=52).contains(&delta));
                assert!(delta == ideal.floor() as i32 || delta == ideal.ceil() as i32);
                assert!(v3.adjustment.abs() <= 0.30);
            }
        }
    }
}

fn game(id: i64, blue_wins: bool) -> GameInput {
    GameInput {
        game: MatchIngestPayload {
            game_id: id,
            platform_id: "TEST".into(),
            game_creation_ms: id * 86_400_000,
            game_duration: 420,
            game_mode: "KIWI".into(),
            game_type: "CUSTOM_GAME".into(),
            queue_id: 3270,
            map_id: 12,
            participants: players(blue_wins).into(),
            ..Default::default()
        },
        registered: false,
        manual: None,
        overrides: HashMap::new(),
    }
}

fn assert_same_replay(a: &ReplayOutput, b: &ReplayOutput) {
    assert_eq!(a.ratings, b.ratings);
    assert_eq!(a.games.len(), b.games.len());
    for (a, b) in a.games.iter().zip(&b.games) {
        assert_eq!((&a.platform_id, a.game_id), (&b.platform_id, b.game_id));
        assert_eq!(a.decision, b.decision);
        assert_eq!(a.deltas, b.deltas);
    }
}

#[test]
fn replay_preserves_subject_streaks_across_days_switches_absences_and_nonrated_games() {
    let config = ScoringConfig::v3();
    let mut accounts: HashMap<_, _> = [1, 2, 3, 5, 6, 7]
        .into_iter()
        .map(|i| (format!("fixture-account-{i}"), format!("roster-{i}")))
        .collect();
    let roster: Vec<_> = accounts.values().cloned().collect();
    accounts.insert("fixture-account-alias".into(), "roster-1".into());
    let guest = "guest:fixture-account-0";
    let mut games: Vec<_> = (1..=10).map(|i| game(i, true)).collect();
    games[5].game.participants[1].puuid = "fixture-account-alias".into();
    let mut archived = game(20, false);
    archived.game.game_creation_ms = games[2].game.game_creation_ms;
    archived.manual = Some(false);
    let mut review = game(21, false);
    review.game.game_creation_ms = archived.game.game_creation_ms;
    review.game.participants[1].puuid = "fixture-review-unknown".into();
    let mut absent = game(22, true);
    absent.game.game_creation_ms = archived.game.game_creation_ms;
    absent.game.participants[0].puuid = "fixture-substitute".into();
    let mut outcome_only = game(30, true);
    outcome_only.game.game_creation_ms = games[9].game.game_creation_ms;
    outcome_only.game.participants[0].gold_earned = -1;
    // 用另一赛区的同时间、同 gameId 对局验证末级排序；它是非计分局。
    let mut platform_tie = outcome_only.clone();
    platform_tie.game.platform_id = "AAA".into();
    platform_tie.manual = Some(false);
    games.extend([outcome_only, archived, absent, platform_tie, review]);
    let wins = replay(&games, &accounts, &roster, &config);
    games.reverse();
    for input in &mut games {
        input.game.participants.reverse();
    }
    assert_same_replay(&wins, &replay(&games, &accounts, &roster, &config));
    for (id, status) in [
        (20, RatingStatus::Archived),
        (21, RatingStatus::Review),
        (22, RatingStatus::Rated),
    ] {
        let result = wins.games.iter().find(|g| g.game_id == id).unwrap();
        assert_eq!(result.decision.status, status);
        if id == 22 {
            assert!(result.deltas.iter().all(|d| d.subject_id != guest));
        }
    }

    let mut bonuses = Vec::new();
    for result in &wins.games {
        if result.decision.status != RatingStatus::Rated {
            assert!(result.deltas.iter().all(|d| d.event.is_none()));
        } else if let Some(delta) = result.deltas.iter().find(|d| d.subject_id == guest) {
            let v3 = delta.event.as_ref().unwrap().v3.as_ref().unwrap();
            assert_eq!(v3.streak, bonuses.len() + 1);
            bonuses.push(v3.streak_bonus);
        }
    }
    assert_eq!(bonuses, [0, 0, 2, 2, 4, 4, 6, 6, 6, 6, 6]);
    assert_eq!(bonuses[..7].iter().sum::<usize>(), 18);
    assert_eq!(bonuses[..10].iter().sum::<usize>(), 36);
    let result = wins.games.last().unwrap();
    assert_eq!((&*result.platform_id, result.game_id), ("TEST", 30));
    assert_eq!(
        result.decision.contribution_quality,
        ContributionQuality::OutcomeOnly
    );
    assert!(result.deltas.iter().all(|d| d.contribution.is_none()));
    assert_eq!(wins.ratings[guest].streak_points, 42);
    assert_eq!(wins.ratings[guest].rank, None);
    assert_eq!(wins.ratings["roster-1"].current_streak, 12);
    assert!(wins.ratings["roster-1"].rank.is_some());
    assert_eq!(wins.ratings[guest].confidence, ConfidenceLevel::Established);

    games.extend([game(31, false), game(32, true)]);
    let restarted = replay(&games, &accounts, &roster, &config);
    let rating = &restarted.ratings[guest];
    assert_eq!(
        (
            rating.current_streak,
            rating.best_streak,
            rating.streak_points
        ),
        (1, 11, 42)
    );
    assert_eq!(
        (rating.games_count, rating.wins, rating.losses),
        (13, 12, 1)
    );
    for (result, streak) in restarted.games.iter().rev().zip([1, 0]) {
        let delta = result
            .deltas
            .iter()
            .find(|d| d.subject_id == guest)
            .unwrap();
        let detail = delta.event.as_ref().unwrap().v3.as_ref().unwrap();
        assert_eq!((detail.streak, detail.streak_bonus), (streak, 0));
    }
}
