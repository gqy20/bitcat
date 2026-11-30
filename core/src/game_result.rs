//! 统一的迷你游戏每局结果账本。
//!
//! 所有游戏都在同一路径追加 win / lose / cancel 记录，run_id 提供进程内幂等；
//! 这里不保存词汇、AI 输出、目标标题或任意前端 JSON，只保留可查询的数值结果。
//! app 层负责把当前游戏生命周期转成记录，设置页、成长和 Steam 映射复用本模块查询。

use crate::minigame::MinigameType;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

pub const GAME_RESULT_SCHEMA_VERSION: u32 = 1;
const RESULTS_FILE: &str = "results.jsonl";
static WRITE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

/// 一局的规范化终态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameResult {
    Win,
    Lose,
    Cancel,
}

/// 有限的结束原因，避免自由文本把隐私或调试内容带进账本。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameEndReason {
    TargetReached,
    Collision,
    Timeout,
    OpponentWon,
    AiUnavailable,
    AiMoveFailed,
    BoardFullDraw,
    UserCancel,
    WindowClosed,
    AppShutdown,
    Restarted,
    Other,
}

/// 允许进入统一账本的数值明细；kind 必须与所属 game_type 一致。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameResultDetails {
    pub kind: MinigameType,
    #[serde(default)]
    pub defeated: Option<u32>,
    #[serde(default)]
    pub stolen: Option<u32>,
    #[serde(default)]
    pub max_combo: Option<u32>,
    #[serde(default)]
    pub guarded_targets: Option<u32>,
    #[serde(default)]
    pub elapsed_ms: Option<u32>,
    #[serde(default)]
    pub flawless: Option<bool>,
    #[serde(default)]
    pub wave: Option<u32>,
    #[serde(default)]
    pub clutch_saves: Option<u32>,
    #[serde(default)]
    pub saved_value: Option<u32>,
    #[serde(default)]
    pub lost_value: Option<u32>,
}

/// 一条可持久化、可查询的每局结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameResultRecord {
    pub schema_version: u32,
    pub run_id: String,
    pub instance_id: String,
    pub attempt: u32,
    pub game_type: MinigameType,
    pub started_at_ms: u64,
    pub finished_at_ms: u64,
    pub duration_ms: u64,
    pub result: GameResult,
    pub reason: GameEndReason,
    pub score: u32,
    pub details: Option<GameResultDetails>,
}

impl GameResultRecord {
    /// 校验记录边界；非法 details 类型在写入前拒绝。
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != GAME_RESULT_SCHEMA_VERSION {
            return Err(format!(
                "unsupported game result schema_version: {}",
                self.schema_version
            ));
        }
        if self.run_id.trim().is_empty() || self.instance_id.trim().is_empty() {
            return Err("game result run_id and instance_id are required".into());
        }
        if self.attempt == 0 {
            return Err("game result attempt must be positive".into());
        }
        if self.finished_at_ms < self.started_at_ms {
            return Err("game result finished_at_ms precedes started_at_ms".into());
        }
        if self.duration_ms != self.finished_at_ms.saturating_sub(self.started_at_ms) {
            return Err("game result duration_ms does not match timestamps".into());
        }
        if self
            .details
            .as_ref()
            .is_some_and(|details| details.kind != self.game_type)
        {
            return Err("game result details.kind does not match game_type".into());
        }
        Ok(())
    }

    fn same_payload(&self, other: &Self) -> bool {
        self.instance_id == other.instance_id
            && self.attempt == other.attempt
            && self.game_type == other.game_type
            && self.started_at_ms == other.started_at_ms
            && self.result == other.result
            && self.reason == other.reason
            && self.score == other.score
            && self.details == other.details
    }
}

/// 结果查询条件；默认按完成时间倒序并限制 100 条。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GameResultQuery {
    #[serde(default)]
    pub game_type: Option<MinigameType>,
    #[serde(default)]
    pub result: Option<GameResult>,
    #[serde(default)]
    pub limit: Option<usize>,
}

/// 返回统一账本路径 `data_dir/games/results.jsonl`。
pub fn game_results_path(data_dir: &Path) -> PathBuf {
    data_dir.join("games").join(RESULTS_FILE)
}

/// 追加一条结果；同 run 同载荷返回 false，冲突载荷返回错误。
pub fn append_game_result(data_dir: &Path, record: &GameResultRecord) -> Result<bool, String> {
    record.validate()?;
    let _guard = WRITE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|e| format!("game result write lock poisoned: {e}"))?;
    let path = game_results_path(data_dir);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create game result dir failed: {e}"))?;
    }
    if path.exists() {
        for existing in read_records(&path)? {
            if existing.run_id == record.run_id {
                return if existing.same_payload(record) {
                    Ok(false)
                } else {
                    Err(format!(
                        "conflicting game result for run_id {}",
                        record.run_id
                    ))
                };
            }
        }
    }
    let line =
        serde_json::to_string(record).map_err(|e| format!("serialize game result failed: {e}"))?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("open game result ledger failed: {e}"))?;
    writeln!(file, "{line}").map_err(|e| format!("write game result ledger failed: {e}"))?;
    file.sync_all()
        .map_err(|e| format!("sync game result ledger failed: {e}"))?;
    Ok(true)
}

/// 读取完整账本；坏行明确报错，不静默当成空账本。
pub fn load_game_results(data_dir: &Path) -> Result<Vec<GameResultRecord>, String> {
    read_records(&game_results_path(data_dir))
}

/// 按 run_id 查询单条结果。
pub fn get_game_result(data_dir: &Path, run_id: &str) -> Result<Option<GameResultRecord>, String> {
    Ok(load_game_results(data_dir)?
        .into_iter()
        .find(|record| record.run_id == run_id))
}

/// 按游戏类型、终态和数量限制查询结果。
pub fn query_game_results(
    data_dir: &Path,
    query: &GameResultQuery,
) -> Result<Vec<GameResultRecord>, String> {
    let mut records = load_game_results(data_dir)?
        .into_iter()
        .filter(|record| {
            query
                .game_type
                .is_none_or(|game_type| record.game_type == game_type)
                && query.result.is_none_or(|result| record.result == result)
        })
        .collect::<Vec<_>>();
    records.sort_by(|left, right| {
        right
            .finished_at_ms
            .cmp(&left.finished_at_ms)
            .then_with(|| right.run_id.cmp(&left.run_id))
    });
    let limit = query.limit.unwrap_or(100).clamp(1, 500);
    records.truncate(limit);
    Ok(records)
}

fn read_records(path: &Path) -> Result<Vec<GameResultRecord>, String> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let file = fs::File::open(path).map_err(|e| format!("open game result ledger failed: {e}"))?;
    let reader = BufReader::new(file);
    let mut records = Vec::new();
    for (index, line) in reader.lines().enumerate() {
        let line =
            line.map_err(|e| format!("read game result ledger line {} failed: {e}", index + 1))?;
        if line.trim().is_empty() {
            continue;
        }
        let record: GameResultRecord = serde_json::from_str(&line)
            .map_err(|e| format!("parse game result ledger line {} failed: {e}", index + 1))?;
        record.validate()?;
        records.push(record);
    }
    records.sort_by(|left, right| {
        left.finished_at_ms
            .cmp(&right.finished_at_ms)
            .then_with(|| left.run_id.cmp(&right.run_id))
    });
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> GameResultRecord {
        GameResultRecord {
            schema_version: GAME_RESULT_SCHEMA_VERSION,
            run_id: "instance-1:1".into(),
            instance_id: "instance-1".into(),
            attempt: 1,
            game_type: MinigameType::Invasion,
            started_at_ms: 1_000,
            finished_at_ms: 2_000,
            duration_ms: 1_000,
            result: GameResult::Win,
            reason: GameEndReason::TargetReached,
            score: 120,
            details: Some(GameResultDetails {
                kind: MinigameType::Invasion,
                defeated: Some(12),
                stolen: Some(0),
                max_combo: Some(4),
                guarded_targets: Some(3),
                elapsed_ms: Some(1_000),
                flawless: Some(true),
                wave: Some(2),
                clutch_saves: Some(1),
                saved_value: Some(9),
                lost_value: Some(0),
            }),
        }
    }

    #[test]
    fn game_result_record_snapshot() {
        insta::assert_yaml_snapshot!("game_result_record", sample());
    }

    #[test]
    fn append_is_idempotent_and_rejects_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let record = sample();
        assert!(append_game_result(dir.path(), &record).unwrap());
        assert!(!append_game_result(dir.path(), &record).unwrap());

        let mut conflict = record.clone();
        conflict.score = 999;
        assert!(append_game_result(dir.path(), &conflict).is_err());
        assert_eq!(load_game_results(dir.path()).unwrap(), vec![record]);
    }

    #[test]
    fn query_filters_and_sorts_without_details_loss() {
        let dir = tempfile::tempdir().unwrap();
        let mut first = sample();
        first.run_id = "instance-1:1".into();
        first.finished_at_ms = 2_000;
        first.duration_ms = 1_000;
        let mut second = sample();
        second.run_id = "instance-1:2".into();
        second.attempt = 2;
        second.game_type = MinigameType::Snake;
        second.details = None;
        second.result = GameResult::Cancel;
        second.reason = GameEndReason::UserCancel;
        second.finished_at_ms = 3_000;
        second.duration_ms = 2_000;
        append_game_result(dir.path(), &first).unwrap();
        append_game_result(dir.path(), &second).unwrap();

        let all = query_game_results(dir.path(), &GameResultQuery::default()).unwrap();
        assert_eq!(all[0].run_id, second.run_id);
        assert_eq!(all[1].run_id, first.run_id);
        let wins = query_game_results(
            dir.path(),
            &GameResultQuery {
                game_type: Some(MinigameType::Invasion),
                result: Some(GameResult::Win),
                limit: Some(1),
            },
        )
        .unwrap();
        assert_eq!(wins, vec![first]);
    }

    #[test]
    fn malformed_line_is_reported_instead_of_treated_as_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = game_results_path(dir.path());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{not-json}\n").unwrap();
        assert!(load_game_results(dir.path()).is_err());
    }

    #[test]
    fn details_kind_must_match_game_type() {
        let mut record = sample();
        record.details.as_mut().unwrap().kind = MinigameType::Snake;
        assert!(record.validate().is_err());
    }
}
