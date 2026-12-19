//! 常驻资源自监控（L3）。
//!
//! 每 60 秒把进程内存/CPU、系统内存、WebView 窗口数、可见数和自有 WebView2 子进程工作集写入
//! `~/.bitcat/logs/resource_usage.jsonl`，为"优化前后对比"和常驻健康度
//! 提供自动数据积累——吃狗粮期间无需人工观测，事后 `xtask` 或脚本直接
//! 出资源曲线。进程内存/CPU 采集仅 Windows 实现（与设置页诊断共用）；
//! 其他平台记录窗口数与时间戳，保持文件结构一致。

use serde::Serialize;
use tauri::{AppHandle, Manager};
use tracing::{debug, info};

const SAMPLE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

#[derive(Serialize)]
struct ResourceSample {
    timestamp: String,
    process_memory_mb: f64,
    process_cpu_percent: f64,
    system_memory_used_mb: f64,
    system_memory_total_mb: f64,
    system_memory_percent: f64,
    webview_windows: usize,
    webview_visible: usize,
    webview_processes: Option<usize>,
    webview_working_set_mb: Option<f64>,
}

/// 启动资源采样线程；失败采样只记日志，不影响后续周期。
pub fn spawn_resource_monitor(app: AppHandle) {
    std::thread::spawn(move || {
        while !crate::shutdown::is_requested() {
            std::thread::sleep(SAMPLE_INTERVAL);
            if crate::shutdown::is_requested() {
                break;
            }
            if let Err(e) = sample_once(&app) {
                debug!(error = %e, "resource sample skipped");
            }
        }
        info!("resource monitor stopped");
    });
}

fn sample_once(app: &AppHandle) -> Result<(), String> {
    let (memory_mb, cpu_percent, sys_used, sys_total, sys_percent) = collect_platform_stats()?;
    let windows = app.webview_windows();
    let usage = webview_usage();
    let sample = ResourceSample {
        timestamp: chrono::Local::now().to_rfc3339(),
        process_memory_mb: memory_mb,
        process_cpu_percent: cpu_percent,
        system_memory_used_mb: sys_used,
        system_memory_total_mb: sys_total,
        system_memory_percent: sys_percent,
        webview_windows: windows.len(),
        webview_visible: windows
            .values()
            .filter(|w| w.is_visible().unwrap_or(false))
            .count(),
        webview_processes: usage.map(|(count, _)| count),
        webview_working_set_mb: usage.and_then(|(_, mb)| mb),
    };
    bitcat_core::logging::append_jsonl("resource_usage.jsonl", &sample).map(|_| ())
}

#[cfg(windows)]
fn collect_platform_stats() -> Result<(f64, f64, f64, f64, f64), String> {
    use crate::settings::{current_process_memory_mb, process_cpu_percent, system_memory_stats};
    let (sys_used, sys_total, sys_percent) = system_memory_stats()?;
    Ok((
        current_process_memory_mb()?,
        process_cpu_percent()?,
        sys_used,
        sys_total,
        sys_percent,
    ))
}

#[cfg(not(windows))]
fn collect_platform_stats() -> Result<(f64, f64, f64, f64, f64), String> {
    // 非 Windows 无进程级采集实现（与设置页诊断一致）；记录占位 0，
    // 文件结构保持一致便于统一解析。
    Ok((0.0, 0.0, 0.0, 0.0, 0.0))
}

// Only follow WebView2 parents rooted at this process. Never count other apps' webviews.
#[cfg(any(windows, test))]
fn webview_pids(root: u32, pairs: &[(u32, u32)]) -> std::collections::HashSet<u32> {
    let mut seen = std::collections::HashSet::new();
    loop {
        let before = seen.len();
        for &(pid, parent) in pairs {
            if pid != root && (parent == root || seen.contains(&parent)) {
                seen.insert(pid);
            }
        }
        if seen.len() == before {
            return seen;
        }
    }
}

#[cfg(not(windows))]
fn webview_usage() -> Option<(usize, Option<f64>)> {
    None
}

#[cfg(windows)]
fn webview_usage() -> Option<(usize, Option<f64>)> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::{OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ},
        },
    };
    // Each handle is closed before returning. A disappearing child makes the
    // aggregate unknown rather than silently reporting a smaller working set.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut record = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut pairs = Vec::new();
        let first = Process32FirstW(snap, &mut record);
        let mut ok = first;
        while ok != 0 {
            let len = record
                .szExeFile
                .iter()
                .position(|n| *n == 0)
                .unwrap_or(record.szExeFile.len());
            if String::from_utf16_lossy(&record.szExeFile[..len])
                .eq_ignore_ascii_case("msedgewebview2.exe")
            {
                pairs.push((record.th32ProcessID, record.th32ParentProcessID));
            }
            ok = Process32NextW(snap, &mut record);
        }
        CloseHandle(snap);
        if first == 0 {
            return None;
        }
        let ids = webview_pids(std::process::id(), &pairs);
        let total = ids.iter().try_fold(0f64, |sum, pid| {
            let handle = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, *pid);
            if handle.is_null() {
                return None;
            }
            let mut counters = PROCESS_MEMORY_COUNTERS::default();
            let success = GetProcessMemoryInfo(
                handle,
                &mut counters,
                std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            );
            CloseHandle(handle);
            (success != 0).then_some(sum + counters.WorkingSetSize as f64 / 1048576.0)
        });
        Some((ids.len(), total))
    }
}

#[test]
fn only_counts_owned_webview_descendants() {
    let ids = webview_pids(1, &[(4, 3), (2, 1), (3, 2), (5, 7), (7, 5), (8, 9)]);
    assert_eq!(ids, std::collections::HashSet::from([2, 3, 4]));
}
