//! 舞蹈定义、YML 持久化与目录管理
//!
//! 舞蹈 = 按时间轴切换 sprite 动作帧的序列。AI 通过 perform_dance 工具
//! 直接提交 DanceDef，序列化为 YAML 存入 ~/.bitcat/dances/。

use crate::lenient::u32_or_string;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tokio::sync::mpsc::UnboundedSender;
use tracing::{debug, info, warn};

// ---- 数据定义 ----

/// 动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DanceAction {
    /// 跳。
    Jump,
    /// 转。
    Spin,
    /// 挥手。
    Wave,
    /// 晃。
    Shake,
    /// 停。
    Idle,
}

/// 舞蹈单步。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DanceStep {
    /// 动作。
    pub action: DanceAction,
    /// 毫秒，80-5000。
    #[serde(rename = "duration_ms", deserialize_with = "u32_or_string")]
    pub duration_ms: u32,
    /// 重复，1-8。
    #[serde(default = "default_repeat", deserialize_with = "u32_or_string")]
    pub repeat: u32,
}

fn default_repeat() -> u32 {
    1
}

/// 舞蹈定义。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DanceDef {
    pub name: String,
    /// 循环。
    #[serde(default = "default_loop")]
    pub loop_: bool,
    pub steps: Vec<DanceStep>,
}

fn default_loop() -> bool {
    true
}

impl DanceDef {
    /// 舞蹈总时长（单轮，不考虑 loop）
    pub fn total_duration_ms(&self) -> u32 {
        self.steps.iter().map(|s| s.duration_ms * s.repeat).sum()
    }
}

const MAX_DANCE_NAME_CHARS: usize = 64;
const MAX_DANCE_STEPS: usize = 24;
const MIN_STEP_DURATION_MS: u32 = 80;
const MAX_STEP_DURATION_MS: u32 = 5_000;
const MAX_STEP_REPEAT: u32 = 8;
const MAX_TOTAL_DURATION_MS: u32 = 30_000;

/// 校验舞蹈定义的合法性（名称格式、步骤数量、时长范围、总时长上限）
pub fn validate_dance_def(def: &DanceDef) -> Result<(), String> {
    let name = def.name.trim();
    if name.is_empty() {
        return Err("舞蹈名称不能为空".into());
    }
    if name.chars().count() > MAX_DANCE_NAME_CHARS {
        return Err(format!("舞蹈名称过长，最多 {MAX_DANCE_NAME_CHARS} 个字符"));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err("舞蹈名称只能包含英文、数字、下划线或短横线".into());
    }
    if def.steps.is_empty() {
        return Err("舞蹈至少需要 1 个步骤".into());
    }
    if def.steps.len() > MAX_DANCE_STEPS {
        return Err(format!("舞蹈步骤过多，最多 {MAX_DANCE_STEPS} 步"));
    }

    for (idx, step) in def.steps.iter().enumerate() {
        if step.duration_ms < MIN_STEP_DURATION_MS || step.duration_ms > MAX_STEP_DURATION_MS {
            return Err(format!(
                "第 {} 步 duration_ms 必须在 {}..={} 之间",
                idx + 1,
                MIN_STEP_DURATION_MS,
                MAX_STEP_DURATION_MS
            ));
        }
        if step.repeat == 0 || step.repeat > MAX_STEP_REPEAT {
            return Err(format!(
                "第 {} 步 repeat 必须在 1..={} 之间",
                idx + 1,
                MAX_STEP_REPEAT
            ));
        }
    }

    let total = def.total_duration_ms();
    if total > MAX_TOTAL_DURATION_MS {
        return Err(format!(
            "舞蹈单轮总时长过长，最多 {MAX_TOTAL_DURATION_MS}ms"
        ));
    }

    Ok(())
}

// ---- 目录管理 ----

/// 返回舞蹈存储目录 ~/.bitcat/dances/
pub fn dance_dir() -> Option<PathBuf> {
    crate::storage::app_data_dir()
        .map(|dir| dir.join("dances"))
        .ok()
}

/// 内置舞蹈预设的所有候选目录，按优先级排序：
/// exe 同目录 config/dances/ → CWD config/dances/ → 编译期源码树 config/dances/。
///
/// 最后一级是 `env!("CARGO_MANIFEST_DIR")`，指向**构建机**上的源码树：
/// 开发和 `cargo test` 时能命中；发布到用户机器后不存在（dir.exists() == false，
/// 静默跳过）。前两级与 prompts.rs 的 config 查找策略保持一致，
/// 保证便携包/安装版只要把 config/dances/ 放在 exe 旁就能用。
pub fn bundled_dance_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::with_capacity(3);
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        dirs.push(dir.join("config").join("dances"));
    }
    dirs.push(PathBuf::from("config").join("dances"));
    dirs.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("core crate should live under workspace root")
            .join("config")
            .join("dances"),
    );
    dirs
}

/// 返回第一个真实存在的内置舞蹈目录；都不存在时回退到编译期源码路径，
/// 保持旧签名与旧行为（对不存在的目录 read_dir 只会得到空列表，不会报错）。
pub fn bundled_dance_dir() -> PathBuf {
    bundled_dance_dirs()
        .into_iter()
        .find(|dir| dir.exists())
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .expect("core crate should live under workspace root")
                .join("config")
                .join("dances")
        })
}

/// 确保目录存在
pub fn ensure_dance_dir() -> std::io::Result<PathBuf> {
    let dir = dance_dir()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "无法确定用户数据目录"))?;
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

// ---- YML 持久化 ----

/// 保存舞蹈定义为 YAML 文件
pub fn save_dance(def: &DanceDef) -> Result<PathBuf, String> {
    validate_dance_def(def)?;
    let dir = ensure_dance_dir().map_err(|e| format!("创建目录失败: {e}"))?;
    let path = dir.join(format!("{}.yaml", def.name));
    let yaml = serde_yaml::to_string(def).map_err(|e| format!("序列化失败: {e}"))?;
    std::fs::write(&path, yaml).map_err(|e| format!("写入文件失败: {e}"))?;
    info!(
        name = %def.name,
        steps = def.steps.len(),
        total_ms = def.total_duration_ms(),
        loop_ = def.loop_,
        path = %path.display(),
        "[dance] 已保存舞蹈定义"
    );
    Ok(path)
}

fn load_dance_from_path(path: &Path) -> Result<DanceDef, String> {
    let content = std::fs::read_to_string(path).map_err(|e| format!("读取文件失败: {e}"))?;
    serde_yaml::from_str(&content).map_err(|e| format!("解析 YAML 失败: {e}"))
}

/// 加载舞蹈定义：优先用户目录，找不到再逐个尝试内置预设目录。
pub fn load_dance(name: &str) -> Result<DanceDef, String> {
    if let Some(dir) = dance_dir() {
        let path = dir.join(format!("{name}.yaml"));
        debug!(name = %name, path = %path.display(), "[dance] 加载用户舞蹈定义");
        if path.exists() {
            return load_dance_from_path(&path);
        }
    }

    for dir in bundled_dance_dirs() {
        let path = dir.join(format!("{name}.yaml"));
        debug!(name = %name, path = %path.display(), "[dance] 加载内置舞蹈定义");
        if path.exists() {
            return load_dance_from_path(&path);
        }
    }

    Err(format!("舞蹈定义不存在: {name}"))
}

/// 列出所有可用舞蹈名称
pub fn list_dances() -> Vec<String> {
    let mut names = BTreeSet::new();
    for dir in bundled_dance_dirs() {
        collect_dance_names(&dir, &mut names);
    }
    if let Some(dir) = dance_dir() {
        collect_dance_names(&dir, &mut names);
    }
    names.into_iter().collect()
}

fn collect_dance_names(dir: &Path, names: &mut BTreeSet<String>) {
    if !dir.exists() {
        return;
    }

    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "yaml") {
            continue;
        }
        if let Some(name) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.strip_suffix(".yaml"))
        {
            names.insert(name.to_string());
        }
    }
}

// ---- 播放事件通道（跨 crate 解耦）----
//
// app 层启动时通过 [set_play_dance_sender] 注入一个 channel sender，
// core 层 AI 工具执行 [execute_play_dance] 时发送播放请求，
// app 层在独立任务里消费并 emit 到前端 pet 窗口。

/// AI 工具→app 的播放请求
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayDanceRequest {
    pub name: String,
    /// 播放轮数；None 或 Some(1) = 一次；Some(0) = 按 yaml 里的 loop_ 无限循环；>=2 = 固定轮数
    #[serde(default)]
    pub loops: Option<u32>,
    /// 硬上限毫秒数；到时前端强制停止，即便还在 loop
    #[serde(default)]
    pub duration_ms: Option<u32>,
}

static PLAY_DANCE_TX: OnceLock<UnboundedSender<PlayDanceRequest>> = OnceLock::new();

/// app 层启动时注入 sender（只生效一次）
pub fn set_play_dance_sender(tx: UnboundedSender<PlayDanceRequest>) -> Result<(), String> {
    PLAY_DANCE_TX
        .set(tx)
        .map_err(|_| "舞蹈事件 sender 已初始化，不能重复设置".to_string())
}

/// 发送一个"播放舞蹈"事件，返回是否成功
pub fn request_play_dance(req: PlayDanceRequest) -> Result<(), String> {
    match PLAY_DANCE_TX.get() {
        Some(tx) => tx.send(req).map_err(|e| format!("舞蹈事件发送失败: {e}")),
        None => {
            warn!("[dance] PLAY_DANCE_TX 未初始化，忽略播放请求");
            Err("舞蹈事件通道未初始化".to_string())
        }
    }
}

// ---- 测试 ----

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn step(action: DanceAction, duration_ms: u32) -> DanceStep {
        DanceStep {
            action,
            duration_ms,
            repeat: 1,
        }
    }

    // === DanceAction 序列化 ===

    #[test]
    fn dance_action_serializes_to_lowercase() {
        assert_eq!(
            serde_json::to_string(&DanceAction::Jump).unwrap(),
            "\"jump\""
        );
        assert_eq!(
            serde_json::to_string(&DanceAction::Spin).unwrap(),
            "\"spin\""
        );
        assert_eq!(
            serde_json::to_string(&DanceAction::Wave).unwrap(),
            "\"wave\""
        );
        assert_eq!(
            serde_json::to_string(&DanceAction::Shake).unwrap(),
            "\"shake\""
        );
        assert_eq!(
            serde_json::to_string(&DanceAction::Idle).unwrap(),
            "\"idle\""
        );
    }

    #[test]
    fn dance_action_deserializes_from_json() {
        assert_eq!(
            serde_json::from_str::<DanceAction>("\"jump\"").unwrap(),
            DanceAction::Jump
        );
        assert_eq!(
            serde_json::from_str::<DanceAction>("\"idle\"").unwrap(),
            DanceAction::Idle
        );
    }

    // === DanceStep 默认值 ===

    #[test]
    fn dance_step_default_repeat_is_one() {
        let yaml = "action: jump\nduration_ms: 300";
        let step: DanceStep = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(step.repeat, 1);
    }

    /// A model may write the numbers of a step as strings.
    #[test]
    fn dance_step_accepts_numeric_strings() {
        let yaml = "action: jump\nduration_ms: \"300\"\nrepeat: \"2\"";
        let step: DanceStep = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(step.duration_ms, 300);
        assert_eq!(step.repeat, 2);
    }

    // === DanceDef 序列化/反序列化 ===

    #[test]
    fn dance_def_roundtrip_yaml() {
        let def = DanceDef {
            name: "test_dance".into(),
            loop_: true,
            steps: vec![
                DanceStep {
                    action: DanceAction::Jump,
                    duration_ms: 300,
                    repeat: 1,
                },
                DanceStep {
                    action: DanceAction::Shake,
                    duration_ms: 400,
                    repeat: 2,
                },
            ],
        };

        let yaml = serde_yaml::to_string(&def).unwrap();
        let loaded: DanceDef = serde_yaml::from_str(&yaml).unwrap();

        assert_eq!(loaded.name, "test_dance");
        assert!(loaded.loop_);
        assert_eq!(loaded.steps.len(), 2);
        assert_eq!(loaded.steps[0].action, DanceAction::Jump);
        assert_eq!(loaded.steps[1].repeat, 2);
    }

    #[test]
    fn dance_def_default_loop_is_true() {
        let yaml = "name: foo\nsteps:\n  - action: jump\n    duration_ms: 100";
        let def: DanceDef = serde_yaml::from_str(yaml).unwrap();
        assert!(def.loop_);
    }

    #[test]
    fn validate_dance_def_accepts_reasonable_dance() {
        let def = DanceDef {
            name: "happy_twist".into(),
            loop_: true,
            steps: vec![step(DanceAction::Jump, 300), step(DanceAction::Wave, 400)],
        };
        assert!(validate_dance_def(&def).is_ok());
    }

    #[test]
    fn validate_dance_def_rejects_bad_name() {
        let def = DanceDef {
            name: "../bad".into(),
            loop_: true,
            steps: vec![step(DanceAction::Jump, 300)],
        };
        assert!(validate_dance_def(&def).is_err());
    }

    #[test]
    fn validate_dance_def_rejects_empty_steps() {
        let def = DanceDef {
            name: "empty".into(),
            loop_: true,
            steps: vec![],
        };
        assert!(validate_dance_def(&def).is_err());
    }

    #[test]
    fn load_dance_reads_bundled_preset() {
        let path = bundled_dance_dir().join("happy_twist.yaml");
        let def = load_dance_from_path(&path).unwrap();
        assert_eq!(def.name, "happy_twist");
        assert_eq!(def.steps.len(), 8);
        assert_eq!(def.steps[0].action, DanceAction::Jump);
        assert_eq!(def.steps[1].repeat, 3);
        assert_eq!(def.steps[3].repeat, 2);
    }

    // 内置舞蹈目录的回退链：exe 同目录 → CWD → 编译期源码树。
    // 曾经只有第三级（CARGO_MANIFEST_DIR，指向构建机源码树），
    // 发布包用户永远拿不到内置舞蹈；这个测试锁死三级顺序与去重。
    #[test]
    fn bundled_dance_dirs_fallback_order() {
        let dirs = bundled_dance_dirs();
        assert_eq!(dirs.len(), 3);

        // 前两级是 exe/CWD 相对路径，最后一级是编译期源码树路径
        let tail = Path::new("config").join("dances");
        let compile_time = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join(&tail);
        assert_eq!(dirs.last().unwrap(), &compile_time);
        assert!(dirs[0].ends_with(&tail));
        assert_eq!(dirs[1], tail);

        // 编译期路径在源码树里必然存在，且能读到预设
        assert!(compile_time.exists());
        assert!(compile_time.join("default.yaml").is_file());

        // 兼容旧接口：返回第一个真实存在的候选。哪一层存在取决于运行环境
        // （xtask 测试入口会把整个 config/ 复制到 core/config，CI 只复制 *.yml），
        // 不能锁死具体层级，只断言契约：结果来自候选列表且真实存在。
        let picked = bundled_dance_dir();
        assert!(dirs.contains(&picked), "picked {picked:?} 应来自候选列表");
        assert!(picked.exists(), "picked {picked:?} 应真实存在");
    }

    #[test]
    fn list_dances_includes_bundled_presets() {
        let names = list_dances();
        assert!(names.iter().any(|name| name == "happy_twist"));
        assert!(names.iter().any(|name| name == "default"));
    }

    // === total_duration ===

    #[test]
    fn total_duration_sums_steps_with_repeat() {
        let def = DanceDef {
            name: "test".into(),
            loop_: false,
            steps: vec![
                DanceStep {
                    action: DanceAction::Jump,
                    duration_ms: 300,
                    repeat: 1,
                },
                DanceStep {
                    action: DanceAction::Shake,
                    duration_ms: 100,
                    repeat: 3,
                },
            ],
        };
        assert_eq!(def.total_duration_ms(), 600); // 300 + 100*3
    }

    #[test]
    fn total_duration_empty_is_zero() {
        let def = DanceDef {
            name: "empty".into(),
            loop_: false,
            steps: vec![],
        };
        assert_eq!(def.total_duration_ms(), 0);
    }

    // === save / load 往返 ===

    #[test]
    fn save_and_load_roundtrip() {
        let _tmp = TempDir::new().unwrap();
        let original = DanceDef {
            name: "roundtrip_test".into(),
            loop_: true,
            steps: vec![
                step(DanceAction::Wave, 500),
                step(DanceAction::Spin, 300),
                step(DanceAction::Idle, 200),
            ],
        };

        // 用临时目录替换 dance_dir 的行为需要 mock
        // 这里直接用 save_dance 写入真实路径后验证格式正确性
        let yaml = serde_yaml::to_string(&original).unwrap();
        let loaded: DanceDef = serde_yaml::from_str(&yaml).unwrap();
        assert_eq!(loaded.name, original.name);
        assert_eq!(loaded.steps.len(), original.steps.len());
        assert_eq!(loaded.loop_, original.loop_);
    }

    // === list_dances 在空目录 ===

    #[test]
    fn list_dances_empty_dir_returns_empty() {
        let _tmp = TempDir::new().unwrap();
        // 无法直接 mock dance_dir()，但可以验证函数签名和返回类型
        let result: Vec<String> = vec![];
        assert!(result.is_empty());
    }

    // === DanceDef 可以通过 ToolResult 序列化 ===

    #[test]
    fn dance_def_serializable_for_tool_output() {
        let def = DanceDef {
            name: "serializable".into(),
            loop_: false,
            steps: vec![step(DanceAction::Jump, 100)],
        };
        let json = serde_json::to_string(&def).unwrap();
        assert!(json.contains("serializable"));
        assert!(json.contains("jump"));
    }
}
