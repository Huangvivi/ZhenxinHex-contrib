//! 名单自报标识、登录账号敌友统计及全服自定义战报。只读生效批次和已发布的查询投影。
use crate::{
    db,
    error::{ApiError, Result},
};
use rusqlite::{params, Connection};
use std::collections::HashMap;
use zhenxin_core::*;

fn check_account(puuid: &str) -> Result<()> {
    if !valid_capture_account(puuid) {
        return Err(ApiError::Bad("登录账号标识无效".into()));
    }
    Ok(())
}

pub fn client_seen(db: &Connection, puuid: &str) -> Result<()> {
    check_account(puuid)?;
    db.execute(
        "INSERT OR IGNORE INTO client_accounts(puuid) VALUES(?1)",
        [puuid],
    )?;
    Ok(())
}

fn stats(games: usize, wins: usize) -> MatchupStats {
    MatchupStats {
        games,
        wins,
        win_rate: if games == 0 {
            None
        } else {
            Some(wins as f64 / games as f64)
        },
    }
}

// SQLite 未执行 ANALYZE 时也要从登录账号的少量记录出发，再按单局查找双方事件。
const MATCHUPS_SQL: &str = "
    SELECT s.subject_id, s.is_member, s.display_name,
           count(*) FILTER (WHERE me.team_id=t.team_id),
           count(*) FILTER (WHERE me.team_id=t.team_id AND me.win),
           count(*) FILTER (WHERE me.team_id<>t.team_id),
           count(*) FILTER (WHERE me.team_id<>t.team_id AND me.win)
    FROM match_participants me INDEXED BY participant_account
    CROSS JOIN rating_events mine ON mine.run_id=?1 AND mine.platform_id=me.platform_id
        AND mine.game_id=me.game_id AND mine.participant_id=me.participant_id
    CROSS JOIN rating_events peer ON peer.run_id=mine.run_id AND peer.platform_id=mine.platform_id
        AND peer.game_id=mine.game_id AND peer.subject_id<>mine.subject_id
    CROSS JOIN match_participants t ON t.platform_id=peer.platform_id AND t.game_id=peer.game_id
        AND t.participant_id=peer.participant_id
    CROSS JOIN rating_subjects s ON s.run_id=peer.run_id AND s.subject_id=peer.subject_id
    WHERE me.puuid=?2 AND mine.subject_id=coalesce(
        (SELECT subject_id FROM subject_accounts WHERE run_id=?1 AND puuid=?2), 'guest:'||?2)
    GROUP BY s.subject_id ORDER BY count(*) DESC,s.display_name,s.subject_id";

pub fn matchups(db: &Connection, puuid: &str) -> Result<MatchupsResponse> {
    check_account(puuid)?;
    let current = db::active(db)?;
    if current.rule == crate::publication::LEGACY {
        return Err(ApiError::LegacySnapshotUnsupported);
    }
    // 自己仅取当前账号，剔除已纠正为他人的借号局。对方按正式主体合并多账号。
    let players = db::rows(db, MATCHUPS_SQL, params![current.id, puuid], |row| {
        let id: String = row.get(0)?;
        let member: bool = row.get(1)?;
        // 临时访客不关联到借出的账号，也不暴露内部主体标识。
        let guest_puuid = id
            .strip_prefix("guest:")
            .filter(|p| !member && valid_capture_account(p))
            .map(str::to_owned);
        Ok(PlayerMatchup {
            player_id: member.then_some(id),
            guest_puuid,
            display_name: row.get(2)?,
            ally: stats(db::read_count(row, 3)?, db::read_count(row, 4)?),
            enemy: stats(db::read_count(row, 5)?, db::read_count(row, 6)?),
        })
    })?;
    Ok(MatchupsResponse {
        run_id: current.id,
        rule_version: current.rule,
        roster_revision: current.roster_revision,
        players,
    })
}

// 投影与搜索共用同一份槽位解析。纠正表只在正式发布时切换；纠正后即使没有
// 主体快照（例如未计分的临时访客），也不能回退到被借用账号的名字或 Riot ID。
// 稳定访客可能已没有计分样本。仅在缺少名称时按账号索引找本人最近的已发布修订，
// 跳过本人账号借给别人的场次，不改评分表，也不要求旧库重放。
const CUSTOM_SEATS: &str = "
    SELECT t.participant_id AS slot,
           CASE WHEN i.subject_id LIKE 'guest:temporary:%' THEN '单局临时访客'
                WHEN i.subject_id LIKE 'guest:%' THEN coalesce(nullif(s.display_name,'访客'), (
                    SELECT json_extract(seat.value,'$.gameName') ||
                           coalesce('#' || nullif(json_extract(seat.value,'$.tagLine'),''),'')
                    FROM match_participants own INDEXED BY participant_account
                    CROSS JOIN match_decisions published ON published.run_id=d.run_id
                        AND published.platform_id=own.platform_id AND published.game_id=own.game_id
                    CROSS JOIN match_revisions r ON r.id=published.revision_id
                    CROSS JOIN json_each(r.payload_json,'$.participants') seat
                        ON json_extract(seat.value,'$.participantId')=own.participant_id
                    LEFT JOIN match_identity_overrides assigned ON assigned.platform_id=own.platform_id
                        AND assigned.game_id=own.game_id AND assigned.participant_id=own.participant_id
                    WHERE own.puuid=substr(i.subject_id,7)
                        AND json_extract(seat.value,'$.puuid')=own.puuid
                        AND (assigned.subject_id IS NULL OR assigned.subject_id=i.subject_id)
                        AND NOT EXISTS (SELECT 1 FROM json_each(published.decision_json,'$.reasonCodes')
                                        WHERE value='PENDING_HISTORY')
                        AND json_extract(seat.value,'$.gameName')<>''
                    ORDER BY json_extract(r.payload_json,'$.gameCreationMs') DESC,
                             own.game_id DESC,own.platform_id DESC LIMIT 1), '访客')
                WHEN i.subject_id IS NOT NULL THEN coalesce(s.display_name, '访客')
                ELSE coalesce(s.display_name, nullif(json_extract(j.value,'$.gameName'),''),
                              '访客 '||t.participant_id) END AS name,
           CASE WHEN i.subject_id IS NULL AND json_extract(j.value,'$.gameName')<>'' THEN
               json_extract(j.value,'$.gameName') ||
               coalesce('#' || nullif(json_extract(j.value,'$.tagLine'),''),'') END AS riot_id
    FROM json_each(m.raw_detail_json,'$.participants') j
    CROSS JOIN match_participants t ON t.platform_id=m.platform_id AND t.game_id=m.game_id
        AND t.participant_id=json_extract(j.value,'$.participantId')
    LEFT JOIN match_identity_overrides i USING(platform_id,game_id,participant_id)
    LEFT JOIN rating_subjects s ON s.run_id=d.run_id AND s.subject_id=coalesce(i.subject_id,t.resolved_player_id)";

// 先按自定义战报时间索引遍历，再查对应批次的判定，避免全批次排序。EXISTS 不展开多人命中的对局。
fn custom_filter() -> String {
    format!("
    FROM matches m INDEXED BY custom_match_history
    CROSS JOIN match_decisions d ON d.run_id=?1 AND d.platform_id=m.platform_id AND d.game_id=m.game_id
    WHERE m.game_type='CUSTOM_GAME' COLLATE NOCASE
      AND (?2 IS NULL OR json_extract(d.decision_json,'$.status')=?2)
      AND m.game_creation_ms>=?3
      AND (?4='' OR instr(cast(m.game_id AS TEXT),?4)>0 OR instr(lower(m.game_mode),?4)>0
        OR instr(lower(m.platform_id),?4)>0
        OR EXISTS (SELECT 1 FROM ({CUSTOM_SEATS})
            WHERE instr(lower(name),?4)>0 OR instr(lower(riot_id),?4)>0))")
}

fn custom_page_sql(filter: &str) -> String {
    format!("SELECT m.raw_detail_json, d.decision_json,
            (SELECT json_group_object(slot,name) FROM ({CUSTOM_SEATS}))
         {filter} ORDER BY m.game_creation_ms DESC,m.game_id DESC,m.platform_id DESC LIMIT ?5 OFFSET ?6")
}

pub fn custom_matches(db: &Connection, query: CustomMatchQuery) -> Result<CustomMatchesResponse> {
    let current = db::active(db)?;
    let page = query.page.max(1);
    let page_size = query.page_size.unwrap_or(20).clamp(1, 100);
    let offset = (page - 1)
        .checked_mul(page_size)
        .and_then(|n| i64::try_from(n).ok())
        .ok_or_else(|| ApiError::Bad("页码过大".into()))?;
    let keyword = query.keyword.trim().to_ascii_lowercase();
    if keyword.len() > 256 {
        return Err(ApiError::Bad("搜索关键词过长".into()));
    }
    let status = query.status.map(|s| match s {
        RatingStatus::Rated => "rated",
        RatingStatus::Archived => "archived",
        RatingStatus::Review => "review",
    });
    let since_ms = query.since_ms.unwrap_or(i64::MIN);
    let filter = custom_filter();
    let total_matches = db.query_row(
        &format!("SELECT count(*) {filter}"),
        params![current.id, status, since_ms, keyword],
        |r| db::read_count(r, 0),
    )?;
    let mut stmt = db.prepare_cached(&custom_page_sql(&filter))?;
    let mut rows = stmt.query(params![
        current.id,
        status,
        since_ms,
        keyword,
        db::sql_count(page_size)?,
        offset
    ])?;
    let mut matches = Vec::new();
    while let Some(row) = rows.next()? {
        let game: MatchIngestPayload = serde_json::from_str(&row.get::<_, String>(0)?)?;
        let decision: MatchDecision = serde_json::from_str(&row.get::<_, String>(1)?)?;
        let names: HashMap<i32, String> = serde_json::from_str(&row.get::<_, String>(2)?)?;
        matches.push(summary(game, decision.status, names));
    }
    Ok(CustomMatchesResponse {
        run_id: current.id,
        rule_version: current.rule,
        roster_revision: current.roster_revision,
        total_matches,
        page,
        page_size,
        matches,
    })
}

fn summary(
    game: MatchIngestPayload,
    status: RatingStatus,
    mut names: HashMap<i32, String>,
) -> CustomMatchSummary {
    let mut blue = Vec::new();
    let mut red = Vec::new();
    let mut other = Vec::new();
    let mut winning_team = None;
    let mut consistent = true;
    for p in game.participants {
        let name = names
            .remove(&p.participant_id)
            .unwrap_or_else(|| format!("访客 {}", p.participant_id));
        let opponent = match p.team_id {
            100 => {
                blue.push(name);
                200
            }
            200 => {
                red.push(name);
                100
            }
            _ => {
                other.push(name);
                consistent = false;
                continue;
            }
        };
        if p.capture.win.available() {
            let winner = if p.win { p.team_id } else { opponent };
            consistent &= winning_team.get_or_insert(winner) == &winner;
        } else {
            consistent = false;
        }
    }
    if !consistent || blue.is_empty() || red.is_empty() {
        winning_team = None;
    }
    CustomMatchSummary {
        platform_id: game.platform_id,
        game_id: game.game_id,
        game_creation_ms: game.game_creation_ms,
        game_duration: game.game_duration,
        game_mode: game.game_mode,
        status,
        blue,
        red,
        other,
        winning_team,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_use_time_and_account_indexes_without_analyze() {
        let db = Connection::open_in_memory().unwrap();
        for migration in [
            include_str!("../migrations/001_init.sql"),
            include_str!("../migrations/002_rating_v2.sql"),
            include_str!("../migrations/003_client_accounts.sql"),
        ] {
            db.execute_batch(migration).unwrap();
        }
        let explain = |sql: &str| {
            let mut stmt = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let args = rusqlite::params_from_iter(vec![0; stmt.parameter_count()]);
            stmt.query_map(args, |r| {
                Ok(format!(
                    "{}:{}",
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(3)?
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
            .join("\n")
        };
        let page = explain(&custom_page_sql(&custom_filter()));
        // 主分页不能排序全服历史；缺失快照的访客只在账号索引命中的本人历史中取最新一行。
        assert!(
            page.contains("SEARCH own USING INDEX participant_account (puuid=?)"),
            "{page}"
        );
        assert!(
            page.contains("custom_match_history")
                && !page
                    .lines()
                    .any(|line| line.starts_with("0:") && line.contains("TEMP B-TREE")),
            "{page}"
        );
        let peers = explain(MATCHUPS_SQL);
        assert!(peers.contains("participant_account (puuid=?)"), "{peers}");
        assert!(
            peers.lines().any(|line| line.contains("SEARCH peer ")
                && line.contains("platform_id=? AND game_id=?")),
            "{peers}"
        );
    }
}
