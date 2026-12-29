//! 两个列表独立校验请求号。敌友统计在切号时立即撤销，总战绩不依赖 LCU。
use crate::{api::ApiError, state::RosterState, AppCommand, NavTab, ZhenxinApp};
use zhenxin_core::{CustomMatchQuery, CustomMatchesResponse, MatchupsResponse, PlayerMatchup};

pub struct Load<T> {
    req_id: u64,
    pub loading: bool,
    pub data: Option<T>,
    pub error: Option<ApiError>,
}

impl<T> Default for Load<T> {
    fn default() -> Self {
        Self {
            req_id: 0,
            loading: false,
            data: None,
            error: None,
        }
    }
}

impl<T> Load<T> {
    pub fn clear(&mut self) {
        self.req_id = self.req_id.wrapping_add(1);
        self.loading = false;
        self.data = None;
        self.error = None;
    }

    fn start(&mut self) -> u64 {
        self.clear();
        self.loading = true;
        self.req_id
    }

    pub fn accepts(&self, id: u64) -> bool {
        self.loading && id == self.req_id
    }

    pub fn finish(&mut self, result: Result<T, ApiError>) {
        self.loading = false;
        match result {
            Ok(data) => self.data = Some(data),
            Err(error) => self.error = Some(error),
        }
    }
}

#[derive(Default)]
pub struct Insights {
    pub matchups: Load<MatchupsResponse>,
    pub matchup_page: usize,
    pub history: Load<CustomMatchesResponse>,
    pub query: CustomMatchQuery,
    pub days: Option<i64>,
}

impl Insights {
    // 新查询（包括切回标签或发布刷新）重新锚定相对时间，同轮翻页不移动时间窗。
    fn restart_history(&mut self, now_ms: i64) {
        self.query.since_ms = self.days.map(|n| now_ms - n * 86_400_000);
    }

    // 旧方案只提供账号和兜底名。行标题和胜率必须按同一个当前主体解析。
    pub fn board_identity<'a>(
        &'a self,
        roster: &'a RosterState,
        account: Option<&str>,
        plan_name: &'a str,
    ) -> (&'a str, Option<&'a PlayerMatchup>) {
        let Some(puuid) = account.filter(|id| zhenxin_core::valid_capture_account(id)) else {
            return (plan_name, None);
        };
        let current = self.matchups.data.as_ref().is_some_and(|data| {
            roster.matches_publication(&data.run_id, &data.rule_version, data.roster_revision)
        });
        if let Some(player) = roster
            .players
            .iter()
            .find(|p| p.accounts.iter().any(|a| a.puuid == puuid))
        {
            let peer = if current {
                self.peer(&player.id, true)
            } else {
                None
            };
            return (&player.display_name, peer);
        }
        let peer = if current {
            self.peer(puuid, false)
        } else {
            None
        };
        (peer.map_or(plan_name, |p| p.display_name.as_str()), peer)
    }

    pub fn peer(&self, key: &str, member: bool) -> Option<&PlayerMatchup> {
        self.matchups.data.as_ref()?.players.iter().find(|peer| {
            let id = if member {
                &peer.player_id
            } else {
                &peer.guest_puuid
            };
            id.as_deref() == Some(key)
        })
    }
}

impl ZhenxinApp {
    pub fn load_matchups(&mut self) {
        self.insights.matchup_page = 1;
        let Some(me) = self.lcu.logged_in() else {
            self.insights.matchups.clear();
            return;
        };
        if !self.server.connected || self.roster.publication().is_none() {
            self.insights.matchups.clear();
            return;
        }
        self.runtime.send(AppCommand::LoadMatchups {
            config_gen: self.config_gen,
            req_id: self.insights.matchups.start(),
            puuid: me.puuid.clone(),
        });
    }

    pub fn refresh_custom_matches(&mut self, page: usize) {
        self.insights
            .restart_history(chrono::Utc::now().timestamp_millis());
        self.load_custom_matches(page);
    }

    pub fn load_custom_matches(&mut self, page: usize) {
        self.insights.query.page = page.max(1);
        if !self.server.connected || self.roster.publication().is_none() {
            self.insights.history.clear();
            return;
        }
        self.runtime.send(AppCommand::LoadCustomMatches {
            config_gen: self.config_gen,
            req_id: self.insights.history.start(),
            query: self.insights.query.clone(),
        });
    }

    pub fn reload_insights(&mut self) {
        self.load_matchups();
        if self.active_tab == NavTab::CustomMatches {
            self.refresh_custom_matches(self.insights.query.page);
        } else {
            self.insights.history.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rooms_distinguish_account_keys_from_member_keys() {
        let mut insights = Insights::default();
        insights.matchups.finish(Ok(MatchupsResponse {
            run_id: "run".into(),
            rule_version: "rule".into(),
            roster_revision: 1,
            players: vec![PlayerMatchup {
                player_id: None,
                guest_puuid: Some("key".into()),
                display_name: "访客".into(),
                ally: Default::default(),
                enemy: Default::default(),
            }],
        }));
        assert!(insights.peer("key", true).is_none());
        assert_eq!(insights.peer("key", false).unwrap().display_name, "访客");
        insights.matchups.clear();
        assert!(insights.peer("key", false).is_none());
    }

    #[test]
    fn old_plan_guest_is_resolved_against_the_current_publication() {
        let mut insights = Insights::default();
        let mut roster = RosterState {
            run_id: "new".into(),
            rule_version: "v2".into(),
            roster_revision: 2,
            players: vec![zhenxin_core::PlayerProfile {
                id: "member".into(),
                display_name: "已入册".into(),
                accounts: vec![zhenxin_core::PlayerAccount {
                    puuid: "old-guest".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        insights.matchups.finish(Ok(MatchupsResponse {
            run_id: "new".into(),
            rule_version: "v2".into(),
            roster_revision: 2,
            players: vec![PlayerMatchup {
                player_id: Some("member".into()),
                guest_puuid: None,
                display_name: "已入册".into(),
                ally: Default::default(),
                enemy: Default::default(),
            }],
        }));
        for plan_name in ["旧访客名", "原账号主人"] {
            let (name, peer) = insights.board_identity(&roster, Some("old-guest"), plan_name);
            assert_eq!(name, "已入册");
            assert_eq!(peer.unwrap().player_id.as_deref(), Some("member"));
        }
        roster.roster_revision += 1;
        roster.players[0].display_name = "新名称".into();
        assert_eq!(
            insights.board_identity(&roster, Some("old-guest"), "旧名"),
            ("新名称", None)
        );
        assert_eq!(
            insights.board_identity(&roster, None, "旧名"),
            ("旧名", None)
        );
    }

    #[test]
    fn rolling_history_window_refreshes_between_queries_only() {
        let mut insights = Insights {
            days: Some(7),
            ..Default::default()
        };
        insights.restart_history(8 * 86_400_000);
        insights.query.page = 2;
        assert_eq!(insights.query.since_ms, Some(86_400_000));
        insights.restart_history(9 * 86_400_000);
        assert_eq!(insights.query.since_ms, Some(2 * 86_400_000));
        insights.days = None;
        insights.restart_history(10 * 86_400_000);
        assert_eq!(insights.query.since_ms, None);
    }

    #[test]
    fn switching_accounts_or_pages_rejects_late_results() {
        let mut load = Load::default();
        let first = load.start();
        let second = load.start();
        assert!(!load.accepts(first));
        assert!(load.accepts(second));
        load.finish(Ok(1));
        assert!(!load.accepts(second));
        let third = load.start();
        assert!(load.data.is_none());
        load.clear();
        assert!(!load.accepts(third));
    }
}
