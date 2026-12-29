-- 仅记录客户端曾报告的登录账号，不代表在线，不参与名单、评分或房间会话。
CREATE TABLE IF NOT EXISTS client_accounts (puuid TEXT PRIMARY KEY NOT NULL) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS custom_match_history
    ON matches(game_creation_ms DESC, game_id DESC, platform_id DESC)
    WHERE game_type = 'CUSTOM_GAME' COLLATE NOCASE;
