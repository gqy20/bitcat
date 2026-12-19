//! 系统托盘负责管理，宠物右键负责互动，两个菜单均在末尾提供退出。
//! 菜单打开时读取窗口、看管和音乐的当前状态，避免两个入口各自维护开关。
//! 临时免打扰只影响主动提示，用户操作与权限请求仍可正常处理。

use crate::commands::SharedWindowState;
use chrono::{DateTime, Local, TimeZone};
use std::sync::atomic::{AtomicI64, Ordering};
use tauri::{
    menu::{
        AboutMetadataBuilder, CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu,
    },
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, LogicalPosition, Manager, WebviewWindow,
};
use tauri_plugin_opener::OpenerExt;
use tracing::{info, warn};

const MENU_SCREENSHOT: &str = "screenshot";
const MENU_VISIBILITY: &str = "pet-visibility";
const MENU_WATCH: &str = "watch-tasks";
const MENU_TOP: &str = "top";
const MENU_MUSIC: &str = "music-mode";
const MENU_MORE: &str = "system-help";
const MENU_RELOAD: &str = "reload";
const MENU_SETTINGS: &str = "settings";
const MENU_PANEL: &str = "quick-panel";
const MENU_LOGS: &str = "open-logs";
const MENU_EXPORT_DIAGNOSTICS: &str = "export-diagnostics";
const MENU_RESTART: &str = "restart";
const MENU_EXIT: &str = "exit";
const MENU_QUIET: &str = "quiet";
const QUIET_OPTIONS: [(&str, &str, i64); 5] = [
    ("quiet-30", "30 分钟", 30),
    ("quiet-60", "1 小时", 60),
    ("quiet-120", "2 小时", 120),
    ("quiet-midnight", "直到明天", -1),
    ("quiet-off", "取消免打扰", 0),
];
static QUIET_UNTIL: AtomicI64 = AtomicI64::new(0);

const PET_MENU_CHAT: &str = "pet-context-chat";
const PET_MENU_SCREENSHOT: &str = "pet-context-screenshot";
const PET_MENU_PANEL: &str = "pet-context-panel";
const PET_MENU_MUSIC: &str = "pet-context-music-mode";
const PET_MENU_COLLAPSE: &str = "pet-context-collapse";
const PET_MENU_TOP: &str = "pet-context-top";
const PET_MENU_SETTINGS: &str = "pet-context-settings";
const PET_MENU_EXIT: &str = "pet-context-exit";

fn quiet_deadline(now: DateTime<Local>, minutes: i64) -> i64 {
    match minutes {
        0 => 0,
        -1 => now
            .date_naive()
            .succ_opt()
            .and_then(|date| date.and_hms_opt(0, 0, 0))
            .and_then(|midnight| Local.from_local_datetime(&midnight).earliest())
            .map_or_else(|| now.timestamp() + 86400, |t| t.timestamp()),
        _ => now.timestamp() + minutes * 60,
    }
}

/// 本次运行的临时免打扰，不改写看管的固定静默时段。
pub(crate) fn quiet_active() -> bool {
    QUIET_UNTIL.load(Ordering::Relaxed) > Local::now().timestamp()
}

fn refresh_quiet(menu: &Submenu<tauri::Wry>, cancel: &MenuItem<tauri::Wry>) {
    let until = QUIET_UNTIL.load(Ordering::Relaxed);
    let active = until > Local::now().timestamp();
    let title = Local
        .timestamp_opt(until, 0)
        .single()
        .filter(|_| active)
        .map_or_else(
            || "免打扰".to_string(),
            |t| format!("免打扰至 {}", t.format("%H:%M")),
        );
    let _ = menu.set_text(title);
    let _ = cancel.set_enabled(active);
}

fn watch_title(active: usize, needs: usize) -> String {
    if needs > 0 {
        format!("任务看管    ! {needs}")
    } else if active > 0 {
        format!("任务看管    {active}")
    } else {
        "任务看管".into()
    }
}

fn task_counts(snapshot: &crate::agent_monitor::AgentSessionsSnapshot) -> (usize, usize) {
    let mut active = 0;
    let mut needs = 0;
    for s in &snapshot.sessions {
        if s.display.quiet || s.connection_stale {
            continue;
        }
        if matches!(s.status.as_str(), "waiting" | "error") {
            needs += 1;
        } else if !s.background
            && matches!(s.status.as_str(), "working" | "tool_running" | "compacting")
        {
            active += 1;
        }
    }
    (active, needs)
}

fn snapshot(app: &AppHandle) -> Option<crate::agent_monitor::AgentSessionsSnapshot> {
    app.state::<crate::agent_monitor::SharedAgentMonitor>()
        .snapshot(crate::agent_monitor::now_ms())
        .ok()
}

fn show_watch(app: &AppHandle) {
    if let Some(snapshot) = snapshot(app).filter(|s| {
        s.sessions
            .iter()
            .any(|v| !v.display.quiet && v.status != "idle")
    }) {
        crate::agent_watch_window::show_snapshot(app, &snapshot);
    } else {
        crate::settings::show_from_menu(app, true);
    }
}

fn toggle_visibility(app: &AppHandle) -> tauri::Result<()> {
    if let Some(win) = visible_pet_window(app) {
        crate::snap::save_visible_pet_position(app);
        win.hide()?;
        if let Err(error) = crate::bubble::hide_bubble_window(app) {
            tracing::warn!(%error, "failed to hide bubble with pet");
        }
    } else {
        let ws = app.state::<SharedWindowState>();
        let snapped = ws.is_snapped.lock().map(|s| *s).unwrap_or(false);
        let label = if snapped {
            "pet-snap"
        } else if ws.collapsed.load(Ordering::SeqCst) {
            "pet-mini"
        } else {
            "pet"
        };
        if let Some(win) = app
            .get_webview_window(label)
            .or_else(|| app.get_webview_window("pet"))
        {
            win.show()?;
        }
    }
    Ok(())
}

fn show_panel(app: &AppHandle) {
    if let Err(e) = crate::panel::show_panel(app) {
        warn!(error=%e,"打开快捷面板失败");
    }
}

/// 创建八项托盘菜单；维护与互动操作收进「更多」。
pub fn create_tray(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let item =
        |id: &'static str, label: &str| MenuItem::with_id(app, id, label, true, None::<&str>);
    let visibility = item(MENU_VISIBILITY, "隐藏")?;
    let watch = item(MENU_WATCH, "任务看管")?;
    let top = CheckMenuItem::with_id(
        app,
        MENU_TOP,
        "置顶",
        true,
        app.state::<SharedWindowState>()
            .always_on_top
            .load(Ordering::SeqCst),
        None::<&str>,
    )?;
    let quiet = Submenu::with_id(app, MENU_QUIET, "免打扰", true)?;
    for &(id, label, _) in &QUIET_OPTIONS[..4] {
        quiet.append(&item(id, label)?)?;
    }
    let cancel = item(QUIET_OPTIONS[4].0, QUIET_OPTIONS[4].1)?;
    quiet.append(&PredefinedMenuItem::separator(app)?)?;
    quiet.append(&cancel)?;
    refresh_quiet(&quiet, &cancel);
    let music = item(MENU_MUSIC, "随乐舞动")?;
    update_music_menu_item(app, &music);
    let about = PredefinedMenuItem::about(
        app,
        Some("关于"),
        Some(
            AboutMetadataBuilder::new()
                .name(Some("BitCat"))
                .version(Some(app.package_info().version.to_string()))
                .build(),
        ),
    )?;
    let more = Submenu::with_id_and_items(
        app,
        MENU_MORE,
        "更多",
        true,
        &[
            &item(MENU_SCREENSHOT, "看屏幕")?,
            &music,
            &item(MENU_PANEL, "快捷面板")?,
            &PredefinedMenuItem::separator(app)?,
            &item(MENU_RELOAD, "重载配置")?,
            &item(MENU_LOGS, "查看日志")?,
            &item(MENU_EXPORT_DIAGNOSTICS, "导出诊断")?,
            &about,
        ],
    )?;
    let menu = Menu::with_items(
        app,
        &[
            &visibility,
            &watch,
            &PredefinedMenuItem::separator(app)?,
            &top,
            &quiet,
            &PredefinedMenuItem::separator(app)?,
            &item(MENU_SETTINGS, "设置")?,
            &more,
            &PredefinedMenuItem::separator(app)?,
            &item(MENU_RESTART, "重启")?,
            &item(MENU_EXIT, "退出")?,
        ],
    )?;
    let quiet_menu = quiet.clone();
    let cancel_menu = cancel.clone();
    let visibility_menu = visibility.clone();
    TrayIconBuilder::new()
        .icon(app.default_window_icon().unwrap().clone())
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(move |tray, event| match event {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } => crate::settings::toggle_settings(tray.app_handle()),
            TrayIconEvent::Click {
                button: MouseButton::Right,
                ..
            } => {
                let app = tray.app_handle();
                let _ = visibility.set_text(if visible_pet_window(app).is_some() {
                    "隐藏"
                } else {
                    "显示"
                });
                let _ = top.set_checked(
                    app.state::<SharedWindowState>()
                        .always_on_top
                        .load(Ordering::SeqCst),
                );
                let (active, needs) = snapshot(app).as_ref().map(task_counts).unwrap_or_default();
                let _ = watch.set_text(watch_title(active, needs));
                update_music_menu_item(app, &music);
                refresh_quiet(&quiet, &cancel);
            }
            _ => {}
        })
        .on_menu_event(move |app, event| match event.id.as_ref() {
            MENU_VISIBILITY => {
                if let Err(e) = toggle_visibility(app) {
                    warn!(error=%e,"切换宠物显示失败");
                }
                let _ = visibility_menu.set_text(if visible_pet_window(app).is_some() {
                    "隐藏"
                } else {
                    "显示"
                });
            }
            MENU_WATCH => show_watch(app),
            MENU_TOP => {
                toggle_pet_always_on_top(app);
            }
            MENU_PANEL => show_panel(app),
            MENU_LOGS => {
                match bitcat_core::logging::log_dir()
                    .map_err(|e| e.to_string())
                    .and_then(|path| {
                        app.opener()
                            .open_path(path.to_string_lossy().into_owned(), None::<String>)
                            .map_err(|e| e.to_string())
                    }) {
                    Ok(()) => {}
                    Err(e) => warn!(error=%e,"打开日志目录失败"),
                }
            }
            MENU_SCREENSHOT => analyze_current_screen(app),
            MENU_MUSIC => toggle_music_mode(app),
            MENU_RELOAD => ws_reload_config(app),
            MENU_SETTINGS => crate::settings::show_from_menu(app, false),
            MENU_RESTART => crate::shutdown::request_restart(app),
            MENU_EXIT => crate::shutdown::request_exit(app, "tray-exit"),
            MENU_EXPORT_DIAGNOSTICS => export_diagnostics(app),
            id => {
                if let Some(&(_, _, minutes)) = QUIET_OPTIONS.iter().find(|o| o.0 == id) {
                    QUIET_UNTIL.store(quiet_deadline(Local::now(), minutes), Ordering::Relaxed);
                    refresh_quiet(&quiet_menu, &cancel_menu);
                }
            }
        })
        .build(app)?;
    Ok(())
}

fn export_diagnostics(app: &AppHandle) {
    let handle = app.clone();
    std::thread::spawn(move || {
        if let Err(e) = tauri::async_runtime::block_on(crate::diagnostics::cmd_export_diagnostics(
            handle,
            Some(24),
            Some(true),
        )) {
            warn!(error=%e,"导出诊断失败");
        }
    });
}

/// 响应宠物窗口右键菜单，不重复处理托盘事件。
pub fn handle_pet_context_menu_event(app: &AppHandle, event: MenuEvent) {
    match event.id.as_ref() {
        PET_MENU_CHAT => open_chat(app),
        PET_MENU_SCREENSHOT => analyze_current_screen(app),
        PET_MENU_PANEL => show_panel(app),
        PET_MENU_MUSIC => toggle_music_mode(app),
        PET_MENU_COLLAPSE => {
            toggle_pet_collapse(app);
        }
        PET_MENU_TOP => {
            toggle_pet_always_on_top(app);
        }
        PET_MENU_SETTINGS => crate::settings::show_from_menu(app, false),
        PET_MENU_EXIT => crate::shutdown::request_exit(app, "pet-context-exit"),
        _ => {}
    }
}

fn pet_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let ws = app.state::<SharedWindowState>();
    let item =
        |id: &'static str, label: &str| MenuItem::with_id(app, id, label, true, None::<&str>);
    let music = item(PET_MENU_MUSIC, "随乐舞动")?;
    update_music_menu_item(app, &music);
    let collapse = if ws.collapsed.load(Ordering::SeqCst) {
        "展开"
    } else {
        "折叠"
    };
    Menu::with_items(
        app,
        &[
            &item(PET_MENU_CHAT, "对话")?,
            &item(PET_MENU_SCREENSHOT, "看屏幕")?,
            &item(PET_MENU_PANEL, "快捷面板")?,
            &PredefinedMenuItem::separator(app)?,
            &music,
            &CheckMenuItem::with_id(
                app,
                PET_MENU_TOP,
                "置顶",
                true,
                ws.always_on_top.load(Ordering::SeqCst),
                None::<&str>,
            )?,
            &item(PET_MENU_COLLAPSE, collapse)?,
            &PredefinedMenuItem::separator(app)?,
            &item(PET_MENU_SETTINGS, "设置")?,
            &item(PET_MENU_EXIT, "退出")?,
        ],
    )
}

/// 在宠物点击位置打开快捷菜单。
#[tauri::command]
pub async fn cmd_show_pet_context_menu(
    window: WebviewWindow,
    app: AppHandle,
    x: f64,
    y: f64,
) -> Result<(), String> {
    pet_menu(&app)
        .and_then(|menu| window.popup_menu_at(&menu, LogicalPosition::new(x, y)))
        .map_err(|e| e.to_string())
}

fn open_chat(app: &AppHandle) {
    crate::action_bus::ActionBus::dispatch(
        app,
        crate::action_bus::Action::OpenChat,
        crate::action_bus::ActionSource::Frontend {
            cmd: "pet-context-chat".into(),
        },
    );
}

fn analyze_current_screen(app: &AppHandle) {
    let app_clone = app.clone();
    std::thread::spawn(move || {
        if let Err(e) = crate::screenshot::do_screenshot_now(&app_clone) {
            tracing::warn!(error = %e, "截图失败");
        }
    });
}

fn update_music_menu_item(app: &AppHandle, item: &MenuItem<tauri::Wry>) {
    let shared: tauri::State<'_, crate::audio_reactive::SharedAudioReactive> = app.state();
    let status = crate::audio_reactive::music_mode_status(shared.inner());
    let (label, enabled) = music_menu_presentation(status.enabled, status.phase);
    let _ = item.set_text(label);
    let _ = item.set_enabled(enabled);
}

fn music_menu_presentation(
    enabled: bool,
    phase: crate::audio_reactive::MusicModePhase,
) -> (&'static str, bool) {
    use crate::audio_reactive::MusicModePhase;

    if !enabled {
        return ("随乐舞动", false);
    }
    match phase {
        MusicModePhase::Off => ("随乐舞动", true),
        MusicModePhase::Listening | MusicModePhase::Reacting | MusicModePhase::Silent => {
            ("停止舞动", true)
        }
        MusicModePhase::Error => ("重试舞动", true),
    }
}

fn toggle_music_mode(app: &AppHandle) {
    let shared: tauri::State<'_, crate::audio_reactive::SharedAudioReactive> = app.state();
    let status = crate::audio_reactive::music_mode_status(shared.inner());
    if !status.enabled {
        tracing::info!("音乐舞动未开启：设置中已关闭");
        return;
    }

    use crate::audio_reactive::MusicModePhase;
    let (action, cmd) = match status.phase {
        MusicModePhase::Listening | MusicModePhase::Reacting | MusicModePhase::Silent => {
            (crate::action_bus::Action::StopMusicMode, "tray:stop-music")
        }
        MusicModePhase::Off | MusicModePhase::Error => (
            crate::action_bus::Action::StartMusicMode,
            "tray:start-music",
        ),
    };
    crate::action_bus::ActionBus::dispatch(
        app,
        action,
        crate::action_bus::ActionSource::Frontend { cmd: cmd.into() },
    );
}

fn toggle_pet_collapse(app: &AppHandle) -> bool {
    let ws: tauri::State<'_, SharedWindowState> = app.state();
    let now_collapsed = !ws.collapsed.load(Ordering::SeqCst);
    ws.collapsed.store(now_collapsed, Ordering::SeqCst);

    // 折叠前保存当前窗口位置，展开时用此坐标重建。
    if now_collapsed {
        if let Some(win) = visible_pet_window(app) {
            if let Ok(pos) = win.outer_position() {
                crate::snap::remember_pet_position(&ws, pos.x, pos.y);
                info!(x = pos.x, y = pos.y, "保存折叠前位置");
            }
        }
    }

    let label = if now_collapsed { "展开" } else { "折叠" };
    info!(collapsed = now_collapsed, "宠物菜单: {}", label);
    crate::emit_to_windows(
        app,
        &["pet", "pet-mini"],
        "pet-toggle-collapse",
        &now_collapsed,
    );
    now_collapsed
}

fn toggle_pet_always_on_top(app: &AppHandle) -> bool {
    let ws: tauri::State<'_, SharedWindowState> = app.state();
    let now_top = !ws.always_on_top.load(Ordering::SeqCst);
    ws.always_on_top.store(now_top, Ordering::SeqCst);

    let label = if now_top { "取消置顶" } else { "置顶" };
    info!(always_on_top = now_top, "宠物菜单: {}", label);
    for label in ["pet", "pet-mini", "pet-snap"] {
        if let Some(win) = app.get_webview_window(label) {
            let _ = win.set_always_on_top(now_top);
        }
    }
    crate::emit_to_windows(app, &["pet", "pet-mini"], "pet-toggle-top", &now_top);
    now_top
}

fn visible_pet_window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window("pet")
        .filter(|w| w.is_visible().unwrap_or(false))
        .or_else(|| {
            app.get_webview_window("pet-mini")
                .filter(|w| w.is_visible().unwrap_or(false))
        })
        .or_else(|| {
            app.get_webview_window("pet-snap")
                .filter(|w| w.is_visible().unwrap_or(false))
        })
}

/// 重载 config/actions.yml / config/panel_action.yml / config/prompts.yml，通知 gamepad_loop 刷新。
fn ws_reload_config(app: &AppHandle) {
    match bitcat_core::action::ActionConfig::load("config/actions.yml") {
        Ok(cfg) => tracing::info!(actions = cfg.actions.len(), "已重载 config/actions.yml"),
        Err(e) => tracing::warn!(error = %e, "重载 config/actions.yml 失败"),
    }
    match bitcat_core::panel_action::PanelActionConfig::load("config/panel_action.yml") {
        Ok(cfg) => {
            tracing::info!(
                actions = cfg.actions.len(),
                "已重载 config/panel_action.yml"
            )
        }
        Err(e) => tracing::warn!(error = %e, "重载 config/panel_action.yml 失败"),
    }
    let _ = bitcat_core::prompts::PromptsConfig::load();
    tracing::info!("已重载 config/prompts.yml");

    let ws: tauri::State<'_, SharedWindowState> = app.state();
    ws.config_reload.store(true, Ordering::SeqCst);
}

// ---- 测试 ----

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_menu_ids_are_unique() {
        let ids = [
            MENU_SCREENSHOT,
            MENU_VISIBILITY,
            MENU_WATCH,
            MENU_LOGS,
            MENU_PANEL,
            MENU_RESTART,
            MENU_QUIET,
            MENU_TOP,
            MENU_MUSIC,
            MENU_MORE,
            MENU_RELOAD,
            MENU_SETTINGS,
            MENU_EXPORT_DIAGNOSTICS,
            MENU_EXIT,
            PET_MENU_CHAT,
            PET_MENU_SCREENSHOT,
            PET_MENU_PANEL,
            PET_MENU_MUSIC,
            PET_MENU_COLLAPSE,
            PET_MENU_TOP,
            PET_MENU_SETTINGS,
            PET_MENU_EXIT,
        ];
        let mut sorted = ids.to_vec();
        sorted.extend(QUIET_OPTIONS.iter().map(|option| option.0));
        sorted.sort();
        for i in 0..sorted.len() - 1 {
            assert_ne!(sorted[i], sorted[i + 1], "duplicate menu id: {}", sorted[i]);
        }
    }

    #[test]
    fn quiet_options_expire_at_the_selected_time() {
        let now = Local
            .with_ymd_and_hms(2026, 12, 11, 23, 50, 0)
            .single()
            .unwrap();
        for (index, seconds) in [1800, 3600, 7200, 600].iter().enumerate() {
            assert_eq!(
                quiet_deadline(now, QUIET_OPTIONS[index].2),
                now.timestamp() + seconds
            );
        }
        assert_eq!(quiet_deadline(now, QUIET_OPTIONS[4].2), 0);
    }

    #[test]
    fn watch_title_prioritizes_attention() {
        assert_eq!(watch_title(0, 0), "任务看管");
        assert_eq!(watch_title(3, 0), "任务看管    3");
        assert_eq!(watch_title(3, 1), "任务看管    ! 1");
    }

    #[test]
    fn test_menu_ids_are_non_empty() {
        assert!(!MENU_SCREENSHOT.is_empty());
        assert!(!MENU_VISIBILITY.is_empty());
        assert!(!MENU_TOP.is_empty());
        assert!(!MENU_MUSIC.is_empty());
        assert!(!MENU_MORE.is_empty());
        assert!(!MENU_RELOAD.is_empty());
        assert!(!MENU_SETTINGS.is_empty());
        assert!(!MENU_EXIT.is_empty());
    }

    #[test]
    fn test_music_menu_presentation_reflects_status() {
        use crate::audio_reactive::MusicModePhase;

        assert_eq!(
            music_menu_presentation(false, MusicModePhase::Off),
            ("随乐舞动", false)
        );
        assert_eq!(
            music_menu_presentation(false, MusicModePhase::Reacting),
            ("随乐舞动", false)
        );
        assert_eq!(
            music_menu_presentation(true, MusicModePhase::Off),
            ("随乐舞动", true)
        );
        for phase in [
            MusicModePhase::Listening,
            MusicModePhase::Reacting,
            MusicModePhase::Silent,
        ] {
            assert_eq!(music_menu_presentation(true, phase), ("停止舞动", true));
        }
        assert_eq!(
            music_menu_presentation(true, MusicModePhase::Error),
            ("重试舞动", true)
        );
    }

    #[test]
    fn test_window_state_defaults() {
        let ws = SharedWindowState::default();
        assert!(!ws.collapsed.load(Ordering::SeqCst));
        assert!(ws.always_on_top.load(Ordering::SeqCst));
        assert!(!ws.config_reload.load(Ordering::SeqCst));
    }
}
