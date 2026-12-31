use super::*;
use zhenxin_core::{
    BuildingKill, BuildingKind, ChampionKill, MatchTimeline, ParticipantRatingDelta,
};

fn near(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-12, "{actual} != {expected}");
}

// 原始槽位故意不是连续整数；事件与计分不依赖列表位置或身份映射。
fn slot(player: i32) -> i32 {
    player * 3 + 10
}

fn game() -> MatchIngestPayload {
    MatchIngestPayload {
        game_duration: 420,
        game_ended_in_surrender: Some(false),
        participants: (1..=10)
            .map(|i| {
                let mut p = IngestParticipant {
                    participant_id: slot(i),
                    team_id: if i <= 5 { 100 } else { 200 },
                    win: i <= 5,
                    gold_earned: 16_000,
                    total_damage_to_champions: 40_000,
                    total_damage_taken: 40_000,
                    ..Default::default()
                };
                p.capture.time_ccing_others = Some(0);
                p
            })
            .collect(),
        ..Default::default()
    }
}

fn kill(timestamp_ms: i64, killer: i32, victim: i32, assists: &[i32]) -> ChampionKill {
    ChampionKill {
        timestamp_ms,
        killer_id: if killer == 0 { 0 } else { slot(killer) },
        victim_id: slot(victim),
        assists: assists.iter().copied().map(slot).collect(),
    }
}

fn build(timestamp_ms: i64, killer: i32, team_id: i32, assists: &[i32]) -> BuildingKill {
    BuildingKill {
        timestamp_ms,
        killer_id: if killer == 0 { 0 } else { slot(killer) },
        assists: assists.iter().copied().map(slot).collect(),
        team_id,
        kind: BuildingKind::Tower,
    }
}

fn with_timeline(kills: Vec<ChampionKill>, buildings: Vec<BuildingKill>) -> MatchIngestPayload {
    let mut g = game();
    for p in &mut g.participants {
        for event in &kills {
            p.kills += i32::from(event.killer_id == p.participant_id);
            p.deaths += i32::from(event.victim_id == p.participant_id);
            p.assists += i32::from(event.assists.contains(&p.participant_id));
        }
    }
    g.timeline = Some(MatchTimeline {
        end_ms: 420_000,
        kills,
        buildings,
    });
    assert!(crate::capture::verified_timeline(&g).is_some());
    g
}

fn run(
    game: &MatchIngestPayload,
    status: RatingStatus,
    quality: ContributionQuality,
) -> Vec<Option<Contribution>> {
    let mut seats: Vec<_> = game
        .participants
        .iter()
        .map(|player| Seat {
            player,
            delta: ParticipantRatingDelta::default(),
        })
        .collect();
    score(
        game,
        &mut seats,
        &MatchDecision {
            status,
            contribution_quality: quality,
            ..Default::default()
        },
    );
    assert!(seats
        .iter()
        .zip(&game.participants)
        .all(|(s, p)| std::ptr::eq(s.player, p)));
    seats.sort_unstable_by_key(|s| s.player.participant_id);
    seats.into_iter().map(|s| s.delta.contribution).collect()
}

fn scored(game: &MatchIngestPayload, quality: ContributionQuality) -> Vec<Contribution> {
    run(game, RatingStatus::Rated, quality)
        .into_iter()
        .map(Option::unwrap)
        .collect()
}

fn detail(c: &Contribution) -> &ContributionV3 {
    c.v3.as_ref().unwrap()
}

fn numerical_fixture() -> MatchIngestPayload {
    let mut g = game();
    let values = [
        [18, 8, 17, 24, 35, 12, 30, 20],
        [5, 11, 36, 19, 14, 36, 5, 40],
        [2, 7, 41, 17, 10, 12, 5, 30],
        [20, 8, 6, 22, 30, 10, 60, 10],
        [5, 16, 11, 18, 11, 30, 0, 0],
    ];
    for (i, p) in g.participants.iter_mut().enumerate() {
        let [k, d, a, gold, damage, taken, turrets, control] = values[i % 5];
        p.kills = k;
        p.deaths = d;
        p.assists = a;
        p.gold_earned = gold * 800;
        p.total_damage_to_champions = damage * 2_000;
        p.total_damage_taken = taken * 2_000;
        p.damage_to_turrets = turrets * 100;
        p.capture.time_ccing_others = Some(control);
    }
    g
}

#[test]
fn numerical_contributions_are_centered_once_and_ignore_seat_permutation() {
    let mut g = numerical_fixture();
    let result = scored(&g, ContributionQuality::Full);
    let bases = [
        7.088821937321937,
        7.4297407407407405,
        5.467497150997151,
        6.655488603988604,
        5.858451566951567,
    ];
    for (i, c) in result.iter().enumerate() {
        near(detail(c).base_score, bases[i % 5]);
        near(c.score, bases[i % 5]);
        assert_eq!(detail(c).evidence, None);
        assert_eq!(
            c.badge.as_deref(),
            match i {
                1 => Some("MVP"),
                6 => Some("SVP"),
                _ => None,
            }
        );
    }
    let frontliner = &result[1];
    near(frontliner.raw, 1.4925854700854702);
    near(frontliner.participation, 0.2933333333333334);
    near(frontliner.output, -0.4125);
    near(frontliner.frontline, 1.0416666666666667);
    near(frontliner.survival, -0.03472222222222221);
    near(detail(frontliner).control, 0.19230769230769232);
    near(result[3].turrets, 0.25);
    g.participants.rotate_left(3);
    g.participants.reverse();
    assert_eq!(result, scored(&g, ContributionQuality::Full));
}

#[test]
fn guards_require_rated_usable_five_on_each_side() {
    let mut g = game();
    for (status, quality) in [
        (RatingStatus::Archived, ContributionQuality::Full),
        (RatingStatus::Review, ContributionQuality::Full),
        (RatingStatus::Rated, ContributionQuality::Unavailable),
        (RatingStatus::Rated, ContributionQuality::OutcomeOnly),
    ] {
        assert!(run(&g, status, quality).iter().all(Option::is_none));
    }
    g.participants[4].team_id = 200;
    assert!(run(&g, RatingStatus::Rated, ContributionQuality::Full)
        .iter()
        .all(Option::is_none));
    g.participants.remove(4);
    g.participants.pop();
    assert!(run(&g, RatingStatus::Rated, ContributionQuality::Full)
        .iter()
        .all(Option::is_none));
}

#[test]
fn zero_totals_and_exact_ties_are_valid_but_tiny_differences_are_not_ties() {
    let mut g = game();
    for p in &mut g.participants {
        p.gold_earned = 0;
        p.total_damage_to_champions = 0;
        p.total_damage_taken = 0;
    }
    for (i, c) in scored(&g, ContributionQuality::Full).iter().enumerate() {
        assert_eq!(c.score, 6.5);
        assert_eq!(c.raw, 0.0);
        assert_eq!(c.badge.as_deref(), Some(if i < 5 { "MVP" } else { "SVP" }));
    }

    for p in &mut g.participants {
        p.total_damage_to_champions = 100_000_000;
    }
    g.participants[0].total_damage_to_champions += 1;
    let result = scored(&g, ContributionQuality::Full);
    assert!((0.0..1e-6).contains(&(result[0].score - result[1].score)));
    assert!(result[0].score > result[1].score);
    assert_eq!(result[0].badge.as_deref(), Some("MVP"));
    assert!(result[1..5].iter().all(|c| c.badge.is_none()));
}

#[test]
fn risk_exchange_engage_and_support_match_the_raw_formula() {
    let p = IngestParticipant {
        kills: 18,
        assists: 26,
        deaths: 12,
        gold_earned: 24_000,
        total_damage_to_champions: 10_000,
        total_damage_taken: 30_000,
        capture: zhenxin_core::CaptureInfo {
            time_ccing_others: Some(35),
            ..Default::default()
        },
        ..Default::default()
    };
    let totals = TeamTotals {
        kills: 50.0,
        deaths: 40.0,
        damage: 100_000.0,
        taken: 100_000.0,
        gold: 100_000.0,
        turrets: 0.0,
        control: Some(100.0),
    };
    let e = CombatEvidence {
        untraded_deaths: 6,
        early_trades: 2,
        positive_trades: 2,
        ..Default::default()
    };
    let (c, d) = player_score(&p, &totals, 1.0, Some(&e));
    near(c.participation, -0.2);
    near(c.survival, -1.0 / 6.0);
    near(c.output, -0.7714285714285715);
    near(c.frontline, 0.31746031746031744);
    near(d.exchange_relief, 0.2 + 1.0 / 6.0);
    near(d.no_trade_penalty, -1.0 / 15.0);
    near(d.engage, 0.5);
    near(d.support, 0.0);
    near(
        c.raw,
        c.frontline + d.control + d.no_trade_penalty + d.engage,
    );

    let mut p = p;
    p.total_damage_taken = 15_000;
    p.assists = 27;
    let e = CombatEvidence {
        untraded_deaths: 0,
        ..e
    };
    let (c, d) = player_score(&p, &totals, 1.0, Some(&e));
    near(d.support, 0.60);
    near(d.engage, 5.0 / 14.0);
    near(c.raw, c.frontline + d.control + d.support);

    p.total_damage_taken = 10_000;
    p.assists = 0;
    p.kills = 10;
    let (c, d) = player_score(&p, &totals, 0.6, None);
    near(d.low_activity, -7.0 / 6.0);
    near(c.participation, -1.0 / 3.0);
    near(d.support, 0.0);
    near(d.engage, 0.0);
    assert_eq!(d.evidence, None);
}

#[test]
fn independent_teamwide_downgrades_keep_other_evidence() {
    let mut g = numerical_fixture();
    g.participants[0].capture.time_ccing_others = None;
    g.participants[0].capture.total_time_crowd_control_dealt = Some(90_000);
    let no_control = scored(&g, ContributionQuality::Full);
    assert!(no_control
        .iter()
        .all(|c| detail(c).control == 0.0 && detail(c).engage == 0.0));
    assert!(no_control[3].turrets > 0.0 && no_control[8].turrets > 0.0);

    let mut g = with_timeline(
        vec![
            kill(10_000, 1, 6, &[2]),
            kill(20_000, 1, 7, &[2]),
            kill(25_000, 1, 8, &[2]),
        ],
        vec![build(45_000, 1, 200, &[])],
    );
    g.participants[0].damage_to_turrets = 2_000;
    g.participants[5].damage_to_turrets = 2_000;
    g.participants[0].capture.time_ccing_others = Some(90);
    g.participants[8].capture.time_ccing_others = Some(90);
    let result = scored(&g, ContributionQuality::WithoutTurrets);
    assert!(result.iter().all(|c| c.turrets == 0.0));
    assert!(detail(&result[0]).control > 0.0 && detail(&result[8]).control > 0.0);
    near(detail(&result[0]).event_bonus, 0.15);
    near(detail(&result[1]).event_bonus, 0.10);
    g.participants[9].capture.time_ccing_others = None;
    let no_control = scored(&g, ContributionQuality::WithoutTurrets);
    assert!(no_control.iter().all(|c| detail(c).control == 0.0));
    near(detail(&no_control[0]).event_bonus, 0.15);
    near(detail(&no_control[0]).support, 0.60);

    g.timeline.as_mut().unwrap().kills[0].victim_id = slot(1);
    let invalid = scored(&g, ContributionQuality::WithoutTurrets);
    g.timeline = None;
    assert_eq!(invalid, scored(&g, ContributionQuality::WithoutTurrets));
    assert!(invalid.iter().all(|c| {
        let d = detail(c);
        d.evidence.is_none()
            && [
                d.exchange_relief,
                d.no_trade_penalty,
                d.engage,
                d.support,
                d.event_bonus,
                d.late_penalty,
            ] == [0.0; 6]
    }));
}

#[test]
fn exchange_windows_observe_each_endpoint_and_exclude_nonplayer_kills() {
    let exchange = |kills: Vec<_>| {
        let c = scored(&with_timeline(kills, vec![]), ContributionQuality::Full);
        detail(&c[5]).evidence.clone().unwrap()
    };
    for (time, untraded) in [(94_999, 1), (95_000, 0), (110_000, 0), (110_001, 1)] {
        let mut kills = vec![kill(100_000, 0, 6, &[]), kill(time, 6, 1, &[])];
        kills.sort_by_key(|e| e.timestamp_ms);
        assert_eq!(exchange(kills).untraded_deaths, untraded);
    }
    let mut kills = vec![
        kill(97_000, 7, 1, &[6]),
        kill(100_000, 1, 6, &[]),
        kill(112_000, 6, 2, &[]),
    ];
    let e = exchange(kills.clone());
    assert_eq!((e.early_trades, e.positive_trades), (1, 1));
    kills.insert(2, kill(100_000, 2, 8, &[]));
    let e = exchange(kills.clone());
    // 同毫秒友方阵亡不挡早期交换，但使净优势归零。
    assert_eq!((e.early_trades, e.positive_trades), (1, 0));
    kills.reverse();
    kills.sort_by_key(|e| e.timestamp_ms);
    assert_eq!(e, exchange(kills));
    for (time, early) in [(91_999, 1), (92_000, 0)] {
        let mut kills = vec![
            kill(time, 0, 7, &[]),
            kill(97_000, 7, 1, &[6]),
            kill(100_000, 1, 6, &[]),
            kill(112_000, 6, 2, &[]),
        ];
        assert_eq!(exchange(kills.clone()).early_trades, early);
        kills[1].timestamp_ms -= 1;
        assert_eq!(exchange(kills).early_trades, 0);
    }
    let e = exchange(vec![
        kill(97_000, 6, 1, &[]),
        kill(100_000, 1, 6, &[]),
        kill(112_001, 6, 2, &[]),
    ]);
    assert_eq!(e.early_trades, 0);
    let e = exchange(vec![kill(100_000, 1, 6, &[]), kill(105_000, 0, 1, &[])]);
    assert_eq!(e.untraded_deaths, 1);
}

#[test]
fn fight_windows_conflict_across_teams_at_closed_endpoints() {
    let run = |end| {
        scored(
            &with_timeline(
                vec![
                    kill(10_000, 1, 6, &[]),
                    kill(15_000, 1, 7, &[]),
                    kill(25_000, 1, 8, &[]),
                    kill(26_000, 6, 1, &[]),
                    kill(30_000, 6, 2, &[]),
                    kill(end, 6, 3, &[]),
                ],
                vec![],
            ),
            ContributionQuality::Full,
        )
    };
    let touching = run(40_000);
    assert_eq!(detail(&touching[0]).evidence.as_ref().unwrap().fights, 1);
    assert_eq!(detail(&touching[5]).evidence.as_ref().unwrap().fights, 0);
    let separate = run(40_001);
    assert_eq!(detail(&separate[0]).evidence.as_ref().unwrap().fights, 1);
    assert_eq!(detail(&separate[5]).evidence.as_ref().unwrap().fights, 1);
}

#[test]
fn fight_windows_prioritize_advantage_then_own_kills_over_earlier_end() {
    for extra_red_kill in [true, false] {
        let mut kills = vec![
            kill(10_000, 1, 6, &[]),
            kill(12_000, 1, 7, &[]),
            kill(25_000, 1, 8, &[]),
            kill(26_000, 6, 1, &[]),
            kill(30_000, 6, 2, &[]),
            kill(36_000, 6, 3, &[]),
            kill(40_000, 6, 4, &[]),
        ];
        if extra_red_kill {
            kills.push(kill(38_000, 6, 5, &[]));
        }
        kills.sort_by_key(|kill| kill.timestamp_ms);
        let result = scored(&with_timeline(kills, vec![]), ContributionQuality::Full);
        let fights = |i: usize| detail(&result[i]).evidence.as_ref().unwrap().team_fights;
        assert_eq!((fights(0), fights(5)), (0, 1));
    }
}

#[test]
fn pushes_use_nearest_own_window_and_count_each_player_and_team_once() {
    let mut inhibitor = build(61_000, 2, 200, &[3]);
    inhibitor.kind = BuildingKind::Inhibitor;
    let g = with_timeline(
        vec![
            kill(10_000, 1, 6, &[3]),
            kill(11_000, 1, 7, &[3]),
            kill(25_000, 1, 8, &[4]),
            kill(40_001, 2, 6, &[3]),
            kill(40_500, 2, 7, &[3]),
            kill(41_000, 2, 8, &[4]),
        ],
        vec![
            build(25_000, 1, 200, &[3]),    // 窗口终点不计。
            build(41_000, 1, 200, &[4]),    // 不归第二窗，归最近且已结束的第一窗。
            build(41_001, 0, 200, &[1, 3]), // 非玩家拆除不计。
            build(42_000, 1, 200, &[]),     // 归第二窗，不会给未参与第二窗的玩家奖励。
            build(48_000, 2, 200, &[3]),
            inhibitor,
            build(61_001, 2, 200, &[3]),
        ],
    );
    let result = scored(&g, ContributionQuality::Full);
    let counts: Vec<_> = result[..5]
        .iter()
        .map(|c| {
            let e = detail(c).evidence.as_ref().unwrap();
            assert_eq!((e.team_fights, e.team_pushes), (2, 2));
            (e.fights, e.pushes)
        })
        .collect();
    assert_eq!(counts, [(1, 1), (1, 1), (2, 1), (0, 0), (0, 0)]);
    near(detail(&result[2]).event_bonus, 0.25);

    let timeline = g.timeline.unwrap();
    let edge = |time| {
        let mut g = with_timeline(timeline.kills.clone(), vec![build(time, 2, 200, &[])]);
        g.participants.reverse();
        scored(&g, ContributionQuality::Full)
    };
    assert_eq!(
        detail(&edge(61_000)[1]).evidence.as_ref().unwrap().pushes,
        1
    );
    assert_eq!(
        detail(&edge(61_001)[1]).evidence.as_ref().unwrap().pushes,
        0
    );
}

fn wipe() -> Vec<ChampionKill> {
    vec![
        kill(360_000, 1, 6, &[]),
        kill(364_000, 1, 7, &[]),
        kill(368_000, 1, 8, &[]),
        kill(372_000, 1, 9, &[]),
        kill(375_000, 1, 10, &[]),
    ]
}

#[test]
fn late_penalty_only_changes_final_score_and_badge_and_needs_confirmed_non_surrender() {
    let g = with_timeline(wipe(), vec![build(400_000, 1, 200, &[])]);
    let yes = scored(&g, ContributionQuality::Full);
    assert!(detail(&yes[0]).event_bonus > 0.0);
    for (i, c) in yes.iter().enumerate() {
        assert_eq!(detail(c).late_penalty, if i == 5 { 0.35 } else { 0.0 });
    }
    assert_eq!(yes[5].badge, None);
    assert!(yes[6..].iter().all(|c| c.badge.as_deref() == Some("SVP")));
    for surrender in [Some(true), None] {
        let mut g = g.clone();
        g.game_ended_in_surrender = surrender;
        let no = scored(&g, ContributionQuality::Full);
        for (i, c) in no.iter().enumerate() {
            let mut expected = yes[i].clone();
            if i == 5 {
                expected.score = detail(&expected).base_score;
                expected.v3.as_mut().unwrap().late_penalty = 0.0;
                expected.badge = Some("SVP".into());
            }
            assert_eq!(c, &expected);
        }
    }
}

#[test]
fn late_wipe_checks_all_deaths_distinct_victims_buildings_and_exact_boundaries() {
    let penalized = |kills, buildings| {
        let c = scored(&with_timeline(kills, buildings), ContributionQuality::Full);
        detail(&c[5]).late_penalty > 0.0
    };
    for (when, expected) in [(347_999, true), (348_000, false)] {
        let mut kills = wipe();
        kills.insert(0, kill(when, 0, 3, &[]));
        assert_eq!(
            penalized(kills, vec![build(400_000, 1, 200, &[])]),
            expected
        );
    }
    for building in [
        build(375_000, 1, 200, &[]),
        build(400_001, 1, 200, &[]),
        build(400_000, 0, 200, &[1]),
        build(400_000, 6, 100, &[]),
    ] {
        assert!(!penalized(wipe(), vec![building]));
    }
    let mut inhibitor = build(400_000, 1, 200, &[]);
    inhibitor.kind = BuildingKind::Inhibitor;
    for (death, when) in [(0, 359_999), (1, 363_999), (4, 375_001)] {
        let mut kills = wipe();
        kills[death].timestamp_ms = when;
        assert!(!penalized(kills, vec![inhibitor.clone()]));
    }
    for kill in [
        kill(375_000, 1, 6, &[]),
        kill(375_000, 0, 10, &[]),
        kill(375_000, 6, 2, &[]),
    ] {
        let mut kills = wipe();
        kills[4] = kill;
        assert!(!penalized(kills, vec![inhibitor.clone()]));
    }
    assert!(penalized(wipe(), vec![inhibitor]));
    let mut kills = wipe();
    kills.push(kill(410_000, 0, 3, &[]));
    assert!(!penalized(kills, vec![build(400_000, 1, 200, &[])]));
    let mut kills = wipe();
    for kill in &mut kills {
        kill.timestamp_ms += 40_000;
    }
    assert!(penalized(kills, vec![build(420_000, 1, 200, &[])]));
}
