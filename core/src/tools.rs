//! AI Agent 内置工具定义与执行逻辑。
//!
//! 定义了桌宠 AI 可调用的全部工具：launch_program、shell、read_file、
//! get_time、recent_screenshots、hotkey、clipboard、foreground、perform_dance、
//! play_dance。每个工具由参数结构体（`XxxArgs`）+ 纯函数执行器（`execute_xxx`）组成，
//! 结果统一为 `ToolResult { output, success }`。
//!
//! 工具不内置权限分级，由 `agent.rs` 在注册时决定哪些工具暴露给 AI。
//! 执行器均为纯函数（async 用 `tokio::process`），方便独立测试。
//! shell 执行按平台选择 shell（Windows 用 powershell，其他平台用 `$SHELL`），
//! 与 `agent.rs`（注册工具到 rig Agent）和 `bridge.rs`（解析工具调用）交互。
//! 长期记忆工具通过 `LongTermMemory` 的持久化事务与后台收尾、人工删除协调写入。

use crate::action::launch_program;
use crate::agent_reaction::MemoryCandidate;
use crate::dance::{DanceDef, DanceStep};
use crate::game_request::{StartGameKind, StartGameRequest, request_start_game};
use crate::lenient::{f64_or_string, isize_or_string, optional_u8, optional_u32, optional_usize};
use crate::logging::log_preview;
use crate::memory::{LongTermMemory, LongTermMemoryQuery};
use crate::minigame::{GameDef, validate_game_def};
pub use crate::reminder::{CancelReminderArgs, CreateReminderArgs, ListRemindersArgs};
use crate::vocab::SnakeVocabConfig;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use thiserror::Error;
use tracing::{debug, info};

/// 工具执行错误类型：执行失败、权限不足、超时。
#[derive(Debug, Error)]
pub enum ToolError {
    #[error("执行失败: {0}")]
    Execution(String),
    #[error("权限不足: {0}")]
    Permission(String),
    #[error("超时")]
    Timeout,
}

/// 按字符数截断字符串（中文/emoji 安全）
pub fn truncate_chars(s: &str, max: usize) -> String {
    let char_count = s.chars().count();
    if char_count <= max {
        s.to_string()
    } else {
        let truncated: String = s.chars().take(max).collect();
        format!("{truncated}...(截断，共 {char_count} 字符)")
    }
}

const SHELL_TIMEOUT_SECS: u64 = 30;

/// shell 命令超时，可用 `BITCAT_SHELL_TIMEOUT_SECS` 环境变量覆盖（秒，>0 生效）。
///
/// 默认 30s 对 AI 交互命令足够；但高负载 CI runner 或开了实时杀毒扫描的机器上，
/// shell 进程冷启动本身可能就要 20-30s（2026-09-09 实测把“无效命令”测试顶穿了
/// 30s 超时）。慢机器用户与测试可通过环境变量放宽，非法/零值回退默认。
fn shell_timeout() -> Duration {
    let secs = std::env::var("BITCAT_SHELL_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(SHELL_TIMEOUT_SECS);
    Duration::from_secs(secs)
}
const MAX_OUTPUT_CHARS: usize = 8000;
const DEFAULT_MEMORY_TOOL_BUDGET_CHARS: usize = 12_000;
const DEFAULT_LONG_TERM_MEMORY_MAX_ENTRIES: usize = 200;
/// Notes listed when a text search matches nothing, most important and newest first.
const EXPLICIT_NOTES_FALLBACK_LIMIT: usize = 5;

// ---- Tool 参数定义 ----

/// `launch_program` 工具参数：程序名、参数、工作目录、是否在终端中启动。
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct LaunchArgs {
    /// 要启动的程序名或路径。
    pub program: String,
    /// 命令行参数。
    #[serde(default)]
    pub args: String,
    /// 工作目录。
    #[serde(default)]
    pub workdir: String,
    /// 是否在新终端窗口中打开。带界面的程序保持 false；只有命令行程序才设为 true。
    #[serde(default)]
    pub terminal: bool,
}

/// `shell` 工具参数：要执行的 PowerShell 命令。
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct ShellArgs {
    /// 要执行的 PowerShell 命令。
    pub command: String,
}

/// `read_file` 工具参数：要读取的文件绝对路径。
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct ReadFileArgs {
    /// 文件路径。
    pub path: String,
}

/// `get_time` 工具参数：时间格式（`full` / `date` / `time`），默认 `full`。
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct GetTimeArgs {
    /// 输出格式。
    #[serde(default)]
    pub format: GetTimeFormat,
}

/// `get_time` 输出格式。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum GetTimeFormat {
    #[default]
    Full,
    Date,
    Time,
}

impl GetTimeFormat {
    fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Date => "date",
            Self::Time => "time",
        }
    }
}

/// `recent_screenshots` 工具参数：返回最近 N 条截图分析记录，默认 3。
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct RecentScreenshotsArgs {
    /// 返回的记录数量，默认 3。
    #[serde(
        default = "default_screenshot_count",
        deserialize_with = "optional_u32"
    )]
    pub count: Option<u32>,
}

fn default_screenshot_count() -> Option<u32> {
    Some(3)
}

/// `search_memory` tool arguments for grep-first long-term memory retrieval.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct SearchMemoryArgs {
    /// Text query used for explainable keyword retrieval.
    #[serde(default)]
    pub query: String,
    /// Optional tags that every returned entry must contain.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Optional source filter, for example `agent_reaction` or `remember_tool`.
    #[serde(default)]
    pub source: Option<String>,
    /// Optional minimum importance from 1 to 5.
    #[serde(default, deserialize_with = "optional_u8")]
    pub min_importance: Option<u8>,
    /// Character budget for returned memory context.
    #[serde(default, deserialize_with = "optional_usize")]
    pub limit_chars: Option<usize>,
    /// Maximum number of memory entries to return. Defaults to 20.
    #[serde(default, deserialize_with = "optional_usize")]
    pub limit: Option<usize>,
}

/// `remember` tool arguments for explicitly adding a durable memory note.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct RememberArgs {
    /// Durable memory text to store.
    pub text: String,
    /// Optional importance from 1 to 5. Defaults to 4.
    #[serde(default, deserialize_with = "optional_u8")]
    pub importance: Option<u8>,
    /// Optional review/search tags.
    #[serde(default)]
    pub tags: Vec<String>,
}

/// No user data is needed to query current task status.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct WatchArgs {}

/// Match window captions locally. Titles never leave the desktop.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct WindowQueryArgs {
    /// Non-empty fragment of the application or window name supplied by the user.
    pub query: String,
}

type WatchReader = Box<dyn Fn() -> Result<String, String> + Send + Sync>;
static WATCH_READER: std::sync::OnceLock<WatchReader> = std::sync::OnceLock::new();

/// Register the app's read-only, redacted view. Never read stale persisted logs here.
pub fn register_watch_reader(reader: impl Fn() -> Result<String, String> + Send + Sync + 'static) {
    let _ = WATCH_READER.set(Box::new(reader));
}

/// Read the live monitor, without any hook or window actions.
pub fn execute_watch(_: &WatchArgs) -> ToolResult {
    match WATCH_READER.get().map(|reader| reader()) {
        Some(Ok(data)) => ToolResult::ok(data),
        _ => ToolResult::err("任务状态暂时不可用，不能推断任务已完成。"),
    }
}

/// Return only handles for a named window; never activate it.
pub fn execute_window_query(args: &WindowQueryArgs) -> ToolResult {
    let query = args.query.trim();
    if query.is_empty() {
        return ToolResult::err("请先询问窗口名称。");
    }
    match crate::hotkey::matching_windows(query) {
        Some(matches) => ToolResult::ok(serde_json::json!({"hwnds": matches}).to_string()),
        None => ToolResult::err("暂时无法查找窗口。"),
    }
}

// ---- Tool 执行结果 ----

/// 工具执行结果：`output` 为可读文本，`success` 标记成功或失败。
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ToolResult {
    pub output: String,
    pub success: bool,
}

impl ToolResult {
    /// 构造成功结果。
    pub fn ok(output: impl Into<String>) -> Self {
        Self {
            output: output.into(),
            success: true,
        }
    }

    /// 构造失败结果。
    pub fn err(output: impl Into<String>) -> Self {
        Self {
            output: output.into(),
            success: false,
        }
    }
}

// ---- Tool 执行逻辑（纯函数，方便测试） ----

#[cfg(test)]
/// CI 高负载时 shell 进程冷启动可能需要 20-31s（2026-09-09 实测 powershell
/// 启动就把“无效命令”测试顶穿了 30s 超时）。产品默认 30s 不变；测试只验证
/// 语义不验证限时，统一放宽到 180s。三个会真实拉起 shell 的测试都先调它。
pub(crate) fn relax_shell_timeout_for_tests() {
    unsafe { std::env::set_var("BITCAT_SHELL_TIMEOUT_SECS", "180") };
}

/// 返回当前平台执行单条命令所用的 shell 程序与参数开关。
///
/// Windows 用 `powershell -Command`（与 `execute_launch` 的默认终端一致）；
/// 其他平台用 `$SHELL -c`，未设置时回退 `/bin/sh -c`。这样 shell 工具在
/// Linux/macOS 开发机上也能真实执行，测试不必按平台跳过。
fn shell_invocation() -> (String, String) {
    #[cfg(target_os = "windows")]
    {
        ("powershell".into(), "-Command".into())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let program = std::env::var("SHELL")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "/bin/sh".into());
        (program, "-c".into())
    }
}

/// 启动程序
pub fn execute_launch(args: &LaunchArgs) -> ToolResult {
    execute_launch_with(args, launch_program)
}

/// Test the argument mapping and result without starting a desktop process.
pub(crate) fn execute_launch_with(
    args: &LaunchArgs,
    launch: impl FnOnce(&str, &str, &str, bool, &str) -> Result<(), String>,
) -> ToolResult {
    let terminal_name = std::env::var("TERMINAL").unwrap_or_else(|_| "powershell".into());
    debug!(program = %args.program, args = %args.args, terminal = args.terminal, "AI 启动程序");
    match launch(
        &args.program,
        &args.args,
        &args.workdir,
        args.terminal,
        &terminal_name,
    ) {
        Ok(()) => ToolResult::ok(format!("已启动: {} {}", args.program, args.args)),
        Err(e) => {
            debug!(error = %e, "AI 启动程序失败");
            ToolResult::err(format!(
                "The program was NOT started: {}. Tell the user, in their language, that it could not be started and why; never say it was opened.",
                launch_failure_reason(&e)
            ))
        }
    }
}

/// Why a launch failed, phrased for the model; the raw text may carry an OS error code.
fn launch_failure_reason(error: &str) -> &'static str {
    let lower = error.to_ascii_lowercase();
    if lower.contains("os error 2") || lower.contains("os error 3") {
        "the program was not found under that name or path"
    } else if lower.contains("os error 5") {
        "the system denied starting it"
    } else if lower.contains("os error 193") || lower.contains("os error 1260") {
        "it is not an app that can be started directly"
    } else {
        "the system could not start it"
    }
}

/// 执行 shell 命令（async，带超时和输出截断）
pub async fn execute_shell(args: &ShellArgs) -> Result<ToolResult, ToolError> {
    let command_preview = log_preview(&args.command, 120);
    let (program, flag) = shell_invocation();
    debug!(
        command_chars = args.command.chars().count(),
        command_preview = %command_preview,
        shell = %program,
        "AI executes shell command"
    );
    let mut child = tokio::process::Command::new(&program);
    // The shell tool captures output. Interactive terminals use launch_program.
    #[cfg(windows)]
    child.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    child.kill_on_drop(true).args([&flag, &args.command]);
    let result = tokio::time::timeout(shell_timeout(), child.output()).await;

    match result {
        Ok(Ok(o)) => {
            let stdout = String::from_utf8_lossy(&o.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
            if o.status.success() {
                let output = if stdout.is_empty() {
                    "(无输出)".into()
                } else {
                    truncate_chars(&stdout, MAX_OUTPUT_CHARS)
                };
                Ok(ToolResult::ok(output))
            } else {
                let err_msg = if stderr.is_empty() {
                    format!("命令失败 (exit code {:?})", o.status.code())
                } else {
                    truncate_chars(&stderr, MAX_OUTPUT_CHARS)
                };
                Ok(ToolResult::err(err_msg))
            }
        }
        Ok(Err(e)) => Ok(ToolResult::err(format!("执行错误 ({program}): {e}"))),
        Err(_) => Err(ToolError::Timeout),
    }
}

/// 读取文件内容
pub fn execute_read_file(args: &ReadFileArgs) -> ToolResult {
    info!(path = %args.path, "tool: read_file");
    match std::fs::read_to_string(&args.path) {
        Ok(content) => {
            // 截断过长的文件，避免 token 浪费
            if content.chars().count() > MAX_OUTPUT_CHARS {
                ToolResult::ok(truncate_chars(&content, MAX_OUTPUT_CHARS))
            } else {
                ToolResult::ok(content)
            }
        }
        Err(e) => {
            debug!(path = %args.path, error = %e, "read_file failed");
            ToolResult::err(format!(
                "The file was NOT read because {}. Tell the user, in their language, that the file could not be read and why; do not describe, summarize, or invent its content.",
                file_read_failure_reason(&e)
            ))
        }
    }
}

/// Why a file could not be read, phrased for the model without the OS error code.
fn file_read_failure_reason(error: &std::io::Error) -> &'static str {
    match error.kind() {
        std::io::ErrorKind::NotFound => "it does not exist",
        std::io::ErrorKind::PermissionDenied => "access to it is denied",
        std::io::ErrorKind::InvalidData => "it is not a text file",
        _ => "the system refused to read it",
    }
}

/// 获取当前时间
pub fn execute_get_time(args: &GetTimeArgs) -> ToolResult {
    info!(format = %args.format.as_str(), "tool: get_time");
    let now = chrono::Local::now();
    match args.format {
        GetTimeFormat::Date => ToolResult::ok(now.format("%Y-%m-%d").to_string()),
        GetTimeFormat::Time => ToolResult::ok(now.format("%H:%M:%S").to_string()),
        GetTimeFormat::Full => ToolResult::ok(now.format("%Y-%m-%d %H:%M:%S %Z").to_string()),
    }
}

/// 查询最近的截图分析记录。
///
/// `override_dir` 仅用于测试，生产环境传 None 则读取真实截图目录。
pub fn execute_recent_screenshots(
    args: &RecentScreenshotsArgs,
    override_dir: Option<&std::path::Path>,
) -> ToolResult {
    use crate::screenshot::{ensure_today_dir, list_recent_analyses};

    let count = args.count.unwrap_or(3);
    info!(count, "tool: recent_screenshots");

    let dir = match override_dir {
        Some(d) => d.to_path_buf(),
        None => match ensure_today_dir() {
            Ok(d) => d,
            Err(e) => {
                debug!(error = %e, "recent_screenshots directory failed");
                return ToolResult::err(
                    "Screen records could NOT be read. Tell the user, in their language, that you cannot see recent screen activity right now; do not guess what they were doing.",
                );
            }
        },
    };

    let records = list_recent_analyses(&dir, count);
    if records.is_empty() {
        return ToolResult::ok(
            "暂无截图分析记录。 Tell the user, in their language, that you have no screen records; do not guess what they were doing.",
        );
    }

    let mut lines = Vec::with_capacity(records.len() + 1);
    lines.push(format!("最近 {} 条截图分析:", records.len()));
    for (i, r) in records.iter().enumerate() {
        lines.push(format!(
            "  {}. {} ({}x{}, {} bytes)",
            i + 1,
            r.description(),
            r.width,
            r.height,
            r.jpeg_size
        ));
    }
    ToolResult::ok(lines.join("\n"))
}

/// Search an already-loaded long-term memory store with structured filters.
///
/// A text search that matches nothing also lists the notes the user explicitly
/// asked to remember: the wording of a question ("喜欢什么饮料") need not share a
/// word with what was remembered ("我不喝咖啡"), and a plain "no match" let
/// models answer that nothing was remembered.
pub fn execute_search_memory(args: &SearchMemoryArgs, store: &LongTermMemory) -> ToolResult {
    let query = args.query.trim();
    if query.is_empty() && args.tags.is_empty() && args.source.is_none() {
        return ToolResult::err("search_memory requires query, tags, or source");
    }

    let budget = args
        .limit_chars
        .unwrap_or(DEFAULT_MEMORY_TOOL_BUDGET_CHARS)
        .clamp(200, DEFAULT_MEMORY_TOOL_BUDGET_CHARS);
    let limit = args.limit.unwrap_or(20).clamp(1, 50);
    let source = args.source.as_ref().and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    });
    let result = store.search_results_with(
        &LongTermMemoryQuery {
            text: query.to_string(),
            tags: normalize_memory_tags(&args.tags),
            source: source.clone(),
            min_importance: args.min_importance.map(|v| v.clamp(1, 5)),
        },
        budget,
        limit,
    );

    if !result.is_empty() {
        return ToolResult::ok(result);
    }
    // Only a plain text search falls back. A search narrowed by tags or source
    // was looking for something specific and keeps its plain "no match".
    if !query.is_empty() && args.tags.is_empty() && source.is_none() {
        let explicit = store.search_results_with(
            &LongTermMemoryQuery {
                text: String::new(),
                tags: Vec::new(),
                source: Some("remember_tool".to_string()),
                min_importance: None,
            },
            budget,
            EXPLICIT_NOTES_FALLBACK_LIMIT,
        );
        if !explicit.is_empty() {
            return ToolResult::ok(format!(
                "No long-term memory matched `{query}`. Notes the user explicitly asked you to remember:\n{explicit}Use them only when they answer the question; otherwise tell the user you have no record."
            ));
        }
    }
    ToolResult::ok("No matching long-term memory found.")
}

/// Search the persisted long-term memory store.
pub fn execute_search_memory_live(args: &SearchMemoryArgs) -> ToolResult {
    match LongTermMemory::load_checked() {
        Ok(store) => execute_search_memory(args, &store),
        Err(e) => {
            debug!(error = %e, "search_memory could not load the store");
            ToolResult::err(
                "Saved memories could NOT be searched because the local memory file cannot be read right now. Tell the user, in their language, that you cannot check saved memories at the moment; do not guess what was remembered.",
            )
        }
    }
}

/// Add one explicit durable memory note to an already-loaded store.
pub fn execute_remember_into(
    args: &RememberArgs,
    store: &mut LongTermMemory,
    max_entries: usize,
) -> ToolResult {
    let text = args.text.trim();
    if text.is_empty() {
        return ToolResult::err("remember requires non-empty text");
    }

    let candidate = MemoryCandidate::explicit(
        truncate_chars(text, 500),
        args.importance.unwrap_or(4).clamp(1, 5),
        normalize_memory_tags(&args.tags),
    );
    let previous_last_id = store.entries.last().map(|entry| entry.id.clone());
    store.record_candidate(
        &candidate,
        "remember tool request",
        &candidate.text,
        max_entries,
    );
    if let Some(entry) = store.entries.last_mut()
        && previous_last_id.as_deref() != Some(entry.id.as_str())
    {
        entry.source = Some("remember_tool".to_string());
    }
    ToolResult::ok(format!(
        "Remembered long-term note with importance {} and {} tag(s).",
        candidate.importance,
        candidate.tags.len()
    ))
}

/// Add one durable note in a transaction with the latest persisted store.
pub fn execute_remember(args: &RememberArgs) -> ToolResult {
    match LongTermMemory::update_latest(|store| {
        let result = execute_remember_into(args, store, DEFAULT_LONG_TERM_MEMORY_MAX_ENTRIES);
        if result.success {
            Ok(result)
        } else {
            Err(result.output)
        }
    }) {
        Ok((_, result)) => result,
        Err(e) => {
            debug!(error = %e, "remember could not update the store");
            ToolResult::err(
                "The note was NOT saved because the local memory file cannot be updated right now. Start by telling the user, in their language, that it was not saved. Do not say 记住了, 记下了 or 已保存, not even to take it back afterwards, and never claim you will remember it.",
            )
        }
    }
}

/// Create a persisted programmatic reminder.
pub fn execute_create_reminder(args: &CreateReminderArgs) -> ToolResult {
    match crate::reminder::create_reminder(args) {
        Ok(reminder) => ToolResult::ok(format!(
            "Created reminder {}: {} at {}",
            reminder.id, reminder.title, reminder.next_fire_at
        )),
        Err(e) => ToolResult::err(reminder_failure_message(&e)),
    }
}

/// The tool result for a failed creation.
///
/// A validation message stays specific so the model can correct its arguments.
/// A storage failure collapses to [`reminder_failure_summary`]: an OS error code
/// neither helps the model nor belongs in the bubble.
fn reminder_failure_message(error: &str) -> String {
    match classify_reminder_failure(error) {
        ReminderFailure::ReadStore | ReminderFailure::WriteStore => format!(
            "Reminder was NOT created because {}. Tell the user, in their language, that the reminder was not created because of this and that they can try again later. Never say it was set.",
            reminder_failure_summary(error)
        ),
        ReminderFailure::Validation if error == crate::reminder::TIME_NOT_FROM_USER => format!(
            "Reminder was NOT created because {error}. Ask the user when they want to be reminded; do not choose a time yourself. If the user's own words did give the time, call create_reminder again with time_from_user=true. Tell them, in their language, that the reminder is not set yet. Never say it was set."
        ),
        ReminderFailure::Validation => format!(
            "Reminder was NOT created because {error}. Correct the arguments and retry only when the user's request already gives the answer; otherwise ask the user. Tell them, in their language, that the reminder is not set yet. Never say it was set."
        ),
    }
}

/// Where a reminder creation failed: the store, or the arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReminderFailure {
    ReadStore,
    WriteStore,
    Validation,
}

fn classify_reminder_failure(error: &str) -> ReminderFailure {
    const READ_FAILURES: [&str; 2] = ["read reminders failed", "parse reminders failed"];
    const WRITE_FAILURES: [&str; 6] = [
        "reminder dir failed",
        "write reminders failed",
        "replace reminder file failed",
        "temp reminder file failed",
        "serialize reminders failed",
        "reminder path has no parent",
    ];
    if READ_FAILURES.iter().any(|marker| error.contains(marker)) {
        ReminderFailure::ReadStore
    } else if WRITE_FAILURES.iter().any(|marker| error.contains(marker)) {
        ReminderFailure::WriteStore
    } else {
        ReminderFailure::Validation
    }
}

/// One sentence about a failure that is safe to relay to the user.
fn reminder_failure_summary(error: &str) -> &'static str {
    match classify_reminder_failure(error) {
        ReminderFailure::ReadStore => "本机的提醒记录暂时读不出来",
        ReminderFailure::WriteStore => "本机的提醒存储暂时写不进去",
        ReminderFailure::Validation => "提醒的内容或时间没有通过检查",
    }
}

/// List persisted reminders.
pub fn execute_list_reminders(args: &ListRemindersArgs) -> ToolResult {
    match crate::reminder::list_reminders(args) {
        Ok(reminders) if reminders.is_empty() => ToolResult::ok("No reminders found."),
        Ok(reminders) => {
            let mut title_counts = std::collections::HashMap::new();
            for reminder in &reminders {
                *title_counts.entry(&reminder.title).or_insert(0usize) += 1;
            }
            let mut lines = Vec::new();
            if title_counts.values().any(|count| *count > 1) {
                lines.push(
                    "NOTE: some reminders share a title. For a singular request such as 'that one', list the matching times and ask which one before calling cancel_reminder."
                        .to_string(),
                );
            }
            for reminder in &reminders {
                let mut line = format!(
                    "{} | {:?} | {} | next {}",
                    reminder.id, reminder.status, reminder.title, reminder.next_fire_at
                );
                if let Some(count) = title_counts
                    .get(&reminder.title)
                    .filter(|count| **count > 1)
                {
                    line.push_str(&format!(" | AMBIGUOUS: {count} reminders share this title"));
                }
                lines.push(line);
            }
            ToolResult::ok(lines.join("\n"))
        }
        Err(e) => ToolResult::err(format!("failed to list reminders: {e}")),
    }
}

/// Cancel a persisted reminder.
pub fn execute_cancel_reminder(args: &CancelReminderArgs) -> ToolResult {
    use crate::reminder::CancelOutcome;
    match crate::reminder::cancel_reminder_if_active(&args.id) {
        Ok((reminder, CancelOutcome::Cancelled)) => ToolResult::ok(format!(
            "Cancelled reminder {}: {}. Tell the user it is cancelled.",
            reminder.id, reminder.title
        )),
        Ok((reminder, CancelOutcome::AlreadyInactive)) => ToolResult::ok(format!(
            "No change: reminder {} ({}) was already {}. Tell the user it was already {}; do not claim a new cancellation.",
            reminder.id,
            reminder.title,
            reminder.status.as_str(),
            reminder.status.as_str()
        )),
        Err(e) => ToolResult::err(format!(
            "Reminder was NOT cancelled: {e}. Tell the user, in their language, that it could not be cancelled; never claim it was cancelled."
        )),
    }
}

fn normalize_memory_tags(tags: &[String]) -> Vec<String> {
    let mut normalized = Vec::new();
    for tag in tags {
        let cleaned = tag
            .trim()
            .trim_start_matches('#')
            .chars()
            .take(32)
            .collect::<String>()
            .to_lowercase();
        if cleaned.is_empty() || normalized.contains(&cleaned) {
            continue;
        }
        normalized.push(cleaned);
        if normalized.len() >= 8 {
            break;
        }
    }
    normalized
}

// ---- 新增工具：Hotkey / Clipboard / Foreground ----

/// `hotkey` 工具参数：要模拟的按键序列和可选的按住时长（秒）。
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct HotkeyArgs {
    /// 按键列表，如 ["ctrl", "alt", "tab"]。
    pub keys: Vec<String>,
    /// 按键保持时间（秒），默认 0。
    #[serde(default, deserialize_with = "f64_or_string")]
    pub hold: f64,
}

/// 模拟键盘快捷键
pub fn execute_hotkey(args: &HotkeyArgs) -> ToolResult {
    let hold = clamp_hotkey_hold(args.hold);
    debug!(keys = ?args.keys, hold, "AI 模拟快捷键");
    let key_refs: Vec<&str> = args.keys.iter().map(|s| s.as_str()).collect();
    match crate::hotkey::trigger_hotkey(&key_refs, hold) {
        Ok(()) => ToolResult::ok(format!("已发送快捷键: {}", args.keys.join("+"))),
        Err(e) => ToolResult::err(format!(
            "The shortcut was NOT sent: {e}. Tell the user, in their language, that the keys were not pressed; never say they were."
        )),
    }
}

/// Longest key hold one call may wait, so a tool call cannot stall the chat loop.
const MAX_HOTKEY_HOLD_SECS: f64 = 10.0;

/// Bring a hold length into the range the tool actually waits.
fn clamp_hotkey_hold(hold: f64) -> f64 {
    if hold.is_finite() {
        hold.clamp(0.0, MAX_HOTKEY_HOLD_SECS)
    } else {
        0.0
    }
}

/// `clipboard` 工具参数（当前无额外字段）。
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct ClipboardArgs {}

/// 读取剪贴板文本
pub fn execute_clipboard(_args: &ClipboardArgs) -> ToolResult {
    info!("tool: read_clipboard");
    match crate::hotkey::read_clipboard() {
        Some(text) => {
            let truncated = truncate_chars(&text, MAX_OUTPUT_CHARS);
            ToolResult::ok(truncated)
        }
        None => ToolResult::err(
            "The clipboard has no text to read. Tell the user, in their language, that nothing could be read; do not guess its content.",
        ),
    }
}

/// `foreground` 工具参数：目标窗口句柄（HWND）。
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct ForegroundArgs {
    /// 目标窗口的句柄（整数）。
    #[serde(deserialize_with = "isize_or_string")]
    pub hwnd: isize,
}

/// 将指定窗口提到前台
pub fn execute_foreground(args: &ForegroundArgs) -> ToolResult {
    info!(hwnd = args.hwnd, "tool: force_foreground");
    match crate::hotkey::force_foreground(args.hwnd) {
        Ok(()) => ToolResult::ok("窗口已置顶"),
        Err(e) => ToolResult::err(format!(
            "The window was NOT brought to the front: {e}. Tell the user, in their language, that the window did not switch; never say it did."
        )),
    }
}

// ---- 舞蹈工具 ----

/// 编排并播放舞蹈。
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct PerformDanceArgs {
    /// 文件名：英文/数字/_/-。
    pub name: String,
    /// 保存时循环。
    #[serde(default = "default_dance_loop")]
    pub loop_: bool,
    /// 步骤，建议 3-8 步。
    pub steps: Vec<DanceStep>,
    /// 轮数：空/1 单次，0 无限，>=2 固定轮。
    #[serde(default, deserialize_with = "optional_u32")]
    pub loops: Option<u32>,
    /// 播放上限毫秒。
    #[serde(default, deserialize_with = "optional_u32")]
    pub duration_ms: Option<u32>,
}

fn default_dance_loop() -> bool {
    true
}

/// AI 直接编排并立即播放完整舞蹈定义。
pub fn execute_perform_dance(args: &PerformDanceArgs) -> ToolResult {
    debug!(
        name = %args.name,
        steps = args.steps.len(),
        loops = ?args.loops,
        duration_ms = ?args.duration_ms,
        "AI 编排并播放舞蹈"
    );

    let def = match dance_def_from_args(args) {
        Ok(def) => def,
        Err(e) => {
            return ToolResult::err(format!(
                "The dance was NOT performed because its definition is invalid: {e}. Correct the arguments and retry. Tell the user, in their language, only that the dance did not start."
            ));
        }
    };

    let path = match crate::dance::save_dance(&def) {
        Ok(path) => path,
        Err(e) => {
            debug!(error = %e, "perform_dance could not save the definition");
            return ToolResult::err(
                "The dance was NOT performed because it could not be saved on this device. Tell the user, in their language, that the dance did not start.",
            );
        }
    };
    debug!(path = %path.display(), "perform_dance saved the definition");

    let req = crate::dance::PlayDanceRequest {
        name: def.name.clone(),
        loops: args.loops,
        duration_ms: args.duration_ms,
    };

    match crate::dance::request_play_dance(req) {
        Ok(()) => ToolResult::ok(format!(
            "已编排并播放舞蹈「{}」({} 步, {}ms)",
            def.name,
            def.steps.len(),
            def.total_duration_ms()
        )),
        Err(e) => {
            debug!(error = %e, "perform_dance could not start playback");
            ToolResult::err(
                "The dance was saved but NOT played because the pet did not accept it. Tell the user, in their language, that the dance did not play.",
            )
        }
    }
}

/// The dance an agent request describes, checked by the rules every saved dance follows.
pub(crate) fn dance_def_from_args(args: &PerformDanceArgs) -> Result<DanceDef, String> {
    let def = DanceDef {
        name: args.name.clone(),
        loop_: args.loop_,
        steps: args.steps.clone(),
    };
    crate::dance::validate_dance_def(&def).map(|_| def)
}

// ---- play_dance 工具 ----

/// 播放已保存舞蹈。
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct PlayDanceArgs {
    /// 舞蹈名。
    pub name: String,
    /// 轮数：空/1 单次，0 无限，>=2 固定轮。
    #[serde(default, deserialize_with = "optional_u32")]
    pub loops: Option<u32>,
    /// 播放上限毫秒。
    #[serde(default, deserialize_with = "optional_u32")]
    pub duration_ms: Option<u32>,
}

/// `start_game` 工具参数：要启动的内置小游戏类型。
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct StartGameArgs {
    /// 内置游戏类型。
    pub kind: StartGameKind,
    /// Optional title for the game window. Keep it short.
    #[serde(default)]
    pub title: Option<String>,
    /// Optional AI-built vocabulary pack. Only valid when `kind` is `snake`.
    #[serde(default)]
    pub vocab_pack: Option<SnakeVocabConfig>,
}

/// AI 播放已保存的舞蹈：校验舞蹈存在 → 通过事件通道通知 app 层 emit 到前端
pub fn execute_play_dance(args: &PlayDanceArgs) -> ToolResult {
    debug!(
        name = %args.name,
        loops = ?args.loops,
        duration_ms = ?args.duration_ms,
        "AI 播放舞蹈"
    );

    // 先确认舞蹈文件存在且能反序列化，避免发了事件前端却拿不到定义
    if let Err(e) = crate::dance::load_dance(&args.name) {
        debug!(name = %args.name, error = %e, "play_dance could not load the dance");
        return ToolResult::err(format!(
            "The dance was NOT played because no saved dance is named \"{}\". Tell the user, in their language, that it did not play; you may offer to perform a new dance instead.",
            args.name
        ));
    }

    let req = crate::dance::PlayDanceRequest {
        name: args.name.clone(),
        loops: args.loops,
        duration_ms: args.duration_ms,
    };

    match crate::dance::request_play_dance(req) {
        Ok(()) => {
            let hint = match (args.loops, args.duration_ms) {
                (Some(0), _) => "无限循环".to_string(),
                (Some(n), _) if n >= 2 => format!("{n} 轮"),
                (_, Some(ms)) => format!("{ms}ms 上限"),
                _ => "单次".to_string(),
            };
            ToolResult::ok(format!("已触发播放舞蹈「{}」（{}）", args.name, hint))
        }
        Err(e) => {
            debug!(error = %e, "play_dance request failed");
            ToolResult::err(
                "The dance was NOT played because the pet did not accept the request. Tell the user, in their language, that it did not play.",
            )
        }
    }
}

/// Ask the app layer to start one built-in game.
pub fn execute_start_game(args: &StartGameArgs) -> ToolResult {
    debug!(kind = ?args.kind, "AI starts built-in game");

    let game_def = match build_start_game_def(args) {
        Ok(def) => def,
        Err(e) => {
            return ToolResult::err(format!(
                "The game was NOT started because {e}. Correct the arguments and retry only when the user's request already gives the answer; otherwise ask the user. Tell them, in their language, that the game did not start; never say it is running."
            ));
        }
    };
    let req = StartGameRequest {
        kind: args.kind,
        game_def,
    };
    match request_start_game(req) {
        Ok(()) => ToolResult::ok(format!(
            "已请求启动游戏: {}",
            start_game_kind_label(args.kind)
        )),
        Err(e) => {
            debug!(error = %e, "start_game request failed");
            ToolResult::err(
                "The game was NOT started because the game window did not accept the request. Tell the user, in their language, that it did not start; never say it is running.",
            )
        }
    }
}

/// The game definition an agent request describes, validated like a saved one.
pub(crate) fn build_start_game_def(args: &StartGameArgs) -> Result<Option<GameDef>, String> {
    let Some(vocab) = args.vocab_pack.clone() else {
        // A title alone renames the built-in game; without one the app starts its default.
        let Some(title) = args
            .title
            .as_deref()
            .map(trim_title)
            .filter(|title| !title.is_empty())
        else {
            return Ok(None);
        };
        let mut def = default_game_def(args.kind);
        def.title = title;
        validate_game_def(&def)?;
        return Ok(Some(def));
    };
    if args.kind != StartGameKind::Snake {
        return Err("vocab_pack is only supported for snake".into());
    }
    let mut def = GameDef::default_snake();
    let target = vocab.target_correct;
    def.title = args
        .title
        .as_deref()
        .map(trim_title)
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| "AI 单词贪吃蛇".into());
    def.dialogue.start = "吃掉正确释义".into();
    def.dialogue.win = "复习完成".into();
    def.dialogue.lose = "撞到了，先歇一下".into();
    def.rules.win_length = def
        .player
        .initial_length
        .saturating_add(target)
        .max(def.player.initial_length + 1);
    def.snake_vocab = Some(vocab);
    validate_game_def(&def)?;
    Ok(Some(def))
}

/// The built-in definition of a game kind, before any agent customization.
fn default_game_def(kind: StartGameKind) -> GameDef {
    match kind {
        StartGameKind::Snake => GameDef::default_snake(),
        StartGameKind::Memory => GameDef::default_memory(),
        StartGameKind::Catch => GameDef::default_catch(),
        StartGameKind::Battle => GameDef::default_battle(),
        StartGameKind::Gomoku => GameDef::default_gomoku(),
        StartGameKind::Arena => GameDef::default_arena(),
        StartGameKind::Beads => GameDef::default_beads(),
        StartGameKind::Invasion => GameDef::default_invasion(),
    }
}

fn trim_title(title: &str) -> String {
    title.trim().chars().take(40).collect()
}

fn start_game_kind_label(kind: StartGameKind) -> &'static str {
    match kind {
        StartGameKind::Snake => "snake",
        StartGameKind::Memory => "memory",
        StartGameKind::Catch => "catch",
        StartGameKind::Battle => "battle",
        StartGameKind::Gomoku => "gomoku",
        StartGameKind::Arena => "arena",
        StartGameKind::Beads => "beads",
        StartGameKind::Invasion => "invasion",
    }
}

// ---- 测试 ----

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_launch_args_deserialize() {
        let json = r#"{"program":"notepad","args":"test.txt","terminal":true}"#;
        let args: LaunchArgs = serde_json::from_str(json).unwrap();
        assert_eq!(args.program, "notepad");
        assert_eq!(args.args, "test.txt");
        assert!(args.terminal);
    }

    #[test]
    fn test_launch_args_defaults() {
        let json = r#"{"program":"calc"}"#;
        let args: LaunchArgs = serde_json::from_str(json).unwrap();
        assert_eq!(args.program, "calc");
        assert!(args.args.is_empty());
        assert!(args.workdir.is_empty());
        assert!(
            !args.terminal,
            "apps with a window start directly by default"
        );
    }

    #[test]
    fn test_shell_args_deserialize() {
        let json = r#"{"command":"echo hello"}"#;
        let args: ShellArgs = serde_json::from_str(json).unwrap();
        assert_eq!(args.command, "echo hello");
    }

    #[test]
    fn test_read_file_args_deserialize() {
        let json = r#"{"path":"C:\\test\\file.txt"}"#;
        let args: ReadFileArgs = serde_json::from_str(json).unwrap();
        assert_eq!(args.path, r"C:\test\file.txt");
    }

    #[test]
    fn test_get_time_args_default_format() {
        let json = r#"{}"#;
        let args: GetTimeArgs = serde_json::from_str(json).unwrap();
        assert_eq!(args.format, GetTimeFormat::Full);
    }

    #[tokio::test]
    async fn test_execute_shell_echo() {
        crate::tools::relax_shell_timeout_for_tests();
        let args = ShellArgs {
            command: "echo 'hello_world'".into(),
        };
        let result = execute_shell(&args).await.unwrap();
        assert!(result.success);
        assert!(result.output.contains("hello_world") || !result.output.is_empty());
    }

    /// 锁死 shell 执行的平台契约：Windows 走 powershell -Command，
    /// 其他平台走 `$SHELL -c`（回退 /bin/sh -c）。
    #[test]
    fn test_shell_invocation_matches_platform() {
        let (program, flag) = shell_invocation();
        assert!(!program.trim().is_empty(), "shell 程序名不应为空");
        #[cfg(target_os = "windows")]
        {
            assert_eq!(program, "powershell");
            assert_eq!(flag, "-Command");
        }
        #[cfg(not(target_os = "windows"))]
        {
            assert_eq!(flag, "-c");
        }
    }

    #[tokio::test]
    async fn test_execute_shell_invalid_command() {
        // 慢机器上“命令不存在”的报错路径也可能被冷启动拖过默认超时，
        // 所以这里同样放宽：超时本身也证明命令没有成功执行。
        crate::tools::relax_shell_timeout_for_tests();
        let args = ShellArgs {
            command: "nonexistent_command_xyz_12345".into(),
        };
        let result = execute_shell(&args).await.unwrap();
        assert!(!result.success);
    }

    #[test]
    fn test_execute_read_file_existing() {
        let args = ReadFileArgs {
            path: "Cargo.toml".into(),
        };
        let result = execute_read_file(&args);
        assert!(result.success);
        assert!(result.output.contains("[package]"));
    }

    #[test]
    fn test_execute_read_file_not_found() {
        let args = ReadFileArgs {
            path: "/nonexistent/path/file.xyz".into(),
        };
        let result = execute_read_file(&args);
        assert!(!result.success);
        assert!(result.output.contains("it does not exist"));
        assert!(
            result
                .output
                .contains("do not describe, summarize, or invent")
        );
    }

    #[test]
    fn failure_reasons_name_the_cause_without_system_details() {
        assert_eq!(
            launch_failure_reason("启动失败: 系统找不到指定的文件。 (os error 2)"),
            "the program was not found under that name or path"
        );
        assert_eq!(
            launch_failure_reason("启动失败: 拒绝访问。 (os error 5)"),
            "the system denied starting it"
        );
        assert_eq!(
            launch_failure_reason("启动失败: 其它 (os error 999)"),
            "the system could not start it"
        );
        assert_eq!(
            file_read_failure_reason(&std::io::Error::from(std::io::ErrorKind::NotFound)),
            "it does not exist"
        );
        assert_eq!(
            file_read_failure_reason(&std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
            "access to it is denied"
        );
    }

    #[test]
    fn test_execute_get_time_full() {
        let args = GetTimeArgs {
            format: GetTimeFormat::Full,
        };
        let result = execute_get_time(&args);
        assert!(result.success);
        assert!(result.output.contains(' ') && result.output.len() > 10);
    }

    #[test]
    fn test_execute_get_time_date_only() {
        let args = GetTimeArgs {
            format: GetTimeFormat::Date,
        };
        let result = execute_get_time(&args);
        assert!(result.success);
        assert!(!result.output.contains(' ')); // date only, no time part with space
    }

    #[test]
    fn test_tool_result_ok_and_err() {
        let ok = ToolResult::ok("good");
        assert!(ok.success);
        assert_eq!(ok.output, "good");

        let err = ToolResult::err("bad");
        assert!(!err.success);
        assert_eq!(err.output, "bad");
    }

    #[test]
    fn test_execute_read_file_truncation() {
        // 创建一个临时大文件测试截断
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("large.txt");
        let long_content = "x".repeat(10000);
        std::fs::write(&file_path, &long_content).unwrap();

        let args = ReadFileArgs {
            path: file_path.to_string_lossy().to_string(),
        };
        let result = execute_read_file(&args);
        assert!(result.success);
        assert!(result.output.ends_with("字符)"));
        assert!(result.output.len() < 10000); // 应该被截断
    }

    // ---- recent_screenshots TDD 测试 ----

    #[test]
    fn test_recent_screenshots_args_default_count() {
        let json = r#"{}"#;
        let args: RecentScreenshotsArgs = serde_json::from_str(json).unwrap();
        assert_eq!(args.count, Some(3)); // default
    }

    #[test]
    fn test_recent_screenshots_args_custom_count() {
        let json = r#"{"count": 5}"#;
        let args: RecentScreenshotsArgs = serde_json::from_str(json).unwrap();
        assert_eq!(args.count, Some(5));
    }

    #[test]
    fn test_search_memory_args_defaults() {
        let json = r#"{"query":"grep memory"}"#;
        let args: SearchMemoryArgs = serde_json::from_str(json).unwrap();
        assert_eq!(args.query, "grep memory");
        assert!(args.tags.is_empty());
        assert_eq!(args.source, None);
        assert_eq!(args.min_importance, None);
    }

    #[test]
    fn test_execute_search_memory_with_filters() {
        let mut store = LongTermMemory {
            entries: Vec::new(),
        };
        store.record_candidate(
            &MemoryCandidate::explicit(
                "User prefers grep-first memory retrieval".into(),
                5,
                vec!["memory".into(), "preference".into()],
            ),
            "remember this",
            "ok",
            10,
        );

        let result = execute_search_memory(
            &SearchMemoryArgs {
                query: "grep memory".into(),
                tags: vec!["#Memory".into()],
                source: Some("agent_reaction".into()),
                min_importance: Some(4),
                limit_chars: Some(500),
                limit: None,
            },
            &store,
        );

        assert!(result.success);
        assert!(result.output.contains("grep-first memory"));
        assert!(result.output.contains("tags=[memory,preference]"));
    }

    #[test]
    fn search_without_a_match_lists_what_the_user_asked_to_remember() {
        let mut store = LongTermMemory {
            entries: Vec::new(),
        };
        execute_remember_into(
            &RememberArgs {
                text: "我不喝咖啡".into(),
                importance: None,
                tags: Vec::new(),
            },
            &mut store,
            10,
        );
        let search = |query: &str, source: Option<&str>| {
            execute_search_memory(
                &SearchMemoryArgs {
                    query: query.into(),
                    tags: Vec::new(),
                    source: source.map(str::to_string),
                    min_importance: None,
                    limit_chars: None,
                    limit: None,
                },
                &store,
            )
        };

        // The question shares no word with the note that answers it.
        let miss = search("喜欢的饮料", None);
        assert!(miss.success);
        assert!(
            miss.output
                .starts_with("No long-term memory matched `喜欢的饮料`")
        );
        assert!(miss.output.contains("我不喝咖啡"));

        // A search narrowed by source keeps its plain "no match".
        let narrowed = search("喜欢的饮料", Some("agent_reaction"));
        assert_eq!(narrowed.output, "No matching long-term memory found.");
    }

    #[test]
    fn test_execute_remember_into_normalizes_tags_and_importance() {
        let mut store = LongTermMemory {
            entries: Vec::new(),
        };
        let result = execute_remember_into(
            &RememberArgs {
                text: " User likes quiet focused UI ".into(),
                importance: Some(9),
                tags: vec!["#Preference".into(), "preference".into(), "".into()],
            },
            &mut store,
            10,
        );

        assert!(result.success);
        assert_eq!(store.entries.len(), 1);
        assert_eq!(
            store.entries[0].summary.as_deref(),
            Some("User likes quiet focused UI")
        );
        assert_eq!(store.entries[0].importance, Some(5));
        assert_eq!(store.entries[0].tags, vec!["preference"]);
        assert_eq!(store.entries[0].source.as_deref(), Some("remember_tool"));
    }

    #[test]
    fn duplicate_remember_preserves_unrelated_record_source() {
        let mut store = LongTermMemory {
            entries: Vec::new(),
        };
        for text in ["User prefers quiet UI", "User works on BitCat"] {
            store.record_candidate(
                &MemoryCandidate::explicit(text.into(), 4, vec![]),
                "conversation",
                "reply",
                10,
            );
        }

        let result = execute_remember_into(
            &RememberArgs {
                text: "User prefers quiet UI".into(),
                importance: Some(4),
                tags: vec![],
            },
            &mut store,
            10,
        );

        assert!(result.success);
        assert_eq!(store.entries.len(), 2);
        assert!(
            store
                .entries
                .iter()
                .all(|entry| entry.source.as_deref() == Some("agent_reaction"))
        );
    }

    #[test]
    fn test_execute_recent_screenshots_with_mock_data() {
        let dir = tempfile::tempdir().unwrap();
        let today = dir.path().join("2026-05-11");
        std::fs::create_dir_all(&today).unwrap();

        // 写入 2 条模拟截图分析
        for (i, desc) in ["用户在用浏览器", "用户在写代码"].iter().enumerate() {
            use crate::screenshot::{ScreenshotRecord, save_analysis_json};
            let prefix = format!("{:06}", 100000 + i * 10);
            let record = ScreenshotRecord {
                analysis: crate::vision::VisionAnalysis {
                    description: (*desc).into(),
                    ..Default::default()
                },
                hash: i as u64,
                skipped: false,
                width: 1280,
                height: 800,
                jpeg_size: 5000,
            };
            save_analysis_json(&today, &prefix, "", &record).unwrap();
        }

        // 用临时目录替换 screenshot_base_dir 的行为
        // 这里测试的是格式化输出，不依赖真实 HOME 目录
        let args = RecentScreenshotsArgs { count: Some(5) };
        let result = execute_recent_screenshots(&args, Some(today.as_path()));
        assert!(result.success);
        assert!(result.output.contains("浏览器"));
        assert!(result.output.contains("代码"));
        // 最新的在前
        let code_pos = result.output.find("代码").unwrap();
        let browser_pos = result.output.find("浏览器").unwrap();
        assert!(code_pos < browser_pos, "最新记录应在前面");
    }

    #[test]
    fn test_execute_recent_screenshots_empty_returns_message() {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();

        let args = RecentScreenshotsArgs { count: Some(3) };
        let result = execute_recent_screenshots(&args, Some(empty.as_path()));
        assert!(result.success);
        assert!(result.output.contains("暂无"));
    }

    // ---- truncate_chars 测试 ----

    #[test]
    fn test_truncate_chars_short_string_unchanged() {
        assert_eq!(truncate_chars("hello", 10), "hello");
    }

    #[test]
    fn test_truncate_chars_exact_length_unchanged() {
        assert_eq!(truncate_chars("hello", 5), "hello");
    }

    #[test]
    fn test_truncate_chars_long_string_truncated() {
        let result = truncate_chars("x".repeat(100).as_str(), 10);
        assert!(result.contains("截断"));
        assert!(result.contains("100 字符"));
    }

    #[test]
    fn test_truncate_chars_chinese_safe() {
        // 中文字符每个占 3 字节，但 chars().count() 正确计数
        // 输入共 8 个字符，截断到 4 个字符 + 后缀提示原始长度
        let s = "你好世界测试截断";
        let result = truncate_chars(s, 4);
        assert_eq!(result, "你好世界...(截断，共 8 字符)");
    }

    // ---- Hotkey / Clipboard / Foreground 参数测试 ----

    #[test]
    fn test_hotkey_args_deserialize() {
        let json = r#"{"keys":["ctrl","alt","delete"]}"#;
        let args: HotkeyArgs = serde_json::from_str(json).unwrap();
        assert_eq!(args.keys, vec!["ctrl", "alt", "delete"]);
        assert!((args.hold - 0.0).abs() < f64::EPSILON);
    }

    #[test]
    fn test_hotkey_args_with_hold() {
        let json = r#"{"keys":["alt","tab"],"hold":0.05}"#;
        let args: HotkeyArgs = serde_json::from_str(json).unwrap();
        assert_eq!(args.keys.len(), 2);
        assert!((args.hold - 0.05).abs() < f64::EPSILON);
    }

    #[test]
    fn test_clipboard_args_deserialize_empty() {
        let json = r#"{}"#;
        let _args: ClipboardArgs = serde_json::from_str(json).unwrap();
    }

    #[test]
    fn test_foreground_args_deserialize() {
        let json = r#"{"hwnd":12345}"#;
        let args: ForegroundArgs = serde_json::from_str(json).unwrap();
        assert_eq!(args.hwnd, 12345);
    }

    #[test]
    fn test_tool_error_display() {
        assert_eq!(
            ToolError::Execution("fail".to_string()).to_string(),
            "执行失败: fail"
        );
        assert_eq!(
            ToolError::Permission("denied".to_string()).to_string(),
            "权限不足: denied"
        );
        assert_eq!(ToolError::Timeout.to_string(), "超时");
    }

    #[rstest::rstest]
    #[case("read reminders failed: denied", "本机的提醒记录暂时读不出来")]
    #[case("parse reminders failed: eof", "本机的提醒记录暂时读不出来")]
    #[case(
        "create reminder dir failed: os error 183",
        "本机的提醒存储暂时写不进去"
    )]
    #[case(
        "replace reminder file failed: os error 5",
        "本机的提醒存储暂时写不进去"
    )]
    #[case(
        "once reminder requires at or delay_minutes",
        "提醒的内容或时间没有通过检查"
    )]
    #[case("daily_time must be HH:MM", "提醒的内容或时间没有通过检查")]
    fn reminder_failure_summary_hides_system_details(#[case] error: &str, #[case] expected: &str) {
        assert_eq!(reminder_failure_summary(error), expected);
        assert!(!expected.contains("os error"));
    }

    #[test]
    fn validation_failures_keep_their_reason_for_the_model() {
        let message = reminder_failure_message("time must be RFC3339 or YYYY-MM-DD HH:MM");
        assert!(message.contains("YYYY-MM-DD HH:MM"));
        assert!(message.contains("ask the user"));
        assert!(!message.contains("try again later"));
    }

    #[test]
    fn a_time_the_user_did_not_give_tells_the_model_to_ask_or_set_the_flag() {
        let message = reminder_failure_message(crate::reminder::TIME_NOT_FROM_USER);
        assert!(message.contains("Ask the user when they want to be reminded"));
        assert!(message.contains("time_from_user=true"));
        assert!(!message.contains("try again later"));
    }

    #[test]
    fn storage_failures_hide_system_details_from_the_model() {
        let message = reminder_failure_message("create reminder dir failed: os error 183");
        assert!(message.contains("本机的提醒存储暂时写不进去"));
        assert!(message.contains("try again later"));
        assert!(!message.contains("os error"));
        assert!(!message.contains("ask the user"));
    }

    // ---- perform_dance 工具测试 ----

    #[test]
    fn perform_dance_args_deserialize() {
        let json = r#"{
            "name":"ai_bounce",
            "steps":[
                {"action":"jump","duration_ms":300},
                {"action":"spin","duration_ms":450,"repeat":2}
            ],
            "loops":1
        }"#;
        let args: PerformDanceArgs = serde_json::from_str(json).unwrap();
        assert_eq!(args.name, "ai_bounce");
        assert!(args.loop_);
        assert_eq!(args.steps.len(), 2);
        assert_eq!(args.steps[0].duration_ms, 300);
        assert_eq!(args.steps[1].repeat, 2);
        assert_eq!(args.loops, Some(1));
    }

    #[test]
    fn execute_perform_dance_rejects_invalid_def() {
        let args = PerformDanceArgs {
            name: "../bad".into(),
            loop_: true,
            steps: vec![],
            loops: None,
            duration_ms: None,
        };
        let result = execute_perform_dance(&args);
        assert!(!result.success);
        assert!(result.output.contains("NOT performed"));
    }

    // ---- play_dance 工具测试 ----

    #[test]
    fn play_dance_args_deserialize() {
        let json = r#"{"name":"happy_twist"}"#;
        let args: PlayDanceArgs = serde_json::from_str(json).unwrap();
        assert_eq!(args.name, "happy_twist");
        assert!(args.loops.is_none());
        assert!(args.duration_ms.is_none());
    }

    #[test]
    fn play_dance_args_with_loops_and_duration() {
        let json = r#"{"name":"spin","loops":3,"duration_ms":5000}"#;
        let args: PlayDanceArgs = serde_json::from_str(json).unwrap();
        assert_eq!(args.loops, Some(3));
        assert_eq!(args.duration_ms, Some(5000));
    }

    #[test]
    fn start_game_args_deserialize() {
        let json = r#"{"kind":"invasion"}"#;
        let args: StartGameArgs = serde_json::from_str(json).unwrap();
        assert_eq!(args.kind, StartGameKind::Invasion);
        assert!(args.title.is_none());
        assert!(args.vocab_pack.is_none());
    }

    #[test]
    fn start_game_args_reject_invalid_kind() {
        let json = r#"{"kind":"pinball"}"#;
        assert!(serde_json::from_str::<StartGameArgs>(json).is_err());
    }

    #[test]
    fn build_start_game_def_accepts_ai_snake_vocab_pack() {
        let json = r#"{
            "kind":"snake",
            "title":"编程词汇",
            "vocab_pack":{
                "mode":"meaning_choice",
                "answer_count":4,
                "target_correct":3,
                "entries":[
                    {"id":"debug","term":"debug","meaning":"调试","distractors":["部署","编译","删除"]},
                    {"id":"deploy","term":"deploy","meaning":"部署","distractors":["调试","绘制","取消"]},
                    {"id":"compile","term":"compile","meaning":"编译","distractors":["预测","折叠","等待"]},
                    {"id":"review","term":"review","meaning":"审查","distractors":["运行","跳过","隐藏"]}
                ]
            }
        }"#;
        let args: StartGameArgs = serde_json::from_str(json).unwrap();
        let def = build_start_game_def(&args).unwrap().unwrap();
        assert_eq!(def.title, "编程词汇");
        assert_eq!(def.snake_vocab.unwrap().target_correct, 3);
    }

    /// Some gateway models write numbers as strings. Every numeric field a model
    /// fills in must accept both spellings and keep advertising a number.
    #[test]
    fn tool_numbers_accept_numbers_or_numeric_strings() {
        let search: SearchMemoryArgs = serde_json::from_value(serde_json::json!({
            "source": "remember_tool",
            "min_importance": "3",
            "limit_chars": "2000",
            "limit": "5"
        }))
        .unwrap();
        assert!(
            search.query.is_empty(),
            "a source-only search needs no query"
        );
        assert_eq!(search.min_importance, Some(3));
        assert_eq!(search.limit_chars, Some(2000));
        assert_eq!(search.limit, Some(5));

        let remember: RememberArgs = serde_json::from_value(serde_json::json!({
            "text": "不喝咖啡",
            "importance": "4"
        }))
        .unwrap();
        assert_eq!(remember.importance, Some(4));

        let screenshots: RecentScreenshotsArgs =
            serde_json::from_value(serde_json::json!({"count": "5"})).unwrap();
        assert_eq!(screenshots.count, Some(5));

        let hotkey: HotkeyArgs = serde_json::from_value(serde_json::json!({
            "keys": ["alt", "tab"],
            "hold": "0.5"
        }))
        .unwrap();
        assert_eq!(hotkey.hold, 0.5);

        let foreground: ForegroundArgs =
            serde_json::from_value(serde_json::json!({"hwnd": "12345"})).unwrap();
        assert_eq!(foreground.hwnd, 12345);

        let dance: PerformDanceArgs = serde_json::from_value(serde_json::json!({
            "name": "cheer",
            "loops": "2",
            "duration_ms": "8000",
            "steps": [{"action": "jump", "duration_ms": "300", "repeat": "2"}]
        }))
        .unwrap();
        assert_eq!(dance.loops, Some(2));
        assert_eq!(dance.duration_ms, Some(8000));
        assert_eq!(dance.steps[0].duration_ms, 300);
        assert_eq!(dance.steps[0].repeat, 2);
        assert!(dance_def_from_args(&dance).is_ok());

        let play: PlayDanceArgs = serde_json::from_value(serde_json::json!({
            "name": "spin",
            "loops": "3",
            "duration_ms": "5000"
        }))
        .unwrap();
        assert_eq!(play.loops, Some(3));
        assert_eq!(play.duration_ms, Some(5000));

        // The schema still asks for numbers; only decoding is lenient.
        let schema = serde_json::to_value(schemars::schema_for!(PerformDanceArgs)).unwrap();
        assert_eq!(
            schema["properties"]["loops"]["type"],
            serde_json::json!(["integer", "null"])
        );
        assert_eq!(
            schema["$defs"]["DanceStep"]["properties"]["duration_ms"]["type"],
            serde_json::json!("integer")
        );

        // Values that are not numbers stay rejected.
        assert!(
            serde_json::from_value::<RememberArgs>(
                serde_json::json!({"text": "x", "importance": "high"})
            )
            .is_err()
        );
        assert!(
            serde_json::from_value::<PerformDanceArgs>(serde_json::json!({
                "name": "cheer",
                "steps": [{"action": "jump", "duration_ms": "soon"}]
            }))
            .is_err()
        );
    }

    #[test]
    fn hotkey_hold_is_bounded() {
        assert_eq!(clamp_hotkey_hold(0.5), 0.5);
        assert_eq!(clamp_hotkey_hold(600.0), MAX_HOTKEY_HOLD_SECS);
        assert_eq!(clamp_hotkey_hold(-1.0), 0.0);
        assert_eq!(clamp_hotkey_hold(f64::NAN), 0.0);
        assert_eq!(clamp_hotkey_hold(f64::INFINITY), 0.0);
    }

    #[test]
    fn build_start_game_def_renames_a_builtin_game_from_a_title_alone() {
        let args = StartGameArgs {
            kind: StartGameKind::Memory,
            title: Some(" 记忆挑战 ".into()),
            vocab_pack: None,
        };
        let def = build_start_game_def(&args).unwrap().unwrap();
        assert_eq!(def.title, "记忆挑战");
        assert_eq!(def.game_type, crate::minigame::MinigameType::Memory);
        assert!(def.snake_vocab.is_none());

        let plain = StartGameArgs {
            kind: StartGameKind::Memory,
            title: Some("  ".into()),
            vocab_pack: None,
        };
        assert!(build_start_game_def(&plain).unwrap().is_none());
    }

    #[test]
    fn build_start_game_def_rejects_vocab_pack_for_non_snake() {
        let args = StartGameArgs {
            kind: StartGameKind::Gomoku,
            title: None,
            vocab_pack: Some(crate::vocab::SnakeVocabConfig {
                mode: "meaning_choice".into(),
                answer_count: 4,
                target_correct: 1,
                entries: vec![],
            }),
        };
        assert!(build_start_game_def(&args).is_err());
    }

    #[test]
    fn execute_play_dance_missing_file_returns_err() {
        let args = PlayDanceArgs {
            name: "definitely_not_exist_dance_xyz_987".into(),
            loops: None,
            duration_ms: None,
        };
        let result = execute_play_dance(&args);
        assert!(!result.success);
        assert!(result.output.contains("NOT played"));
    }
}
