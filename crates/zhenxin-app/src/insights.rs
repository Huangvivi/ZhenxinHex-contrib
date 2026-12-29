//! 两个列表独立校验请求号。敌友统计在切号时立即撤销，总战绩不依赖 LCU。
use crate::{AppCommand, NavTab, ZhenxinApp};
use zhenxin_core::{CustomMatchQuery, CustomMatchesResponse, MatchupsResponse, PlayerMatchup};

pub struct Load<T> {
    req_id: u64,
    pub loading: bool,
    pub data: Option<T>,
    pub error: Option<String>,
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

    pub fn finish(&mut self, result: Result<T, String>) {
        self.loading = false;
        match result {
            Ok(data) => self.data = Some(data),
            Err(message) => self.error = Some(message),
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
        let Some(me) = self
            .lcu
            .summoner
            .as_ref()
            .filter(|m| self.lcu.connected && !m.puuid.is_empty())
        else {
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
            self.load_custom_matches(self.insights.query.page);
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
