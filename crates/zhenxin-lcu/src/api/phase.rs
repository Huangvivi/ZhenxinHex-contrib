use crate::http::{get, optional, LcuError};
use serde::Deserialize;
use serde_json::Value;

pub async fn get_phase() -> Result<String, LcuError> {
    get("lol-gameflow/v1/gameflow-phase").await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GameflowSession {
    game_data: Option<GameflowGameData>,
    game_id: Option<Value>,
    error_code: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GameflowGameData {
    game_id: Option<Value>,
}

fn positive_game_id(id: &Value) -> Option<i64> {
    id.as_i64()
        .or_else(|| id.as_str()?.trim().parse().ok())
        .filter(|&id| id > 0)
}

impl GameflowSession {
    fn current_game_id(&self) -> Result<Option<i64>, LcuError> {
        if self.error_code.is_some() {
            return Err(LcuError::Invalid("游戏会话接口返回错误".into()));
        }
        let nested = self
            .game_data
            .as_ref()
            .and_then(|data| data.game_id.as_ref())
            .and_then(positive_game_id);
        let top = self.game_id.as_ref().and_then(positive_game_id);
        if let (Some(nested), Some(top)) = (nested, top) {
            if nested != top {
                return Err(LcuError::Invalid("游戏会话中的对局 ID 不一致".into()));
            }
        }
        Ok(nested.or(top))
    }
}

/// 读取当前游戏会话的正整数对局 ID，不从游戏阶段或其他接口推断。
pub async fn get_current_game_id() -> Result<Option<i64>, LcuError> {
    match optional::<Option<GameflowSession>>("lol-gameflow/v1/session")
        .await?
        .flatten()
    {
        Some(session) => session.current_game_id(),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(raw: Value) -> Result<Option<i64>, LcuError> {
        serde_json::from_value::<GameflowSession>(raw)?.current_game_id()
    }

    #[test]
    fn reads_exact_positive_game_ids() {
        let id = 9_007_199_254_740_993_i64;
        for raw in [
            json!({"gameData":{"gameId":id}}),
            json!({"gameData":{"gameId":id.to_string()},"gameId":id}),
            json!({"gameData":{"gameId":0},"gameId":id.to_string()}),
            json!({"gameData":null,"gameId":id}),
        ] {
            assert_eq!(parse(raw).unwrap(), Some(id));
        }
    }

    #[test]
    fn absent_or_invalid_ids_do_not_identify_a_game() {
        for value in [
            json!(null),
            json!(0),
            json!(-12),
            json!("-12"),
            json!(""),
            json!("unavailable"),
            json!("9223372036854775808"),
            json!(9_223_372_036_854_775_808_u64),
            json!(1.5),
            json!(true),
        ] {
            assert_eq!(parse(json!({"gameData":{"gameId":value}})).unwrap(), None);
        }
        assert_eq!(parse(json!({})).unwrap(), None);
    }

    #[test]
    fn malformed_or_conflicting_sessions_are_errors() {
        for raw in [
            json!({"gameData": []}),
            json!({"errorCode":"RPC_ERROR"}),
            json!({"gameData":{"gameId":7},"gameId":"8"}),
        ] {
            assert!(parse(raw).is_err());
        }
    }
}
