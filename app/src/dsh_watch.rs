//! 只读跟踪 DSH v4 会话，按完整 Zstd 帧推进游标。
//! 只恢复近期活跃状态，子任务并入父卡片；动作摘要只提取标题与文件名。
//! 归一后的状态交给 agent_monitor，与脚本连接共用通知策略。
use crate::agent_monitor::{now_ms, receive_event};
use bitcat_core::{
    agent_session::{
        preview_text, AgentSessionEvent, AgentSessionOrigin, AgentSource, AgentStatus,
        WaitingReason,
    },
    app_settings::AppSettings,
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::Duration,
};
use tracing::warn;

const FILE: &str = "session.v4.jsonl.zstd";
const LIMIT: usize = 16 * 1024 * 1024;

/// 只探测会话目录，不读取凭据或用户配置。
pub(crate) fn root() -> Option<PathBuf> {
    std::env::var_os("DSH_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|p| p.join(".dsh")))
        .map(|p| p.join("sessions"))
        .filter(|p| p.is_dir())
}

/// 独立于 TCP 端口运行；重新启用时重新建立基线。
pub(crate) fn spawn(app: tauri::AppHandle) {
    std::thread::spawn(move || {
        let mut watch = Watch::default();
        loop {
            if AppSettings::load().agent_watch.enabled {
                if let Some(path) = root() {
                    let restoring = !watch.ready;
                    if let Err(e) = watch.poll(&path, |event| {
                        if restoring {
                            crate::agent_monitor::restore_active_dsh(&app, event);
                            return;
                        }
                        if let Err(e) = receive_event(&app, event) {
                            warn!(error=%e,"DSH event delivery failed");
                        }
                    }) {
                        warn!(error=%e,"DSH scan failed");
                    }
                }
            } else {
                watch = Watch::default();
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

#[derive(Default)]
struct Watch {
    ready: bool,
    files: HashMap<PathBuf, Cursor>,
}
fn directories(parent: &Path) -> io::Result<Vec<PathBuf>> {
    fs::read_dir(parent)?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            entry.file_type().ok()?.is_dir().then(|| Ok(entry.path()))
        })
        .collect()
}
impl Watch {
    fn poll(&mut self, root: &Path, mut send: impl FnMut(AgentSessionEvent)) -> io::Result<()> {
        let mut seen = HashSet::new();
        for project in directories(root)? {
            let Ok(dirs) = directories(&project) else {
                continue;
            };
            for dir in dirs {
                let path = dir.join(FILE);
                let Ok(meta) = path.symlink_metadata() else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                seen.insert(path.clone());
                let cursor = self.files.entry(path.clone()).or_default();
                let len = meta.len();
                if !self.ready || len < cursor.pos {
                    *cursor = Cursor::default();
                    // 仅回放近期、大小有界的文件。静默恢复最后一个仍活跃的状态。
                    if !self.ready
                        && len <= LIMIT as u64
                        && meta
                            .modified()
                            .ok()
                            .and_then(|t| t.elapsed().ok())
                            .is_some_and(|age| age < Duration::from_secs(300))
                    {
                        let mut last = None;
                        if let Err(e) = cursor.read(&path, len, &mut |event| last = Some(event)) {
                            warn!(error=%e,"DSH baseline read failed");
                        } else if let Some(mut event) = last.filter(|e| {
                            e.status.is_active() && now_ms().saturating_sub(e.at_ms) < 300_000
                        }) {
                            if let Some(s) = &cursor.session {
                                event.user_prompt_preview =
                                    s.label.clone().or_else(|| s.title.clone());
                                event.agent_type = s.label.clone();
                            }
                            send(event);
                        }
                    }
                    cursor.pos = len;
                    continue;
                }
                if len > cursor.pos {
                    if let Err(e) = cursor.read(&path, len, &mut send) {
                        warn!(error=%e,"DSH read failed");
                    }
                }
            }
        }
        self.files.retain(|p, _| seen.contains(p) || p.exists());
        self.ready = true;
        Ok(())
    }
}
#[derive(Default)]
struct Cursor {
    pos: u64,
    session: Option<Session>,
    ignored: bool,
}
fn decode(frame: &[u8]) -> io::Result<Vec<u8>> {
    let mut decoder = zstd::stream::read::Decoder::new(frame)?;
    decoder.window_log_max(24)?;
    let mut out = Vec::new();
    decoder.take(LIMIT as u64 + 1).read_to_end(&mut out)?;
    if out.len() > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(out)
}
impl Cursor {
    fn read(
        &mut self,
        path: &Path,
        len: u64,
        send: &mut impl FnMut(AgentSessionEvent),
    ) -> io::Result<()> {
        if self.ignored {
            self.pos = len;
            return Ok(());
        }
        let mut file = File::open(path)?;
        if self.session.is_none() {
            let mut header = Vec::new();
            (&mut file).take(len.min(65536)).read_to_end(&mut header)?;
            let Ok(size) = zstd::zstd_safe::find_frame_compressed_size(&header) else {
                if header.len() == 65536 {
                    self.ignored = true;
                    warn!("DSH invalid session header");
                }
                return Ok(());
            };
            let bytes = decode(&header[..size])?;
            let value: Value = serde_json::from_slice(&bytes)?;
            self.session = Session::new(&value);
            if self.session.is_none() {
                self.ignored = true;
                self.pos = len;
                return Ok(());
            }
            self.pos = self.pos.max(size as u64);
        }
        file.seek(SeekFrom::Start(self.pos))?;
        let mut buf = Vec::new();
        file.take((len - self.pos).min(LIMIT as u64))
            .read_to_end(&mut buf)?;
        let mut rest = &buf[..];
        while !rest.is_empty() {
            let Ok(size) = zstd::zstd_safe::find_frame_compressed_size(rest) else {
                // 半帧留到下一轮。损坏时仅在下一个完整帧处恢复。
                if let Some(next) = rest.windows(4).enumerate().skip(1).find_map(|(i, b)| {
                    (b == [0x28, 0xb5, 0x2f, 0xfd]
                        && zstd::zstd_safe::find_frame_compressed_size(&rest[i..]).is_ok())
                    .then_some(i)
                }) {
                    warn!(bytes = next, "DSH skipped damaged frame");
                    self.pos += next as u64;
                    rest = &rest[next..];
                    continue;
                }
                if rest.len() == LIMIT {
                    self.pos += (LIMIT - 3) as u64;
                    warn!("DSH skipped oversized frame");
                }
                break;
            };
            match decode(&rest[..size]) {
                Ok(bytes) => {
                    for line in bytes.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
                        if let Ok(row) = serde_json::from_slice::<Value>(line) {
                            if let Some(event) = self.session.as_mut().and_then(|s| s.event(&row)) {
                                send(event)
                            }
                        } else {
                            warn!("DSH invalid event record");
                        }
                    }
                }
                Err(e) => warn!(error=%e,"DSH damaged frame"),
            }
            rest = &rest[size..];
            self.pos += size as u64;
        }
        Ok(())
    }
}

struct Session {
    id: String,
    cwd: String,
    pending: HashSet<String>,
    parent: Option<String>,
    label: Option<String>,
    title: Option<String>,
}
impl Session {
    fn new(h: &Value) -> Option<Self> {
        if h["type"] != "session" || h["version"] != 4 || h["delegationDepth"].as_u64().is_none() {
            return None;
        }
        let id = h["id"].as_str()?.trim();
        if id.is_empty() {
            return None;
        }
        let parent = if h["delegationDepth"] == 0 {
            None
        } else {
            let p = h["parentSession"].as_str()?.trim();
            if p.is_empty() || p == id {
                return None;
            }
            Some(format!("dsh:{p}"))
        };
        Some(Self {
            parent,
            label: None,
            title: None,

            id: format!("dsh:{id}"),
            cwd: h["cwd"].as_str()?.to_owned(),
            pending: HashSet::new(),
        })
    }
    fn event(&mut self, row: &Value) -> Option<AgentSessionEvent> {
        use AgentStatus::*;
        let d = &row["data"];
        let mut tool = None;
        let mut message = None;
        let mut input = None;
        let status = match row["type"].as_str()? {
            "session/title" => {
                self.title = preview_text(d["title"].as_str()?, 64);
                return None;
            }
            "subagent/descriptor" => {
                self.label = preview_text(d["label"].as_str()?, 40);
                return None;
            }
            "turn/start" => {
                self.pending.clear();
                Working
            }
            "approval/asked" => {
                self.pending.insert(d["id"].to_string());
                tool = d["toolName"].as_str();
                Waiting
            }
            "approval/decided" => {
                self.pending.remove(&d["id"].to_string());
                if !self.pending.is_empty() {
                    return None;
                }
                Working
            }
            "tool/call" | "tool/ptc-dispatch-start" if self.pending.is_empty() => {
                let name = d["name"].as_str()?;
                tool = Some(name);
                let file = matches!(name, "read" | "edit" | "write")
                    .then(|| d["arguments"]["file_path"].as_str())
                    .flatten()
                    .and_then(|p| p.rsplit(['/', '\\']).next())
                    .and_then(|s| preview_text(s, 64));
                if let Some(file) = file.as_ref() {
                    input = Some(serde_json::json!({"file_path":file}).to_string());
                }
                ToolRunning
            }
            "tool/result" if self.pending.is_empty() => Working,
            "turn/end" => {
                self.pending.clear();
                match d["reason"]["kind"].as_str()? {
                    "completed" => Done,
                    "aborted" => Interrupted,
                    "error" => {
                        message = Some("任务出错，请回到 DSH 查看原因。");
                        Error
                    }
                    "max-tokens" => {
                        message = Some("回复达到长度上限，请回到 DSH 继续。");
                        Error
                    }
                    _ => return None,
                }
            }
            _ => return None,
        };
        Some(AgentSessionEvent {
            session_id: self.id.clone(),
            source: AgentSource::Dsh,
            origin: if self.parent.is_some() {
                AgentSessionOrigin::Subagent
            } else {
                AgentSessionOrigin::Interactive
            },
            workspace: self.cwd.clone(),
            parent_session_id: self.parent.clone(),
            status,
            tool_name: tool.map(|s| s.chars().take(80).collect()),
            tool_input_preview: input,
            user_prompt_preview: self.label.clone().or_else(|| self.title.clone()),
            last_response_preview: message.map(str::to_owned),
            background: self.parent.is_some(),
            agent_id: self.parent.as_ref().map(|_| self.id.clone()),
            agent_type: self.label.clone(),
            task_id: None,
            output_file: None,
            pid: None,
            machine: None,
            at_ms: row["time"].as_u64().unwrap_or_else(now_ms),
            needs_user: status.needs_user(),
            usage: None,
            waiting_reason: (status == Waiting).then_some(WaitingReason::Permission),
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;
    use AgentStatus::*;

    fn frame(row: Value) -> Vec<u8> {
        zstd::encode_all(format!("{row}\n").as_bytes(), 1).unwrap()
    }
    fn header(depth: u32) -> Value {
        json!({"type":"session","version":4,"id":"demo","cwd":"C:/dev","delegationDepth":depth})
    }
    fn append(path: &Path, bytes: &[u8]) {
        fs::OpenOptions::new()
            .append(true)
            .open(path)
            .unwrap()
            .write_all(bytes)
            .unwrap()
    }
    fn poll(w: &mut Watch, p: &Path) -> Vec<AgentStatus> {
        let mut states = vec![];
        w.poll(p, |e| {
            assert_eq!(e.source, AgentSource::Dsh);
            assert_eq!(e.session_id, "dsh:demo");
            assert_eq!(e.workspace, "C:/dev");
            assert!(e.tool_input_preview.is_none() && e.user_prompt_preview.is_none());
            states.push(e.status)
        })
        .unwrap();
        states
    }

    #[test]
    fn baseline_append_partial_frame_corruption_and_reset() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = root.join("project/session");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        let mut w = Watch::default();
        let h = frame(header(0));
        let done = frame(json!({"type":"turn/end","data":{"reason":{"kind":"completed"}}}));
        fs::write(&path, &h).unwrap();
        append(&path, &done);
        assert!(poll(&mut w, root).is_empty());
        append(&path, &frame(json!({"type":"turn/start"})));
        append(&path, &done[..10]);
        assert_eq!(poll(&mut w, root), [Working]);
        append(&path, &done[10..]);
        assert_eq!(poll(&mut w, root), [Done]);
        assert!(poll(&mut w, root).is_empty());
        fs::write(&path, h).unwrap();
        assert!(poll(&mut w, root).is_empty());
        append(&path, b"broken");
        append(&path, &done);
        assert_eq!(poll(&mut w, root), [Done]);
        fs::remove_file(path).unwrap();
        assert!(poll(&mut w, root).is_empty());
        assert!(w.files.is_empty());
    }

    #[test]
    fn new_session_skips_unlinked_children_and_preserves_pending_approvals() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut w = Watch::default();
        assert!(poll(&mut w, root).is_empty());
        for depth in 0..=1 {
            let dir = root.join(format!("project/session-{depth}"));
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join(FILE);
            fs::write(&path, frame(header(depth))).unwrap();
            for r in [
                json!({"type":"turn/start"}),
                json!({"type":"user/message","data":{"text":"private"}}),
                json!({"type":"tool/call","data":{"name":"read","arguments":"private"}}),
                json!({"type":"approval/asked","data":{"id":"a"}}),
                json!({"type":"approval/asked","data":{"id":"b"}}),
                json!({"type":"tool/result"}),
                json!({"type":"approval/decided","data":{"id":"a"}}),
                json!({"type":"approval/decided","data":{"id":"b"}}),
                json!({"type":"step/end"}),
                json!({"type":"turn/end","data":{"reason":{"kind":"aborted"}}}),
            ] {
                append(&path, &frame(r))
            }
        }
        assert_eq!(
            poll(&mut w, root),
            [Working, ToolRunning, Waiting, Waiting, Working, Interrupted]
        );
    }

    #[test]
    fn error_message_does_not_leak_into_next_turn() {
        let mut s = Session::new(&header(0)).unwrap();
        let mut session = s
            .event(&json!({"type":"turn/end","data":{"reason":{"kind":"error"}}}))
            .unwrap()
            .into_session();
        assert!(session.last_response_preview.is_some());
        session.apply_event(s.event(&json!({"type":"turn/start"})).unwrap());
        assert!(session.last_response_preview.is_none());
    }

    #[test]
    fn nested_actions_and_subagents_use_only_display_metadata() {
        let mut child = header(1);
        child["parentSession"] = json!("session-main");
        let mut s = Session::new(&child).unwrap();
        s.event(&json!({"type":"subagent/descriptor","data":{"label":"检查构建"}}));
        let e=s.event(&json!({"type":"tool/ptc-dispatch-start","data":{"name":"edit","arguments":{"file_path":"C:/private/入口.rs","new_string":"secret"}}})).unwrap();
        assert_eq!(e.parent_session_id.as_deref(), Some("dsh:session-main"));
        assert!(e.background);
        assert_eq!(e.agent_type.as_deref(), Some("检查构建"));
        let view =
            bitcat_core::agent_session::AgentSessionView::from_session(&e.into_session(), now_ms());
        assert_eq!(view.display.headline, "修改");
        assert_eq!(view.display.detail, "入口.rs");
        assert!(!serde_json::to_string(&view).unwrap().contains("private"));
    }

    #[test]
    fn baseline_restores_only_the_last_active_state() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("p/s");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        fs::write(&path, frame(header(0))).unwrap();
        append(&path, &frame(json!({"type":"turn/start"})));
        append(
            &path,
            &frame(json!({"type":"session/title","data":{"title":"整理插件"}})),
        );
        let mut watch = Watch::default();
        let mut events = vec![];
        watch.poll(tmp.path(), |e| events.push(e)).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].user_prompt_preview.as_deref(), Some("整理插件"));
        assert!(poll(&mut watch, tmp.path()).is_empty());
    }

    #[test]
    fn terminal_state_mapping() {
        let mut h = header(0);
        let mut s = Session::new(&h).unwrap();
        h["version"] = json!(5);
        assert!(Session::new(&h).is_none());
        for (kind, status) in [
            ("completed", Some(Done)),
            ("aborted", Some(Interrupted)),
            ("error", Some(Error)),
            ("max-tokens", Some(Error)),
            ("other", None),
        ] {
            assert_eq!(
                s.event(&json!({"type":"turn/end","data":{"reason":{"kind":kind}}}))
                    .map(|e| e.status),
                status
            )
        }
    }

    #[test]
    #[ignore = "read-only local DSH replay; no UI or persistence"]
    fn replay_local_dsh() {
        let path = root().unwrap();
        let mut w = Watch {
            ready: true,
            ..Default::default()
        };
        let mut totals = HashMap::new();
        let mut sessions = HashMap::new();
        w.poll(&path, |event| {
            *totals.entry(event.status).or_insert(0usize) += 1;
            bitcat_core::agent_session::apply_session_event(&mut sessions, event);
        })
        .unwrap();
        println!(
            "files={} sessions={} statuses={totals:?}",
            w.files.len(),
            sessions.len()
        );
        let children = sessions.values().filter(|s| s.background).count();
        let linked = sessions
            .values()
            .filter(|s| {
                s.parent_session_id
                    .as_ref()
                    .is_some_and(|p| sessions.contains_key(p))
            })
            .count();
        println!("children={children} linked={linked}");
        assert!(totals.contains_key(&Done));
    }
}
