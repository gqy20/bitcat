//! 外部编码 Agent 的会话看管线程。
//!
//! DSH 本地日志和各连接脚本共享会话更新、持久化与通知入口。
//! 本模块在本地 TCP 端口接收 Claude Code、Codex、ZCode、pi 和 opencode 事件，
//! 按 core 的来源与可见性策略生成 `AgentSession` 快照，并向宠物事件总线发低频提醒。
//! 提供方内部请求默认不进入快照、通知或忙碌状态；模块不处理 hook 安装，也不回写权限决策。

use bitcat_core::agent_nudge::{AgentNudge, AgentNudgeDecision, AgentNudgeKind, AgentNudgePolicy};
use bitcat_core::agent_session::{
    apply_session_event, sort_sessions, AgentSession, AgentSessionEvent, AgentSessionOrigin,
    AgentSessionView, AgentSource, AgentStatus,
};
use bitcat_core::app_settings::{AgentWatchSettings, AppSettings};
use bitcat_core::claude_code::{is_codex_internal_prompt, ClaudeHookEvent};
use bitcat_core::pet_event::PetEvent;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager};
use tracing::{debug, info, warn};

use crate::remote_endpoint::RemoteInstallInfo;

pub const DEFAULT_AGENT_MONITOR_PORT: u16 = 5342;
pub const DEFAULT_AGENT_VIEW_PORT: u16 = 5344;
const MAX_HOOK_PAYLOAD_BYTES: u64 = 512 * 1024;
const SESSION_SNAPSHOT_LOG_INTERVAL_MS: u64 = 60_000;
const NUDGE_SKIP_LOG_INTERVAL_MS: u64 = 60_000;
/// 恢复的会话超过该时长没有事件就丢弃：陈旧会话不如让下一个事件重建。
const RESTORE_MAX_AGE_MS: u64 = 30 * 60 * 1000;
/// 远程设备超过该时长没有新事件，展示层降级为「连接中断」，不再当作活跃任务。
const REMOTE_CONNECTION_STALE_MS: u64 = 5 * 60 * 1000;
/// 活跃主会话（Working/ToolRunning/Compacting）沉默超过该时长视为僵尸。
/// hook 是单向一次性连接，完成事件丢失后没有对账机制，必须有兜底上限。
const ACTIVE_SILENCE_LIMIT_MS: u64 = 6 * 60 * 60 * 1000;
/// 后台子代理生命周期短、事件密集，沉默 1 小时即视为僵尸。
const BACKGROUND_ACTIVE_SILENCE_LIMIT_MS: u64 = 60 * 60 * 1000;
/// Waiting 会话沉默上限放宽到 7 天：权限提示可能挂一个周末。
const WAITING_SILENCE_LIMIT_MS: u64 = 7 * 24 * 60 * 60 * 1000;
/// 定时清扫间隔。
const SWEEP_INTERVAL: Duration = Duration::from_secs(60);
/// 状态文件名（位于 ~/.bitcat/logs/）。
const AGENT_WATCH_STATE_FILE: &str = "agent_watch_state.json";
const AGENT_WATCH_STATE_VERSION: u32 = 2;
/// 未提升的内部请求只保留短时间用于诊断，不长期占据会话表。
const INTERNAL_SILENCE_LIMIT_MS: u64 = 30 * 60 * 1000;

/// Claude Code 看管共享状态。
pub struct SharedAgentMonitor {
    sessions: Mutex<HashMap<String, AgentSession>>,
    unconfirmed: Mutex<HashSet<String>>,
    nudge_policy: Mutex<AgentNudgePolicy>,
    event_count: Mutex<u64>,
    last_event_at_ms: Mutex<Option<u64>>,
    recent_events: Mutex<RecentAgentEvents>,
    last_persist_at: Mutex<Option<std::time::Instant>>,
    last_session_snapshot_log_at_ms: Mutex<Option<u64>>,
    nudge_skip_log_at_ms: Mutex<HashMap<String, u64>>,
    /// 用户「已查看」标记时间戳。抑制同一注意力 episode 的重复提醒与卡片占位，
    /// 直到出现更新的待处理/失败 episode 才解除（见 clear_ack_if_new_episode）。
    ack_at_ms: Mutex<HashMap<String, u64>>,
}

impl Default for SharedAgentMonitor {
    fn default() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            unconfirmed: Mutex::new(HashSet::new()),
            nudge_policy: Mutex::new(AgentNudgePolicy::new()),
            event_count: Mutex::new(0),
            last_event_at_ms: Mutex::new(None),
            recent_events: Mutex::new(RecentAgentEvents::default()),
            last_persist_at: Mutex::new(None),
            last_session_snapshot_log_at_ms: Mutex::new(None),
            nudge_skip_log_at_ms: Mutex::new(HashMap::new()),
            ack_at_ms: Mutex::new(HashMap::new()),
        }
    }
}

#[derive(Default)]
struct RecentAgentEvents {
    order: VecDeque<(String, u64)>,
    seen: HashSet<String>,
}

impl RecentAgentEvents {
    fn should_accept(&mut self, fingerprint: String, now_ms: u64) -> bool {
        const WINDOW_MS: u64 = 1_500;
        const MAX_RECENT: usize = 256;

        while let Some((old, at_ms)) = self.order.front() {
            if now_ms.saturating_sub(*at_ms) <= WINDOW_MS && self.order.len() <= MAX_RECENT {
                break;
            }
            let old = old.clone();
            self.order.pop_front();
            self.seen.remove(&old);
        }

        if self.seen.contains(&fingerprint) {
            return false;
        }
        self.seen.insert(fingerprint.clone());
        self.order.push_back((fingerprint, now_ms));
        true
    }
}

/// 前端会话列表快照。
#[derive(Debug, Clone, Serialize)]
pub struct AgentSessionsSnapshot {
    pub sessions: Vec<AgentSessionView>,
    pub primary: Option<AgentSessionView>,
    pub generated_at_ms: u64,
    pub monitor_port: u16,
    pub view_port: u16,
    pub event_count: u64,
    pub last_event_at_ms: Option<u64>,
    pub log_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct AgentNudgeLogRecord {
    seq: u64,
    at_ms: u64,
    session_id: String,
    kind: String,
    decision: String,
    status: String,
    reason: Option<String>,
    message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeviceSummary {
    pub machine: String,
    pub session_count: usize,
    pub active_count: usize,
    pub last_updated_at_ms: u64,
    pub stale: bool,
}

impl SharedAgentMonitor {
    /// 创建并从状态文件恢复最近会话（应用启动入口）。
    pub fn restore_default() -> Self {
        let monitor = Self::default();
        monitor.restore_sessions(now_ms());
        monitor
    }

    pub fn snapshot(&self, now_ms: u64) -> Result<AgentSessionsSnapshot, String> {
        let sessions = self
            .sessions
            .lock()
            .map_err(|e| format!("agent sessions lock poisoned: {e}"))?;
        let event_count = *self
            .event_count
            .lock()
            .map_err(|e| format!("agent event count lock poisoned: {e}"))?;
        let last_event_at_ms = *self
            .last_event_at_ms
            .lock()
            .map_err(|e| format!("agent last event lock poisoned: {e}"))?;
        let mut snapshot = snapshot_from_sessions(
            sort_sessions(sessions.values().cloned().collect()),
            now_ms,
            event_count,
            last_event_at_ms,
        );
        self.apply_ack_quiet(&mut snapshot);
        Ok(snapshot)
    }

    fn next_event_seq(&self, now_ms: u64) -> Result<u64, String> {
        let mut count = self
            .event_count
            .lock()
            .map_err(|e| format!("agent event count lock poisoned: {e}"))?;
        *count = count.saturating_add(1);
        *self
            .last_event_at_ms
            .lock()
            .map_err(|e| format!("agent last event lock poisoned: {e}"))? = Some(now_ms);
        Ok(*count)
    }

    /// 标记会话「已查看」：隐藏卡片并抑制重复提醒，直到新的待处理/失败 episode。
    fn acknowledge(&self, session_id: &str, now_ms: u64) {
        if let Ok(mut ack) = self.ack_at_ms.lock() {
            ack.insert(session_id.to_string(), now_ms);
        }
    }

    fn is_acknowledged(&self, session_id: &str) -> bool {
        self.ack_at_ms
            .lock()
            .map(|ack| ack.contains_key(session_id))
            .unwrap_or(false)
    }

    /// 出现比标记更新的待处理/失败 episode 时解除「已查看」，让卡片重新浮现并提醒。
    fn clear_ack_if_new_episode(&self, session_id: &str, status_changed_at_ms: u64) {
        if let Ok(mut ack) = self.ack_at_ms.lock() {
            if ack
                .get(session_id)
                .is_some_and(|at| status_changed_at_ms > *at)
            {
                ack.remove(session_id);
            }
        }
    }

    /// 已查看的会话在快照里置 quiet：浮窗/徽章不再占位，但保留在 monitor 以抑制提醒。
    fn apply_ack_quiet(&self, snapshot: &mut AgentSessionsSnapshot) {
        let Ok(ack) = self.ack_at_ms.lock() else {
            return;
        };
        let pending = self.unconfirmed.lock().ok();
        for view in &mut snapshot.sessions {
            if pending
                .as_ref()
                .is_some_and(|set| set.contains(&view.session_id))
                && !view.connection_stale
            {
                view.connection_stale = true;
                view.display.tone = "muted".into();
                view.display.headline = "待确认".into();
                view.display.detail = "等待任务更新".into();
            }
            if ack.contains_key(&view.session_id) {
                view.display.quiet = true;
            }
        }
        snapshot.primary = snapshot
            .sessions
            .iter()
            .find(|v| {
                !v.display.quiet
                    && !v.connection_stale
                    && (!v.background || v.parent_session_id.is_none())
            })
            .cloned();
    }

    /// 启动时从状态文件恢复最近的会话，避免 bitcat 重启后运行中的任务"失联"。
    /// 使用统一的过期规则（含活跃会话的沉默上限），解析失败时静默跳过。
    pub fn restore_sessions(&self, now_ms: u64) {
        let Some(dir) = log_dir() else {
            return;
        };
        let path = dir.join(AGENT_WATCH_STATE_FILE);
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return;
        };
        let Ok(mut state) = serde_json::from_str::<AgentWatchPersistedState>(&raw) else {
            warn!(path = %path.display(), "agent watch state 文件解析失败，跳过恢复");
            return;
        };
        let migrated = migrate_agent_watch_state(&mut state);
        if migrated {
            let backup = path.with_extension(format!("json.bak-{now_ms}"));
            if let Err(error) = std::fs::write(&backup, &raw) {
                warn!(path = %backup.display(), %error, "backup agent watch state before migration failed");
            }
        }
        let mut expired = 0usize;
        let restored: Vec<AgentSession> = state
            .sessions
            .into_iter()
            .filter(|session| {
                if session_is_expired(session, now_ms) {
                    expired += 1;
                    false
                } else {
                    true
                }
            })
            .collect();
        let count = restored.len();
        let ids: HashSet<_> = restored.iter().map(|s| s.session_id.as_str()).collect();
        state.ack_at_ms.retain(|id, _| ids.contains(id.as_str()));
        if let Ok(mut sessions) = self.sessions.lock() {
            let mut pending = self.unconfirmed.lock().ok();
            for session in restored {
                if session.is_active() {
                    if let Some(set) = pending.as_mut() {
                        set.insert(session.session_id.clone());
                    }
                }
                sessions.insert(session.session_id.clone(), session);
            }
        }
        if let Ok(mut ack) = self.ack_at_ms.lock() {
            ack.extend(state.ack_at_ms);
        }
        if count > 0 || expired > 0 || migrated {
            info!(count, expired, migrated, "agent watch sessions restored");
        }
        if migrated || expired > 0 {
            self.persist_sessions(now_ms, true);
        }
    }

    /// 淘汰过期会话（含沉默过久的活跃会话），与恢复共用 `session_is_expired`。
    ///
    /// 会话表只进不出是慢性泄漏：跑一周积累数百条历史会话，每次快照
    /// 全量序列化、每次 persist 全量写盘（P3）。活跃会话也有沉默上限，
    /// 避免完成事件丢失后僵尸会话永远占据列表和宠物模式。
    fn evict_stale_sessions(&self, now_ms: u64) -> usize {
        let mut evicted = Vec::new();
        if let Ok(mut sessions) = self.sessions.lock() {
            sessions.retain(|id, session| {
                if session_is_expired(session, now_ms) {
                    evicted.push(id.clone());
                    false
                } else {
                    true
                }
            });
        }
        if !evicted.is_empty() {
            if let Ok(mut set) = self.unconfirmed.lock() {
                for id in &evicted {
                    set.remove(id);
                }
            }
            // nudge 策略状态同步清理，避免策略表同样只进不出。
            if let Ok(mut policy) = self.nudge_policy.lock() {
                for id in &evicted {
                    policy.remove_session(id);
                }
            }
            if let Ok(mut ack) = self.ack_at_ms.lock() {
                for id in &evicted {
                    ack.remove(id);
                }
            }
            info!(count = evicted.len(), "agent watch stale sessions evicted");
        }
        evicted.len()
    }

    /// Serialize writes so a slower, older snapshot cannot replace a terminal state.
    fn persist_sessions(&self, now_ms: u64, force: bool) {
        const PERSIST_INTERVAL: Duration = Duration::from_secs(2);
        let Ok(mut last) = self.last_persist_at.lock() else {
            return;
        };
        if !force && last.is_some_and(|at| at.elapsed() < PERSIST_INTERVAL) {
            return;
        }
        // 与持久化同节流：先淘汰过期会话，再落盘（写盘量也随之收敛）。
        self.evict_stale_sessions(now_ms);
        let sessions: Vec<AgentSession> = match self.sessions.lock() {
            Ok(sessions) => sessions.values().cloned().collect(),
            Err(_) => return,
        };
        let Some(dir) = log_dir() else {
            return;
        };
        let path = dir.join(AGENT_WATCH_STATE_FILE);
        let ack_at_ms: HashMap<String, u64> = self
            .ack_at_ms
            .lock()
            .map(|ack| {
                ack.iter()
                    .filter(|(id, _)| sessions.iter().any(|s| &s.session_id == *id))
                    .map(|(id, at)| (id.clone(), *at))
                    .collect()
            })
            .unwrap_or_default();
        let state = AgentWatchPersistedState {
            schema_version: AGENT_WATCH_STATE_VERSION,
            saved_at_ms: now_ms,
            sessions,
            ack_at_ms,
        };
        let Ok(body) = serde_json::to_string(&state) else {
            return;
        };
        match bitcat_core::storage::write_file_atomically(&path, body.as_bytes()) {
            Ok(()) => *last = Some(std::time::Instant::now()),
            Err(e) => warn!(error = %e, "persist agent watch state failed"),
        }
    }

    fn should_log_full_session_snapshot(&self, now_ms: u64) -> Result<bool, String> {
        let mut last = self
            .last_session_snapshot_log_at_ms
            .lock()
            .map_err(|e| format!("agent session snapshot log lock poisoned: {e}"))?;
        let due = last
            .map(|last_ms| now_ms.saturating_sub(last_ms) >= SESSION_SNAPSHOT_LOG_INTERVAL_MS)
            .unwrap_or(true);
        if due {
            *last = Some(now_ms);
        }
        Ok(due)
    }

    fn should_log_nudge_skip(
        &self,
        session_id: &str,
        status: bitcat_core::agent_session::AgentStatus,
        reason: bitcat_core::agent_nudge::AgentNudgeSkipReason,
        now_ms: u64,
    ) -> Result<bool, String> {
        let key = format!("{}:{}:{}", session_id, status.as_str(), reason.as_str());
        let mut last = self
            .nudge_skip_log_at_ms
            .lock()
            .map_err(|e| format!("agent nudge skip log lock poisoned: {e}"))?;
        let due = last
            .get(&key)
            .map(|last_ms| now_ms.saturating_sub(*last_ms) >= NUDGE_SKIP_LOG_INTERVAL_MS)
            .unwrap_or(true);
        if due {
            last.insert(key, now_ms);
        }
        Ok(due)
    }
}

/// 统一的会话过期判定：恢复和淘汰共用同一条规则。
///
/// - 非活跃会话：安静超过 `RESTORE_MAX_AGE_MS`（30 分钟）即过期。
/// - 未提升的内部请求：安静超过 `INTERNAL_SILENCE_LIMIT_MS`（30 分钟）即过期。
/// - Waiting：安静超过 `WAITING_SILENCE_LIMIT_MS`（7 天）才过期。
/// - 后台活跃子代理：安静超过 `BACKGROUND_ACTIVE_SILENCE_LIMIT_MS`（1 小时）。
/// - 其余活跃主会话：安静超过 `ACTIVE_SILENCE_LIMIT_MS`（6 小时）。
fn session_is_expired(session: &AgentSession, now_ms: u64) -> bool {
    let silence = now_ms.saturating_sub(session.updated_at_ms);
    if session.origin == AgentSessionOrigin::ProviderInternal && !session.is_user_visible() {
        return silence > INTERNAL_SILENCE_LIMIT_MS;
    }
    if session.is_active() {
        let limit = if session.status == bitcat_core::agent_session::AgentStatus::Waiting {
            WAITING_SILENCE_LIMIT_MS
        } else if session.background {
            BACKGROUND_ACTIVE_SILENCE_LIMIT_MS
        } else {
            ACTIVE_SILENCE_LIMIT_MS
        };
        silence > limit
    } else {
        silence > RESTORE_MAX_AGE_MS
    }
}

#[derive(Debug, Clone, Serialize)]
struct AgentSessionsCompactLogRecord {
    schema: &'static str,
    seq: u64,
    at_ms: u64,
    session_count: usize,
    primary_session_id: Option<String>,
    primary_status: Option<String>,
    updated_session_id: Option<String>,
    updated_status: Option<String>,
    updated_source: Option<String>,
    updated_origin: Option<String>,
    updated_workspace: Option<String>,
    full_snapshot: bool,
}

impl AgentSessionsCompactLogRecord {
    fn from_snapshot(
        seq: u64,
        snapshot: &AgentSessionsSnapshot,
        updated_session: Option<&bitcat_core::agent_session::AgentSession>,
        full_snapshot: bool,
    ) -> Self {
        Self {
            schema: "bitcat.agent-sessions.compact.v1",
            seq,
            at_ms: snapshot.generated_at_ms,
            session_count: snapshot.sessions.len(),
            primary_session_id: snapshot.primary.as_ref().map(|s| s.session_id.clone()),
            primary_status: snapshot.primary.as_ref().map(|s| s.status.clone()),
            updated_session_id: updated_session.map(|s| s.session_id.clone()),
            updated_status: updated_session.map(|s| s.status.as_str().to_string()),
            updated_source: updated_session.map(|s| s.source.as_str().to_string()),
            updated_origin: updated_session.map(|s| s.origin.as_str().to_string()),
            updated_workspace: updated_session.map(|s| s.workspace.clone()),
            full_snapshot,
        }
    }
}

/// 会话状态文件结构（持久化）。
#[derive(Debug, Serialize, Deserialize)]
struct AgentWatchPersistedState {
    #[serde(default = "legacy_state_version")]
    schema_version: u32,
    saved_at_ms: u64,
    sessions: Vec<AgentSession>,
    #[serde(default)]
    ack_at_ms: HashMap<String, u64>,
}

fn legacy_state_version() -> u32 {
    1
}

fn migrate_agent_watch_state(state: &mut AgentWatchPersistedState) -> bool {
    if state.schema_version >= AGENT_WATCH_STATE_VERSION {
        return false;
    }
    for session in &mut state.sessions {
        if session.origin == AgentSessionOrigin::Interactive
            && session.source == AgentSource::Codex
            && is_codex_internal_prompt(session.user_prompt_preview.as_deref())
        {
            session.origin = AgentSessionOrigin::ProviderInternal;
        }
    }
    state.schema_version = AGENT_WATCH_STATE_VERSION;
    true
}

/// 启动 Claude Code hook TCP 接收线程。
pub fn spawn_agent_monitor(app: AppHandle) {
    std::thread::spawn(move || {
        let addr = format!("0.0.0.0:{DEFAULT_AGENT_MONITOR_PORT}");
        let listener = match TcpListener::bind(&addr) {
            Ok(listener) => listener,
            Err(e) => {
                warn!(error = %e, addr, "Claude Code monitor bind failed");
                return;
            }
        };
        if let Err(e) = listener.set_nonblocking(true) {
            warn!(error = %e, "Claude Code monitor set_nonblocking failed");
        }
        info!(addr, "Claude Code monitor listening");

        // 恢复的会话在启动时立即推给浮窗：后续首条事件可能是 no-op 心跳，
        // 不会触发常规推送路径。
        {
            let monitor: tauri::State<SharedAgentMonitor> = app.state();
            if let Ok(snapshot) = monitor.snapshot(now_ms()) {
                if !snapshot.sessions.is_empty() {
                    crate::agent_watch_window::show_snapshot(&app, &snapshot);
                }
                sync_pet_agent_mode(&app, &monitor);
            }
        }

        while !crate::shutdown::is_requested() {
            match listener.accept() {
                Ok((stream, _)) => handle_hook_stream(&app, stream),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => {
                    warn!(error = %e, "Claude Code monitor accept failed");
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
        }
        info!("Claude Code monitor stopped");
    });
}

/// 定时清扫僵尸会话：每 60 秒检查一次，淘汰沉默过久的会话并落盘、刷新 UI。
/// 独立于事件驱动路径，确保即使没有新事件也能清理。
pub fn spawn_session_sweeper(app: AppHandle) {
    std::thread::Builder::new()
        .name("bitcat-session-sweeper".to_string())
        .spawn(move || loop {
            std::thread::sleep(SWEEP_INTERVAL);
            if crate::shutdown::is_requested() {
                break;
            }
            let monitor: tauri::State<SharedAgentMonitor> = app.state();
            let now = now_ms();
            let evicted = monitor.evict_stale_sessions(now);
            if evicted > 0 {
                monitor.persist_sessions(now, true);
            }
            let local = std::env::var("COMPUTERNAME").ok();
            let crossed = monitor.sessions.lock().is_ok_and(|sessions| {
                sessions.values().any(|s| {
                    let age = now.saturating_sub(s.updated_at_ms);
                    s.is_active()
                        && is_remote(s, local.as_deref())
                        && age > REMOTE_CONNECTION_STALE_MS
                        && age <= REMOTE_CONNECTION_STALE_MS + SWEEP_INTERVAL.as_millis() as u64
                })
            });
            if evicted > 0 || crossed {
                if let Ok(snapshot) = monitor.snapshot(now) {
                    crate::emit_to_windows(
                        &app,
                        &["agent-watch", "pet", "pet-inbox", "settings"],
                        "agent-session-update",
                        &snapshot,
                    );
                    crate::agent_watch_window::show_snapshot(&app, &snapshot);
                    sync_pet_agent_mode(&app, &monitor);
                }
            }
        })
        .expect("failed to spawn session sweeper");
}

pub fn spawn_agent_view_server(app: AppHandle) {
    std::thread::spawn(move || {
        let addr = format!("0.0.0.0:{DEFAULT_AGENT_VIEW_PORT}");
        let listener = match TcpListener::bind(&addr) {
            Ok(listener) => listener,
            Err(e) => {
                warn!(error = %e, addr, "Agent Watch view server bind failed");
                return;
            }
        };
        if let Err(e) = listener.set_nonblocking(true) {
            warn!(error = %e, "Agent Watch view server set_nonblocking failed");
        }
        info!(addr, "Agent Watch view server listening");

        while !crate::shutdown::is_requested() {
            match listener.accept() {
                Ok((stream, _)) => handle_view_stream(&app, stream),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => {
                    warn!(error = %e, "Agent Watch view server accept failed");
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
        }
        info!("Agent Watch view server stopped");
    });
}

fn handle_hook_stream(app: &AppHandle, stream: TcpStream) {
    if let Err(e) = stream.set_nonblocking(false) {
        debug!(error = %e, "Claude hook stream set blocking failed");
    }
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut raw = String::new();
    match stream.take(MAX_HOOK_PAYLOAD_BYTES).read_to_string(&mut raw) {
        Ok(_) => {
            if raw.trim().is_empty() {
                debug!("Claude hook payload empty");
                return;
            }
            if let Err(e) = handle_hook_payload(app, &raw) {
                warn!(error = %e, "Claude hook payload handling failed");
            }
        }
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            debug!(error = %e, "Claude hook stream had no payload ready");
        }
        Err(e) => warn!(error = %e, "Claude hook read failed"),
    }
}

fn handle_view_stream(app: &AppHandle, mut stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut buffer = [0u8; 8192];
    let read = match stream.read(&mut buffer) {
        Ok(read) => read,
        Err(e) => {
            debug!(error = %e, "Agent Watch view request read failed");
            return;
        }
    };
    let request = String::from_utf8_lossy(&buffer[..read]);
    let mut lines = request.lines();
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let path = parts.next().unwrap_or("/");
    // 读取 POST body（dismiss 请求携带极小的 JSON）。
    let mut body = String::new();
    if method == "POST" {
        let mut content_length = 0usize;
        for line in lines {
            let Some((name, value)) = line.split_once(':') else {
                continue;
            };
            if name.trim().eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse().unwrap_or(0);
                break;
            }
        }
        content_length = content_length.min(4096);
        let header_end = request.find("\r\n\r\n").map(|pos| pos + 4).unwrap_or(read);
        body.push_str(&request[header_end.min(read)..]);
        while body.len() < content_length {
            let mut extra = [0u8; 1024];
            match stream.read(&mut extra) {
                Ok(0) => break,
                Ok(n) => body.push_str(&String::from_utf8_lossy(&extra[..n])),
                Err(_) => break,
            }
        }
    }
    let response = view_response(app, method, path, &body);
    let charset = if response.content_type.starts_with("text/")
        || response.content_type == "application/json"
        || response.content_type == "application/manifest+json"
        || response.content_type == "application/javascript"
    {
        "; charset=utf-8"
    } else {
        ""
    };
    let headers = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}{}\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        response.status,
        response.content_type,
        charset,
        response.body.len()
    );
    if let Err(e) = stream
        .write_all(headers.as_bytes())
        .and_then(|_| stream.write_all(&response.body))
    {
        debug!(error = %e, "Agent Watch view response write failed");
    }
}

struct ViewResponse {
    status: &'static str,
    content_type: &'static str,
    body: Vec<u8>,
}

impl ViewResponse {
    fn text(status: &'static str, content_type: &'static str, body: impl Into<String>) -> Self {
        Self {
            status,
            content_type,
            body: body.into().into_bytes(),
        }
    }

    fn bytes(status: &'static str, content_type: &'static str, body: &'static [u8]) -> Self {
        Self {
            status,
            content_type,
            body: body.to_vec(),
        }
    }
}

fn view_response(app: &AppHandle, method: &str, path: &str, body: &str) -> ViewResponse {
    let clean_path = path.split('?').next().unwrap_or(path);
    if method == "OPTIONS" {
        return ViewResponse::text("204 No Content", "text/plain", String::new());
    }
    let app_settings = AppSettings::load();
    if let Some(response) = remote_access_forbidden(
        clean_path,
        &app_settings.agent_watch,
        app_settings.permissions.allow_agent_watch_remote,
    ) {
        return response;
    }
    // 唯一的写操作：隐藏一条会话，与桌面浮窗的 × 一致。
    if method == "POST" && clean_path == "/agent-sessions/dismiss" {
        let monitor: tauri::State<SharedAgentMonitor> = app.state();
        let payload = serde_json::from_str::<serde_json::Value>(body).unwrap_or_default();
        let session_id = payload
            .get("sessionId")
            .or_else(|| payload.get("session_id"))
            .and_then(|value| value.as_str())
            .unwrap_or_default();
        if session_id.is_empty() {
            return ViewResponse::text(
                "400 Bad Request",
                "application/json",
                json_error("missing sessionId"),
            );
        }
        monitor.acknowledge(session_id, now_ms());
        let snapshot = monitor
            .snapshot(now_ms())
            .and_then(|snapshot| serde_json::to_string(&snapshot).map_err(|e| e.to_string()));
        return match snapshot {
            Ok(body) => ViewResponse::text("200 OK", "application/json", body),
            Err(e) => ViewResponse::text(
                "500 Internal Server Error",
                "application/json",
                json_error(&e),
            ),
        };
    }
    if method != "GET" {
        return ViewResponse::text(
            "405 Method Not Allowed",
            "application/json",
            json_error("method not allowed"),
        );
    }
    match clean_path {
        "/" | "/watch" => ViewResponse::text("200 OK", "text/html", watch_page_html()),
        "/manifest.webmanifest" => {
            ViewResponse::text("200 OK", "application/manifest+json", watch_manifest_json())
        }
        "/sw.js" => ViewResponse::text(
            "200 OK",
            "application/javascript",
            watch_service_worker_js(),
        ),
        "/agent-watch-icon-128.png" => ViewResponse::bytes(
            "200 OK",
            "image/png",
            include_bytes!("../../app/icons/128x128.png"),
        ),
        "/agent-watch-icon-256.png" => ViewResponse::bytes(
            "200 OK",
            "image/png",
            include_bytes!("../../app/icons/128x128@2x.png"),
        ),
        "/agent-sessions" => {
            let monitor: tauri::State<SharedAgentMonitor> = app.state();
            match monitor
                .snapshot(now_ms())
                .and_then(|snapshot| serde_json::to_string(&snapshot).map_err(|e| e.to_string()))
            {
                Ok(body) => ViewResponse::text("200 OK", "application/json", body),
                Err(e) => ViewResponse::text(
                    "500 Internal Server Error",
                    "application/json",
                    json_error(&e),
                ),
            }
        }
        "/devices" => {
            let monitor: tauri::State<SharedAgentMonitor> = app.state();
            match remote_devices(&monitor, now_ms())
                .and_then(|devices| serde_json::to_string(&devices).map_err(|e| e.to_string()))
            {
                Ok(body) => ViewResponse::text("200 OK", "application/json", body),
                Err(e) => ViewResponse::text(
                    "500 Internal Server Error",
                    "application/json",
                    json_error(&e),
                ),
            }
        }
        "/remote-install.sh" => ViewResponse::text(
            "200 OK",
            "text/x-shellscript",
            include_str!("../../scripts/remote-install.sh").to_string(),
        ),
        "/health" => ViewResponse::text("200 OK", "application/json", "{\"ok\":true}".to_string()),
        _ => ViewResponse::text(
            "404 Not Found",
            "application/json",
            "{\"error\":\"not found\"}".to_string(),
        ),
    }
}

fn remote_access_forbidden(
    clean_path: &str,
    settings: &AgentWatchSettings,
    permission_enabled: bool,
) -> Option<ViewResponse> {
    let is_view_path = matches!(
        clean_path,
        "/" | "/watch"
            | "/agent-sessions"
            | "/agent-sessions/dismiss"
            | "/devices"
            | "/manifest.webmanifest"
            | "/sw.js"
            | "/agent-watch-icon-128.png"
            | "/agent-watch-icon-256.png"
    );
    if (is_view_path || clean_path == "/remote-install.sh") && !permission_enabled {
        return Some(ViewResponse::text(
            "403 Forbidden",
            "application/json",
            json_error("remote Agent Watch is disabled in permission settings"),
        ));
    }
    if is_view_path && !settings.remote_view_enabled {
        return Some(ViewResponse::text(
            "403 Forbidden",
            "application/json",
            json_error("remote Agent Watch view is disabled"),
        ));
    }
    if clean_path == "/remote-install.sh" && !settings.remote_install_enabled {
        return Some(ViewResponse::text(
            "403 Forbidden",
            "application/json",
            json_error("remote Agent Watch installer is disabled"),
        ));
    }
    None
}

fn json_error(error: &str) -> String {
    serde_json::json!({ "error": error }).to_string()
}

fn watch_page_html() -> String {
    r##"<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <meta name="theme-color" content="#101217" />
  <meta name="apple-mobile-web-app-capable" content="yes" />
  <meta name="apple-mobile-web-app-title" content="Agent Watch" />
  <link rel="manifest" href="/manifest.webmanifest" />
  <link rel="apple-touch-icon" href="/agent-watch-icon-256.png" />
  <title>Agent Watch</title>
  <style>
    :root {
      color-scheme: dark;
      font-family: "MiSans", "Sarasa Mono SC", "Segoe UI", system-ui, sans-serif;
      background: #101217;
      color: rgba(255, 255, 255, .92);
    }
    * { box-sizing: border-box; }
    body {
      margin: 0;
      min-height: 100vh;
      background: #101217;
    }
    .shell {
      width: min(100%, 760px);
      margin: 0 auto;
      padding: 14px 12px 28px;
    }
    header {
      position: sticky;
      top: 0;
      z-index: 2;
      margin: 0 -12px 14px;
      padding: 12px;
      background: rgba(16, 18, 23, .96);
      border-bottom: 1px solid rgba(255, 255, 255, .08);
      backdrop-filter: blur(14px);
    }
    .headline {
      display: flex;
      justify-content: space-between;
      align-items: baseline;
      gap: 12px;
    }
    h1 {
      margin: 0;
      font-size: 21px;
      font-weight: 780;
      letter-spacing: 0;
    }
    #status {
      color: rgba(255, 255, 255, .58);
      font-size: 12px;
      white-space: nowrap;
    }
    .summary {
      display: grid;
      grid-template-columns: repeat(3, 1fr);
      gap: 8px;
      margin-top: 12px;
    }
    .summary-item,
    .summary-button {
      min-width: 0;
      border: 1px solid rgba(255, 255, 255, .1);
      border-radius: 8px;
      padding: 9px 10px;
      background: rgba(255, 255, 255, .045);
    }
    .summary-button {
      width: 100%;
      color: inherit;
      font: inherit;
      text-align: left;
    }
    .summary-button.active {
      border-color: rgba(142, 230, 168, .34);
      background: rgba(142, 230, 168, .07);
    }
    .summary-label {
      display: block;
      color: rgba(255, 255, 255, .56);
      font-size: 11px;
    }
    .summary-value {
      display: block;
      margin-top: 3px;
      font-size: 18px;
      font-weight: 760;
    }
    .groups {
      display: grid;
      gap: 16px;
    }
    .group[hidden] { display: none; }
    .group-title {
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 10px;
      margin: 0 0 8px;
      color: rgba(255, 255, 255, .66);
      font-size: 12px;
      font-weight: 760;
      text-transform: uppercase;
    }
    .stack {
      display: grid;
      gap: 9px;
    }
    .card {
      position: relative;
      width: 100%;
      text-align: left;
      color: inherit;
      border: 1px solid rgba(255, 255, 255, .1);
      border-left: 4px solid rgba(160, 174, 192, .65);
      border-radius: 8px;
      padding: 12px;
      padding-right: 34px;
      background: rgba(255, 255, 255, .045);
    }
    .card:active { transform: translateY(1px); }
    .card .dismiss {
      position: absolute;
      top: 6px;
      right: 6px;
      width: 22px;
      height: 22px;
      display: grid;
      place-items: center;
      border: 0;
      border-radius: 6px;
      background: transparent;
      color: rgba(255, 255, 255, .4);
      font-size: 15px;
      line-height: 1;
      cursor: pointer;
      opacity: 0;
      transition: opacity .12s ease;
    }
    .card:hover .dismiss, .card .dismiss:focus-visible { opacity: 1; }
    .card .dismiss:hover { background: rgba(255, 255, 255, .1); color: rgba(255, 255, 255, .9); }
    .card .dismiss:disabled { opacity: .35; cursor: default; }
    .card.waiting, .card.error { border-left-color: #ff8a7a; }
    .card.working, .card.tool_running, .card.compacting { border-left-color: #7ea5e8; }
    .card.done { border-left-color: #8ee6a8; }
    .top {
      display: flex;
      align-items: flex-start;
      justify-content: space-between;
      gap: 12px;
    }
    .title {
      min-width: 0;
      font-size: 15px;
      font-weight: 760;
      line-height: 1.25;
      overflow-wrap: anywhere;
    }
    .age {
      flex: 0 0 auto;
      color: rgba(255, 255, 255, .5);
      font-size: 12px;
    }
    .meta {
      display: flex;
      flex-wrap: wrap;
      gap: 6px;
      margin-top: 9px;
      color: rgba(255, 255, 255, .68);
      font-size: 12px;
    }
    .meta span {
      max-width: 100%;
      overflow: hidden;
      text-overflow: ellipsis;
      border: 1px solid rgba(255, 255, 255, .08);
      border-radius: 8px;
      padding: 3px 7px;
      white-space: nowrap;
    }
    .meta .device {
      border-color: rgba(126, 165, 232, .28);
      background: rgba(126, 165, 232, .12);
      color: rgba(184, 211, 255, .95);
      font-weight: 720;
    }
    .detail {
      display: none;
      margin: 10px 0 0;
      color: rgba(255, 255, 255, .76);
      font-size: 13px;
      line-height: 1.45;
      overflow-wrap: anywhere;
      white-space: pre-wrap;
    }
    .card.open .detail { display: block; }
    .empty {
      margin-top: 34px;
      color: rgba(255, 255, 255, .54);
      text-align: center;
      line-height: 1.5;
    }
    @media (min-width: 640px) {
      .shell { padding-top: 20px; }
      header {
        margin-left: 0;
        margin-right: 0;
        border: 1px solid rgba(255, 255, 255, .08);
        border-radius: 8px;
      }
    }
    @media (max-width: 430px) {
      .shell { padding: 10px 10px 24px; }
      header {
        margin: 0 -10px 12px;
        padding: 10px;
      }
      h1 { font-size: 18px; }
      .summary {
        gap: 6px;
        margin-top: 10px;
      }
      .summary-item,
      .summary-button {
        padding: 7px 8px;
      }
      .summary-label { font-size: 10px; }
      .summary-value { font-size: 16px; }
      .group-title { margin-bottom: 7px; }
      .card { padding: 10px; }
      .title { font-size: 14px; }
      .detail { font-size: 12px; }
    }
  </style>
</head>
<body>
  <main class="shell">
    <header>
      <div class="headline">
        <h1>Agent Watch</h1>
        <div id="status">loading</div>
      </div>
      <section class="summary" aria-label="summary">
        <div class="summary-item"><span class="summary-label">Needs You</span><span id="needs-count" class="summary-value">0</span></div>
        <div class="summary-item"><span class="summary-label">Running</span><span id="active-count" class="summary-value">0</span></div>
        <button id="done-toggle" class="summary-button active" type="button"><span class="summary-label">Done</span><span id="done-count" class="summary-value">0</span></button>
      </section>
    </header>
    <section id="groups" class="groups"></section>
  </main>
  <script>
    const groups = document.getElementById('groups');
    const status = document.getElementById('status');
    const needsCount = document.getElementById('needs-count');
    const activeCount = document.getElementById('active-count');
    const doneCount = document.getElementById('done-count');
    const doneToggle = document.getElementById('done-toggle');
    let lastEventCount = null;
    let lastRenderedAt = 0;
    let timer = null;
    const openCards = new Set();
    let showDone = localStorage.getItem('agentWatchRemoteShowDone') !== 'false';

    function esc(v) {
      return String(v ?? '').replace(/[&<>"']/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
    }

    function bucketOf(session) {
      const value = String(session.status || '').toLowerCase();
      if (value === 'waiting' || value === 'error') return 'needs';
      if (value === 'working' || value === 'tool_running' || value === 'compacting') return 'active';
      if (value === 'done') return 'done';
      return 'other';
    }

    function visibleSession(session, allSessions) {
      if (session.display?.quiet) return false;
      if (String(session.status || '').toLowerCase() === 'idle') return false;
      // background 子会话聚合进主卡片（parent 已知时不独立展示）。
      if (session.background && session.parent_session_id && allSessions) {
        const parentKnown = allSessions.some((c) => c.session_id === session.parent_session_id);
        if (parentKnown) return false;
      }
      return true;
    }

    function titleOf(session) {
      const display = session.display || {};
      return display.project || session.workspace_name || display.headline || session.status_label || 'Agent task';
    }

    function subtitleOf(session) {
      const display = session.display || {};
      return display.headline || session.status_label || '';
    }

    function detailOf(session) {
      const display = session.display || {};
      const head = String(display.headline || '').trim();
      const lines = [display.detail, session.user_prompt_preview, session.last_response_preview]
        .map(v => String(v || '').trim())
        .filter(Boolean)
        // headline 已含文件名等 detail 时不再重复（与桌面浮窗同款包含去重）。
        .filter(v => !head || (v !== head && !head.includes(v)));
      const detail = [...new Set(lines)].join('\n');
      return detail.length > 900 ? `${detail.slice(0, 900)}...` : detail;
    }

    function card(session) {
      const display = session.display || {};
      const meta = [];
      if (session.machine) meta.push({ value: session.machine, className: 'device' });
      // 项目名已是卡片标题，meta 不再重复；保留设备/来源/用量/子任务。
      meta.push({ value: display.source_label || session.source || 'Agent' });
      if (display.usage_label) meta.push({ value: display.usage_label });
      if (display.subtask_label) meta.push({ value: display.subtask_label });
      const detail = detailOf(session);
      const open = openCards.has(session.session_id) ? ' open' : '';
      return `
        <div class="card ${esc(session.status)}${open}" data-id="${esc(session.session_id)}}">
          <div class="top">
            <div class="title">${esc(titleOf(session))}</div>
            <div class="age">${esc(display.age_label || '')}</div>
          </div>
          <div class="meta">
            ${meta.map(item => `<span class="${esc(item.className || '')}" title="${esc(item.value)}">${esc(item.value)}</span>`).join('')}
          </div>
          <div class="detail">${esc(subtitleOf(session))}${detail ? '\n' + esc(detail) : ''}</div>
          <button class="dismiss" type="button" data-id="${esc(session.session_id)}" title="Mark viewed, stop repeat alerts" aria-label="Mark viewed, stop repeat alerts">×</button>
        </div>`;
    }

    function render(snapshot) {
      const all = snapshot.sessions || [];
      const sessions = all.filter((session) => visibleSession(session, all));
      const buckets = {
        needs: sessions.filter(s => bucketOf(s) === 'needs'),
        active: sessions.filter(s => bucketOf(s) === 'active'),
        done: sessions.filter(s => bucketOf(s) === 'done'),
      };
      needsCount.textContent = String(buckets.needs.length);
      activeCount.textContent = String(buckets.active.length);
      doneCount.textContent = String(buckets.done.length);
      doneToggle.classList.toggle('active', showDone);
      doneToggle.setAttribute('aria-pressed', String(showDone));
      status.textContent = `${sessions.length} visible`;
      if (!sessions.length) {
        groups.innerHTML = '<div class="empty">No active agent sessions yet.</div>';
        return;
      }
      const sections = [
        ['needs', 'Needs attention', buckets.needs],
        ['active', 'Running', buckets.active],
        ['done', 'Recently done', showDone ? buckets.done : []],
      ];
      groups.innerHTML = sections
        .filter(([, , items]) => items.length)
        .map(([key, label, items]) => `
          <section class="group" data-group="${key}">
            <h2 class="group-title"><span>${label}</span><span>${items.length}</span></h2>
            <div class="stack">${items.map(card).join('')}</div>
          </section>`)
        .join('');
    }

    async function refresh() {
      try {
        const response = await fetch('/agent-sessions', { cache: 'no-store' });
        if (!response.ok) throw new Error(`HTTP ${response.status}`);
        const snap = await response.json();
        const now = Date.now();
        if (lastEventCount !== snap.event_count || now - lastRenderedAt > 30000) {
          lastEventCount = snap.event_count;
          lastRenderedAt = now;
          render(snap);
        }
      } catch (e) {
        status.textContent = 'offline';
      }
    }

    function schedule() {
      clearInterval(timer);
      timer = setInterval(refresh, document.hidden ? 15000 : 2000);
    }

    groups.addEventListener('click', async event => {
      const dismiss = event.target.closest('.dismiss');
      if (dismiss) {
        event.stopPropagation();
        const id = dismiss.dataset.id;
        dismiss.disabled = true;
        try {
          const response = await fetch('/agent-sessions/dismiss', {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ sessionId: id }),
          });
          if (response.ok) {
            lastEventCount = null;
            await refresh();
            return;
          }
        } catch (e) { /* fall through */ }
        dismiss.disabled = false;
        return;
      }
      const card = event.target.closest('.card');
      if (!card) return;
      const id = card.dataset.id;
      const open = !card.classList.contains('open');
      card.classList.toggle('open', open);
      if (id && open) openCards.add(id);
      if (id && !open) openCards.delete(id);
    });
    doneToggle.addEventListener('click', () => {
      showDone = !showDone;
      localStorage.setItem('agentWatchRemoteShowDone', String(showDone));
      lastRenderedAt = 0;
      refresh();
    });
    if ('serviceWorker' in navigator && window.isSecureContext) {
      navigator.serviceWorker.register('/sw.js').catch(() => {});
    }
    document.addEventListener('visibilitychange', schedule);
    refresh();
    schedule();
  </script>
</body>
</html>"##
        .to_string()
}

fn watch_manifest_json() -> String {
    serde_json::json!({
        "name": "BitCat Agent Watch",
        "short_name": "Agent Watch",
        "description": "Read-only BitCat Agent Watch dashboard for LAN and tailnet devices.",
        "start_url": "/watch",
        "scope": "/",
        "display": "standalone",
        "background_color": "#101217",
        "theme_color": "#101217",
        "icons": [
            {
                "src": "/agent-watch-icon-128.png",
                "sizes": "128x128",
                "type": "image/png"
            },
            {
                "src": "/agent-watch-icon-256.png",
                "sizes": "256x256",
                "type": "image/png"
            }
        ]
    })
    .to_string()
}

fn watch_service_worker_js() -> String {
    r#"const CACHE = 'bitcat-agent-watch-v1';
const SHELL = ['/watch', '/manifest.webmanifest', '/agent-watch-icon-128.png', '/agent-watch-icon-256.png'];

self.addEventListener('install', event => {
  event.waitUntil(caches.open(CACHE).then(cache => cache.addAll(SHELL)).then(() => self.skipWaiting()));
});

self.addEventListener('activate', event => {
  event.waitUntil(
    caches.keys()
      .then(keys => Promise.all(keys.filter(key => key !== CACHE).map(key => caches.delete(key))))
      .then(() => self.clients.claim())
  );
});

self.addEventListener('fetch', event => {
  const url = new URL(event.request.url);
  if (url.pathname === '/agent-sessions' || url.pathname === '/devices') {
    event.respondWith(fetch(event.request).catch(() => new Response(JSON.stringify({
      sessions: [],
      devices: [],
      offline: true
    }), { headers: { 'Content-Type': 'application/json; charset=utf-8' } })));
    return;
  }
  event.respondWith(fetch(event.request).catch(() => caches.match(event.request)));
});
"#
    .to_string()
}

pub fn handle_hook_payload(app: &AppHandle, raw: &str) -> Result<(), String> {
    let now_ms = now_ms();
    let Some(event) = parse_agent_hook_payload(raw, now_ms)? else {
        return Ok(());
    };
    receive_event(app, event)
}

/// 启动时只补齐仍活跃的本机会话，跳过通知、审计与工具重放。
pub(crate) fn restore_active_dsh(app: &AppHandle, event: AgentSessionEvent) {
    let monitor: tauri::State<SharedAgentMonitor> = app.state();
    let Ok(mut sessions) = monitor.sessions.lock() else {
        return;
    };
    if sessions
        .get(&event.session_id)
        .is_some_and(|old| old.updated_at_ms > event.at_ms)
    {
        return;
    }
    if let Ok(mut set) = monitor.unconfirmed.lock() {
        set.remove(&event.session_id);
    }
    apply_session_event(&mut sessions, event);
}

/// 所有来源在这里汇合。日志按文件位置去重，连接脚本可能重发同一条消息。
pub(crate) fn receive_event(app: &AppHandle, event: AgentSessionEvent) -> Result<(), String> {
    let now_ms = now_ms();
    let monitor: tauri::State<SharedAgentMonitor> = app.state();
    if event.source != AgentSource::Dsh {
        let fingerprint = agent_event_fingerprint(&event);
        let mut recent = monitor
            .recent_events
            .lock()
            .map_err(|e| format!("agent recent events lock poisoned: {e}"))?;
        if !recent.should_accept(fingerprint.clone(), now_ms) {
            debug!(session_id = %event.session_id, status = %event.status.as_str(), "duplicate agent hook ignored");
            return Ok(());
        }
    }
    let seq = monitor.next_event_seq(now_ms)?;
    if let Err(e) = append_jsonl(
        "agent_watch_events.jsonl",
        &AgentWatchEventLogRecord::from_event(seq, &event),
    ) {
        warn!(error = %e, "write agent watch event log failed");
    }

    let (snapshot, updated_session) = {
        let updated_session_id = event.session_id.clone();
        let mut sessions = monitor
            .sessions
            .lock()
            .map_err(|e| format!("agent sessions lock poisoned: {e}"))?;
        let previous = sessions.get(&updated_session_id);
        if previous.is_some_and(|old| old.updated_at_ms > event.at_ms) {
            return Ok(());
        }
        let reconnected = monitor
            .unconfirmed
            .lock()
            .is_ok_and(|mut set| set.remove(&updated_session_id))
            || previous.is_some_and(|old| {
                now_ms.saturating_sub(old.updated_at_ms) > REMOTE_CONNECTION_STALE_MS
            });
        let changed = apply_session_event(&mut sessions, event) || reconnected;
        // Heartbeats update timestamps but need no sort, UI snapshot or nudge.
        if !changed {
            return Ok(());
        }
        let updated = sessions.get(&updated_session_id).cloned();
        // 已查看抑制：更新的待处理/失败 episode 解除标记，卡片重新浮现并提醒。
        if let Some(s) = updated.as_ref() {
            if matches!(s.status, AgentStatus::Waiting | AgentStatus::Error) {
                monitor.clear_ack_if_new_episode(&s.session_id, s.status_changed_at_ms);
            }
        }
        let sorted = sort_sessions(sessions.values().cloned().collect());
        let mut snapshot = snapshot_from_sessions(sorted, now_ms, seq, Some(now_ms));
        monitor.apply_ack_quiet(&mut snapshot);
        (snapshot, updated)
    };

    crate::emit_to_windows(
        app,
        &["agent-watch", "pet", "pet-inbox", "settings"],
        "agent-session-update",
        &snapshot,
    );
    crate::agent_watch_window::show_snapshot(app, &snapshot);
    let should_log_full_snapshot = monitor.should_log_full_session_snapshot(now_ms)?;
    if let Err(e) = append_jsonl(
        "agent_watch_sessions.jsonl",
        &AgentSessionsCompactLogRecord::from_snapshot(
            seq,
            &snapshot,
            updated_session.as_ref(),
            should_log_full_snapshot,
        ),
    ) {
        warn!(error = %e, "write agent watch compact session log failed");
    }
    if should_log_full_snapshot {
        if let Err(e) = append_jsonl("agent_watch_sessions.jsonl", &snapshot) {
            warn!(error = %e, "write agent watch session snapshot failed");
        }
    }
    crate::agent_monitor::sync_pet_agent_mode(app, &monitor);
    let urgent = updated_session
        .as_ref()
        .is_some_and(|s| !s.is_active() || s.status == AgentStatus::Waiting);
    monitor.persist_sessions(now_ms, urgent);

    if let Some(session) = updated_session {
        if session.source == AgentSource::Dsh && session.background && !session.needs_user {
            return Ok(());
        }
        evaluate_nudge(app, &monitor, &session, now_ms)?;
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
struct AgentHookEnvelope {
    #[serde(default)]
    schema: Option<String>,
    source: String,
    #[serde(default)]
    machine: Option<String>,
    payload: Value,
}

/// 会话表中有任务真正在跑（不含 Waiting：等待用户时应由 nudge 表达，
/// 宠物保持可被打断的反应状态）。
fn any_session_busy(monitor: &SharedAgentMonitor) -> bool {
    monitor
        .sessions
        .lock()
        .map(|sessions| {
            let pending = monitor.unconfirmed.lock().ok();
            let machine = std::env::var("COMPUTERNAME").ok();
            let now = now_ms();
            sessions.values().any(|session| {
                session.is_user_visible()
                    && !pending
                        .as_ref()
                        .is_some_and(|set| set.contains(&session.session_id))
                    && !(is_remote(session, machine.as_deref())
                        && now.saturating_sub(session.updated_at_ms) > REMOTE_CONNECTION_STALE_MS)
                    && matches!(
                        session.status,
                        bitcat_core::agent_session::AgentStatus::Working
                            | bitcat_core::agent_session::AgentStatus::ToolRunning
                            | bitcat_core::agent_session::AgentStatus::Compacting
                    )
            })
        })
        .unwrap_or(false)
}

/// 同步宠物"背后有 Agent 在跑"的背景模式。
///
/// - 进入：仅当宠物当前空闲（不打断 Sleep/GamePlay）；
/// - 退出：仅当当前模式就是 AgentWork（睡眠/游戏中不误清）；
/// - Waiting 不算 busy：等待用户时宠物应保持对 nudge 的反应能力。
pub fn sync_pet_agent_mode(app: &AppHandle, monitor: &SharedAgentMonitor) {
    let busy = any_session_busy(monitor);
    let bus: tauri::State<crate::pet_event_bus::SharedPetEventBus> = app.state();
    let current = bus.current_mode();
    let next = match (busy, current) {
        (true, bitcat_core::pet_event::PetMode::Idle) => {
            Some(bitcat_core::pet_event::PetMode::AgentWork)
        }
        (false, bitcat_core::pet_event::PetMode::AgentWork) => {
            Some(bitcat_core::pet_event::PetMode::Idle)
        }
        _ => None,
    };
    if let Some(mode) = next {
        bus.emit(app, PetEvent::set_mode(mode));
    }
}

fn agent_event_fingerprint(event: &AgentSessionEvent) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    event.source.hash(&mut hasher);
    event.session_id.hash(&mut hasher);
    event.status.hash(&mut hasher);
    event.tool_name.hash(&mut hasher);
    event.tool_input_preview.hash(&mut hasher);
    event.user_prompt_preview.hash(&mut hasher);
    event.last_response_preview.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// 解析 hook payload。带 envelope 的按 source 分发到对应 agent 解析器；
/// 裸 payload 保持 Claude Code 兼容。
///
/// 返回 `Ok(None)` 表示事件对会话状态无贡献（如 opencode 的流式增量），跳过。
fn parse_agent_hook_payload(raw: &str, now_ms: u64) -> Result<Option<AgentSessionEvent>, String> {
    if let Ok(envelope) = serde_json::from_str::<AgentHookEnvelope>(raw) {
        let _schema = envelope.schema.as_deref();
        let source = AgentSource::from_envelope(&envelope.source)
            .ok_or_else(|| format!("unknown agent hook source: {}", envelope.source))?;
        let payload = serde_json::to_string(&envelope.payload)
            .map_err(|e| format!("agent hook envelope payload serialize failed: {e}"))?;
        return match source {
            AgentSource::Dsh => Err("DSH only accepts local session logs".into()),
            AgentSource::Pi => {
                bitcat_core::pi_agent::parse_pi_payload(source, &payload, now_ms, envelope.machine)
            }
            AgentSource::OpenCode => bitcat_core::opencode::parse_opencode_payload(
                source,
                &payload,
                now_ms,
                envelope.machine,
            ),
            AgentSource::ClaudeCode | AgentSource::Codex | AgentSource::ZCode => {
                ClaudeHookEvent::from_json(&payload)?
                    .into_session_event_from(source, now_ms, envelope.machine)
                    .map(Some)
            }
        };
    }

    ClaudeHookEvent::from_json(raw)?
        .into_session_event(now_ms)
        .map(Some)
}

fn evaluate_nudge(
    app: &AppHandle,
    monitor: &SharedAgentMonitor,
    session: &AgentSession,
    now_ms: u64,
) -> Result<(), String> {
    if !session.is_user_visible() {
        debug!(
            session_id = %session.session_id,
            origin = session.origin.as_str(),
            "internal agent session suppressed from nudges"
        );
        return Ok(());
    }
    let settings = AppSettings::load().agent_watch;
    // 已查看：用户处理过的 episode 不再重复提醒，直到新的待处理/失败 episode
    // （ingest 路径已解除标记）。决策落日志，保证"为什么没提醒"可复盘。
    if monitor.is_acknowledged(&session.session_id) {
        write_nudge_log(AgentNudgeLogRecord {
            seq: now_ms,
            at_ms: now_ms,
            session_id: session.session_id.clone(),
            kind: "none".to_string(),
            decision: "skipped".to_string(),
            status: session.status.as_str().to_string(),
            reason: Some("acknowledged".to_string()),
            message: None,
        });
        return Ok(());
    }
    // 静默时段：抑制全部 agent 提醒（通知/TTS/气泡），浮窗照常显示。
    // 决策写入 nudge 日志，保证"刚才为什么没提醒"可复盘。
    let temporary_quiet = crate::tray::quiet_active()
        && session.waiting_reason != Some(bitcat_core::agent_session::WaitingReason::Permission);
    if temporary_quiet || settings.quiet_hours.contains_now() {
        write_nudge_log(AgentNudgeLogRecord {
            seq: now_ms,
            at_ms: now_ms,
            session_id: session.session_id.clone(),
            kind: "none".to_string(),
            decision: "skipped".to_string(),
            status: session.status.as_str().to_string(),
            reason: Some(
                if temporary_quiet {
                    "temporary_quiet"
                } else {
                    "quiet_hours"
                }
                .to_string(),
            ),
            message: None,
        });
        return Ok(());
    }
    let decision = {
        let mut policy = monitor
            .nudge_policy
            .lock()
            .map_err(|e| format!("agent nudge lock poisoned: {e}"))?;
        policy.evaluate(session, &settings, now_ms)
    };

    match decision {
        AgentNudgeDecision::Send(nudge) => {
            if low_priority_nudge_is_gated(app, &nudge) {
                write_nudge_log(AgentNudgeLogRecord {
                    seq: now_ms,
                    at_ms: now_ms,
                    session_id: session.session_id.clone(),
                    kind: nudge.kind.as_str().to_string(),
                    decision: "gated".to_string(),
                    status: session.status.as_str().to_string(),
                    reason: Some("ui_gate".to_string()),
                    message: Some(nudge.message),
                });
                return Ok(());
            }
            emit_nudge(app, &nudge, session);
            monitor
                .nudge_policy
                .lock()
                .map_err(|e| format!("agent nudge lock poisoned: {e}"))?
                .mark_sent(&nudge, now_ms);
            write_nudge_log(AgentNudgeLogRecord {
                seq: now_ms,
                at_ms: now_ms,
                session_id: session.session_id.clone(),
                kind: nudge.kind.as_str().to_string(),
                decision: "sent".to_string(),
                status: session.status.as_str().to_string(),
                reason: None,
                message: Some(nudge.message),
            });
        }
        AgentNudgeDecision::Skip { reason, status } => {
            if monitor.should_log_nudge_skip(&session.session_id, status, reason, now_ms)? {
                write_nudge_log(AgentNudgeLogRecord {
                    seq: now_ms,
                    at_ms: now_ms,
                    session_id: session.session_id.clone(),
                    kind: "none".to_string(),
                    decision: "skipped_sampled".to_string(),
                    status: status.as_str().to_string(),
                    reason: Some(reason.as_str().to_string()),
                    message: None,
                });
            }
        }
    }
    Ok(())
}

fn low_priority_nudge_is_gated(app: &AppHandle, nudge: &AgentNudge) -> bool {
    if nudge.kind != bitcat_core::agent_nudge::AgentNudgeKind::AwayWhileWorking {
        return false;
    }
    if bitcat_core::performance::blocks_screenshot_observation() {
        return true;
    }
    if crate::game::is_game_busy(app) {
        return true;
    }
    let bubble: tauri::State<crate::bubble::SharedBubble> = app.state();
    if bubble.is_chat_active() {
        return true;
    }
    let gate: tauri::State<crate::observation_gate::SharedObservationGate> = app.state();
    gate.skip_reason().is_some()
}

fn emit_nudge(app: &AppHandle, nudge: &AgentNudge, session: &AgentSession) {
    let toast = agent_toast_payload(nudge, session);
    let bus: tauri::State<crate::pet_event_bus::SharedPetEventBus> = app.state();
    bus.emit(
        app,
        PetEvent::React {
            mood: nudge.mood,
            speech: Some(toast.title.clone()),
            ttl_ms: Some(nudge.ttl_ms),
        },
    );
    if nudge_uses_notification(nudge.kind, session) {
        let notification = agent_notification_payload(nudge, session, &toast);
        if let Err(e) = crate::notification_window::show_notification(app, notification) {
            warn!(error = %e, "agent notification failed");
            if let Err(fallback) = crate::bubble::show_agent_toast(app, toast) {
                warn!(error = %fallback, "agent toast fallback failed");
            }
        }
    }
    if nudge.use_tts {
        let message = agent_toast_payload(nudge, session).title;
        std::thread::spawn(move || crate::tts::speak(&message));
    }
}

fn nudge_uses_notification(kind: AgentNudgeKind, session: &AgentSession) -> bool {
    match kind {
        AgentNudgeKind::WaitingForUser | AgentNudgeKind::TaskDone => true,
        AgentNudgeKind::TaskError => !is_tool_level_error(session),
        AgentNudgeKind::AwayWhileWorking => false,
    }
}

fn is_tool_level_error(session: &AgentSession) -> bool {
    session.status == bitcat_core::agent_session::AgentStatus::Error
        && session
            .tool_name
            .as_deref()
            .map(str::trim)
            .is_some_and(|tool| !tool.is_empty())
}

fn agent_notification_payload(
    nudge: &AgentNudge,
    session: &AgentSession,
    toast: &crate::bubble::AgentToastPayload,
) -> crate::notification_window::NotificationPayload {
    let title = agent_notification_title(nudge, session);
    let body = agent_notification_body(&title, toast);
    crate::notification_window::NotificationPayload {
        id: format!(
            "agent-watch-{}-{}",
            session.session_id, session.status_changed_at_ms
        ),
        title,
        body,
        tone: agent_notification_tone(nudge.kind).to_string(),
        source: "agent_watch".to_string(),
        reminder_id: None,
        ttl_ms: nudge.ttl_ms,
        actions: Vec::new(),
    }
}

fn agent_notification_title(nudge: &AgentNudge, session: &AgentSession) -> String {
    let view = AgentSessionView::from_session(session, now_ms());
    let project = view.display.project.trim();
    let source = view.display.source_label.trim();
    let action = view.display.action_label.trim();
    let status = match nudge.kind {
        AgentNudgeKind::WaitingForUser => "需要查看",
        AgentNudgeKind::TaskDone => "已完成",
        AgentNudgeKind::TaskError => "任务出错",
        AgentNudgeKind::AwayWhileWorking => "仍在运行",
    };
    let status = if action.is_empty() || action == "Task" {
        status.to_string()
    } else {
        format!("{action} {status}")
    };
    [
        if project.is_empty() { "Agent" } else { project },
        source,
        status.as_str(),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" · ")
}

fn agent_notification_body(
    title: &str,
    toast: &crate::bubble::AgentToastPayload,
) -> Option<String> {
    let detail = toast.detail.trim();
    if detail.is_empty() || title.contains(detail) || status_detail_is_redundant(detail) {
        None
    } else {
        Some(detail.to_string())
    }
}

fn status_detail_is_redundant(detail: &str) -> bool {
    matches!(
        detail,
        "任务已完成" | "任务需要查看" | "仍在运行" | "需要确认下一步"
    ) || detail.ends_with(" 已完成")
        || detail.ends_with(" 仍在运行")
        || detail.ends_with(" 需要确认")
}

fn agent_notification_tone(kind: AgentNudgeKind) -> &'static str {
    match kind {
        AgentNudgeKind::WaitingForUser => "warning",
        AgentNudgeKind::TaskDone => "success",
        AgentNudgeKind::TaskError => "danger",
        AgentNudgeKind::AwayWhileWorking => "info",
    }
}

fn agent_toast_payload(
    nudge: &AgentNudge,
    session: &AgentSession,
) -> crate::bubble::AgentToastPayload {
    let view = AgentSessionView::from_session(session, now_ms());
    let project = view.display.project.trim();
    let source = view.display.source_label.trim();
    let machine = session.machine.as_deref().unwrap_or("").trim();
    // 标题已含项目名；context 补充来源与设备，避免项目名出现两遍。
    let context = [source, machine]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let action = view.display.action_label.trim();
    let detail = match nudge.kind {
        AgentNudgeKind::WaitingForUser => {
            if action.is_empty() || action == "Task" {
                "需要确认下一步".to_string()
            } else {
                format!("{action} 需要确认")
            }
        }
        AgentNudgeKind::TaskDone => {
            if action.is_empty() || action == "Task" {
                "任务已完成".to_string()
            } else {
                format!("{action} 已完成")
            }
        }
        AgentNudgeKind::TaskError => "任务需要查看".to_string(),
        AgentNudgeKind::AwayWhileWorking => {
            if action.is_empty() || action == "Task" {
                "仍在运行".to_string()
            } else {
                format!("{action} 仍在运行")
            }
        }
    };
    let title = match nudge.kind {
        AgentNudgeKind::WaitingForUser => format!(
            "{} 等你处理",
            if project.is_empty() { "Agent" } else { project }
        ),
        AgentNudgeKind::TaskDone => format!(
            "{} 已完成",
            if project.is_empty() { "Agent" } else { project }
        ),
        AgentNudgeKind::TaskError => format!(
            "{} 需要查看",
            if project.is_empty() { "Agent" } else { project }
        ),
        AgentNudgeKind::AwayWhileWorking => format!(
            "{} 仍在运行",
            if project.is_empty() { "Agent" } else { project }
        ),
    };
    crate::bubble::AgentToastPayload {
        title,
        context,
        detail,
        tone: nudge.kind.as_str().to_string(),
    }
}

#[derive(Debug, Clone, Serialize)]
struct AgentWatchEventLogRecord {
    seq: u64,
    at_ms: u64,
    session_id: String,
    source: String,
    workspace: String,
    status: String,
    tool_name: Option<String>,
    needs_user: bool,
    user_prompt_preview: Option<String>,
    tool_input_preview: Option<String>,
}

impl AgentWatchEventLogRecord {
    fn from_event(seq: u64, event: &bitcat_core::agent_session::AgentSessionEvent) -> Self {
        Self {
            seq,
            at_ms: event.at_ms,
            session_id: event.session_id.clone(),
            source: event.source.as_str().to_string(),
            workspace: event.workspace.clone(),
            status: event.status.as_str().to_string(),
            tool_name: event.tool_name.clone(),
            needs_user: event.needs_user,
            user_prompt_preview: event.user_prompt_preview.clone(),
            tool_input_preview: event.tool_input_preview.clone(),
        }
    }
}

fn is_remote(session: &AgentSession, local: Option<&str>) -> bool {
    session.machine.as_deref().is_some_and(|name| {
        !name.trim().is_empty()
            && !local.is_some_and(|here| here.trim().eq_ignore_ascii_case(name.trim()))
    })
}

fn mark_connection_stale(views: &mut [AgentSessionView], now_ms: u64, local_machine: Option<&str>) {
    let Some(local_machine) = local_machine else {
        return;
    };
    for view in views.iter_mut() {
        let Some(machine) = view.machine.as_deref() else {
            continue;
        };
        view.local_machine = machine.trim().eq_ignore_ascii_case(local_machine.trim());
        if machine.trim().is_empty() || view.local_machine {
            continue;
        }
        // 已完成/失败是终态，不因设备离线改写成连接中断；只降级仍可能“假运行”的状态。
        if !matches!(
            view.status.as_str(),
            "working" | "tool_running" | "compacting" | "waiting"
        ) {
            continue;
        }
        if now_ms.saturating_sub(view.updated_at_ms) <= REMOTE_CONNECTION_STALE_MS {
            continue;
        }
        view.connection_stale = true;
        view.display.tone = "muted".to_string();
        view.display.headline = "连接中断".to_string();
        view.display.detail = "状态待确认".to_string();
        view.display.quiet = false;
    }
}

fn snapshot_from_sessions(
    sessions: Vec<AgentSession>,
    now_ms: u64,
    event_count: u64,
    last_event_at_ms: Option<u64>,
) -> AgentSessionsSnapshot {
    let visible_sessions: Vec<AgentSession> = sessions
        .into_iter()
        .filter(|session| session.is_user_visible())
        .collect();
    let mut views: Vec<AgentSessionView> = visible_sessions
        .iter()
        .map(|session| AgentSessionView::from_session(session, now_ms))
        .collect();
    bitcat_core::agent_session::attach_subtask_summaries(&mut views);
    mark_connection_stale(
        &mut views,
        now_ms,
        std::env::var("COMPUTERNAME").ok().as_deref(),
    );
    let primary = views
        .iter()
        .find(|view| !view.background || view.parent_session_id.is_none())
        .cloned();
    AgentSessionsSnapshot {
        primary,
        sessions: views,
        generated_at_ms: now_ms,
        monitor_port: DEFAULT_AGENT_MONITOR_PORT,
        view_port: DEFAULT_AGENT_VIEW_PORT,
        event_count,
        last_event_at_ms,
        log_dir: log_dir().map(|path| path.to_string_lossy().to_string()),
    }
}

fn write_nudge_log(record: AgentNudgeLogRecord) {
    if let Err(e) = append_jsonl("agent_watch_nudges.jsonl", &record) {
        warn!(error = %e, "write agent nudge log failed");
    }
}

pub fn append_jsonl<T: Serialize>(file_name: &str, value: &T) -> Result<(), String> {
    bitcat_core::logging::append_jsonl(file_name, value).map(|_| ())
}

pub fn log_dir() -> Option<PathBuf> {
    bitcat_core::logging::log_dir().ok()
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or_default()
}

#[tauri::command]
pub async fn cmd_get_agent_sessions(
    monitor: tauri::State<'_, SharedAgentMonitor>,
) -> Result<AgentSessionsSnapshot, String> {
    monitor.snapshot(now_ms())
}

#[tauri::command]
pub async fn cmd_get_remote_install_cmd() -> Result<RemoteInstallInfo, String> {
    let settings = AppSettings::load();
    if !settings.permissions.allow_agent_watch_remote {
        return Err("remote Agent Watch is disabled in permission settings".to_string());
    }
    if !settings.agent_watch.remote_install_enabled {
        return Err("remote Agent Watch installer is disabled in settings".to_string());
    }
    crate::remote_endpoint::remote_install_info()
}

#[tauri::command]
pub async fn cmd_list_remote_devices(
    monitor: tauri::State<'_, SharedAgentMonitor>,
) -> Result<Vec<DeviceSummary>, String> {
    remote_devices(&monitor, now_ms())
}

fn remote_devices(monitor: &SharedAgentMonitor, now: u64) -> Result<Vec<DeviceSummary>, String> {
    let sessions = monitor
        .sessions
        .lock()
        .map_err(|e| format!("agent sessions lock poisoned: {e}"))?;
    let mut devices: HashMap<String, DeviceSummary> = HashMap::new();
    for session in sessions.values() {
        let Some(machine) = session
            .machine
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            continue;
        };
        let entry = devices
            .entry(machine.to_string())
            .or_insert_with(|| DeviceSummary {
                machine: machine.to_string(),
                session_count: 0,
                active_count: 0,
                last_updated_at_ms: 0,
                stale: false,
            });
        entry.session_count += 1;
        if session.is_active() {
            entry.active_count += 1;
        }
        entry.last_updated_at_ms = entry.last_updated_at_ms.max(session.updated_at_ms);
    }
    let mut devices = devices.into_values().collect::<Vec<_>>();
    for device in &mut devices {
        device.stale = now.saturating_sub(device.last_updated_at_ms) > REMOTE_CONNECTION_STALE_MS;
    }
    devices.sort_by(|left, right| left.machine.cmp(&right.machine));
    Ok(devices)
}

#[tauri::command]
pub async fn cmd_dismiss_agent_session(
    app: AppHandle,
    monitor: tauri::State<'_, SharedAgentMonitor>,
    session_id: String,
) -> Result<AgentSessionsSnapshot, String> {
    // 「已查看」而非删除：保留会话以抑制重复提醒，卡片置 quiet 隐藏，
    // 直到新的待处理/失败 episode 才重新浮现。
    monitor.acknowledge(&session_id, now_ms());
    monitor.persist_sessions(now_ms(), true);
    let snapshot = monitor.snapshot(now_ms())?;
    crate::emit_to_windows(
        &app,
        &["agent-watch", "pet", "pet-inbox", "settings"],
        "agent-session-update",
        &snapshot,
    );
    crate::agent_watch_window::show_snapshot(&app, &snapshot);
    sync_pet_agent_mode(&app, &monitor);
    Ok(snapshot)
}

#[tauri::command]
pub async fn cmd_open_agent_workspace(
    app: AppHandle,
    monitor: tauri::State<'_, SharedAgentMonitor>,
    session_id: String,
) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let sessions = monitor
        .sessions
        .lock()
        .map_err(|e| format!("agent sessions lock poisoned: {e}"))?;
    let Some(session) = sessions.get(&session_id) else {
        return Err("会话不存在".into());
    };
    if session.workspace.trim().is_empty() {
        return Err("会话没有工作目录".into());
    }
    app.opener()
        .open_path(session.workspace.clone(), None::<String>)
        .map_err(|e| e.to_string())
}

/// 按 hook 上报的 pid 把会话对应的终端窗口提到前台。
/// 只对带 pid 的会话（Claude Code / Codex hook）可用。
#[tauri::command]
pub async fn cmd_focus_agent_terminal(
    monitor: tauri::State<'_, SharedAgentMonitor>,
    session_id: String,
) -> Result<(), String> {
    let pid = {
        let sessions = monitor
            .sessions
            .lock()
            .map_err(|e| format!("agent sessions lock poisoned: {e}"))?;
        let Some(session) = sessions.get(&session_id) else {
            return Err("会话不存在".into());
        };
        if is_remote(session, std::env::var("COMPUTERNAME").ok().as_deref()) {
            return Err("任务在其他设备上，请到对应设备查看".into());
        }
        if monitor
            .unconfirmed
            .lock()
            .is_ok_and(|set| set.contains(&session_id))
        {
            return Err("任务状态待确认，请等下一次更新后再试".into());
        }
        session.pid
    };
    let Some(pid) = pid else {
        return Err("这个会话没有上报终端进程".into());
    };
    let Some(hwnd) = bitcat_core::hotkey::find_window_by_pid(pid) else {
        return Err("没有找到这个进程的窗口，可能已经退出".into());
    };
    bitcat_core::hotkey::force_foreground(hwnd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bitcat_core::agent_session::{apply_session_event, AgentSource, AgentStatus};
    use rstest::rstest;

    #[test]
    fn restored_task_is_not_busy_until_confirmed() {
        let monitor = SharedAgentMonitor::default();
        let mut task: AgentSession = serde_json::from_str(
            r#"{"session_id":"s1","source":"claude_code","status":"working","workspace":"/p","updated_at_ms":1000,"status_changed_at_ms":1000,"needs_user":false}"#
        ).unwrap();
        task.machine = Some("OTHER".into());
        assert!(is_remote(&task, Some("here")));
        assert!(!is_remote(&task, Some("other")));
        task.machine = None;
        monitor.sessions.lock().unwrap().insert("s1".into(), task);
        monitor.unconfirmed.lock().unwrap().insert("s1".into());
        assert!(!any_session_busy(&monitor));
        let snapshot = monitor.snapshot(2000).unwrap();
        assert!(snapshot.primary.is_none());
        assert_eq!(snapshot.sessions[0].display.headline, "待确认");
        monitor.unconfirmed.lock().unwrap().clear();
        assert!(any_session_busy(&monitor));
        assert!(monitor.snapshot(2000).unwrap().primary.is_some());
    }

    #[test]
    fn acknowledge_quiets_card_until_new_attention_episode() {
        let monitor = SharedAgentMonitor::default();
        let session: AgentSession = serde_json::from_str(
            r#"{"session_id":"s1","source":"claude_code","status":"waiting","workspace":"/p","updated_at_ms":1000,"status_changed_at_ms":1000,"needs_user":true}"#,
        )
        .unwrap();
        monitor
            .sessions
            .lock()
            .unwrap()
            .insert("s1".into(), session);

        monitor.acknowledge("s1", 2000);
        assert!(monitor.is_acknowledged("s1"));
        let snap = monitor.snapshot(3000).unwrap();
        let view = snap.sessions.iter().find(|v| v.session_id == "s1").unwrap();
        assert!(
            view.display.quiet,
            "acknowledged card should be quiet/hidden"
        );

        // 更新的待处理 episode 解除标记，卡片重新浮现。
        monitor.clear_ack_if_new_episode("s1", 4000);
        assert!(!monitor.is_acknowledged("s1"));
        let snap2 = monitor.snapshot(5000).unwrap();
        let view2 = snap2
            .sessions
            .iter()
            .find(|v| v.session_id == "s1")
            .unwrap();
        assert!(!view2.display.quiet);

        // 旧于标记的 episode 不解除。
        monitor.acknowledge("s1", 6000);
        monitor.clear_ack_if_new_episode("s1", 5000);
        assert!(monitor.is_acknowledged("s1"));
    }

    #[test]
    fn remote_silence_marks_only_remote_views_as_connection_stale() {
        let now = 1_000_000;
        let stale_at = now - REMOTE_CONNECTION_STALE_MS - 1;
        let make = |id: &str, machine: &str, status: AgentStatus, updated_at: u64| AgentSession {
            session_id: id.into(),
            source: AgentSource::Codex,
            origin: AgentSessionOrigin::Interactive,
            workspace: "/repo".into(),
            parent_session_id: None,
            background: false,
            agent_id: None,
            agent_type: None,
            task_id: None,
            output_file: None,
            status,
            tool_name: Some("Bash".into()),
            tool_input_preview: Some("cargo test".into()),
            user_prompt_preview: None,
            last_response_preview: None,
            pid: None,
            machine: Some(machine.into()),
            recent_action: None,
            first_seen_at_ms: updated_at,
            has_run_tools: true,
            tokens_in: None,
            tokens_out: None,
            cost_usd_micros: None,
            waiting_reason: None,
            updated_at_ms: updated_at,
            status_changed_at_ms: updated_at,
            needs_user: false,
        };
        let mut views = vec![
            AgentSessionView::from_session(
                &make("remote-stale", "qy113", AgentStatus::ToolRunning, stale_at),
                now,
            ),
            AgentSessionView::from_session(
                &make(
                    "remote-fresh",
                    "qy113",
                    AgentStatus::ToolRunning,
                    now - 1_000,
                ),
                now,
            ),
            AgentSessionView::from_session(
                &make("local-stale", "QY", AgentStatus::ToolRunning, stale_at),
                now,
            ),
            AgentSessionView::from_session(
                &make("remote-done", "qy113", AgentStatus::Done, stale_at),
                now,
            ),
        ];

        mark_connection_stale(&mut views, now, Some("QY"));

        assert!(!views[0].local_machine);
        assert!(views[2].local_machine);
        assert!(views[0].connection_stale);
        assert_eq!(views[0].display.headline, "连接中断");
        assert_eq!(views[0].display.detail, "状态待确认");
        assert_eq!(views[0].status, "tool_running");
        assert!(!views[1].connection_stale);
        assert!(!views[2].connection_stale);
        assert!(!views[3].connection_stale);
        assert_eq!(views[3].display.headline, "完成");
    }

    #[test]
    fn snapshot_sorts_and_marks_primary() {
        let mut sessions = vec![
            AgentSession {
                session_id: "work".into(),
                source: AgentSource::ClaudeCode,
                origin: AgentSessionOrigin::Interactive,
                workspace: "D:\\repo\\work".into(),
                parent_session_id: None,
                status: AgentStatus::Working,
                tool_name: None,
                tool_input_preview: None,
                user_prompt_preview: None,
                last_response_preview: None,
                background: false,
                agent_id: None,
                agent_type: None,
                task_id: None,
                output_file: None,
                pid: None,
                machine: None,
                recent_action: None,
                first_seen_at_ms: 10,
                has_run_tools: false,
                tokens_in: None,
                tokens_out: None,
                cost_usd_micros: None,
                waiting_reason: None,
                updated_at_ms: 10,
                status_changed_at_ms: 10,
                needs_user: false,
            },
            AgentSession {
                session_id: "wait".into(),
                source: AgentSource::ClaudeCode,
                origin: AgentSessionOrigin::Interactive,
                workspace: "D:\\repo\\wait".into(),
                parent_session_id: None,
                status: AgentStatus::Waiting,
                tool_name: None,
                tool_input_preview: None,
                user_prompt_preview: None,
                last_response_preview: None,
                background: false,
                agent_id: None,
                agent_type: None,
                task_id: None,
                output_file: None,
                pid: None,
                machine: None,
                recent_action: None,
                first_seen_at_ms: 10,
                has_run_tools: false,
                tokens_in: None,
                tokens_out: None,
                cost_usd_micros: None,
                waiting_reason: None,
                updated_at_ms: 5,
                status_changed_at_ms: 5,
                needs_user: true,
            },
        ];
        let internal = ClaudeHookEvent::from_json(
            r#"{
                "session_id": "suggest-1",
                "hook_event_name": "UserPromptSubmit",
                "cwd": "D:\\repo\\work",
                "prompt": "This is an app-generated request for a suggested next user message. The user did not write this message."
            }"#,
        )
        .unwrap()
        .into_session_event_from(AgentSource::Codex, 10, None)
        .unwrap()
        .into_session();
        sessions.push(internal);

        let snapshot = snapshot_from_sessions(sort_sessions(sessions), 1000, 3, Some(10));
        assert_eq!(snapshot.primary.unwrap().session_id, "wait");
        assert_eq!(snapshot.sessions[0].status, "waiting");
        assert_eq!(snapshot.sessions.len(), 2);
        assert!(snapshot
            .sessions
            .iter()
            .all(|session| session.session_id != "suggest-1"));
        assert_eq!(snapshot.monitor_port, DEFAULT_AGENT_MONITOR_PORT);
        assert_eq!(snapshot.event_count, 3);
    }

    #[test]
    fn snapshot_keeps_real_concurrent_sessions_in_the_same_workspace() {
        let make = |id: &str| {
            ClaudeHookEvent::from_json(&format!(
                r#"{{
                    "session_id": "{id}",
                    "hook_event_name": "UserPromptSubmit",
                    "cwd": "D:\\repo\\shared",
                    "prompt": "Fix the failing test."
                }}"#
            ))
            .unwrap()
            .into_session_event_from(AgentSource::Codex, 10, None)
            .unwrap()
            .into_session()
        };
        let snapshot = snapshot_from_sessions(
            sort_sessions(vec![make("task-a"), make("task-b")]),
            1000,
            2,
            Some(10),
        );
        assert_eq!(snapshot.sessions.len(), 2);
        assert!(snapshot.primary.is_some());
    }

    #[test]
    fn parses_codex_hook_envelope() {
        let raw = r#"{
            "source": "codex",
            "machine": "macbook-pro",
            "payload": {
                "session_id": "codex-session",
                "hook_event_name": "PreToolUse",
                "cwd": "D:\\repo",
                "tool_name": "Bash",
                "tool_input": {"command": "cargo test"}
            }
        }"#;
        let event = parse_agent_hook_payload(raw, 42).unwrap().unwrap();
        assert_eq!(event.session_id, "codex-session");
        assert_eq!(event.source, AgentSource::Codex);
        assert_eq!(event.machine.as_deref(), Some("macbook-pro"));
        assert_eq!(event.status, AgentStatus::ToolRunning);
        assert_eq!(event.tool_name.as_deref(), Some("Bash"));
        assert!(event.tool_input_preview.unwrap().contains("cargo test"));
    }

    #[rstest]
    #[case(
        r#"{"hookEventName":"SessionStart","sessionId":"z-session","cwd":"D:\\repo","source":"startup"}"#,
        AgentStatus::Idle
    )]
    #[case(
        r#"{"hookEventName":"UserPromptSubmit","sessionId":"z-session","cwd":"D:\\repo","prompt":"修复测试"}"#,
        AgentStatus::Working
    )]
    #[case(
        r#"{"hookEventName":"PreToolUse","sessionId":"z-session","cwd":"D:\\repo","toolName":"Bash","toolInput":{"command":"cargo test"},"toolUseId":"call-1"}"#,
        AgentStatus::ToolRunning
    )]
    #[case(
        r#"{"hookEventName":"PermissionRequest","sessionId":"z-session","cwd":"D:\\repo","toolName":"Bash","toolInput":{"command":"cargo test"},"permissionSuggestions":[]}"#,
        AgentStatus::Waiting
    )]
    #[case(
        r#"{"hookEventName":"PostToolUse","sessionId":"z-session","cwd":"D:\\repo","toolName":"Bash","toolInput":{"command":"cargo test"},"toolResponse":{"ok":true}}"#,
        AgentStatus::Working
    )]
    #[case(
        r#"{"hookEventName":"PostToolUseFailure","sessionId":"z-session","cwd":"D:\\repo","toolName":"Bash","toolInput":{"command":"cargo test"},"error":"failed","isInterrupt":false}"#,
        AgentStatus::Working
    )]
    #[case(
        r#"{"hookEventName":"Stop","sessionId":"z-session","cwd":"D:\\repo","lastAssistantMessage":"修复完成"}"#,
        AgentStatus::Done
    )]
    fn parses_zcode_hook_events(#[case] payload: &str, #[case] expected_status: AgentStatus) {
        let raw = format!(
            r#"{{"schema":"bitcat-agent-watch/1","source":"zcode","machine":"QY","payload":{payload}}}"#
        );

        let event = parse_agent_hook_payload(&raw, 42).unwrap().unwrap();

        assert_eq!(event.session_id, "z-session");
        assert_eq!(event.source, AgentSource::ZCode);
        assert_eq!(event.machine.as_deref(), Some("QY"));
        assert_eq!(event.workspace, "D:\\repo");
        assert_eq!(event.status, expected_status);
    }

    #[test]
    fn parses_pi_hook_envelope() {
        let raw = r#"{
            "source": "pi",
            "machine": "dev-box",
            "payload": {
                "schema": "bitcat-pi-watch/1",
                "event": "tool_execution_start",
                "session_id": "01a08fe5-4a2b",
                "cwd": "/home/u/proj",
                "data": {
                    "toolCallId": "c1",
                    "toolName": "bash",
                    "args": "{\"command\": \"cargo test\"}"
                }
            }
        }"#;
        let event = parse_agent_hook_payload(raw, 42).unwrap().unwrap();
        assert_eq!(event.session_id, "01a08fe5-4a2b");
        assert_eq!(event.source, AgentSource::Pi);
        assert_eq!(event.machine.as_deref(), Some("dev-box"));
        assert_eq!(event.status, AgentStatus::ToolRunning);
        assert_eq!(event.tool_name.as_deref(), Some("bash"));
        assert!(event.tool_input_preview.unwrap().contains("cargo test"));
    }

    #[test]
    fn parses_opencode_hook_envelope() {
        let raw = r#"{
            "source": "opencode",
            "machine": "dev-box",
            "payload": {
                "schema": "bitcat-opencode-watch/1",
                "event": {
                    "type": "session.status",
                    "properties": {"sessionID": "ses_abc", "status": {"type": "busy"}}
                },
                "directory": "/home/u/proj"
            }
        }"#;
        let event = parse_agent_hook_payload(raw, 42).unwrap().unwrap();
        assert_eq!(event.session_id, "ses_abc");
        assert_eq!(event.source, AgentSource::OpenCode);
        assert_eq!(event.status, AgentStatus::Working);
        assert_eq!(event.workspace, "/home/u/proj");
    }

    #[test]
    fn opencode_noise_envelope_is_skipped() {
        let raw = r#"{
            "source": "opencode",
            "payload": {
                "event": {"type": "message.part.delta", "properties": {"sessionID": "ses_abc", "delta": "x"}}
            }
        }"#;
        assert!(parse_agent_hook_payload(raw, 42).unwrap().is_none());
    }

    #[test]
    fn dsh_is_local_only() {
        assert!(parse_agent_hook_payload(r#"{"source":"dsh","payload":{}}"#, 42).is_err());
    }

    #[test]
    fn unknown_hook_source_is_error() {
        let raw = r#"{"source": "klingon", "payload": {}}"#;
        assert!(parse_agent_hook_payload(raw, 42).is_err());
    }

    // ---- 以下 envelope 序列来自 2026-09-11 真实端到端联调
    // （pi 0.85.1 / opencode 1.18.30，脚本安装后跑真实会话，monitor 抓包）。
    // 锁定"原始事件 → 归一状态"的完整生命周期，防止映射回归。----

    #[test]
    fn replays_real_pi_lifecycle_into_normalized_states() {
        let sid = "01a08ffc-b505-7088-ac3a-11dd1072a32f";
        let envelopes = [
            format!(
                r#"{{"source":"pi","machine":"dev","payload":{{"schema":"bitcat-pi-watch/1","event":"session_start","session_id":"{sid}","cwd":"/home/u/proj","data":{{"type":"session_start","reason":"startup"}}}}}}"#
            ),
            format!(
                r#"{{"source":"pi","machine":"dev","payload":{{"event":"before_agent_start","session_id":"{sid}","cwd":"/home/u/proj","data":{{"type":"before_agent_start","prompt":"use the bash tool to run exactly: echo pi-e2e-ok"}}}}}}"#
            ),
            format!(
                r#"{{"source":"pi","machine":"dev","payload":{{"event":"agent_start","session_id":"{sid}","cwd":"/home/u/proj","data":{{"type":"agent_start"}}}}}}"#
            ),
            format!(
                r#"{{"source":"pi","machine":"dev","payload":{{"event":"message_end","session_id":"{sid}","cwd":"/home/u/proj","data":{{"type":"message_end","message":{{"role":"user","content":[{{"type":"text","text":"use the bash tool"}}]}}}}}}}}"#
            ),
            format!(
                r#"{{"source":"pi","machine":"dev","payload":{{"event":"tool_execution_start","session_id":"{sid}","cwd":"/home/u/proj","data":{{"toolCallId":"call_45ae","toolName":"bash","args":{{"command":"echo pi-e2e-ok"}}}}}}}}"#
            ),
            format!(
                r#"{{"source":"pi","machine":"dev","payload":{{"event":"tool_execution_end","session_id":"{sid}","cwd":"/home/u/proj","data":{{"toolCallId":"call_45ae","toolName":"bash","result":"pi-e2e-ok","isError":false}}}}}}"#
            ),
            format!(
                r#"{{"source":"pi","machine":"dev","payload":{{"event":"message_end","session_id":"{sid}","cwd":"/home/u/proj","data":{{"message":{{"role":"assistant","content":[{{"type":"text","text":"`pi-e2e-ok`"}}]}}}}}}}}"#
            ),
            format!(
                r#"{{"source":"pi","machine":"dev","payload":{{"event":"agent_settled","session_id":"{sid}","cwd":"/home/u/proj","data":{{"type":"agent_settled"}}}}}}"#
            ),
            format!(
                r#"{{"source":"pi","machine":"dev","payload":{{"event":"session_shutdown","session_id":"{sid}","cwd":"/home/u/proj","data":{{"reason":"quit"}}}}}}"#
            ),
        ];
        let mut sessions = std::collections::HashMap::new();
        let statuses: Vec<AgentStatus> = envelopes
            .iter()
            .filter_map(|raw| parse_agent_hook_payload(raw, 42).unwrap())
            .map(|event| {
                apply_session_event(&mut sessions, event);
                sessions.values().next().unwrap().status
            })
            .collect();
        assert_eq!(
            statuses,
            vec![
                AgentStatus::Idle,
                AgentStatus::Working,
                AgentStatus::Working,
                AgentStatus::Working,
                AgentStatus::ToolRunning,
                AgentStatus::Working,
                AgentStatus::Working,
                AgentStatus::Done,
                AgentStatus::Idle,
            ]
        );
        let session = sessions.values().next().unwrap();
        assert_eq!(session.workspace, "/home/u/proj");
        assert_eq!(session.machine.as_deref(), Some("dev"));
        assert!(session
            .user_prompt_preview
            .as_deref()
            .unwrap_or_default()
            .contains("echo pi-e2e-ok"));
        assert_eq!(
            session.last_response_preview.as_deref(),
            Some("`pi-e2e-ok`")
        );
    }

    #[test]
    fn replays_real_opencode_lifecycle_into_normalized_states() {
        let sid = "ses_f7002ecbaffedPghK01xrexX8G";
        let envelopes = [
            format!(
                r#"{{"source":"opencode","machine":"dev","payload":{{"event":{{"id":"e1","type":"session.created","properties":{{"sessionID":"{sid}","info":{{"directory":"/home/u/proj","title":"New session"}}}}}},"directory":"/home/u/proj"}}}}"#
            ),
            format!(
                r#"{{"source":"opencode","machine":"dev","payload":{{"event":{{"id":"e2","type":"session.updated","properties":{{"sessionID":"{sid}","info":{{"directory":"/home/u/proj","title":"Running echo oc-e2e-ok"}}}}}},"directory":"/home/u/proj"}}}}"#
            ),
            // user 消息 part 无 time 字段，应被跳过。
            format!(
                r#"{{"source":"opencode","machine":"dev","payload":{{"event":{{"id":"e3","type":"message.part.updated","properties":{{"sessionID":"{sid}","part":{{"type":"text","text":"use bash to run"}}}}}}}}}}"#
            ),
            format!(
                r#"{{"source":"opencode","machine":"dev","payload":{{"event":{{"id":"e4","type":"session.status","properties":{{"sessionID":"{sid}","status":{{"type":"busy"}}}}}}}}}}"#
            ),
            format!(
                r#"{{"source":"opencode","machine":"dev","payload":{{"event":{{"id":"bitcat-c1-before","type":"tool.execute.before","properties":{{"sessionID":"{sid}","tool":"bash","args":{{"command":"echo oc-e2e-ok"}}}}}},"directory":"/home/u/proj"}}}}"#
            ),
            format!(
                r#"{{"source":"opencode","machine":"dev","payload":{{"event":{{"id":"bitcat-c1-after","type":"tool.execute.after","properties":{{"sessionID":"{sid}","tool":"bash","args":{{"command":"echo oc-e2e-ok"}}}}}},"directory":"/home/u/proj"}}}}"#
            ),
            format!(
                r#"{{"source":"opencode","machine":"dev","payload":{{"event":{{"id":"e5","type":"message.part.updated","properties":{{"sessionID":"{sid}","part":{{"type":"text","text":"`oc-e2e-ok`","time":{{"start":1789122,"end":1789123}}}}}}}}}}}}"#
            ),
            format!(
                r#"{{"source":"opencode","machine":"dev","payload":{{"event":{{"id":"e6","type":"session.idle","properties":{{"sessionID":"{sid}"}}}}}}}}"#
            ),
        ];
        let mut sessions = std::collections::HashMap::new();
        let statuses: Vec<AgentStatus> = envelopes
            .iter()
            .filter_map(|raw| parse_agent_hook_payload(raw, 42).unwrap())
            .map(|event| {
                apply_session_event(&mut sessions, event);
                sessions.values().next().unwrap().status
            })
            .collect();
        assert_eq!(
            statuses,
            vec![
                AgentStatus::Idle,
                AgentStatus::Working,
                AgentStatus::Working,
                AgentStatus::ToolRunning,
                AgentStatus::Working,
                AgentStatus::Working,
                AgentStatus::Done,
            ]
        );
        let session = sessions.values().next().unwrap();
        assert_eq!(session.workspace, "/home/u/proj");
        assert!(session
            .user_prompt_preview
            .as_deref()
            .unwrap_or_default()
            .contains("echo oc-e2e-ok"));
        assert_eq!(
            session.last_response_preview.as_deref(),
            Some("`oc-e2e-ok`")
        );
    }

    #[test]
    fn legacy_state_migrates_codex_suggestions_without_hiding_real_tasks() {
        let suggestion = ClaudeHookEvent::from_json(
            r#"{
                "session_id": "suggest-1",
                "hook_event_name": "UserPromptSubmit",
                "cwd": "D:\\repo",
                "prompt": "This is an app-generated request for a suggested next user message. The user did not write this message."
            }"#,
        )
        .unwrap()
        .into_session_event_from(AgentSource::Codex, 10, None)
        .unwrap()
        .into_session();
        let mut suggestion = suggestion;
        suggestion.origin = AgentSessionOrigin::Interactive;
        let user = ClaudeHookEvent::from_json(
            r#"{
                "session_id": "user-1",
                "hook_event_name": "UserPromptSubmit",
                "cwd": "D:\\repo",
                "prompt": "Fix the failing test."
            }"#,
        )
        .unwrap()
        .into_session_event_from(AgentSource::Codex, 10, None)
        .unwrap()
        .into_session();
        let mut state = AgentWatchPersistedState {
            schema_version: 1,
            saved_at_ms: 10,
            sessions: vec![suggestion, user],
            ack_at_ms: HashMap::new(),
        };

        assert!(migrate_agent_watch_state(&mut state));
        assert_eq!(state.schema_version, AGENT_WATCH_STATE_VERSION);
        assert_eq!(
            state.sessions[0].origin,
            AgentSessionOrigin::ProviderInternal
        );
        assert_eq!(state.sessions[1].origin, AgentSessionOrigin::Interactive);
        assert!(!migrate_agent_watch_state(&mut state));
    }

    #[test]
    fn internal_sessions_do_not_mark_pet_busy_until_promoted() {
        let monitor = SharedAgentMonitor::default();
        let internal = ClaudeHookEvent::from_json(
            r#"{
                "session_id": "suggest-1",
                "hook_event_name": "UserPromptSubmit",
                "cwd": "D:\\repo",
                "prompt": "This is an app-generated request for a suggested next user message. The user did not write this message."
            }"#,
        )
        .unwrap()
        .into_session_event_from(AgentSource::Codex, 10, None)
        .unwrap()
        .into_session();
        monitor
            .sessions
            .lock()
            .unwrap()
            .insert("suggest-1".into(), internal);
        assert!(!any_session_busy(&monitor));

        let mut promoted = monitor
            .sessions
            .lock()
            .unwrap()
            .get("suggest-1")
            .unwrap()
            .clone();
        promoted.has_run_tools = true;
        monitor
            .sessions
            .lock()
            .unwrap()
            .insert("suggest-1".into(), promoted);
        assert!(any_session_busy(&monitor));
    }

    #[test]
    fn recent_agent_events_deduplicates_short_window() {
        let mut recent = RecentAgentEvents::default();
        assert!(recent.should_accept("same".into(), 1_000));
        assert!(!recent.should_accept("same".into(), 1_500));
        assert!(recent.should_accept("same".into(), 3_000));
    }

    #[test]
    fn evict_stale_sessions_respects_silence_limits() {
        let monitor = SharedAgentMonitor::default();
        let now = 30 * 24 * 60 * 60 * 1000; // 30 天基准
        let make = |id: &str, status: AgentStatus, updated: u64| AgentSession {
            session_id: id.into(),
            source: AgentSource::ClaudeCode,
            origin: AgentSessionOrigin::Interactive,
            workspace: format!("D:\\repo\\{id}"),
            parent_session_id: None,
            status,
            tool_name: None,
            tool_input_preview: None,
            user_prompt_preview: None,
            last_response_preview: None,
            background: false,
            agent_id: None,
            agent_type: None,
            task_id: None,
            output_file: None,
            pid: None,
            machine: None,
            recent_action: None,
            first_seen_at_ms: updated,
            has_run_tools: true,
            tokens_in: None,
            tokens_out: None,
            cost_usd_micros: None,
            waiting_reason: None,
            updated_at_ms: updated,
            status_changed_at_ms: updated,
            needs_user: false,
        };
        {
            let mut sessions = monitor.sessions.lock().unwrap();
            // Working 沉默 1 小时：保留（24h 上限内）。
            sessions.insert(
                "fresh-working".into(),
                make("fresh-working", AgentStatus::Working, now - 60 * 60 * 1000),
            );
            // Working 沉默 25 小时：僵尸，淘汰。
            sessions.insert(
                "zombie-working".into(),
                make(
                    "zombie-working",
                    AgentStatus::Working,
                    now - 25 * 60 * 60 * 1000,
                ),
            );
            // Waiting 沉默 3 天：保留（7 天上限内）。
            sessions.insert(
                "fresh-waiting".into(),
                make(
                    "fresh-waiting",
                    AgentStatus::Waiting,
                    now - 3 * 24 * 60 * 60 * 1000,
                ),
            );
            // Waiting 沉默 8 天：淘汰。
            sessions.insert(
                "zombie-waiting".into(),
                make(
                    "zombie-waiting",
                    AgentStatus::Waiting,
                    now - 8 * 24 * 60 * 60 * 1000,
                ),
            );
            // Done 沉默 31 分钟：淘汰。
            sessions.insert(
                "stale-done".into(),
                make("stale-done", AgentStatus::Done, now - 31 * 60 * 1000),
            );
            // Done 沉默 29 分钟：保留。
            sessions.insert(
                "fresh-done".into(),
                make("fresh-done", AgentStatus::Done, now - 29 * 60 * 1000),
            );
            // 后台子代理沉默 2 小时：淘汰；30 分钟：保留。
            let mut stale_background = make(
                "stale-background",
                AgentStatus::Working,
                now - 2 * 3_600_000,
            );
            stale_background.background = true;
            sessions.insert("stale-background".into(), stale_background);
            let mut fresh_background =
                make("fresh-background", AgentStatus::Working, now - 30 * 60_000);
            fresh_background.background = true;
            sessions.insert("fresh-background".into(), fresh_background);
            let mut stale_internal =
                make("stale-internal", AgentStatus::Working, now - 31 * 60_000);
            stale_internal.origin = AgentSessionOrigin::ProviderInternal;
            stale_internal.has_run_tools = false;
            sessions.insert("stale-internal".into(), stale_internal);
            let mut promoted_internal =
                make("promoted-internal", AgentStatus::Working, now - 31 * 60_000);
            promoted_internal.origin = AgentSessionOrigin::ProviderInternal;
            promoted_internal.has_run_tools = true;
            sessions.insert("promoted-internal".into(), promoted_internal);
        }
        let evicted = monitor.evict_stale_sessions(now);
        assert_eq!(evicted, 5);
        let sessions = monitor.sessions.lock().unwrap();
        assert!(sessions.contains_key("fresh-working"));
        assert!(sessions.contains_key("fresh-waiting"));
        assert!(sessions.contains_key("fresh-done"));
        assert!(sessions.contains_key("fresh-background"));
        assert!(sessions.contains_key("promoted-internal"));
        assert!(!sessions.contains_key("stale-internal"));
        assert!(!sessions.contains_key("zombie-working"));
        assert!(!sessions.contains_key("zombie-waiting"));
        assert!(!sessions.contains_key("stale-done"));
        assert!(!sessions.contains_key("stale-background"));
    }

    #[test]
    fn session_is_expired_covers_all_branches() {
        let now = 100 * 24 * 60 * 60 * 1000;
        let make = |status: AgentStatus, age_ms: u64| AgentSession {
            session_id: "x".into(),
            source: AgentSource::ClaudeCode,
            origin: AgentSessionOrigin::Interactive,
            workspace: "D:\\x".into(),
            parent_session_id: None,
            status,
            tool_name: None,
            tool_input_preview: None,
            user_prompt_preview: None,
            last_response_preview: None,
            background: false,
            agent_id: None,
            agent_type: None,
            task_id: None,
            output_file: None,
            pid: None,
            machine: None,
            recent_action: None,
            first_seen_at_ms: now - age_ms,
            has_run_tools: true,
            tokens_in: None,
            tokens_out: None,
            cost_usd_micros: None,
            waiting_reason: None,
            updated_at_ms: now - age_ms,
            status_changed_at_ms: now - age_ms,
            needs_user: false,
        };
        // Working: 5h 保留, 7h 过期
        assert!(!session_is_expired(
            &make(AgentStatus::Working, 5 * 3_600_000),
            now
        ));
        assert!(session_is_expired(
            &make(AgentStatus::Working, 7 * 3_600_000),
            now
        ));
        // ToolRunning: 同 Working
        assert!(session_is_expired(
            &make(AgentStatus::ToolRunning, 7 * 3_600_000),
            now
        ));
        // Compacting: 同 Working
        assert!(session_is_expired(
            &make(AgentStatus::Compacting, 7 * 3_600_000),
            now
        ));
        // Waiting: 6 天保留, 8 天过期
        assert!(!session_is_expired(
            &make(AgentStatus::Waiting, 6 * 24 * 3_600_000),
            now
        ));
        assert!(session_is_expired(
            &make(AgentStatus::Waiting, 8 * 24 * 3_600_000),
            now
        ));
        // Done: 29 分钟保留, 31 分钟过期
        assert!(!session_is_expired(
            &make(AgentStatus::Done, 29 * 60_000),
            now
        ));
        assert!(session_is_expired(
            &make(AgentStatus::Done, 31 * 60_000),
            now
        ));
    }

    #[test]
    fn agent_toast_keeps_nudge_copy_short() {
        let session = AgentSession {
            session_id: "wait".into(),
            source: AgentSource::ClaudeCode,
            origin: AgentSessionOrigin::Interactive,
            workspace: "/mnt/chestnut/chestnut/01_downstrm/01_population/data".into(),
            parent_session_id: None,
            status: AgentStatus::Waiting,
            tool_name: Some("Shell".into()),
            tool_input_preview: Some(
                "Monitor event: br91auk2l with lots of raw debug detail".into(),
            ),
            user_prompt_preview: Some("br91auk2l".into()),
            last_response_preview: None,
            background: false,
            agent_id: None,
            agent_type: None,
            task_id: None,
            output_file: None,
            pid: None,
            machine: Some("qy113".into()),
            recent_action: None,
            first_seen_at_ms: 10,
            has_run_tools: false,
            tokens_in: None,
            tokens_out: None,
            cost_usd_micros: None,
            waiting_reason: None,
            updated_at_ms: 10,
            status_changed_at_ms: 10,
            needs_user: true,
        };
        let nudge = AgentNudge {
            session_id: "wait".into(),
            kind: AgentNudgeKind::WaitingForUser,
            message: "long legacy message".into(),
            mood: bitcat_core::pet_event::PetMood::Confused,
            ttl_ms: 12_000,
            use_tts: false,
        };

        let toast = agent_toast_payload(&nudge, &session);

        assert_eq!(toast.title, "data 等你处理");
        assert_eq!(toast.context, "Claude Code · qy113");
        assert_eq!(toast.detail, "Shell 需要确认");
        assert!(!toast.title.contains("/mnt/"));
        assert!(!toast.detail.contains("Monitor event"));
        assert!(!toast.detail.contains("br91auk2l"));
    }

    #[test]
    fn agent_notification_uses_high_priority_nudge_copy() {
        let session = AgentSession {
            session_id: "wait".into(),
            source: AgentSource::Codex,
            origin: AgentSessionOrigin::Interactive,
            workspace: "D:\\C\\Desktop\\ai\\bitcat".into(),
            parent_session_id: None,
            status: AgentStatus::Waiting,
            tool_name: Some("Patch".into()),
            tool_input_preview: Some("raw patch content".into()),
            user_prompt_preview: None,
            last_response_preview: None,
            background: false,
            agent_id: None,
            agent_type: None,
            task_id: None,
            output_file: None,
            pid: None,
            machine: Some("qy113".into()),
            recent_action: None,
            first_seen_at_ms: 10,
            has_run_tools: false,
            tokens_in: None,
            tokens_out: None,
            cost_usd_micros: None,
            waiting_reason: None,
            updated_at_ms: 10,
            status_changed_at_ms: 10,
            needs_user: true,
        };
        let nudge = AgentNudge {
            session_id: "wait".into(),
            kind: AgentNudgeKind::WaitingForUser,
            message: "legacy message".into(),
            mood: bitcat_core::pet_event::PetMood::Confused,
            ttl_ms: 12_000,
            use_tts: false,
        };
        let toast = agent_toast_payload(&nudge, &session);
        let notification = agent_notification_payload(&nudge, &session, &toast);

        assert!(nudge_uses_notification(
            AgentNudgeKind::WaitingForUser,
            &session
        ));
        assert!(nudge_uses_notification(AgentNudgeKind::TaskDone, &session));
        assert!(nudge_uses_notification(AgentNudgeKind::TaskError, &session));
        assert!(!nudge_uses_notification(
            AgentNudgeKind::AwayWhileWorking,
            &session
        ));
        assert_eq!(notification.source, "agent_watch");
        assert_eq!(notification.tone, "warning");
        assert_eq!(notification.title, "bitcat · Codex · Patch 需要查看");
        assert!(notification.body.is_none());
        assert!(!notification
            .body
            .as_deref()
            .unwrap_or("")
            .contains("bitcat"));
        assert!(notification.actions.is_empty());
        assert!(notification.reminder_id.is_none());
    }

    #[test]
    fn agent_done_notification_collapses_redundant_status_body() {
        let session = AgentSession {
            session_id: "done".into(),
            source: AgentSource::Codex,
            origin: AgentSessionOrigin::Interactive,
            workspace: "D:\\C\\Desktop\\ai\\pg_gpu".into(),
            parent_session_id: None,
            status: AgentStatus::Done,
            tool_name: None,
            tool_input_preview: None,
            user_prompt_preview: None,
            last_response_preview: None,
            background: false,
            agent_id: None,
            agent_type: None,
            task_id: None,
            output_file: None,
            pid: None,
            machine: None,
            recent_action: None,
            first_seen_at_ms: 10,
            has_run_tools: false,
            tokens_in: None,
            tokens_out: None,
            cost_usd_micros: None,
            waiting_reason: None,
            updated_at_ms: 10,
            status_changed_at_ms: 10,
            needs_user: false,
        };
        let nudge = AgentNudge {
            session_id: "done".into(),
            kind: AgentNudgeKind::TaskDone,
            message: "legacy message".into(),
            mood: bitcat_core::pet_event::PetMood::Happy,
            ttl_ms: 8_000,
            use_tts: false,
        };
        let toast = agent_toast_payload(&nudge, &session);
        let notification = agent_notification_payload(&nudge, &session, &toast);

        assert_eq!(notification.title, "pg_gpu · Codex · 已完成");
        assert!(notification.body.is_none());
    }

    #[test]
    fn agent_tool_error_does_not_show_top_notification() {
        let mut session = AgentSession {
            session_id: "tool-error".into(),
            source: AgentSource::ClaudeCode,
            origin: AgentSessionOrigin::Interactive,
            workspace: "D:\\C\\Desktop\\ai\\pg_gpu".into(),
            parent_session_id: None,
            status: AgentStatus::Error,
            tool_name: Some("Read".into()),
            tool_input_preview: Some("missing.txt".into()),
            user_prompt_preview: None,
            last_response_preview: None,
            background: false,
            agent_id: None,
            agent_type: None,
            task_id: None,
            output_file: None,
            pid: None,
            machine: None,
            recent_action: None,
            first_seen_at_ms: 10,
            has_run_tools: false,
            tokens_in: None,
            tokens_out: None,
            cost_usd_micros: None,
            waiting_reason: None,
            updated_at_ms: 10,
            status_changed_at_ms: 10,
            needs_user: true,
        };

        assert!(!nudge_uses_notification(
            AgentNudgeKind::TaskError,
            &session
        ));

        session.tool_name = None;
        assert!(nudge_uses_notification(AgentNudgeKind::TaskError, &session));
    }

    #[test]
    fn remote_access_switches_gate_view_and_installer() {
        let mut settings = AgentWatchSettings {
            remote_view_enabled: false,
            ..AgentWatchSettings::default()
        };
        assert_eq!(
            remote_access_forbidden("/watch", &settings, true).map(|response| response.status),
            Some("403 Forbidden")
        );
        assert_eq!(
            remote_access_forbidden("/agent-sessions", &settings, true)
                .map(|response| response.status),
            Some("403 Forbidden")
        );
        assert_eq!(
            remote_access_forbidden("/manifest.webmanifest", &settings, true)
                .map(|response| response.status),
            Some("403 Forbidden")
        );
        assert!(remote_access_forbidden("/health", &settings, true).is_none());

        settings.remote_view_enabled = true;
        settings.remote_install_enabled = false;
        assert_eq!(
            remote_access_forbidden("/remote-install.sh", &settings, true)
                .map(|response| response.status),
            Some("403 Forbidden")
        );
        assert!(remote_access_forbidden("/watch", &settings, true).is_none());
        assert_eq!(
            remote_access_forbidden("/watch", &settings, false).map(|response| response.status),
            Some("403 Forbidden")
        );
    }

    #[test]
    fn remote_sender_terminal_events_bypass_backoff_and_retry() {
        let script = include_str!("../../scripts/remote-install.sh");
        assert!(script.contains("TERMINAL_SEND_RETRIES"));
        assert!(script
            .contains("Stop|SessionEnd|PostToolUse|PostToolUseFailure|TaskCompleted|SubagentStop"));
        assert!(script.contains(r#"can_attempt_network "\$is_terminal" || exit 0"#));
        assert!(script.contains(r#"if [ "\$force" != "1" ]"#));
        assert!(script.contains(r#"while [ "\$attempt" -le "\$retries" ]"#));
    }

    #[test]
    fn watch_manifest_describes_installable_pwa() {
        let manifest: serde_json::Value = serde_json::from_str(&watch_manifest_json()).unwrap();
        assert_eq!(manifest["name"], "BitCat Agent Watch");
        assert_eq!(manifest["start_url"], "/watch");
        assert_eq!(manifest["display"], "standalone");
        assert_eq!(manifest["icons"].as_array().unwrap().len(), 2);
    }
}
