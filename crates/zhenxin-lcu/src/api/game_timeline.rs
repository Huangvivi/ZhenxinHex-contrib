use crate::http::{optional, LcuError};
use serde::Deserialize;
use std::{future::Future, time::Duration};
use tokio::time::timeout;
use zhenxin_core::{
    BuildingKill, BuildingKind, ChampionKill, MatchIngestPayload, MatchTimeline,
    MAX_TIMELINE_BUILDINGS, MAX_TIMELINE_KILLS,
};

const TIMELINE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Deserialize)]
pub(super) struct RawTimeline {
    frames: Vec<Frame>,
}

#[derive(Deserialize)]
struct Frame {
    timestamp: i64,
    events: Vec<Event>,
}

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "SCREAMING_SNAKE_CASE",
    rename_all_fields = "camelCase"
)]
enum Event {
    ChampionKill {
        timestamp: i64,
        victim_id: i32,
        killer_id: i32,
        assisting_participant_ids: Option<Vec<i32>>,
    },
    BuildingKill {
        building_type: BuildingType,
        timestamp: Option<i64>,
        team_id: Option<i32>,
        killer_id: Option<i32>,
        assisting_participant_ids: Option<Vec<i32>>,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum BuildingType {
    TowerBuilding,
    InhibitorBuilding,
    #[serde(other)]
    Other,
}

impl RawTimeline {
    fn minimize(self) -> Option<MatchTimeline> {
        let end_ms = self.frames.last()?.timestamp;
        if end_ms <= 0 {
            return None;
        }
        let mut timeline = MatchTimeline {
            end_ms,
            ..Default::default()
        };
        // 保留原有顺序和槽位；时界、敌我关系和逐槽 K/D/A 由服务端核验。
        for event in self.frames.into_iter().flat_map(|frame| frame.events) {
            match event {
                Event::ChampionKill {
                    timestamp,
                    victim_id,
                    killer_id,
                    assisting_participant_ids,
                } => {
                    let assists = assisting_participant_ids.unwrap_or_default();
                    if timeline.kills.len() == MAX_TIMELINE_KILLS || assists.len() > 10 {
                        return None;
                    }
                    timeline.kills.push(ChampionKill {
                        timestamp_ms: timestamp,
                        victim_id,
                        killer_id,
                        assists,
                    });
                }
                Event::BuildingKill {
                    building_type,
                    timestamp,
                    team_id,
                    killer_id,
                    assisting_participant_ids,
                } => {
                    let kind = match building_type {
                        BuildingType::TowerBuilding => BuildingKind::Tower,
                        BuildingType::InhibitorBuilding => BuildingKind::Inhibitor,
                        BuildingType::Other => continue,
                    };
                    let assists = assisting_participant_ids.unwrap_or_default();
                    if timeline.buildings.len() == MAX_TIMELINE_BUILDINGS || assists.len() > 10 {
                        return None;
                    }
                    timeline.buildings.push(BuildingKill {
                        timestamp_ms: timestamp?,
                        team_id: team_id?,
                        kind,
                        killer_id: killer_id.unwrap_or_default(),
                        assists,
                    });
                }
                Event::Other => {}
            }
        }
        Some(timeline)
    }
}

fn should_collect(game: &MatchIngestPayload) -> bool {
    game.game_id > 0
        && game.timeline.is_none()
        && game.map_id == 12
        && game.queue_id == 3270
        && game.game_mode.eq_ignore_ascii_case("KIWI")
        && game.game_type.eq_ignore_ascii_case("CUSTOM_GAME")
        && game.game_duration >= 420
        && game.participants.len() == 10
        && !game.participants.iter().any(|p| p.early_surrender)
        && [100, 200].into_iter().all(|team| {
            game.participants
                .iter()
                .filter(|p| p.team_id == team)
                .count()
                == 5
        })
}

pub(super) async fn read_match_timeline(game_id: i64) -> Result<Option<RawTimeline>, LcuError> {
    Ok(
        optional::<Option<RawTimeline>>(&format!("lol-match-history/v1/game-timelines/{game_id}"))
            .await?
            .flatten(),
    )
}

pub(super) async fn collect_match_timeline(
    game: &mut MatchIngestPayload,
    read: impl Future<Output = Result<Option<RawTimeline>, LcuError>>,
) {
    if should_collect(game) {
        if let Ok(Ok(Some(raw))) = timeout(TIMELINE_TIMEOUT, read).await {
            game.timeline = raw.minimize();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use zhenxin_core::IngestParticipant;

    fn parse(raw: Value) -> Option<MatchTimeline> {
        serde_json::from_value::<Option<RawTimeline>>(raw)
            .ok()
            .flatten()?
            .minimize()
    }

    fn game() -> MatchIngestPayload {
        MatchIngestPayload {
            game_id: 1,
            map_id: 12,
            queue_id: 3270,
            game_mode: "kiwi".into(),
            game_type: "CUSTOM_GAME".into(),
            game_duration: 420,
            // 普通投降不关闭时间线，也不等于提前投降。
            game_ended_in_surrender: Some(true),
            participants: (1..=10)
                .map(|slot| IngestParticipant {
                    participant_id: slot,
                    team_id: if slot <= 5 { 100 } else { 200 },
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn keeps_only_required_facts_and_original_order() {
        let timeline = parse(json!({"frames":[
            {"timestamp":0, "participantFrames":{"1":{"position":{"x":555}}}, "events":[]},
            {"timestamp":60000, "events":[
                {"type":"ITEM_PURCHASED","timestamp":100,"itemId":7},
                {"type":"CHAMPION_KILL","timestamp":200,"victimId":8,"killerId":1,
                 "assistingParticipantIds":[3,2],"position":{"x":123},"puuid":"synthetic"},
                {"type":"CHAMPION_KILL","timestamp":200,"victimId":7,"killerId":0,
                 "assistingParticipantIds":null},
                {"type":"BUILDING_KILL","timestamp":500,"teamId":200,"killerId":4,
                 "assistingParticipantIds":[5],"buildingType":"TOWER_BUILDING","laneType":"MID_LANE"},
                {"type":"BUILDING_KILL","timestamp":600,"teamId":100,"killerId":null,
                 "buildingType":"INHIBITOR_BUILDING"},
                {"type":"BUILDING_KILL","buildingType":"FUTURE_BUILDING"},
                {"type":"ELITE_MONSTER_KILL","timestamp":2000,"killerId":6}
            ]},
            {"timestamp":420001,"events":[]}
        ]})).unwrap();
        assert_eq!(timeline.end_ms, 420_001);
        assert_eq!(
            timeline.kills,
            [
                ChampionKill {
                    timestamp_ms: 200,
                    victim_id: 8,
                    killer_id: 1,
                    assists: vec![3, 2]
                },
                ChampionKill {
                    timestamp_ms: 200,
                    victim_id: 7,
                    killer_id: 0,
                    assists: vec![]
                },
            ]
        );
        assert_eq!(
            timeline.buildings,
            [
                BuildingKill {
                    timestamp_ms: 500,
                    team_id: 200,
                    kind: BuildingKind::Tower,
                    killer_id: 4,
                    assists: vec![5]
                },
                BuildingKill {
                    timestamp_ms: 600,
                    team_id: 100,
                    kind: BuildingKind::Inhibitor,
                    killer_id: 0,
                    assists: vec![]
                },
            ]
        );
        let encoded = serde_json::to_value(&timeline).unwrap();
        for extra in ["frames", "position", "puuid", "laneType", "itemId"] {
            assert!(!encoded.to_string().contains(extra));
        }
    }

    #[test]
    fn distinguishes_genuinely_empty_events_from_missing_evidence() {
        assert_eq!(
            parse(json!({"frames":[{"timestamp":420000,"events":[]}]})),
            Some(MatchTimeline {
                end_ms: 420_000,
                ..Default::default()
            })
        );
        for raw in [
            json!(null),
            json!({}),
            json!({"frames":null}),
            json!({"frames":[]}),
            json!({"frames":[{"timestamp":0,"events":[]}]}),
            json!({"frames":[{"timestamp":420000,"events":null}]}),
            json!({"frames":[{"timestamp":420000,"events":[{"type":"CHAMPION_KILL","timestamp":1,"killerId":1}]}]}),
            json!({"frames":[{"timestamp":420000,"events":[{"type":"BUILDING_KILL","buildingType":"TOWER_BUILDING","timestamp":1}]}]}),
        ] {
            assert!(parse(raw).is_none());
        }
    }

    #[test]
    fn accepts_limits_but_never_truncates_excess_events() {
        for (event, limit, is_kill) in [
            (
                json!({"type":"CHAMPION_KILL","timestamp":30000,"victimId":7,"killerId":1}),
                MAX_TIMELINE_KILLS,
                true,
            ),
            (
                json!({"type":"BUILDING_KILL","timestamp":30000,"buildingType":"TOWER_BUILDING","teamId":200}),
                MAX_TIMELINE_BUILDINGS,
                false,
            ),
        ] {
            let frame = |count| json!({"frames":[{"timestamp":420000,"events":vec![event.clone(); count]}]});
            let timeline = parse(frame(limit)).unwrap();
            assert_eq!(
                if is_kill {
                    timeline.kills.len()
                } else {
                    timeline.buildings.len()
                },
                limit
            );
            assert!(parse(frame(limit + 1)).is_none());
        }
    }

    #[tokio::test]
    async fn only_applicable_games_attempt_a_read() {
        let mut good = game();
        let read = || async {
            Ok(
                serde_json::from_value(json!({"frames":[{"timestamp":420000,"events":[]}]}))
                    .unwrap(),
            )
        };
        collect_match_timeline(&mut good, read()).await;
        assert!(good.timeline.is_some());
        for mut excluded in [
            MatchIngestPayload {
                map_id: 11,
                ..game()
            },
            MatchIngestPayload {
                queue_id: 0,
                ..game()
            },
            MatchIngestPayload {
                game_mode: "ARAM".into(),
                ..game()
            },
            MatchIngestPayload {
                game_type: String::new(),
                ..game()
            },
            MatchIngestPayload {
                game_duration: 419,
                ..game()
            },
            {
                let mut g = game();
                g.participants.remove(0);
                g.participants.pop();
                g
            },
            {
                let mut g = game();
                g.participants[0].team_id = 200;
                g
            },
            {
                let mut g = game();
                g.participants[0].early_surrender = true;
                g
            },
            good,
        ] {
            let original = excluded.clone();
            collect_match_timeline(&mut excluded, async { panic!("不应读取时间线") }).await;
            assert_eq!(excluded, original);
        }
    }

    #[tokio::test]
    async fn missing_error_and_timeout_keep_detail_uploadable() {
        let original = game();
        let mut g = original.clone();
        for result in [Ok(None), Err(LcuError::Invalid("synthetic error".into()))] {
            collect_match_timeline(&mut g, async { result }).await;
            assert_eq!(g, original);
        }
        collect_match_timeline(&mut g, std::future::pending()).await;
        assert_eq!(g, original);
    }
}
