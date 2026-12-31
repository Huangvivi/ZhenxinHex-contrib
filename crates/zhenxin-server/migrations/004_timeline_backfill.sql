-- 只跟踪时间线补采，不继承 V2 明细补采次数，也不改写历史评分输入。
CREATE TABLE IF NOT EXISTS timeline_backfill_attempts (
    platform_id TEXT NOT NULL,
    game_id INTEGER NOT NULL,
    attempts INTEGER NOT NULL CHECK (attempts BETWEEN 1 AND 3),
    PRIMARY KEY (platform_id, game_id),
    FOREIGN KEY (platform_id, game_id) REFERENCES matches(platform_id, game_id) ON DELETE CASCADE
);
