//! Claude Code、Codex 与 ZCode 的同构 hook 事件解析。
//!
//! 这些 hook payload 可能随版本演进，因此这里接受宽松 JSON 字段，再转换为
//! 项目内部稳定的 `AgentSessionEvent`，并在 Codex 适配层标记建议/记忆整理等内部请求。
//! 本模块只提取 session、cwd、hook 名称和短 preview，不保存完整工具输入或对话内容。

use crate::agent_session::{
    AgentSessionEvent, AgentSessionOrigin, AgentSource, AgentStatus, WaitingReason, preview_text,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const PREVIEW_CHARS: usize = 160;
/// Codex Desktop 为“下一条消息建议”创建的临时 fork 会话提示。
const CODEX_SUGGESTION_PROMPT_PREFIX: &str = "This is an app-generated request for a suggested next user message. The user did not write this message.";
/// Codex 的 rollout 记忆整理也是提供方内部请求，不应占 Agent Watch 卡片。
const CODEX_MEMORY_PROMPT_PREFIX: &str =
    "Consolidate the supplied rollout summaries into `memory_summary.md`";

/// 判断 Codex 提示是否来自提供方内部工作流。
///
/// Codex 当前 hook payload 没有 origin/parent 字段，建议请求只表现为临时 fork
/// 会话；因此这里使用开头锚定的稳定协议指纹，并放在 Codex 适配器内，避免
/// 通用状态层依赖提示词文本。未知内容默认按真实用户任务处理。
pub fn is_codex_internal_prompt(prompt: Option<&str>) -> bool {
    prompt.is_some_and(|value| {
        let value = value.trim_start();
        value.starts_with(CODEX_SUGGESTION_PROMPT_PREFIX)
            || value.starts_with(CODEX_MEMORY_PROMPT_PREFIX)
    })
}

/// 宽松的 Claude Code hook payload。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ClaudeHookEvent {
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub hook_event_name: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub tool_name: Option<String>,
    #[serde(default)]
    pub tool_input: Option<Value>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub last_assistant_message: Option<String>,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Default)]
struct BackgroundFields {
    parent_session_id: Option<String>,
    background: bool,
    agent_id: Option<String>,
    agent_type: Option<String>,
    task_id: Option<String>,
    output_file: Option<String>,
}

impl ClaudeHookEvent {
    /// 解析 hook JSON 并兼容少量常见别名字段。
    pub fn from_json(raw: &str) -> Result<Self, String> {
        let value: Value =
            serde_json::from_str(raw).map_err(|e| format!("Claude hook JSON 解析失败: {e}"))?;
        let mut event: Self = serde_json::from_value(value.clone())
            .map_err(|e| format!("Claude hook payload 反序列化失败: {e}"))?;
        event.fill_aliases(&value);
        Ok(event)
    }

    /// 转换为归一 session event。
    pub fn into_session_event(self, now_ms: u64) -> Result<AgentSessionEvent, String> {
        self.into_session_event_from(AgentSource::ClaudeCode, now_ms, None)
    }

    /// 转换为归一 session event，并允许调用方标记真实来源。
    pub fn into_session_event_from(
        self,
        source: AgentSource,
        now_ms: u64,
        machine: Option<String>,
    ) -> Result<AgentSessionEvent, String> {
        let session_id_alias = string_field(&self.extra, "sessionId");
        let session_id_snake_alias = string_field(&self.extra, "session_id");
        let session_id = first_non_empty([
            self.session_id.as_deref(),
            session_id_alias.as_deref(),
            session_id_snake_alias.as_deref(),
        ])
        .ok_or_else(|| "Claude hook 缺少 session_id".to_string())?;

        let event_alias = string_field(&self.extra, "event");
        let hook_event_alias = string_field(&self.extra, "hookEventName");
        let hook_name = first_non_empty([
            self.hook_event_name.as_deref(),
            self.status.as_deref(),
            event_alias.as_deref(),
            hook_event_alias.as_deref(),
        ])
        .unwrap_or("unknown");

        let mut status = map_hook_status(hook_name);
        // Notification 有两种语义：需要权限（真告警）与空闲等待输入（回合已结束，
        // 只是轮到用户输入）。后者不应把已完成的卡片重新标成「需要你处理」。
        // 这里解析协议 message 字段区分，未知文案保守按待处理保留，避免漏报。
        let mut notification_reason: Option<WaitingReason> = None;
        if normalize_hook_name(hook_name).as_str() == "notification" {
            let message = string_field(&self.extra, "message")
                .unwrap_or_default()
                .to_ascii_lowercase();
            if message.contains("waiting for your input") {
                status = AgentStatus::Done;
            } else if message.contains("permission") {
                notification_reason = Some(WaitingReason::Permission);
            }
        }
        let tool_name = self
            .tool_name
            .or_else(|| string_field(&self.extra, "toolName"))
            .or_else(|| nested_string(&self.extra, &["tool", "name"]));
        let tool_input = self
            .tool_input
            .as_ref()
            .cloned()
            .or_else(|| value_field(&self.extra, "tool_input"))
            .or_else(|| value_field(&self.extra, "toolInput"));
        let tool_input_preview = tool_input
            .as_ref()
            .and_then(|value| preview_tool_input(tool_name.as_deref(), value));
        let tool_response = value_field(&self.extra, "tool_response")
            .or_else(|| value_field(&self.extra, "toolResponse"));
        let background = background_fields(
            session_id,
            hook_name,
            tool_name.as_deref(),
            tool_input.as_ref(),
            tool_response.as_ref(),
            &self.extra,
        );
        if matches!(
            normalize_hook_name(hook_name).as_str(),
            "subagentstop" | "taskcompleted"
        ) {
            status = AgentStatus::Done;
        } else if background.background {
            status = AgentStatus::Working;
        }

        let extra_prompt = string_field(&self.extra, "user_prompt");
        let raw_prompt = self.prompt.as_deref().or(extra_prompt.as_deref());
        let origin = if background.background {
            AgentSessionOrigin::Subagent
        } else if source == AgentSource::Codex
            && (is_codex_internal_prompt(raw_prompt)
                || (normalize_hook_name(hook_name).as_str() == "sessionstart"
                    && string_field(&self.extra, "source").as_deref() == Some("fork")))
        {
            AgentSessionOrigin::ProviderInternal
        } else {
            AgentSessionOrigin::Interactive
        };

        let workspace = first_non_empty([
            self.cwd.as_deref(),
            string_field(&self.extra, "workspace").as_deref(),
            string_field(&self.extra, "cwd").as_deref(),
        ])
        .unwrap_or("")
        .to_string();

        let show_tool_context = matches!(
            status,
            AgentStatus::ToolRunning | AgentStatus::Waiting | AgentStatus::Error
        );

        Ok(AgentSessionEvent {
            session_id: background_session_id(source, session_id, &background),
            source,
            origin,
            workspace,
            parent_session_id: background.parent_session_id,
            status,
            tool_name: show_tool_context.then_some(tool_name).flatten(),
            tool_input_preview: show_tool_context.then_some(tool_input_preview).flatten(),
            user_prompt_preview: self
                .prompt
                .as_deref()
                .and_then(clean_hook_preview)
                .or_else(|| {
                    string_field(&self.extra, "user_prompt")
                        .as_deref()
                        .and_then(clean_hook_preview)
                })
                .or_else(|| {
                    string_field(&self.extra, "task_subject")
                        .as_deref()
                        .and_then(clean_hook_preview)
                })
                .or_else(|| {
                    string_field(&self.extra, "task_description")
                        .as_deref()
                        .and_then(clean_hook_preview)
                }),
            last_response_preview: self
                .last_assistant_message
                .as_deref()
                .and_then(clean_hook_preview)
                .or_else(|| {
                    string_field(&self.extra, "lastAssistantMessage")
                        .as_deref()
                        .and_then(clean_hook_preview)
                }),
            pid: self.pid.or_else(|| u32_field(&self.extra, "pid")),
            background: background.background,
            agent_id: background.agent_id,
            agent_type: background.agent_type,
            task_id: background.task_id,
            output_file: background.output_file,
            machine,
            at_ms: now_ms,
            needs_user: status.needs_user(),
            usage: None,
            waiting_reason: if status == AgentStatus::Waiting {
                match normalize_hook_name(hook_name).as_str() {
                    "permissionrequest" | "permissiondenied" => Some(WaitingReason::Permission),
                    "notification" => notification_reason.or(Some(WaitingReason::Input)),
                    _ => Some(WaitingReason::Input),
                }
            } else {
                None
            },
        })
    }

    fn fill_aliases(&mut self, value: &Value) {
        if self.hook_event_name.is_none() {
            self.hook_event_name = value
                .get("hookEventName")
                .and_then(Value::as_str)
                .map(str::to_string);
        }
        if self.session_id.is_none() {
            self.session_id = value
                .get("sessionId")
                .and_then(Value::as_str)
                .map(str::to_string);
        }
        if self.tool_name.is_none() {
            self.tool_name = value
                .get("toolName")
                .and_then(Value::as_str)
                .map(str::to_string);
        }
        if self.tool_input.is_none() {
            self.tool_input = value
                .get("toolInput")
                .cloned()
                .or_else(|| value.get("tool_input").cloned());
        }
        if self.last_assistant_message.is_none() {
            self.last_assistant_message = value
                .get("lastAssistantMessage")
                .and_then(Value::as_str)
                .map(str::to_string);
        }
    }
}

/// Claude hook 名称到内部状态的映射。
pub fn map_hook_status(name: &str) -> AgentStatus {
    match normalize_hook_name(name).as_str() {
        "userpromptsubmit" => AgentStatus::Working,
        "sessionstart" => AgentStatus::Idle,
        "pretooluse" => AgentStatus::ToolRunning,
        "posttooluse" => AgentStatus::Working,
        "permissionrequest" => AgentStatus::Waiting,
        "precompact" => AgentStatus::Compacting,
        "stop" => AgentStatus::Done,
        "stopfailure" => AgentStatus::Error,
        "subagentstart" => AgentStatus::Working,
        "subagentstop" => AgentStatus::Working,
        "subagentstopfailure" => AgentStatus::Working,
        "taskcreated" => AgentStatus::Working,
        "taskcompleted" => AgentStatus::Done,
        "posttoolbatch" => AgentStatus::Working,
        "sessionend" => AgentStatus::Idle,
        "notification" => AgentStatus::Waiting,
        // 用户已拒绝权限＝用户已行动，Claude 会继续工作，不应再标「待处理」。
        "permissiondenied" => AgentStatus::Working,
        // 工具失败（命令非零退出、Edit 未匹配等）由 Claude 自行消化并继续工作，
        // 不是会话级错误；真正的回合失败由 StopFailure 表达。映射 Working，
        // 避免把普通工具失败误报成「遇到异常了」并置顶提醒。
        "posttoolusefailure" => AgentStatus::Working,
        "error" => AgentStatus::Error,
        "interrupted" => AgentStatus::Interrupted,
        _ => AgentStatus::Working,
    }
}

/// Keep task-notification envelopes out of user-facing previews.
///
/// Claude Code injects background-task completion as XML-like system text. The
/// useful part is the short `<summary>`; task/tool ids and output paths are
/// diagnostics and should not occupy the Agent Watch card.
fn clean_hook_preview(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.contains("<task-notification>") {
        let start = trimmed.find("<task-notification>")?;
        let rest = &trimmed[start..];
        let summary_start = rest.find("<summary>")?;
        let after = &rest[summary_start + "<summary>".len()..];
        let end = after.find("</summary>")?;
        return preview_text(&after[..end], PREVIEW_CHARS);
    }
    preview_text(trimmed, PREVIEW_CHARS)
}

fn background_fields(
    parent_session_id: &str,
    hook_name: &str,
    tool_name: Option<&str>,
    tool_input: Option<&Value>,
    tool_response: Option<&Value>,
    extra: &serde_json::Map<String, Value>,
) -> BackgroundFields {
    let hook = normalize_hook_name(hook_name);
    let mut fields = BackgroundFields::default();

    if matches!(
        hook.as_str(),
        "subagentstart" | "subagentstop" | "taskcreated" | "taskcompleted"
    ) {
        fields.parent_session_id = Some(parent_session_id.to_string());
        fields.background = true;
    }

    fields.agent_id = first_string([
        string_field(extra, "agent_id"),
        string_field(extra, "agentId"),
        nested_string(extra, &["tool_response", "agentId"]),
        nested_string(extra, &["toolResponse", "agentId"]),
        tool_response
            .and_then(|value| value.get("agentId"))
            .and_then(Value::as_str)
            .map(str::to_string),
        tool_response
            .and_then(|value| value.get("agent_id"))
            .and_then(Value::as_str)
            .map(str::to_string),
    ]);

    fields.agent_type = first_string([
        string_field(extra, "agent_type"),
        string_field(extra, "agentType"),
        tool_input
            .and_then(|value| value.get("subagent_type"))
            .and_then(Value::as_str)
            .map(str::to_string),
        tool_response
            .and_then(|value| value.get("agentType"))
            .and_then(Value::as_str)
            .map(str::to_string),
    ]);

    fields.task_id = first_string([
        string_field(extra, "task_id"),
        string_field(extra, "taskId"),
        tool_input
            .and_then(|value| value.get("task_id"))
            .and_then(Value::as_str)
            .map(str::to_string),
        tool_response
            .and_then(|value| value.get("task_id"))
            .and_then(Value::as_str)
            .map(str::to_string),
    ]);

    fields.output_file = first_string([
        string_field(extra, "output_file"),
        string_field(extra, "outputFile"),
        string_field(extra, "agent_transcript_path"),
        string_field(extra, "agentTranscriptPath"),
        tool_response
            .and_then(|value| value.get("outputFile"))
            .and_then(Value::as_str)
            .map(str::to_string),
    ]);

    let tool = tool_name
        .unwrap_or_default()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect::<String>();
    let input_background = tool_input
        .and_then(|value| value.get("run_in_background"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let response_async = tool_response
        .and_then(|value| value.get("status"))
        .and_then(Value::as_str)
        .map(|value| value == "async_launched")
        .unwrap_or(false);
    let is_agent_tool = tool == "agent" || tool == "task";

    // 普通后台 Shell 命令只有 backgroundTaskId，没有可靠的完成 Hook；把它们
    // 合成常驻子任务会永久停在 working。只有真实 Agent/Task 子代理（有
    // SubagentStop/TaskCompleted 生命周期）才进入 background 聚合。
    if (is_agent_tool || fields.agent_id.is_some()) && (input_background || response_async) {
        fields.parent_session_id = Some(parent_session_id.to_string());
        fields.background = true;
    }

    if fields.background && fields.agent_id.is_none() && fields.task_id.is_none() && is_agent_tool {
        fields.task_id = fields
            .agent_type
            .clone()
            .or_else(|| Some("agent".to_string()));
    }

    fields
}

fn background_session_id(
    source: AgentSource,
    parent_session_id: &str,
    fields: &BackgroundFields,
) -> String {
    if !fields.background {
        return parent_session_id.to_string();
    }
    let prefix = match source {
        AgentSource::ClaudeCode => "claude",
        AgentSource::Codex => "codex",
        AgentSource::ZCode => "zcode",
        AgentSource::Pi => "pi",
        AgentSource::OpenCode => "opencode",
        AgentSource::Dsh => "dsh",
    };
    if let Some(agent_id) = fields.agent_id.as_deref() {
        return format!("{prefix}:{parent_session_id}:agent:{agent_id}");
    }
    if let Some(task_id) = fields.task_id.as_deref() {
        return format!("{prefix}:{parent_session_id}:task:{task_id}");
    }
    format!("{prefix}:{parent_session_id}:background")
}

fn normalize_hook_name(name: &str) -> String {
    name.chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn first_non_empty<'a>(values: impl IntoIterator<Item = Option<&'a str>>) -> Option<&'a str> {
    values
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|value| !value.is_empty())
}

fn first_string<const N: usize>(values: [Option<String>; N]) -> Option<String> {
    values
        .into_iter()
        .flatten()
        .map(|value| value.trim().to_string())
        .find(|value| !value.is_empty())
}

fn string_field(map: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    map.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn u32_field(map: &serde_json::Map<String, Value>, key: &str) -> Option<u32> {
    map.get(key)
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
}

fn value_field(map: &serde_json::Map<String, Value>, key: &str) -> Option<Value> {
    map.get(key).cloned()
}

fn nested_string(map: &serde_json::Map<String, Value>, path: &[&str]) -> Option<String> {
    let mut current = Value::Object(map.clone());
    for key in path {
        current = current.get(*key)?.clone();
    }
    current.as_str().map(str::to_string)
}

fn preview_json(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => preview_text(sanitize_preview_text(text), PREVIEW_CHARS),
        other => serde_json::to_string(other)
            .ok()
            .and_then(|text| preview_text(sanitize_preview_text(&text), PREVIEW_CHARS)),
    }
}

/// 按工具名挑选 preview 字段并截断，供 hook payload 归一化复用。
pub(crate) fn preview_tool_input(tool_name: Option<&str>, value: &Value) -> Option<String> {
    let Value::Object(input) = value else {
        return preview_json(value);
    };
    let tool = tool_name
        .unwrap_or_default()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect::<String>();
    let keys: &[&str] = match tool.as_str() {
        "bash" | "powershell" => &["description", "command", "timeout"],
        "read" => &["file_path", "offset", "limit"],
        "write" => &["file_path"],
        "edit" | "multiedit" => &["file_path", "replace_all"],
        "grep" => &[
            "pattern",
            "path",
            "glob",
            "output_mode",
            "-n",
            "-i",
            "head_limit",
        ],
        "glob" => &["pattern", "path"],
        "agent" | "task" => &["description", "subagent_type"],
        "taskoutput" | "taskstop" => &["task_id", "block", "timeout"],
        "skill" => &["skill", "args"],
        _ => &[
            "description",
            "file_path",
            "path",
            "pattern",
            "command",
            "url",
            "task_id",
        ],
    };

    let mut output = serde_json::Map::new();
    for key in keys {
        if let Some(value) = input.get(*key).and_then(preview_value) {
            output.insert((*key).to_string(), value);
        }
    }
    if output.is_empty() {
        return None;
    }
    // 字段已经逐项截断并脱敏；这里只序列化，不再二次截断整个 JSON。
    // 否则长 command 会留下非法 JSON（如结尾的 …），后续 action_summary
    // 无法提取命令，只能回退显示「命令」。
    serde_json::to_string(&Value::Object(output)).ok()
}

fn preview_value(value: &Value) -> Option<Value> {
    match value {
        Value::Null => None,
        Value::String(text) => {
            preview_text(sanitize_preview_text(text), PREVIEW_CHARS).map(Value::String)
        }
        Value::Bool(_) | Value::Number(_) => Some(value.clone()),
        Value::Array(items) => {
            let values = items
                .iter()
                .filter_map(preview_value)
                .take(4)
                .collect::<Vec<_>>();
            (!values.is_empty()).then_some(Value::Array(values))
        }
        Value::Object(_) => serde_json::to_string(value)
            .ok()
            .and_then(|text| preview_text(sanitize_preview_text(&text), PREVIEW_CHARS))
            .map(Value::String),
    }
}

fn sanitize_preview_text(text: &str) -> String {
    let mut output = Vec::new();
    let mut redact_next = false;

    for part in text.split_whitespace() {
        if redact_next {
            output.push("[redacted]".to_string());
            redact_next = false;
            continue;
        }

        let lower = part.to_ascii_lowercase();
        if lower == "bearer" || lower == "basic" {
            output.push(part.to_string());
            redact_next = true;
            continue;
        }

        if let Some(masked) = mask_assignment(part) {
            output.push(masked);
        } else {
            output.push(part.to_string());
        }
    }

    let mut sanitized = output.join(" ");
    for marker in [
        "authorization:",
        "api_key:",
        "token:",
        "password:",
        "secret:",
    ] {
        sanitized = mask_inline_after(&sanitized, marker);
    }
    sanitized
}

fn mask_assignment(part: &str) -> Option<String> {
    let split_at = part.find('=')?;
    let key = &part[..split_at];
    if !is_sensitive_key(key) {
        return None;
    }
    let quote_prefix = part
        .get(split_at + 1..split_at + 2)
        .filter(|value| *value == "\"" || *value == "'")
        .unwrap_or("");
    Some(format!("{key}={quote_prefix}[redacted]"))
}

fn is_sensitive_key(key: &str) -> bool {
    let normalized = key
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect::<String>();
    normalized.contains("apikey")
        || normalized.contains("token")
        || normalized.contains("secret")
        || normalized.contains("password")
        || normalized.ends_with("key")
}

fn mask_inline_after(text: &str, marker: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let Some(pos) = lower.find(marker) else {
        return text.to_string();
    };
    let marker_end = pos + marker.len();
    let rest_slice = &text[marker_end..];
    let rest = rest_slice.trim_start();
    let whitespace_len = rest_slice.len().saturating_sub(rest.len());
    let value_len = rest
        .find(|ch: char| ch.is_whitespace() || ch == ',' || ch == '"' || ch == '\'')
        .unwrap_or(rest.len());
    let value_start = marker_end + whitespace_len;
    let value_end = value_start + value_len;
    if value_start >= value_end {
        return text.to_string();
    }
    format!("{}[redacted]{}", &text[..value_start], &text[value_end..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[test]
    fn maps_known_hook_names() {
        assert_eq!(map_hook_status("UserPromptSubmit"), AgentStatus::Working);
        assert_eq!(map_hook_status("SessionStart"), AgentStatus::Idle);
        assert_eq!(map_hook_status("PreToolUse"), AgentStatus::ToolRunning);
        assert_eq!(map_hook_status("PostToolUse"), AgentStatus::Working);
        assert_eq!(map_hook_status("PermissionRequest"), AgentStatus::Waiting);
        assert_eq!(map_hook_status("PreCompact"), AgentStatus::Compacting);
        assert_eq!(map_hook_status("Stop"), AgentStatus::Done);
        assert_eq!(map_hook_status("StopFailure"), AgentStatus::Error);
        assert_eq!(map_hook_status("SubagentStop"), AgentStatus::Working);
        assert_eq!(map_hook_status("SubagentStopFailure"), AgentStatus::Working);
        assert_eq!(map_hook_status("PermissionDenied"), AgentStatus::Working);
        assert_eq!(map_hook_status("PostToolUseFailure"), AgentStatus::Working);
        assert_eq!(map_hook_status("Notification"), AgentStatus::Waiting);
        assert_eq!(map_hook_status("SessionEnd"), AgentStatus::Idle);
    }

    #[test]
    fn parses_snake_case_payload() {
        let raw = r#"{
            "session_id": "s1",
            "hook_event_name": "PreToolUse",
            "cwd": "D:\\C\\Desktop\\ai\\bitcat",
            "tool_name": "Bash",
            "tool_input": {"command": "cargo test"},
            "pid": 123
        }"#;
        let event = ClaudeHookEvent::from_json(raw)
            .unwrap()
            .into_session_event(42)
            .unwrap();
        assert_eq!(event.session_id, "s1");
        assert_eq!(event.status, AgentStatus::ToolRunning);
        assert_eq!(event.tool_name.as_deref(), Some("Bash"));
        assert_eq!(event.pid, Some(123));
        assert!(event.tool_input_preview.unwrap().contains("cargo test"));
    }

    #[test]
    fn post_tool_use_clears_visible_tool_context() {
        let raw = r#"{
            "session_id": "s1",
            "hook_event_name": "PostToolUse",
            "cwd": "D:\\repo",
            "tool_name": "Bash",
            "tool_input": {"command": "cargo test"}
        }"#;
        let event = ClaudeHookEvent::from_json(raw)
            .unwrap()
            .into_session_event(42)
            .unwrap();
        assert_eq!(event.status, AgentStatus::Working);
        assert!(event.tool_name.is_none());
        assert!(event.tool_input_preview.is_none());
    }

    #[test]
    fn tool_preview_redacts_common_secret_shapes() {
        let raw = r#"{
            "session_id": "s1",
            "hook_event_name": "PreToolUse",
            "cwd": "D:\\repo",
            "tool_name": "Bash",
            "tool_input": {
                "command": "export WEREAD_API_KEY=\"wrk-secret\" && curl -H \"Authorization: Bearer abc123\" https://example.test?token=secret"
            }
        }"#;
        let event = ClaudeHookEvent::from_json(raw)
            .unwrap()
            .into_session_event(42)
            .unwrap();
        let preview = event.tool_input_preview.unwrap();
        assert!(preview.contains("[redacted]"));
        assert!(!preview.contains("wrk-secret"));
        assert!(!preview.contains("abc123"));
    }

    #[test]
    fn parses_camel_case_payload() {
        let raw = r#"{
            "sessionId": "s2",
            "hookEventName": "PermissionRequest",
            "cwd": "D:\\repo",
            "toolName": "Edit",
            "toolInput": {"file_path": "src/main.rs"}
        }"#;
        let event = ClaudeHookEvent::from_json(raw)
            .unwrap()
            .into_session_event(100)
            .unwrap();
        assert_eq!(event.session_id, "s2");
        assert_eq!(event.status, AgentStatus::Waiting);
        assert!(event.needs_user);
        assert_eq!(event.tool_name.as_deref(), Some("Edit"));
        assert_eq!(event.waiting_reason, Some(WaitingReason::Permission));
    }

    #[test]
    fn write_preview_keeps_target_path_not_content() {
        let raw = r#"{
            "session_id": "s3",
            "hook_event_name": "PreToolUse",
            "cwd": "D:\\repo",
            "tool_name": "Write",
            "tool_input": {
                "file_path": "D:\\repo\\reviews.py",
                "content": "Steam 评测爬取 + 分析一体化脚本，包含很多很多正文内容"
            }
        }"#;
        let event = ClaudeHookEvent::from_json(raw)
            .unwrap()
            .into_session_event(100)
            .unwrap();
        let preview = event.tool_input_preview.unwrap();
        assert!(preview.contains("reviews.py"));
        assert!(!preview.contains("content"));
        assert!(!preview.contains("Steam 评测"));
    }

    #[test]
    fn agent_preview_omits_large_prompt() {
        let raw = r#"{
            "session_id": "s4",
            "hook_event_name": "PreToolUse",
            "cwd": "D:\\repo",
            "tool_name": "Agent",
            "tool_input": {
                "description": "Review UI overlap",
                "subagent_type": "explorer",
                "prompt": "A very long delegated prompt that should not be shown in the tray"
            }
        }"#;
        let event = ClaudeHookEvent::from_json(raw)
            .unwrap()
            .into_session_event(100)
            .unwrap();
        let preview = event.tool_input_preview.unwrap();
        assert!(preview.contains("Review UI overlap"));
        assert!(preview.contains("explorer"));
        assert!(!preview.contains("delegated prompt"));
    }

    #[test]
    fn background_bash_stays_on_parent_session() {
        let pre = r#"{
            "session_id": "parent",
            "hook_event_name": "PreToolUse",
            "cwd": "D:\\repo",
            "tool_name": "Bash",
            "tool_input": {"command": "cargo test", "run_in_background": true}
        }"#;
        let pre_event = ClaudeHookEvent::from_json(pre)
            .unwrap()
            .into_session_event(100)
            .unwrap();
        assert_eq!(pre_event.session_id, "parent");
        assert!(!pre_event.background);
        assert_eq!(pre_event.status, AgentStatus::ToolRunning);

        let post = r#"{
            "session_id": "parent",
            "hook_event_name": "PostToolUse",
            "cwd": "D:\\repo",
            "tool_name": "Bash",
            "tool_input": {"command": "cargo test", "run_in_background": true},
            "tool_response": {
                "backgroundTaskId": "bg-42",
                "backgroundCwdHint": "D:\\repo"
            }
        }"#;
        let post_event = ClaudeHookEvent::from_json(post)
            .unwrap()
            .into_session_event(120)
            .unwrap();
        assert_eq!(post_event.session_id, "parent");
        assert!(!post_event.background);
        assert_eq!(post_event.status, AgentStatus::Working);
    }

    #[test]
    fn post_tool_use_async_agent_becomes_background_session() {
        let raw = r#"{
            "session_id": "parent",
            "hook_event_name": "PostToolUse",
            "cwd": "D:\\repo",
            "tool_name": "Agent",
            "tool_input": {
                "description": "Review the UI",
                "subagent_type": "explorer",
                "run_in_background": true
            },
            "tool_response": {
                "status": "async_launched",
                "agentId": "agent-42",
                "outputFile": "D:\\repo\\.claude\\agents\\agent-42.md"
            }
        }"#;
        let event = ClaudeHookEvent::from_json(raw)
            .unwrap()
            .into_session_event(100)
            .unwrap();
        assert_eq!(event.session_id, "claude:parent:agent:agent-42");
        assert_eq!(event.parent_session_id.as_deref(), Some("parent"));
        assert_eq!(event.status, AgentStatus::Working);
        assert!(event.background);
        assert_eq!(event.agent_id.as_deref(), Some("agent-42"));
        assert_eq!(event.agent_type.as_deref(), Some("explorer"));
        assert_eq!(
            event.output_file.as_deref(),
            Some("D:\\repo\\.claude\\agents\\agent-42.md")
        );
    }

    #[test]
    fn codex_suggestion_and_memory_prompts_are_internal() {
        let suggestion = r#"{
            "session_id": "suggest-1",
            "hook_event_name": "UserPromptSubmit",
            "cwd": "D:\\repo",
            "prompt": "This is an app-generated request for a suggested next user message. The user did not write this message.\n\nSuggest the next step."
        }"#;
        let event = ClaudeHookEvent::from_json(suggestion)
            .unwrap()
            .into_session_event_from(AgentSource::Codex, 100, None)
            .unwrap();
        assert_eq!(event.origin, AgentSessionOrigin::ProviderInternal);

        let memory = r#"{
            "session_id": "memory-1",
            "hook_event_name": "UserPromptSubmit",
            "cwd": "D:\\repo",
            "prompt": "Consolidate the supplied rollout summaries into `memory_summary.md`."
        }"#;
        let event = ClaudeHookEvent::from_json(memory)
            .unwrap()
            .into_session_event_from(AgentSource::Codex, 100, None)
            .unwrap();
        assert_eq!(event.origin, AgentSessionOrigin::ProviderInternal);
    }

    #[test]
    fn codex_fork_start_is_internal_but_similar_user_text_is_not() {
        let fork = r#"{
            "session_id": "fork-1",
            "hook_event_name": "SessionStart",
            "source": "fork",
            "cwd": "D:\\repo"
        }"#;
        let event = ClaudeHookEvent::from_json(fork)
            .unwrap()
            .into_session_event_from(AgentSource::Codex, 100, None)
            .unwrap();
        assert_eq!(event.origin, AgentSessionOrigin::ProviderInternal);

        let user = r#"{
            "session_id": "user-1",
            "hook_event_name": "UserPromptSubmit",
            "cwd": "D:\\repo",
            "prompt": "Please explain This is an app-generated request for a suggested next user message."
        }"#;
        let event = ClaudeHookEvent::from_json(user)
            .unwrap()
            .into_session_event_from(AgentSource::Codex, 100, None)
            .unwrap();
        assert_eq!(event.origin, AgentSessionOrigin::Interactive);
    }

    #[test]
    fn zcode_subagent_uses_source_specific_session_id() {
        let raw = r#"{
            "session_id": "parent",
            "hook_event_name": "SubagentStart",
            "cwd": "D:\\repo",
            "agent_id": "agent-42",
            "agent_type": "explorer"
        }"#;
        let event = ClaudeHookEvent::from_json(raw)
            .unwrap()
            .into_session_event_from(AgentSource::ZCode, 100, None)
            .unwrap();

        assert_eq!(event.session_id, "zcode:parent:agent:agent-42");
        assert_eq!(event.source, AgentSource::ZCode);
    }

    #[test]
    fn subagent_stop_completes_background_session() {
        let raw = r#"{
            "session_id": "parent",
            "hook_event_name": "SubagentStop",
            "cwd": "D:\\repo",
            "agent_id": "agent-42",
            "agent_type": "explorer",
            "agent_transcript_path": "D:\\repo\\agent.jsonl",
            "last_assistant_message": "I found the issue."
        }"#;
        let event = ClaudeHookEvent::from_json(raw)
            .unwrap()
            .into_session_event(100)
            .unwrap();
        assert_eq!(event.session_id, "claude:parent:agent:agent-42");
        assert_eq!(event.status, AgentStatus::Done);
        assert!(event.background);
        assert_eq!(event.parent_session_id.as_deref(), Some("parent"));
        assert_eq!(
            event.last_response_preview.as_deref(),
            Some("I found the issue.")
        );
        assert_eq!(event.output_file.as_deref(), Some("D:\\repo\\agent.jsonl"));
    }

    #[test]
    fn task_created_and_completed_use_task_session() {
        let created = r#"{
            "session_id": "parent",
            "hook_event_name": "TaskCreated",
            "cwd": "D:\\repo",
            "task_id": "task-9",
            "task_subject": "Fix docs",
            "task_description": "Update documentation"
        }"#;
        let event = ClaudeHookEvent::from_json(created)
            .unwrap()
            .into_session_event(100)
            .unwrap();
        assert_eq!(event.session_id, "claude:parent:task:task-9");
        assert_eq!(event.status, AgentStatus::Working);
        assert!(event.background);
        assert_eq!(event.user_prompt_preview.as_deref(), Some("Fix docs"));

        let completed = r#"{
            "session_id": "parent",
            "hook_event_name": "TaskCompleted",
            "cwd": "D:\\repo",
            "task_id": "task-9",
            "last_assistant_message": "Docs updated"
        }"#;
        let event = ClaudeHookEvent::from_json(completed)
            .unwrap()
            .into_session_event(120)
            .unwrap();
        assert_eq!(event.session_id, "claude:parent:task:task-9");
        assert_eq!(event.status, AgentStatus::Done);
        assert_eq!(event.parent_session_id.as_deref(), Some("parent"));
    }

    #[test]
    fn task_notification_preview_uses_summary_only() {
        let raw = r#"{
            "session_id": "parent",
            "hook_event_name": "TaskCompleted",
            "cwd": "D:\\repo",
            "task_id": "bg-42",
            "last_assistant_message": "<task-notification><task-id>bg-42</task-id><tool-use-id>call-1</tool-use-id><status>completed</status><summary>Background command tests completed</summary></task-notification>"
        }"#;
        let event = ClaudeHookEvent::from_json(raw)
            .unwrap()
            .into_session_event(120)
            .unwrap();

        assert_eq!(
            event.last_response_preview.as_deref(),
            Some("Background command tests completed")
        );
        assert!(!event.last_response_preview.unwrap().contains("task-id"));
    }

    #[test]
    fn task_notification_without_summary_is_ignored() {
        let raw = r#"{
            "session_id": "parent",
            "hook_event_name": "TaskCompleted",
            "cwd": "D:\\repo",
            "task_id": "bg-42",
            "last_assistant_message": "<task-notification><task-id>bg-42</task-id><status>completed</status></task-notification>"
        }"#;
        let event = ClaudeHookEvent::from_json(raw)
            .unwrap()
            .into_session_event(120)
            .unwrap();

        assert!(event.last_response_preview.is_none());
    }

    #[rstest]
    #[case("Claude is waiting for your input", AgentStatus::Done, None)]
    #[case(
        "Claude needs your permission to use Bash",
        AgentStatus::Waiting,
        Some(WaitingReason::Permission)
    )]
    #[case(
        "Something unexpected",
        AgentStatus::Waiting,
        Some(WaitingReason::Input)
    )]
    fn notification_message_discriminates_idle_from_permission(
        #[case] message: &str,
        #[case] expected: AgentStatus,
        #[case] reason: Option<WaitingReason>,
    ) {
        let raw = format!(
            r#"{{"session_id":"s1","hook_event_name":"Notification","cwd":"/p","message":{}}}"#,
            serde_json::to_string(message).unwrap()
        );
        let event = ClaudeHookEvent::from_json(&raw)
            .unwrap()
            .into_session_event(100)
            .unwrap();
        assert_eq!(event.status, expected);
        assert_eq!(event.needs_user, expected.needs_user());
        assert_eq!(event.waiting_reason, reason);
    }

    #[test]
    fn notification_without_message_stays_conservative() {
        let raw = r#"{"session_id":"s1","hook_event_name":"Notification","cwd":"/p"}"#;
        let event = ClaudeHookEvent::from_json(raw)
            .unwrap()
            .into_session_event(100)
            .unwrap();
        assert_eq!(event.status, AgentStatus::Waiting);
        assert!(event.needs_user);
        assert_eq!(event.waiting_reason, Some(WaitingReason::Input));
    }

    #[test]
    fn long_tool_preview_stays_valid_json_and_keeps_command_summary() {
        let command = format!("printf '{}' {}", "x".repeat(2_000), "done");
        let raw = serde_json::json!({
            "session_id": "long-command",
            "hook_event_name": "PreToolUse",
            "cwd": "/repo",
            "tool_name": "Bash",
            "tool_input": { "command": command },
        })
        .to_string();
        let event = ClaudeHookEvent::from_json(&raw)
            .unwrap()
            .into_session_event(100)
            .unwrap();
        let preview = event.tool_input_preview.as_deref().unwrap();
        let parsed: Value = serde_json::from_str(preview).expect("preview must remain valid JSON");
        let summarized = parsed["command"].as_str().unwrap();
        assert!(summarized.starts_with("printf"));
        assert!(summarized.chars().count() <= PREVIEW_CHARS + 1);

        let session = event.into_session();
        let view = crate::agent_session::AgentSessionView::from_session(&session, 100);
        assert_ne!(view.display.detail, "命令");
        assert!(view.display.detail.contains("printf"));
    }

    #[test]
    fn missing_session_id_is_error() {
        let raw = r#"{"hook_event_name":"Stop"}"#;
        let err = ClaudeHookEvent::from_json(raw)
            .unwrap()
            .into_session_event(0)
            .unwrap_err();
        assert!(err.contains("session_id"));
    }
}
