use super::{enrich, get_phase, merge_member, valid_id, LobbyMember, Member};
use crate::http::{optional, LcuError};
use futures::{stream, StreamExt, TryStreamExt};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::HashSet, future::Future};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RoomSnapshot {
    pub lobby_id: String,
    pub name: String,
    pub host_puuid: String,
    pub members: Vec<LobbyMember>,
    pub blue: Vec<String>,
    pub red: Vec<String>,
    pub spectators: Vec<LobbyMember>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RoomLobby {
    game_config: Option<RoomGameConfig>,
    is_custom_game: Option<bool>,
    party_id: Option<Value>,
    lobby_id: Option<Value>,
    custom_lobby_name: Option<String>,
    lobby_name: Option<String>,
    host_puuid: Option<String>,
    leader_puuid: Option<String>,
    members: Option<Vec<Member>>,
    local_member: Option<Member>,
    error_code: Option<Value>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RoomGameConfig {
    is_custom: Option<bool>,
    is_custom_game: Option<bool>,
    custom_lobby_name: Option<String>,
    custom_game_name: Option<String>,
    custom_team100: Option<Vec<Member>>,
    custom_team200: Option<Vec<Member>>,
    custom_spectators: Option<Vec<Member>>,
}

#[derive(Clone, Copy)]
enum Side {
    Blue,
    Red,
}

impl Side {
    fn from_member(member: &Member) -> Option<Self> {
        if member.team_conflict {
            return None;
        }
        match member.team_id()? {
            100 => Some(Self::Blue),
            200 => Some(Self::Red),
            _ => None,
        }
    }
}

struct Seat {
    order: usize,
    side: Option<Side>,
}

struct RoomRoster {
    snapshot: RoomSnapshot,
    explicit_hosts: Vec<String>,
    entries: Vec<(Member, Option<Seat>)>,
}

fn invalid(message: &str) -> LcuError {
    LcuError::Invalid(message.into())
}

fn stable_lobby_id(value: Value) -> Option<String> {
    match value {
        Value::String(id) if valid_id(&id) => Some(id),
        Value::Number(id) if id.as_u64().is_some_and(|id| id > 0) => Some(id.to_string()),
        _ => None,
    }
}

fn display_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|&c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}'
                        | '\u{2060}'..='\u{206F}' | '\u{FEFF}'
                )
        })
        .collect();
    cleaned.trim().to_owned()
}

impl RoomLobby {
    fn roster(self) -> Result<Option<RoomRoster>, LcuError> {
        if self.error_code.is_some() {
            return Err(invalid("大厅接口返回错误"));
        }
        let cfg = self.game_config.unwrap_or_default();
        let custom_flags = [cfg.is_custom, cfg.is_custom_game, self.is_custom_game];
        if custom_flags.iter().all(Option::is_none) {
            return Err(invalid("大厅响应缺少自定义房间标记"));
        }
        if !custom_flags.contains(&Some(true)) {
            return Ok(None);
        }

        let blue = cfg.custom_team100;
        let red = cfg.custom_team200;
        let spectators = cfg.custom_spectators.unwrap_or_default();
        // 非空分队表或完整的空分队表具有席位权威。否则才使用 members。
        let has_teams = (blue.is_some() && red.is_some())
            || blue.as_ref().is_some_and(|team| !team.is_empty())
            || red.as_ref().is_some_and(|team| !team.is_empty());
        let mut entries = Vec::new();
        let mut has_anonymous_bot = false;
        let blue = blue
            .into_iter()
            .flatten()
            .map(|m| (m, true, Some(Side::Blue)));
        let red = red
            .into_iter()
            .flatten()
            .map(|m| (m, true, Some(Side::Red)));
        let members = self
            .members
            .into_iter()
            .flatten()
            .map(|m| (m, !has_teams, None));
        let local = self.local_member.into_iter().map(|m| (m, false, None));
        let spectators = spectators.into_iter().map(|mut m| {
            m.is_spectator = true;
            (m, false, None)
        });
        for (order, (mut m, seated, side)) in blue
            .chain(red)
            .chain(members)
            .chain(local)
            .chain(spectators)
            .enumerate()
        {
            m.normalize();
            if m.puuid.is_empty() && m.id() == 0 {
                has_anonymous_bot |= m.is_bot && (seated || m.is_spectator);
                if !m.is_bot && (seated || m.is_spectator) {
                    return Err(invalid("房间席位缺少稳定账号标识"));
                }
                continue;
            }
            let seat = seated.then_some(Seat { order, side });
            merge_member(&mut entries, m, seat)
                .ok_or_else(|| invalid("房间成员标识冲突或席位重复"))?;
        }
        // 自定义大厅至少要有一个可识别的席位、观战者或机器人。
        // 单独的 localMember 或空数组不足以证明参赛者已经离开。
        if !has_anonymous_bot
            && !entries
                .iter()
                .any(|(member, seat)| seat.is_some() || member.is_spectator)
        {
            return Err(invalid("自定义房间响应缺少有效成员名单"));
        }
        entries.sort_by_key(|(_, seat)| seat.as_ref().map_or(usize::MAX, |s| s.order));

        let lobby_id = [self.party_id, self.lobby_id]
            .into_iter()
            .flatten()
            .find_map(stable_lobby_id)
            .unwrap_or_default();
        // 仅使用明确的房名字段，不读取密码或把密码用作回退值。
        let name = [
            cfg.custom_lobby_name,
            cfg.custom_game_name,
            self.custom_lobby_name,
            self.lobby_name,
        ]
        .into_iter()
        .flatten()
        .map(|name| display_name(&name))
        .find(|name| !name.is_empty())
        .unwrap_or_default();
        let explicit_hosts = [self.host_puuid, self.leader_puuid]
            .into_iter()
            .flatten()
            .filter(|puuid| valid_id(puuid))
            .collect();
        Ok(Some(RoomRoster {
            snapshot: RoomSnapshot {
                lobby_id,
                name,
                ..RoomSnapshot::default()
            },
            explicit_hosts,
            entries,
        }))
    }
}

impl RoomRoster {
    async fn resolve<F: Future<Output = Result<LobbyMember, LcuError>>>(
        self,
        resolve_member: impl Fn(Member) -> F,
    ) -> Result<RoomSnapshot, LcuError> {
        let mut snapshot = self.snapshot;
        let mut hosts: HashSet<_> = self.explicit_hosts.into_iter().collect();
        let mut bot_ids = HashSet::new();
        let mut selected = Vec::new();
        for (member, seat) in self.entries {
            if member.is_bot {
                if !member.puuid.is_empty() {
                    bot_ids.insert(member.puuid);
                }
                continue;
            }
            let leader = member.is_leader || member.is_host;
            let spectator = member.is_spectator;
            if seat.is_none() && !spectator {
                if leader && !member.puuid.is_empty() {
                    hosts.insert(member.puuid);
                }
                continue;
            }
            let side = seat.and_then(|s| s.side.or_else(|| Side::from_member(&member)));
            selected.push((member, side, leader, spectator));
        }
        let resolved = stream::iter(selected)
            .map(|(member, side, leader, spectator)| {
                let result = resolve_member(member);
                async move { result.await.map(|member| (member, side, leader, spectator)) }
            })
            .buffered(3)
            .try_collect::<Vec<_>>()
            .await?;

        let mut seen = HashSet::new();
        for (member, side, leader, spectator) in resolved {
            if !valid_id(&member.puuid)
                || !seen.insert(member.puuid.clone())
                || bot_ids.contains(&member.puuid)
            {
                return Err(invalid("房间成员解析后账号无效或重复"));
            }
            if leader {
                hosts.insert(member.puuid.clone());
            }
            if spectator {
                snapshot.spectators.push(member);
            } else {
                match side {
                    Some(Side::Blue) => snapshot.blue.push(member.puuid.clone()),
                    Some(Side::Red) => snapshot.red.push(member.puuid.clone()),
                    None => {}
                }
                snapshot.members.push(member);
            }
        }
        if hosts.len() == 1 {
            snapshot.host_puuid = hosts
                .into_iter()
                .find(|host| !bot_ids.contains(host))
                .unwrap_or_default();
        }
        Ok(snapshot)
    }
}

fn is_lobby_phase(phase: &str) -> Result<bool, LcuError> {
    match phase {
        "Lobby" => Ok(true),
        "None"
        | "Matchmaking"
        | "ReadyCheck"
        | "ChampSelect"
        | "GameStart"
        | "InProgress"
        | "Reconnect"
        | "WaitingForStats"
        | "PreEndOfGame"
        | "EndOfGame"
        | "TerminatedInError"
        | "WatchInProgress"
        | "CheckedIntoTournament" => Ok(false),
        _ => Err(invalid("游戏流程接口返回未知阶段")),
    }
}

/// 返回当前自定义房间。全观战是有效快照；无法确认的响应返回错误。
pub async fn get_room_snapshot() -> Result<Option<RoomSnapshot>, LcuError> {
    let Some(lobby) = optional::<RoomLobby>("lol-lobby/v2/lobby").await? else {
        return Ok(None);
    };
    let Some(roster) = lobby.roster()? else {
        return Ok(None);
    };
    let snapshot = roster.resolve(enrich).await?;
    // 成员解析期间可能已经进入选人，完成后再次核对阶段。
    Ok(is_lobby_phase(&get_phase().await?)?.then_some(snapshot))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn roster(raw: Value) -> Result<Option<RoomRoster>, LcuError> {
        serde_json::from_value::<RoomLobby>(raw)?.roster()
    }

    async fn snapshot(raw: Value) -> RoomSnapshot {
        roster(raw)
            .unwrap()
            .unwrap()
            .resolve(|m| async move {
                // 禁止测试发起资料查询；缺少 PUUID 时用专门的测试替身。
                assert!(valid_id(&m.puuid));
                Ok(LobbyMember {
                    puuid: m.puuid,
                    game_name: m.game_name,
                    tag_line: m.tag_line,
                })
            })
            .await
            .unwrap()
    }

    fn ids(members: &[LobbyMember]) -> Vec<&str> {
        members.iter().map(|member| member.puuid.as_str()).collect()
    }

    #[tokio::test]
    async fn separates_players_and_spectators_and_resolves_leader_aliases() {
        let room = snapshot(json!({
            "partyId":"party-1", "lobbyId":99, "lobbyPassword":"synthetic-secret",
            "gameConfig": {
                "isCustom":true, "customLobbyName":" \u{202E}测试房\u{0000} ",
                "customLobbyPassword":"other-synthetic-secret",
                "customTeam100":[{"summonerId":"12"},{"puuid":"bot","botChampionId":55}],
                "customTeam200":[{"puuid":"red-1"},{"puuid":"moved","summonerId":34}],
                "customSpectators":[{"summonerId":7},{"puuid":"bot-observer","isBot":true}]
            },
            "members":[{"summonerId":12,"puuid":"blue-1","gameName":"Blue"},
                       {"puuid":"moved","isObserver":true},
                       {"puuid":"observer","summonerId":7}, {"puuid":"unseated"}],
            "localMember":{"summonerId":"7","isLeader":true}
        }))
        .await;
        assert_eq!(room.lobby_id, "party-1");
        assert_eq!(room.name, "测试房");
        assert_eq!(room.host_puuid, "observer");
        assert_eq!(ids(&room.members), ["blue-1", "red-1"]);
        assert_eq!(room.members[0].game_name, "Blue");
        assert_eq!(room.blue, ["blue-1"]);
        assert_eq!(room.red, ["red-1"]);
        assert_eq!(ids(&room.spectators), ["moved", "observer"]);
        assert!(!format!("{room:?}").contains("synthetic-secret"));
    }

    #[tokio::test]
    async fn all_spectators_still_returns_a_room_without_guessing_metadata() {
        for cfg in [
            json!({"isCustom":true, "customTeam100":[], "customTeam200":[],
                   "customSpectators":[{"puuid":"observer"}]}),
            json!({"isCustom":true, "customSpectators":[{"puuid":"observer"}]}),
            json!({"isCustom":true, "customSpectators":null}),
        ] {
            let room = snapshot(json!({
                "gameConfig":cfg,
                "members":[{"puuid":"observer","isSpectator":true}],
                "localMember":{"puuid":"observer"},
                "customLobbyPassword":"synthetic-secret"
            }))
            .await;
            assert_eq!(room.lobby_id, "");
            assert_eq!(room.name, "");
            assert_eq!(room.host_puuid, "");
            assert!(room.members.is_empty() && room.blue.is_empty() && room.red.is_empty());
            assert_eq!(ids(&room.spectators), ["observer"]);
        }
    }

    #[tokio::test]
    async fn anonymous_bots_do_not_need_account_lookups() {
        let room = snapshot(json!({
            "gameConfig":{"isCustomGame":true, "customTeam100":[{"isBot":true}]},
            "localMember":{"puuid":"observer","isObserver":true,"isLeader":true}
        }))
        .await;
        assert_eq!(room.host_puuid, "observer");
        assert_eq!(ids(&room.spectators), ["observer"]);
        assert!(room.members.is_empty() && room.blue.is_empty() && room.red.is_empty());
    }

    #[tokio::test]
    async fn falls_back_to_member_list_without_guessing_team_or_conflicting_host() {
        let raw = json!({
            "isCustomGame":true, "partyId":"0", "lobbyId":42, "hostPuuid":"left",
            "members":[{"puuid":"left","teamId":"100"}, {"puuid":"right","teamId":200},
                       {"puuid":"unknown","teamId":0}],
            "localMember":{"puuid":"right","isHost":true}
        });
        let room = snapshot(raw.clone()).await;
        assert_eq!(room.lobby_id, "42");
        assert_eq!(room.host_puuid, "");
        assert_eq!(ids(&room.members), ["left", "right", "unknown"]);
        assert_eq!(room.blue, ["left"]);
        assert_eq!(room.red, ["right"]);

        let mut matching = raw;
        matching["hostPuuid"] = json!("right");
        matching["localMember"]["teamId"] = json!(100);
        let room = snapshot(matching).await;
        assert_eq!(room.host_puuid, "right");
        assert_eq!(room.blue, ["left"]);
        assert!(room.red.is_empty());
        assert_eq!(ids(&room.members), ["left", "right", "unknown"]);
    }

    #[test]
    fn ambiguous_payloads_and_duplicate_seats_are_not_absence() {
        assert!(roster(json!({"gameConfig":{"isCustom":false}}))
            .unwrap()
            .is_none());
        for raw in [
            json!({}),
            json!({"errorCode":"RPC_ERROR", "isCustomGame":false}),
            json!({"isCustomGame":true, "members":null}),
            json!({"isCustomGame":true, "members":[]}),
            json!({"isCustomGame":true, "gameConfig":{"customTeam100":[],"customTeam200":[]},
                   "localMember":{"puuid":"local"}}),
            json!({"isCustomGame":true, "members":[{"gameName":"ambiguous"}]}),
            json!({"isCustomGame":true, "members":[{"puuid":"a","summonerId":1},
                                                 {"puuid":"b","summonerId":1}]}),
            json!({"gameConfig":{"isCustom":true,"customTeam100":[{"summonerId":1}],
                                 "customTeam200":[{"puuid":"a"}]},
                   "localMember":{"puuid":"a","summonerId":1}}),
        ] {
            assert!(roster(raw.clone()).is_err(), "{raw}");
        }
    }

    #[tokio::test]
    async fn lookup_does_not_turn_errors_or_cross_role_duplicates_into_empty_seats() {
        let raw = json!({
            "gameConfig":{"isCustom":true, "customTeam100":[{"summonerId":12,"isLeader":true}],
                          "customSpectators":[{"puuid":"observer"}]}
        });
        let staged = || roster(raw.clone()).unwrap().unwrap();
        let room = staged()
            .resolve(|m| async move {
                Ok(LobbyMember {
                    puuid: if m.id() == 12 {
                        "resolved".into()
                    } else {
                        m.puuid
                    },
                    ..LobbyMember::default()
                })
            })
            .await
            .unwrap();
        assert_eq!(room.host_puuid, "resolved");
        assert_eq!(room.blue, ["resolved"]);

        let failure = staged()
            .resolve(|_| async { Err(invalid("synthetic lookup failure")) })
            .await;
        assert!(
            matches!(failure, Err(LcuError::Invalid(message)) if message == "synthetic lookup failure")
        );
        let duplicate = staged()
            .resolve(|_| async {
                Ok(LobbyMember {
                    puuid: "observer".into(),
                    ..LobbyMember::default()
                })
            })
            .await;
        assert!(duplicate.is_err());
    }

    #[test]
    fn distinguishes_known_non_lobby_phases_from_unknown_values() {
        assert!(is_lobby_phase("Lobby").unwrap());
        for phase in ["None", "ChampSelect", "InProgress", "EndOfGame"] {
            assert!(!is_lobby_phase(phase).unwrap());
        }
        assert!(is_lobby_phase("").is_err());
    }
}
