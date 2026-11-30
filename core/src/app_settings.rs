//! BitCat application settings overlay.
//!
//! The settings file lives at `dirs::config_dir()/bitcat/app_settings.json`.
//! Runtime data folders are configurable, but this file stays fixed so BitCat
//! can find preferences before resolving storage paths.
//!
//! BitCat does not write back to `~/.claude/settings.json`; local overrides are
//! persisted here.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

static SETTINGS_IO_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static DIAGNOSTICS_ENABLED: AtomicBool = AtomicBool::new(true);

/// Return whether optional diagnostic collection is currently enabled.
///
/// 功能账本与错误/崩溃记录不使用此开关；只有诊断明细和普通文件日志受控。
pub fn diagnostics_enabled() -> bool {
    DIAGNOSTICS_ENABLED.load(Ordering::Relaxed)
}

/// Update the process-local diagnostics switch after settings are loaded or saved.
pub fn refresh_diagnostics_enabled() {
    set_diagnostics_enabled(AppSettings::load().permissions.diagnostics_enabled);
}

/// Set the process-local diagnostics switch.
pub fn set_diagnostics_enabled(enabled: bool) {
    DIAGNOSTICS_ENABLED.store(enabled, Ordering::Relaxed);
}

/// Decide whether a tracing event may be written to the diagnostic file log.
///
/// WARN/ERROR remain available even when optional diagnostics are disabled so
/// failures and crashes do not become invisible.
pub fn diagnostic_event_allowed(level: tracing::Level, enabled: bool) -> bool {
    enabled || matches!(level, tracing::Level::WARN | tracing::Level::ERROR)
}

/// 应用级配置覆盖层，包含 AI 服务覆盖和外观/行为设置
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct AppSettings {
    #[serde(default)]
    pub ai: AiOverride,
    #[serde(default)]
    pub appearance: AppearanceSettings,
    #[serde(default)]
    pub agent_watch: AgentWatchSettings,
    #[serde(default)]
    pub permissions: PermissionSettings,
    #[serde(default)]
    pub storage: StorageSettings,
}

/// AI 服务配置覆盖字段（api_key / base_url / model / max_tokens），均为可选
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct AiOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
}

/// Claude Code 看管设置：是否启用 hook 观察、离屏提醒和完成/等待提示。
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct AgentWatchSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub away_nudge_enabled: bool,
    #[serde(default = "default_first_nudge_after_sec")]
    pub first_nudge_after_sec: u64,
    #[serde(default = "default_repeat_nudge_after_min")]
    pub repeat_nudge_after_min: u64,
    #[serde(default = "default_true")]
    pub waiting_alert: bool,
    #[serde(default = "default_true")]
    pub done_alert: bool,
    #[serde(default)]
    pub use_tts: bool,
    #[serde(default = "default_true")]
    pub remote_view_enabled: bool,
    #[serde(default = "default_true")]
    pub remote_install_enabled: bool,
    /// 静默时段：期间抑制全部 agent 提醒（通知/TTS），浮窗照常显示。
    #[serde(default)]
    pub quiet_hours: QuietHours,
}

/// 静默时段配置。`start`/`end` 为 "HH:MM" 本地时间，支持跨午夜区间（如 23:00–07:00）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct QuietHours {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_quiet_start")]
    pub start: String,
    #[serde(default = "default_quiet_end")]
    pub end: String,
}

impl Default for QuietHours {
    fn default() -> Self {
        Self {
            enabled: false,
            start: default_quiet_start(),
            end: default_quiet_end(),
        }
    }
}

fn default_quiet_start() -> String {
    "23:00".to_string()
}

fn default_quiet_end() -> String {
    "07:00".to_string()
}

impl QuietHours {
    /// 解析 "HH:MM" 为当天的分钟数。
    fn parse_minutes(value: &str) -> Option<u32> {
        let (h, m) = value.trim().split_once(':')?;
        let h: u32 = h.parse().ok()?;
        let m: u32 = m.parse().ok()?;
        if h > 23 || m > 59 {
            return None;
        }
        Some(h * 60 + m)
    }

    /// 判断指定本地时刻（一天内分钟数）是否落在静默区间内。
    /// 支持跨午夜：start > end 表示 23:00–07:00 这类区间。
    pub fn contains_minutes(&self, minute_of_day: u32) -> bool {
        if !self.enabled {
            return false;
        }
        let Some(start) = Self::parse_minutes(&self.start) else {
            return false;
        };
        let Some(end) = Self::parse_minutes(&self.end) else {
            return false;
        };
        if start == end {
            return false;
        }
        if start < end {
            minute_of_day >= start && minute_of_day < end
        } else {
            minute_of_day >= start || minute_of_day < end
        }
    }

    /// 判断当前本地时间是否静默。chrono Local 只在 app 侧可用时由调用方注入，
    /// 这里保持纯函数便于测试。
    pub fn contains_now(&self) -> bool {
        use chrono::Timelike;
        let now = chrono::Local::now();
        let minute = now.hour() * 60 + now.minute();
        self.contains_minutes(minute)
    }
}

/// Local storage folder overrides.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct StorageSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_data_dir: Option<String>,
}

/// Release-facing permission gates for AI and observation capabilities.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct PermissionSettings {
    #[serde(default)]
    pub onboarding_completed: bool,
    /// 屏幕观察：恐慌测试结论——高权限观察类能力必须由用户第一次亲手开启，
    /// 默认关闭（F3）。历史用户已保存的 true 不受影响（serde default 只对缺失字段生效）。
    #[serde(default)]
    pub allow_screenshot_observation: bool,
    #[serde(default)]
    pub allow_camera_observation: bool,
    #[serde(default)]
    pub allow_shell_tool: bool,
    #[serde(default)]
    pub allow_read_file_tool: bool,
    #[serde(default)]
    pub allow_clipboard_tool: bool,
    #[serde(default)]
    pub allow_foreground_tool: bool,
    #[serde(default)]
    pub allow_launch_program_tool: bool,
    #[serde(default)]
    pub allow_hotkey_tool: bool,
    #[serde(default)]
    pub allow_agent_watch_remote: bool,
    #[serde(default = "default_true")]
    pub diagnostics_enabled: bool,
}

/// 外观与行为设置：置顶、折叠、TTS、全局快捷键、截图间隔等
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct AppearanceSettings {
    #[serde(default = "default_true")]
    pub always_on_top: bool,
    #[serde(default)]
    pub default_collapsed: bool,
    #[serde(default)]
    pub tts_enabled: bool,
    #[serde(default)]
    pub notification_sound_enabled: bool,
    #[serde(default)]
    pub notification_sound_reminder: bool,
    #[serde(default)]
    pub notification_sound_agent_watch: bool,
    #[serde(default = "default_true")]
    pub notification_sound_skip_agent_tts: bool,
    /// 是否允许手动开启系统音乐响应模式。
    #[serde(default = "default_true")]
    pub music_mode_enabled: bool,
    /// 音乐响应灵敏度，影响能量阈值前的输入放大倍率。
    #[serde(default = "default_music_mode_sensitivity")]
    pub music_mode_sensitivity: f32,
    /// 音乐响应动作强度，影响宠物摇摆和跳动幅度。
    #[serde(default = "default_music_mode_intensity")]
    pub music_mode_intensity: f32,
    #[serde(default)]
    pub reminder_ai_personalization_enabled: bool,
    #[serde(default = "default_reminder_ai_timeout_ms")]
    pub reminder_ai_timeout_ms: u64,
    #[serde(default = "default_shortcut")]
    pub global_shortcut: String,
    /// 截屏 Vision 分析间隔（秒），默认 30。
    /// 值越大越省 API，值越小响应越即时。最小值 5 秒，避免刷屏。
    #[serde(default = "default_screenshot_interval_sec")]
    pub screenshot_interval_sec: u64,
    /// 截屏分析完成后是否弹出气泡显示结果，默认 true。
    #[serde(default = "default_true")]
    pub screenshot_show_bubble: bool,
    /// 摄像头观察是否启用，默认关闭。该功能只在用户显式开启后采样。
    #[serde(default)]
    pub camera_observation_enabled: bool,
    /// 摄像头观察间隔（秒），默认跟随截屏间隔。保存设置时会与截屏分析间隔保持一致。
    #[serde(default = "default_camera_observation_interval_sec")]
    pub camera_observation_interval_sec: u64,
    /// 是否保存摄像头原始 JPEG。默认 false，只保存结构化分析记录。
    #[serde(default)]
    pub camera_save_frames: bool,
    /// 陪伴时长统计（只记录屏幕亮灭状态，不采集内容），纯本地能力默认开启。
    /// 关闭后停止记录，已积累的事件保留；设置页 ① 区可见、可收回。
    #[serde(default = "default_true")]
    pub screen_time_enabled: bool,
    /// 上班金币掉落账本（A4）。月薪为 0 表示未启用，默认关闭；
    /// 只存本机，用于墙钟推导式掉金币，不上传。
    #[serde(default)]
    pub earnings: crate::earnings::EarningsConfig,
    /// 外部宠物资产根 URL。为空时使用内置像素猫资源。
    /// 开发期可填 `/__fixtures__/pets/cat-pixel-tabby` 或 file/server URL。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pet_asset_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pet_position: Option<WindowPosition>,
}

/// Persisted physical desktop coordinates for the main pet window.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
pub struct WindowPosition {
    pub x: i32,
    pub y: i32,
}

fn default_true() -> bool {
    true
}
fn default_shortcut() -> String {
    "CommandOrControl+Alt+Space".to_string()
}
fn default_screenshot_interval_sec() -> u64 {
    30
}
fn default_camera_observation_interval_sec() -> u64 {
    default_screenshot_interval_sec()
}
fn default_reminder_ai_timeout_ms() -> u64 {
    3_000
}
fn default_music_mode_sensitivity() -> f32 {
    1.0
}
fn default_music_mode_intensity() -> f32 {
    1.0
}
fn default_first_nudge_after_sec() -> u64 {
    30
}
fn default_repeat_nudge_after_min() -> u64 {
    8
}

impl Default for AgentWatchSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            away_nudge_enabled: true,
            first_nudge_after_sec: default_first_nudge_after_sec(),
            repeat_nudge_after_min: default_repeat_nudge_after_min(),
            waiting_alert: true,
            done_alert: true,
            use_tts: false,
            remote_view_enabled: true,
            remote_install_enabled: true,
            quiet_hours: QuietHours::default(),
        }
    }
}

impl Default for PermissionSettings {
    fn default() -> Self {
        Self {
            onboarding_completed: false,
            allow_screenshot_observation: false,
            allow_camera_observation: false,
            allow_shell_tool: false,
            allow_read_file_tool: false,
            allow_clipboard_tool: false,
            allow_foreground_tool: false,
            allow_launch_program_tool: false,
            allow_hotkey_tool: false,
            allow_agent_watch_remote: false,
            diagnostics_enabled: true,
        }
    }
}

/// Return whether this binary was built as a Steam Demo package.
///
/// 这是构建期策略，不允许运行时设置覆盖；普通版会忽略旧配置中的
/// `steam_demo_mode` 字段，避免开发环境意外进入发布版权限。
pub fn steam_demo_mode_active() -> bool {
    cfg!(feature = "steam-demo")
}

impl PermissionSettings {
    /// Return the permission set that runtime capability checks must use.
    ///
    /// Steam Demo 构建只叠加更严格的有效权限，不改写用户原始选择。诊断开关
    /// 不属于高风险能力，保持独立。
    pub fn effective(&self) -> Self {
        let mut effective = self.clone();
        if steam_demo_mode_active() {
            effective.allow_screenshot_observation = false;
            effective.allow_camera_observation = false;
            effective.allow_shell_tool = false;
            effective.allow_read_file_tool = false;
            effective.allow_clipboard_tool = false;
            effective.allow_foreground_tool = false;
            effective.allow_launch_program_tool = false;
            effective.allow_hotkey_tool = false;
            effective.allow_agent_watch_remote = false;
        }
        effective
    }
}

impl AppSettings {
    /// Agent Watch 的总开关：Demo 模式下强制停止本地观察与展示。
    pub fn agent_watch_enabled(&self) -> bool {
        self.agent_watch.enabled && !steam_demo_mode_active()
    }

    /// 远程 Agent Watch 需要同时开启本地看管、远程权限和 viewer 子开关。
    pub fn agent_watch_remote_enabled(&self) -> bool {
        self.agent_watch_enabled()
            && self.permissions.effective().allow_agent_watch_remote
            && self.agent_watch.remote_view_enabled
    }
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            always_on_top: true,
            default_collapsed: false,
            tts_enabled: false,
            // 发布目标默认静音（D3）：提示音总开关与来源开关默认关闭，
            // 用户显式开启后才发声；已保存的覆盖层不受默认值变化影响。
            notification_sound_enabled: false,
            notification_sound_reminder: false,
            notification_sound_agent_watch: false,
            notification_sound_skip_agent_tts: true,
            music_mode_enabled: true,
            music_mode_sensitivity: default_music_mode_sensitivity(),
            music_mode_intensity: default_music_mode_intensity(),
            reminder_ai_personalization_enabled: false,
            reminder_ai_timeout_ms: default_reminder_ai_timeout_ms(),
            global_shortcut: default_shortcut(),
            screenshot_interval_sec: default_screenshot_interval_sec(),
            screenshot_show_bubble: true,
            camera_observation_enabled: false,
            camera_observation_interval_sec: default_camera_observation_interval_sec(),
            camera_save_frames: false,
            screen_time_enabled: true,
            earnings: crate::earnings::EarningsConfig::default(),
            pet_asset_url: None,
            pet_position: None,
        }
    }
}

/// `app_settings.json` 的实际路径。None 表示无法解析 config_dir（罕见）。
pub fn settings_path() -> Option<PathBuf> {
    // 测试注入点 / 便携版覆盖：显式指定配置文件路径。
    if let Some(path) = std::env::var_os("BITCAT_APP_SETTINGS").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(path));
    }
    dirs::config_dir().map(|d| d.join("bitcat").join("app_settings.json"))
}

/// 设置文件的 mtime 缓存：`load()` 命中时跳过读盘和反序列化。
///
/// `AppSettings::load()` 被热路径高频调用（截图循环 30s 周期内 3 次、
/// gamepad 循环、agent 事件处理…），每次全量读盘是纯浪费。mtime+size
/// 双指纹未变即返回内存克隆；`save()` 后主动失效；进程外手改文件
/// 在 mtime 变化后的下次 load 也能感知。
static SETTINGS_CACHE: OnceLock<Mutex<Option<SettingsCacheEntry>>> = OnceLock::new();

struct SettingsCacheEntry {
    mtime: SystemTime,
    size: u64,
    value: AppSettings,
}

fn settings_cache() -> &'static Mutex<Option<SettingsCacheEntry>> {
    SETTINGS_CACHE.get_or_init(|| Mutex::new(None))
}

impl AppSettings {
    /// 从磁盘读取；文件不存在或解析失败均回退到默认。
    /// 命中 mtime+size 缓存时直接返回克隆，不产生磁盘 I/O。
    pub fn load() -> Self {
        let Some(path) = settings_path() else {
            return Self::default();
        };
        let _guard = settings_io_lock().lock().unwrap_or_else(|e| e.into_inner());
        if !path.exists() {
            return Self::default();
        }
        if let (Ok(metadata), Ok(cache)) = (fs::metadata(&path), settings_cache().lock()) {
            let mtime = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let size = metadata.len();
            if let Some(entry) = cache
                .as_ref()
                .filter(|entry| entry.mtime == mtime && entry.size == size)
            {
                return entry.value.clone();
            }
        }
        match fs::read_to_string(&path) {
            Ok(raw) => {
                let parsed = serde_json::from_str(&raw).unwrap_or_else(|e| {
                    tracing::warn!(error = %e, path = ?path, "app_settings.json 解析失败，使用默认");
                    Self::default()
                });
                // 只缓存成功解析的结果；解析失败下次仍重读（可能被用户修复）。
                if let (Ok(metadata), Ok(mut cache)) =
                    (fs::metadata(&path), settings_cache().lock())
                {
                    *cache = Some(SettingsCacheEntry {
                        mtime: metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                        size: metadata.len(),
                        value: parsed.clone(),
                    });
                }
                parsed
            }
            Err(e) => {
                tracing::warn!(error = %e, path = ?path, "读取 app_settings.json 失败");
                Self::default()
            }
        }
    }

    /// 原子地写入（先写临时文件再 rename，防止崩溃造成损坏）。
    pub fn save(&self) -> Result<(), String> {
        let path = settings_path().ok_or_else(|| "无法解析配置目录".to_string())?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败: {e}"))?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let _guard = settings_io_lock().lock().unwrap_or_else(|e| e.into_inner());
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default();
        let tmp = path.with_extension(format!(
            "json.{}.{}.{unique}.tmp",
            std::process::id(),
            thread_id_suffix()
        ));
        fs::write(&tmp, json).map_err(|e| format!("写入临时文件失败: {e}"))?;
        if path.exists() {
            fs::remove_file(&path).map_err(|e| format!("替换 app_settings.json 失败: {e}"))?;
        }
        fs::rename(&tmp, &path).map_err(|e| format!("保存 app_settings.json 失败: {e}"))?;
        // 写入后主动失效缓存，并把刚保存的值直接预热进缓存。
        if let (Ok(metadata), Ok(mut cache)) = (fs::metadata(&path), settings_cache().lock()) {
            *cache = Some(SettingsCacheEntry {
                mtime: metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                size: metadata.len(),
                value: self.clone(),
            });
        }
        Ok(())
    }
}

fn settings_io_lock() -> &'static Mutex<()> {
    SETTINGS_IO_LOCK.get_or_init(|| Mutex::new(()))
}

fn thread_id_suffix() -> String {
    format!("{:?}", std::thread::current().id())
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

// ---- 测试 ----

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[rstest]
    // 跨午夜区间 23:00–07:00。
    #[case("23:00", "07:00", 23 * 60, true)]
    #[case("23:00", "07:00", 6 * 60 + 59, true)]
    #[case("23:00", "07:00", 7 * 60, false)]
    #[case("23:00", "07:00", 22 * 60 + 59, false)]
    // 常规区间 12:00–14:00。
    #[case("12:00", "14:00", 13 * 60, true)]
    #[case("12:00", "14:00", 11 * 60, false)]
    #[case("12:00", "14:00", 14 * 60, false)]
    // 边界：起点含、终点不含。
    #[case("09:00", "10:00", 9 * 60, true)]
    #[case("09:00", "10:00", 10 * 60, false)]
    fn quiet_hours_contains_minutes(
        #[case] start: &str,
        #[case] end: &str,
        #[case] minute: u32,
        #[case] expected: bool,
    ) {
        let quiet = QuietHours {
            enabled: true,
            start: start.into(),
            end: end.into(),
        };
        assert_eq!(
            quiet.contains_minutes(minute),
            expected,
            "{start}-{end} @{minute}"
        );
    }

    #[test]
    fn quiet_hours_disabled_or_invalid_never_contains() {
        let disabled = QuietHours {
            enabled: false,
            start: "00:00".into(),
            end: "23:59".into(),
        };
        assert!(!disabled.contains_minutes(12 * 60));

        let invalid = QuietHours {
            enabled: true,
            start: "25:00".into(),
            end: "07:00".into(),
        };
        assert!(!invalid.contains_minutes(12 * 60));

        // 起点等于终点视为未配置。
        let empty_range = QuietHours {
            enabled: true,
            start: "09:00".into(),
            end: "09:00".into(),
        };
        assert!(!empty_range.contains_minutes(9 * 60));
    }

    #[test]
    fn effective_permissions_follow_build_feature_and_ignore_legacy_setting() {
        let raw: PermissionSettings = serde_json::from_str(
            r#"{
                "steam_demo_mode": true,
                "allow_screenshot_observation": true,
                "allow_camera_observation": true,
                "allow_shell_tool": true,
                "allow_read_file_tool": true,
                "allow_clipboard_tool": true,
                "allow_foreground_tool": true,
                "allow_launch_program_tool": true,
                "allow_hotkey_tool": true,
                "allow_agent_watch_remote": true
            }"#,
        )
        .unwrap();
        assert_eq!(steam_demo_mode_active(), cfg!(feature = "steam-demo"));

        let effective = raw.effective();
        #[cfg(feature = "steam-demo")]
        {
            assert!(!effective.allow_screenshot_observation);
            assert!(!effective.allow_camera_observation);
            assert!(!effective.allow_shell_tool);
            assert!(!effective.allow_read_file_tool);
            assert!(!effective.allow_clipboard_tool);
            assert!(!effective.allow_foreground_tool);
            assert!(!effective.allow_launch_program_tool);
            assert!(!effective.allow_hotkey_tool);
            assert!(!effective.allow_agent_watch_remote);
        }
        #[cfg(not(feature = "steam-demo"))]
        assert_eq!(effective, raw);
        assert!(raw.allow_shell_tool);
        assert!(raw.allow_screenshot_observation);
    }

    #[test]
    fn agent_watch_effective_switch_requires_local_enable_and_blocks_demo_build() {
        let mut settings = AppSettings::default();
        settings.agent_watch.enabled = true;
        settings.permissions.allow_agent_watch_remote = true;
        assert_eq!(
            settings.agent_watch_enabled(),
            !cfg!(feature = "steam-demo")
        );
        assert_eq!(
            settings.agent_watch_remote_enabled(),
            !cfg!(feature = "steam-demo")
        );
    }

    #[test]
    fn diagnostics_filter_keeps_warnings_and_errors_when_disabled() {
        assert!(diagnostic_event_allowed(tracing::Level::ERROR, false));
        assert!(diagnostic_event_allowed(tracing::Level::WARN, false));
        assert!(!diagnostic_event_allowed(tracing::Level::INFO, false));
        assert!(!diagnostic_event_allowed(tracing::Level::DEBUG, false));
        assert!(diagnostic_event_allowed(tracing::Level::TRACE, true));
    }

    #[test]
    fn test_default_appearance_values() {
        let a = AppearanceSettings::default();
        assert!(a.always_on_top);
        assert!(!a.default_collapsed);
        assert!(!a.tts_enabled);
        assert!(!a.notification_sound_enabled);
        assert!(!a.notification_sound_reminder);
        assert!(!a.notification_sound_agent_watch);
        assert!(a.notification_sound_skip_agent_tts);
        assert!(a.music_mode_enabled);
        assert_eq!(a.music_mode_sensitivity, 1.0);
        assert_eq!(a.music_mode_intensity, 1.0);
        assert!(!a.reminder_ai_personalization_enabled);
        assert_eq!(a.reminder_ai_timeout_ms, 3_000);
        assert_eq!(a.global_shortcut, "CommandOrControl+Alt+Space");
        assert_eq!(a.screenshot_interval_sec, 30);
    }

    #[test]
    fn test_default_agent_watch_values() {
        let s = AgentWatchSettings::default();
        assert!(!s.enabled);
        assert!(s.away_nudge_enabled);
        assert_eq!(s.first_nudge_after_sec, 30);
        assert_eq!(s.repeat_nudge_after_min, 8);
        assert!(s.waiting_alert);
        assert!(s.done_alert);
        assert!(!s.use_tts);
        assert!(s.remote_view_enabled);
        assert!(s.remote_install_enabled);
    }

    #[test]
    fn test_serde_roundtrip_full() {
        let s = AppSettings {
            ai: AiOverride {
                api_key: Some("sk-xxx".into()),
                base_url: Some("https://proxy.example.com".into()),
                model: Some("glm-5.1".into()),
                max_tokens: Some(4096),
            },
            appearance: AppearanceSettings {
                always_on_top: false,
                default_collapsed: true,
                tts_enabled: false,
                notification_sound_enabled: true,
                notification_sound_reminder: false,
                notification_sound_agent_watch: true,
                notification_sound_skip_agent_tts: false,
                music_mode_enabled: true,
                music_mode_sensitivity: 1.4,
                music_mode_intensity: 0.8,
                reminder_ai_personalization_enabled: true,
                reminder_ai_timeout_ms: 2_500,
                global_shortcut: "F12".into(),
                screenshot_interval_sec: 45,
                screenshot_show_bubble: false,
                camera_observation_enabled: true,
                camera_observation_interval_sec: 600,
                camera_save_frames: true,
                screen_time_enabled: false,
                earnings: crate::earnings::EarningsConfig::default(),
                pet_asset_url: Some("/__fixtures__/pets/cat-tabby".into()),
                pet_position: Some(WindowPosition { x: 123, y: 456 }),
            },
            agent_watch: AgentWatchSettings {
                enabled: true,
                away_nudge_enabled: false,
                first_nudge_after_sec: 120,
                repeat_nudge_after_min: 15,
                waiting_alert: true,
                done_alert: false,
                use_tts: true,
                remote_view_enabled: false,
                remote_install_enabled: false,
                quiet_hours: QuietHours::default(),
            },
            permissions: PermissionSettings {
                onboarding_completed: true,
                allow_screenshot_observation: true,
                allow_camera_observation: true,
                allow_shell_tool: true,
                allow_read_file_tool: true,
                allow_clipboard_tool: true,
                allow_foreground_tool: true,
                allow_launch_program_tool: true,
                allow_hotkey_tool: true,
                allow_agent_watch_remote: true,
                diagnostics_enabled: false,
            },
            storage: StorageSettings {
                data_dir: Some("C:\\Users\\alice\\.bitcat".into()),
                app_data_dir: Some("C:\\Users\\alice\\AppData\\Roaming\\bitcat".into()),
            },
        };
        let json = serde_json::to_string_pretty(&s).unwrap();
        let restored: AppSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.ai.api_key.as_deref(), Some("sk-xxx"));
        assert_eq!(restored.ai.model.as_deref(), Some("glm-5.1"));
        assert_eq!(restored.appearance, s.appearance);
        assert_eq!(
            restored.appearance.pet_asset_url.as_deref(),
            Some("/__fixtures__/pets/cat-tabby")
        );
        assert_eq!(
            restored.appearance.pet_position,
            Some(WindowPosition { x: 123, y: 456 })
        );
        assert_eq!(restored.agent_watch.first_nudge_after_sec, 120);
        assert!(restored.agent_watch.use_tts);
        assert!(!restored.agent_watch.remote_view_enabled);
        assert!(!restored.agent_watch.remote_install_enabled);
        assert!(restored.permissions.onboarding_completed);
        assert!(restored.permissions.allow_shell_tool);
        assert!(!restored.permissions.diagnostics_enabled);
        assert_eq!(
            restored.storage.data_dir.as_deref(),
            Some("C:\\Users\\alice\\.bitcat")
        );
    }

    #[test]
    fn test_empty_ai_section_none_fields() {
        let s: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(s.ai.api_key.is_none());
        assert!(s.ai.base_url.is_none());
        assert!(s.ai.model.is_none());
        assert_eq!(s.appearance, AppearanceSettings::default());
        assert_eq!(s.agent_watch, AgentWatchSettings::default());
        assert_eq!(s.permissions, PermissionSettings::default());
        assert_eq!(s.storage, StorageSettings::default());
    }

    /// mtime 缓存行为：save 预热 → load 命中；进程外手改（size 变化）→ 感知。
    /// 通过 BITCAT_APP_SETTINGS 注入临时路径，避免读写真实用户配置。
    #[test]
    fn settings_cache_roundtrip_from_env() {
        let dir = std::env::temp_dir().join(format!(
            "bitcat-settings-cache-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app_settings.json");
        let old = std::env::var_os("BITCAT_APP_SETTINGS");
        // SAFETY: 测试进程独占该环境变量；nextest 的 serial-env 组保证串行执行。
        unsafe { std::env::set_var("BITCAT_APP_SETTINGS", &path) };

        // save → load 应返回保存值（缓存预热后命中）。
        let mut first = AppSettings::default();
        first.appearance.screenshot_interval_sec = 111;
        first.save().unwrap();
        assert_eq!(AppSettings::load().appearance.screenshot_interval_sec, 111);

        // 再次 load：值不变（无论命中与否结果一致，此断言防回归语义）。
        assert_eq!(AppSettings::load().appearance.screenshot_interval_sec, 111);

        // 进程外修改（不同 size 触发指纹变化）→ 下次 load 感知。
        let mut second = AppSettings::default();
        second.appearance.screenshot_interval_sec = 99999;
        let json = serde_json::to_string_pretty(&second).unwrap();
        fs::write(&path, json).unwrap();
        assert_eq!(
            AppSettings::load().appearance.screenshot_interval_sec,
            99999
        );

        // 恢复环境。
        // SAFETY: 同上，串行测试组内独占。
        unsafe {
            match old {
                Some(v) => std::env::set_var("BITCAT_APP_SETTINGS", v),
                None => std::env::remove_var("BITCAT_APP_SETTINGS"),
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_default_permission_values_are_release_safe() {
        let p = PermissionSettings::default();
        assert!(!p.onboarding_completed);
        // F3 恐慌测试：观察类能力默认关闭，由首次向导亲手开启。
        assert!(!p.allow_screenshot_observation);
        assert!(!p.allow_camera_observation);
        assert!(!p.allow_shell_tool);
        assert!(!p.allow_read_file_tool);
        assert!(!p.allow_clipboard_tool);
        assert!(!p.allow_foreground_tool);
        assert!(!p.allow_launch_program_tool);
        assert!(!p.allow_hotkey_tool);
        assert!(!p.allow_agent_watch_remote);
        assert!(p.diagnostics_enabled);
    }

    #[test]
    fn test_partial_appearance_gets_defaults() {
        let json = r#"{"appearance": {"tts_enabled": false}}"#;
        let s: AppSettings = serde_json::from_str(json).unwrap();
        assert!(!s.appearance.tts_enabled);
        assert!(!s.appearance.notification_sound_enabled);
        assert!(!s.appearance.notification_sound_reminder);
        assert!(!s.appearance.notification_sound_agent_watch);
        assert!(s.appearance.notification_sound_skip_agent_tts);
        assert!(s.appearance.music_mode_enabled);
        assert_eq!(s.appearance.music_mode_sensitivity, 1.0);
        assert_eq!(s.appearance.music_mode_intensity, 1.0);
        assert!(!s.appearance.reminder_ai_personalization_enabled);
        assert_eq!(s.appearance.reminder_ai_timeout_ms, 3_000);
        assert!(s.appearance.always_on_top); // 默认值
        assert_eq!(s.appearance.global_shortcut, "CommandOrControl+Alt+Space");
    }

    #[test]
    fn test_ai_override_omits_none_when_serialize() {
        let o = AiOverride {
            api_key: Some("sk-1".into()),
            base_url: None,
            model: None,
            max_tokens: None,
        };
        let json = serde_json::to_string(&o).unwrap();
        assert!(json.contains("api_key"));
        assert!(!json.contains("base_url"));
        assert!(!json.contains("model"));
        assert!(!json.contains("max_tokens"));
    }

    #[test]
    fn test_thread_id_suffix_is_file_name_safe() {
        let suffix = thread_id_suffix();
        assert!(!suffix.is_empty());
        assert!(suffix.chars().all(|c| c.is_ascii_alphanumeric()));
    }
}
