//! 第五版的服务端结算结果。缺少扩展字段的历史快照仍按原规则展示。
use serde::{Deserialize, Serialize};

/// 管理端写请求的能力声明，与业务 API 和采集器版本分开演进。
pub const RATING_PROTOCOL: u32 = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RatingAlgorithm {
    #[default]
    V2,
    V3,
}

impl RatingAlgorithm {
    pub fn family(self) -> &'static str {
        match self {
            Self::V2 => "rating-v2",
            Self::V3 => "rating-v3",
        }
    }

    pub(crate) fn is_v2(&self) -> bool {
        *self == Self::V2
    }
}

/// V1 是只读迁移快照；未知规则不可按当前算法编辑或发布。
pub fn rule_algorithm(version: &str) -> Option<RatingAlgorithm> {
    if version == RatingAlgorithm::V2.family() {
        return Some(RatingAlgorithm::V2);
    }
    let (family, index) = version.split_once('.')?;
    if index.is_empty() || !index.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    [RatingAlgorithm::V2, RatingAlgorithm::V3]
        .into_iter()
        .find(|algorithm| family == algorithm.family())
}

pub fn is_v3(version: &str) -> bool {
    rule_algorithm(version) == Some(RatingAlgorithm::V3)
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CombatEvidence {
    pub untraded_deaths: usize,
    pub early_trades: usize,
    pub positive_trades: usize,
    pub fights: usize,
    pub team_fights: usize,
    pub pushes: usize,
    pub team_pushes: usize,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContributionV3 {
    /// 只有基础分调节能力；事件奖励和末段扣分只影响最终分与奖章。
    pub base_score: f64,
    pub control: f64,
    pub low_activity: f64,
    pub exchange_relief: f64,
    pub no_trade_penalty: f64,
    pub engage: f64,
    pub support: f64,
    pub event_bonus: f64,
    pub late_penalty: f64,
    pub evidence: Option<CombatEvidence>,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettlementV3 {
    pub common_base: f64,
    pub team_pool: i32,
    /// 相对共同基准的有符号比例，不是个人信号与胜负的混合权重。
    pub adjustment: f64,
    pub streak: usize,
    pub streak_bonus: usize,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct V3Coverage {
    pub rated: usize,
    pub timeline: usize,
    pub control: usize,
    pub outcome_only: usize,
    pub late_penalties: usize,
}
