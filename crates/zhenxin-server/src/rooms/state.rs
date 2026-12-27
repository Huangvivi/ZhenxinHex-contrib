use super::MAX_QUEUE;
use crate::error::{ApiError, Result};
use std::collections::{HashMap, HashSet, VecDeque};
use uuid::Uuid;
use zhenxin_core::*;

const SEATS: usize = 10;
const SIDE: usize = 5;
const HOST_OFFLINE_MS: i64 = 15_000;
const HOST_EXPIRE_MS: i64 = 90_000;
const DEPARTURE_MS: i64 = 30_000;
const POSTGAME_MS: i64 = 60_000;
const OFFER_MS: i64 = 30_000;
const SEAT_MS: i64 = 90_000;

pub(super) struct Room {
    pub(super) owner: Uuid,
    pub(super) info: RoomInfo,
    pub(super) last_balance: Option<RoomBalance>,
    last_heartbeat: RoomHeartbeat,
    heartbeat_at: i64,
    protect_until: i64,
    // None 是仍在观战换边的原参赛者，只有真正离房后才设置截止时间。
    held: HashMap<String, Option<i64>>,
    replies: VecDeque<(String, String, bool)>,
}

fn bad(text: &str) -> ApiError {
    ApiError::Bad(text.into())
}
fn conflict(text: &str) -> ApiError {
    ApiError::ConflictMsg(text.into())
}

fn text(value: &str, max: usize) -> bool {
    value.len() <= max && !value.chars().any(char::is_control)
}

pub(super) fn validate_member(member: &LobbyMemberQuery) -> Result<()> {
    if !valid_capture_account(&member.puuid)
        || !text(&member.game_name, 160)
        || !text(&member.tag_line, 40)
    {
        return Err(bad("房间成员账号或名称无效"));
    }
    Ok(())
}

fn accounts(members: &[LobbyMemberQuery]) -> Result<HashSet<&str>> {
    let mut seen = HashSet::with_capacity(members.len());
    for m in members {
        validate_member(m)?;
        if !seen.insert(m.puuid.as_str()) {
            return Err(bad("房间成员账号重复"));
        }
    }
    Ok(seen)
}

pub(super) fn validate_snapshot(h: &RoomHeartbeat) -> Result<()> {
    if !valid_capture_account(&h.lobby_id)
        || !text(&h.name, 160)
        || h.members.len() > SEATS
        || h.spectators.len() > SEATS
        || h.blue.len() > SIDE
        || h.red.len() > SIDE
    {
        return Err(bad("房间标识、名称或人数不符合限制"));
    }
    let players = accounts(&h.members)?;
    let spectators = accounts(&h.spectators)?;
    let mut teams = HashSet::new();
    if !players.is_disjoint(&spectators)
        || h.blue
            .iter()
            .chain(&h.red)
            .any(|id| !players.contains(id.as_str()) || !teams.insert(id))
    {
        return Err(bad("房间队伍有重复账号或引用了非参赛账号"));
    }
    Ok(())
}

pub(super) fn normalize(h: &mut RoomHeartbeat) {
    h.members.sort_unstable_by(|a, b| a.puuid.cmp(&b.puuid));
    h.spectators.sort_unstable_by(|a, b| a.puuid.cmp(&b.puuid));
    h.blue.sort_unstable();
    h.red.sort_unstable();
}

impl Room {
    pub(super) fn new(
        owner: Uuid,
        identity: RoomIdentity,
        mut snapshot: RoomHeartbeat,
        now: i64,
    ) -> Result<Self> {
        normalize(&mut snapshot);
        if snapshot.phase != RoomPhase::Lobby {
            return Err(conflict("只能在大厅阶段发布房间"));
        }
        Ok(Self {
            owner,
            last_heartbeat: snapshot.clone(),
            heartbeat_at: now,
            protect_until: 0,
            held: HashMap::new(),
            replies: VecDeque::new(),
            last_balance: None,
            info: RoomInfo {
                id: Uuid::new_v4().to_string(),
                platform_id: identity.platform_id,
                host: identity.member,
                online: true,
                ever_full: snapshot.members.len() == SEATS,
                snapshot,
                round: 1,
                revision: 1,
                ..Default::default()
            },
        })
    }

    pub(super) fn host(&self, actor: Uuid) -> Result<()> {
        if self.owner == actor {
            Ok(())
        } else {
            Err(ApiError::RoomPermission)
        }
    }

    fn seated(&self, puuid: &str) -> bool {
        self.info.snapshot.members.iter().any(|m| m.puuid == puuid)
    }

    pub(super) fn queued(&self, puuid: &str) -> bool {
        self.info.queue.iter().any(|e| e.member.puuid == puuid)
    }

    pub(super) fn tick(
        &mut self,
        now: i64,
        host_active: bool,
        active_accounts: &HashSet<(&str, &str)>,
    ) -> bool {
        if now - self.heartbeat_at >= HOST_EXPIRE_MS || !host_active {
            return false;
        }
        let online = now - self.heartbeat_at < HOST_OFFLINE_MS;
        let mut changed = self.info.online != online;
        self.info.online = online;
        let before = self.info.queue.len();
        self.info.queue.retain(|e| {
            (e.offer_id.is_none() || e.expires_at > now)
                && active_accounts
                    .contains(&(self.info.platform_id.as_str(), e.member.puuid.as_str()))
        });
        changed |= self.info.queue.len() != before;
        let previous = self.held.len();
        self.held
            .retain(|_, expires| expires.is_none_or(|at| at > now));
        if self.held.len() != previous {
            self.sync_holds();
            changed = true;
        }
        changed |= self.invalidate_plan();
        if changed {
            self.info.revision += 1;
        }
        true
    }

    pub(super) fn sync(&mut self, mut snapshot: RoomHeartbeat, now: i64) -> Result<()> {
        normalize(&mut snapshot);
        if snapshot.seq <= self.last_heartbeat.seq {
            return if snapshot == self.last_heartbeat {
                Ok(())
            } else {
                Err(conflict("心跳序号已过期或被重复使用"))
            };
        }
        let old = &self.info.snapshot;
        let resumed = snapshot.phase == RoomPhase::Lobby
            && matches!(old.phase, RoomPhase::InGame | RoomPhase::Returning);
        if snapshot.lobby_id != old.lobby_id && !resumed {
            return Err(conflict("心跳不属于当前房间"));
        }
        if matches!(old.phase, RoomPhase::InGame | RoomPhase::Returning)
            && snapshot.phase == RoomPhase::Selecting
        {
            return Err(conflict("房间尚未回到大厅"));
        }
        self.heartbeat_at = now;
        self.last_heartbeat = snapshot.clone();
        let mut next = snapshot;
        if next.phase == RoomPhase::Lobby {
            if resumed {
                self.info.round += 1;
                self.protect_until = now + POSTGAME_MS;
                self.info.plan = None;
                self.last_balance = None;
            }
            for m in &old.members {
                if !next.members.iter().any(|p| p.puuid == m.puuid)
                    && !self.info.resting.contains(&m.puuid)
                {
                    self.held.entry(m.puuid.clone()).or_default();
                }
            }
            self.held.retain(|id, deadline| {
                if next.members.iter().any(|m| &m.puuid == id) {
                    return false;
                }
                if next.spectators.iter().any(|m| &m.puuid == id) {
                    *deadline = None;
                } else {
                    deadline.get_or_insert(now + DEPARTURE_MS);
                }
                true
            });
            // 直接入座的替补已占用一个空位，优先释放离房者的保留位。
            let empty = SEATS.saturating_sub(next.members.len());
            if self.held.len() > empty {
                let mut deadlines: Vec<_> = self
                    .held
                    .iter()
                    .map(|(id, &expires)| (expires.unwrap_or(i64::MAX), id.clone()))
                    .collect();
                deadlines.sort_unstable();
                for (_, id) in deadlines.into_iter().take(self.held.len() - empty) {
                    self.held.remove(&id);
                }
            }
        } else {
            // LCU can disappear or return a partial roster during gameflow transitions.
            next.members.clone_from(&old.members);
            next.blue.clone_from(&old.blue);
            next.red.clone_from(&old.red);
            next.spectators.clone_from(&old.spectators);
        }
        let changed = !self.info.online || resumed || !same_snapshot(old, &next);
        self.sync_holds();
        self.info.online = true;
        self.info.ever_full |= next.members.len() == SEATS;
        self.info.snapshot = next;
        let before = self.info.queue.len();
        self.info.queue.retain(|e| {
            !self
                .info
                .snapshot
                .members
                .iter()
                .any(|m| m.puuid == e.member.puuid)
        });
        let before_rest = self.info.resting.len();
        self.info
            .resting
            .retain(|p| self.info.snapshot.members.iter().any(|m| &m.puuid == p));
        let plan_changed = self.invalidate_plan();
        let offers_changed = self.limit_offers();
        if changed
            || before != self.info.queue.len()
            || before_rest != self.info.resting.len()
            || plan_changed
            || offers_changed
        {
            self.info.revision += 1;
        }
        self.auto_call(now);
        Ok(())
    }

    fn sync_holds(&mut self) {
        self.info.held.clear();
        self.info.held.extend(self.held.keys().cloned());
        self.info.held.sort_unstable();
    }

    fn invalidate_plan(&mut self) -> bool {
        let Some(shared) = &self.info.plan else {
            return false;
        };
        let players = &self.info.snapshot.members;
        if players
            .iter()
            .all(|m| shared.accounts.values().any(|id| *id == m.puuid))
            && shared
                .accounts
                .values()
                .all(|id| self.held.contains_key(id) || self.seated(id))
        {
            return false;
        }
        self.info.plan = None;
        self.last_balance = None;
        true
    }

    pub(super) fn check_balance(&self, req: &RoomBalance) -> Result<()> {
        if self.info.round != req.round
            || self.info.revision != req.revision
            || self.info.snapshot.phase != RoomPhase::Lobby
            || !self.info.online
        {
            return Err(conflict("房间局次、版本或阶段已变化，请刷新后重试"));
        }
        let r = &req.request;
        let c = &r.constraints;
        if !valid_capture_account(&r.run_id)
            || r.roster_revision < 0
            || !can_balance_size(r.members.len())
            || r.adjustments.len() > SEATS
            || c.same_team.len() > 45
            || c.split_pairs.len() > 45
            || c.locked_blue.len() > SIDE
            || c.locked_red.len() > SIDE
            || req.index.is_some_and(|i| i >= 252)
            || r.adjustments
                .keys()
                .chain(&c.locked_blue)
                .chain(&c.locked_red)
                .map(String::as_str)
                .chain(
                    c.same_team
                        .iter()
                        .chain(&c.split_pairs)
                        .flat_map(|(a, b)| [a.as_str(), b.as_str()]),
                )
                .any(|id| !valid_capture_account(id))
        {
            return Err(bad("分队请求参数无效或超出限制"));
        }
        let wanted = accounts(&r.members)?;
        if wanted.len() != self.info.snapshot.members.len()
            || !self
                .info
                .snapshot
                .members
                .iter()
                .all(|m| wanted.contains(m.puuid.as_str()))
        {
            return Err(conflict("分队账号必须与当前参赛阵容一致"));
        }
        Ok(())
    }

    fn capacity(&self) -> usize {
        SEATS.saturating_sub(self.info.snapshot.members.len() + self.held.len())
    }

    fn limit_offers(&mut self) -> bool {
        // Unmanaged joins can consume reserved slots. Keep older (and already accepted)
        // offers first, and return displaced entries to their original place in line.
        let mut left = self.capacity();
        let mut changed = false;
        for accepted in [true, false] {
            for e in self
                .info
                .queue
                .iter_mut()
                .filter(|e| e.offer_id.is_some() && e.accepted == accepted)
            {
                if left != 0 {
                    left -= 1;
                } else {
                    e.offer_id = None;
                    e.accepted = false;
                    e.expires_at = 0;
                    changed = true;
                }
            }
        }
        changed
    }

    fn can_call(&self, now: i64) -> bool {
        self.info.online
            && self.info.snapshot.phase == RoomPhase::Lobby
            && now >= self.protect_until
    }

    pub(super) fn auto_call(&mut self, now: i64) {
        if self.info.ever_full && self.can_call(now) {
            self.fill(now);
        }
    }

    pub(super) fn call(&mut self, now: i64) -> Result<()> {
        if !self.can_call(now) {
            return Err(conflict("当前阶段不能叫号"));
        }
        self.fill(now);
        Ok(())
    }

    fn fill(&mut self, now: i64) {
        let reserved = self
            .info
            .queue
            .iter()
            .filter(|e| e.offer_id.is_some())
            .count();
        let free = self.capacity().saturating_sub(reserved);
        let mut changed = false;
        for entry in self
            .info
            .queue
            .iter_mut()
            .filter(|e| e.offer_id.is_none())
            .take(free)
        {
            entry.offer_id = Some(Uuid::new_v4().to_string());
            entry.expires_at = now + OFFER_MS;
            changed = true;
        }
        if changed {
            self.info.revision += 1;
        }
    }

    pub(super) fn enqueue(&mut self, member: LobbyMemberQuery, now: i64) -> Result<()> {
        if self.queued(&member.puuid) {
            return Ok(());
        }
        if self.seated(&member.puuid) || self.held.contains_key(&member.puuid) {
            return Err(conflict("已在该房间占有席位"));
        }
        if self.info.queue.len() >= MAX_QUEUE {
            return Err(ApiError::RoomCapacity);
        }
        self.info.queue.push(RoomQueueEntry {
            member,
            ..Default::default()
        });
        self.info.revision += 1;
        self.auto_call(now);
        Ok(())
    }

    pub(super) fn leave(&mut self, puuid: &str, now: i64) {
        let before = self.info.queue.len();
        self.info.queue.retain(|e| e.member.puuid != puuid);
        if before != self.info.queue.len() {
            self.info.revision += 1;
        }
        self.auto_call(now);
    }

    pub(super) fn rest(&mut self, req: RoomRest, now: i64) -> Result<()> {
        if !valid_capture_account(&req.puuid) {
            return Err(bad("休息账号无效"));
        }
        if req.round != self.info.round {
            return Err(conflict("房间已进入下一局"));
        }
        let resting = self.info.resting.contains(&req.puuid);
        if req.resting == resting {
            return Ok(());
        }
        if !self.seated(&req.puuid) && !self.held.contains_key(&req.puuid) {
            return Err(conflict("该账号没有该房间的席位"));
        }
        if req.resting {
            if self.held.remove(&req.puuid).is_some() {
                self.sync_holds();
            }
            if self.seated(&req.puuid) {
                self.info.resting.push(req.puuid);
                self.info.resting.sort_unstable();
            }
        } else {
            self.info.resting.retain(|p| p != &req.puuid);
        }
        self.invalidate_plan();
        self.info.revision += 1;
        self.auto_call(now);
        Ok(())
    }

    pub(super) fn offer(&mut self, puuid: &str, req: RoomOfferReply, now: i64) -> Result<()> {
        if req.offer_id.len() != 36 || Uuid::parse_str(&req.offer_id).is_err() {
            return Err(bad("叫号标识无效"));
        }
        if let Some((_, owner, accepted)) = self
            .replies
            .iter()
            .rev()
            .find(|(id, _, _)| id == &req.offer_id)
        {
            if owner != puuid {
                return Err(ApiError::RoomPermission);
            }
            // A confirmed candidate may still decline and release the reservation.
            if *accepted == req.accept {
                return Ok(());
            }
        }
        let i = self
            .info
            .queue
            .iter()
            .position(|e| e.offer_id.as_deref() == Some(&req.offer_id))
            .ok_or_else(|| conflict("叫号已失效"))?;
        if self.info.queue[i].member.puuid != puuid {
            return Err(ApiError::RoomPermission);
        }
        if req.accept {
            if !self.can_call(now) {
                return Err(conflict("当前阶段不能确认叫号"));
            }
            self.info.queue[i].accepted = true;
            self.info.queue[i].expires_at = now + SEAT_MS;
        } else {
            self.info.queue.remove(i);
        }
        if self.replies.len() == 128 {
            self.replies.pop_front();
        }
        self.replies
            .push_back((req.offer_id, puuid.to_owned(), req.accept));
        self.info.revision += 1;
        self.auto_call(now);
        Ok(())
    }
}

fn same_snapshot(a: &RoomHeartbeat, b: &RoomHeartbeat) -> bool {
    a.lobby_id == b.lobby_id
        && a.name == b.name
        && a.phase == b.phase
        && a.members == b.members
        && a.blue == b.blue
        && a.red == b.red
        && a.spectators == b.spectators
}
