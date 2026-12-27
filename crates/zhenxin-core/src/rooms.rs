//! 同服临时房间。席位按实际账号识别，不等同于评分主体或赛前登记。
use crate::{BalanceRequest, LobbyMemberQuery, TeamPlan};
use serde::{Deserialize, Serialize};

pub const ROOM_SESSION_HEADER: &str = "x-room-session";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoomIdentity {
    pub platform_id: String,
    pub member: LobbyMemberQuery,
}

// 不派生 Debug，避免会话凭据进入日志。
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomSessionToken {
    pub token: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoomPhase {
    #[default]
    Lobby,
    Selecting,
    InGame,
    Returning,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoomHeartbeat {
    pub lobby_id: String,
    pub name: String,
    pub phase: RoomPhase,
    /// 同一房主会话内单调递增，重试不得回退状态。
    pub seq: u64,
    /// 在选人、对局、结算期间维持最后一次房间快照，不以空数组推断离房。
    pub members: Vec<LobbyMemberQuery>,
    pub blue: Vec<String>,
    pub red: Vec<String>,
    pub spectators: Vec<LobbyMemberQuery>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomDirectory {
    pub server_time_ms: i64,
    pub rooms: Vec<RoomInfo>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomInfo {
    pub id: String,
    pub platform_id: String,
    pub host: LobbyMemberQuery,
    pub snapshot: RoomHeartbeat,
    pub round: u64,
    pub revision: u64,
    pub online: bool,
    pub ever_full: bool,
    /// 暂时观战或短暂离房但仍占用参赛席位的账号。
    #[serde(default)]
    pub held: Vec<String>,
    pub resting: Vec<String>,
    pub queue: Vec<RoomQueueEntry>,
    pub plan: Option<SharedPlan>,
}

/// 自动预分队和正式分队共用服务端的等人数约束。
pub fn can_balance_size(count: usize) -> bool {
    (2..=10).contains(&count) && count.is_multiple_of(2)
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomQueueEntry {
    pub member: LobbyMemberQuery,
    /// None 表示等待；确认后延长到实际入座期限。
    pub offer_id: Option<String>,
    pub accepted: bool,
    pub expires_at: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedPlan {
    pub round: u64,
    pub revision: u64,
    pub run_id: String,
    pub rule_version: String,
    pub roster_revision: i64,
    pub waiting: bool,
    /// 保存本次方案的账号与成员 ID 对应关系，换边时仍可对照。
    pub accounts: std::collections::HashMap<String, String>,
    pub plan: TeamPlan,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoomBalance {
    pub round: u64,
    pub revision: u64,
    pub request: BalanceRequest,
    /// 自动分队传 None；房主发布草稿时选择服务端生成的序号。
    pub index: Option<usize>,
    pub waiting: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoomRest {
    pub puuid: String,
    pub resting: bool,
    pub round: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoomOfferReply {
    pub offer_id: String,
    pub accept: bool,
}
