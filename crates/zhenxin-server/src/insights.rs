//! 名单连接标识、登录账号敌友统计及全服自定义战报。只读生效批次和已发布的查询投影。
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

pub fn matchups(db: &Connection, puuid: &str) -> Result<MatchupsResponse> {
    check_account(puuid)?;
    let current = db::active(db)?;
    // 自己仅取当前账号，剔除已纠正为他人的借号局。对方按正式主体合并多账号。
    let players = db::rows(
        db,
        "SELECT s.subject_id, s.is_member, s.display_name,
                count(*) FILTER (WHERE me.team_id=t.team_id),
                count(*) FILTER (WHERE me.team_id=t.team_id AND me.win),
                count(*) FILTER (WHERE me.team_id<>t.team_id),
                count(*) FILTER (WHERE me.team_id<>t.team_id AND me.win)
         FROM match_participants me
         JOIN rating_events mine ON mine.run_id=?1 AND mine.platform_id=me.platform_id
             AND mine.game_id=me.game_id AND mine.participant_id=me.participant_id
         JOIN rating_events peer ON peer.run_id=mine.run_id AND peer.platform_id=mine.platform_id
             AND peer.game_id=mine.game_id AND peer.subject_id<>mine.subject_id
         JOIN match_participants t ON t.platform_id=peer.platform_id AND t.game_id=peer.game_id
             AND t.participant_id=peer.participant_id
         JOIN rating_subjects s ON s.run_id=peer.run_id AND s.subject_id=peer.subject_id
         WHERE me.puuid=?2 AND mine.subject_id=coalesce(
             (SELECT subject_id FROM subject_accounts WHERE run_id=?1 AND puuid=?2), 'guest:'||?2)
         GROUP BY s.subject_id ORDER BY count(*) DESC,s.display_name,s.subject_id",
        params![current.id, puuid],
        |row| {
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
        },
    )?;
    Ok(MatchupsResponse {
        run_id: current.id,
        rule_version: current.rule,
        roster_revision: current.roster_revision,
        players,
    })
}

// 用 EXISTS 而不是联接展开分页，避免同一场多人命中关键字时重复计数。
const CUSTOM_FILTER: &str = "
    FROM matches m JOIN match_decisions d ON d.run_id=?1 AND d.platform_id=m.platform_id AND d.game_id=m.game_id
    WHERE m.game_type='CUSTOM_GAME' COLLATE NOCASE
      AND (?2 IS NULL OR json_extract(d.decision_json,'$.status')=?2)
      AND (?3 IS NULL OR m.game_creation_ms>=?3)
      AND (?4='' OR instr(cast(m.game_id AS TEXT),?4)>0 OR instr(lower(m.game_mode),?4)>0
        OR instr(lower(m.platform_id),?4)>0
        OR EXISTS (SELECT 1 FROM match_participants t
            JOIN rating_subjects s ON s.run_id=d.run_id AND s.subject_id=t.resolved_player_id
            WHERE t.platform_id=m.platform_id AND t.game_id=m.game_id AND instr(lower(s.display_name),?4)>0)
        OR EXISTS (SELECT 1 FROM json_each(m.raw_detail_json,'$.participants') j
            WHERE instr(lower(json_extract(j.value,'$.gameName')||'#'||json_extract(j.value,'$.tagLine')),?4)>0))";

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
    let total_matches = db.query_row(
        &format!("SELECT count(*) {CUSTOM_FILTER}"),
        params![current.id, status, query.since_ms, keyword],
        |r| db::read_count(r, 0),
    )?;
    let mut stmt = db.prepare_cached(&format!(
        "SELECT m.raw_detail_json, d.decision_json,
            (SELECT json_group_object(t.participant_id,s.display_name) FROM match_participants t
             JOIN rating_subjects s ON s.run_id=d.run_id AND s.subject_id=t.resolved_player_id
             WHERE t.platform_id=m.platform_id AND t.game_id=m.game_id)
         {CUSTOM_FILTER} ORDER BY m.game_creation_ms DESC,m.game_id DESC,m.platform_id DESC LIMIT ?5 OFFSET ?6"))?;
    let mut rows = stmt.query(params![
        current.id,
        status,
        query.since_ms,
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
    let mut winning_team = None;
    let mut consistent = true;
    for p in game.participants {
        let (team, other) = match p.team_id {
            100 => (&mut blue, 200),
            200 => (&mut red, 100),
            _ => {
                consistent = false;
                continue;
            }
        };
        let winner = if p.win { p.team_id } else { other };
        consistent &= winning_team.get_or_insert(winner) == &winner;
        team.push(names.remove(&p.participant_id).unwrap_or_else(|| {
            if p.game_name.is_empty() {
                format!("访客 {}", p.participant_id)
            } else {
                p.game_name
            }
        }));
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
        winning_team,
    }
}
