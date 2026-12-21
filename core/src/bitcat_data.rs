//! `bitcat_data` 工具：让 AI 直接查询 BitCat 自己的本地记录。
//!
//! 只读 `~/.bitcat/logs/*.jsonl` 与权限设置，按天数筛选并做计数/求和聚合，
//! 这样“我用了多少 token”这类问题不必依赖默认关闭的 shell 工具去硬读文件。
//! 与 `agent.rs`（注册工具）和 `logging`（日志目录）交互。

use crate::lenient::optional_u32;
use crate::tools::ToolResult;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// 可查询的本地数据集。`settings` 返回当前权限设置，其余为 JSONL 事件记录。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Dataset {
    /// token 用量明细（按模型、类别统计消耗）
    TokenUsage,
    /// AI 工具调用事件（次数、成功、被拦截）
    ToolEvents,
    /// 积分与成就事件
    PointsEvents,
    /// 内存与 CPU 采样
    ResourceUsage,
    /// 当前权限设置
    Settings,
}

impl Dataset {
    fn file_name(self) -> Option<&'static str> {
        match self {
            Self::TokenUsage => Some("token_usage.jsonl"),
            Self::ToolEvents => Some("tool_events.jsonl"),
            Self::PointsEvents => Some("points_events.jsonl"),
            Self::ResourceUsage => Some("resource_usage.jsonl"),
            Self::Settings => None,
        }
    }
}

/// `bitcat_data` 工具参数。
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct BitcatDataArgs {
    /// 要查询的数据集
    pub dataset: Dataset,
    /// 最近多少天，默认 7；0 表示全部
    #[serde(default, deserialize_with = "optional_u32")]
    pub days: Option<u32>,
    /// 只保留满足条件的记录：`字段=值` 或 `字段!=值`，多个条件用逗号分隔，例如 `category=Vision,model!=test-model`；可省略
    pub filter: Option<String>,
    /// 分组字段：记录里的字段名，或 `date`（按天）；不填则返回最近的原始记录
    pub group_by: Option<String>,
    /// 每组要合计的数字字段，例如 token_usage 的 `total_tokens`
    pub sum: Option<String>,
    /// 返回的组数或记录数，默认 20
    #[serde(default, deserialize_with = "optional_u32")]
    pub limit: Option<u32>,
}

/// 执行查询；生产入口，读取真实日志目录和设置。
pub fn execute(args: &BitcatDataArgs) -> ToolResult {
    tracing::info!(dataset = ?args.dataset, "tool: bitcat_data");
    let settings = serde_json::to_string(&crate::app_settings::AppSettings::load().permissions)
        .unwrap_or_else(|_| "{}".into());
    match crate::logging::log_dir() {
        Ok(dir) => query(&dir, args, chrono::Local::now().date_naive(), &settings),
        Err(_) => unreadable(),
    }
}

/// 纯查询函数：`today` 决定时间范围起点，便于测试。
pub fn query(
    log_dir: &Path,
    args: &BitcatDataArgs,
    today: chrono::NaiveDate,
    settings_json: &str,
) -> ToolResult {
    if args.dataset == Dataset::Settings {
        return ToolResult::ok(format!("当前权限设置：{settings_json}"));
    }
    let name = args.dataset.file_name().unwrap_or_default();
    let path = log_dir.join(name);
    let content = match std::fs::read_to_string(&path) {
        Ok(c) => c,
        Err(_) if !path.exists() => {
            return ToolResult::ok(
                "暂无记录。 Tell the user, in their language, that there are no records yet; do not estimate numbers.",
            );
        }
        Err(_) => return unreadable(),
    };

    let days = args.days.unwrap_or(7);
    let since = days
        .checked_sub(1)
        .and_then(|d| today.checked_sub_signed(chrono::Duration::days(d as i64)));
    let mut rows: Vec<serde_json::Value> = content
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .filter(|r: &serde_json::Value| r.is_object())
        .filter(|r| since.is_none_or(|s| record_date(r).is_none_or(|d| d >= s)))
        .filter(|r| args.filter.as_deref().is_none_or(|f| matches_filter(r, f)))
        .collect();

    let limit = args.limit.unwrap_or(20).max(1) as usize;
    let scope = if days == 0 {
        "全部".to_string()
    } else {
        format!("近 {days} 天")
    };
    let Some(field) = args.group_by.as_deref() else {
        let total = rows.len();
        rows.reverse();
        rows.truncate(limit);
        let mut lines = vec![format!(
            "{name}：{scope}共 {total} 条记录，最近 {} 条（新的在前）：",
            rows.len()
        )];
        for row in &rows {
            lines.push(crate::tools::truncate_chars(&row.to_string(), 400));
        }
        return ToolResult::ok(lines.join("\n"));
    };

    let sum_field = args.sum.as_deref();
    let mut groups: BTreeMap<String, (u64, f64)> = BTreeMap::new();
    for row in &rows {
        let key = if field == "date" {
            record_date(row).map(|d| d.to_string())
        } else {
            row.get(field).map(value_label)
        }
        .unwrap_or_else(|| "(无)".into());
        let entry = groups.entry(key).or_insert((0, 0.0));
        entry.0 += 1;
        if let Some(n) = sum_field
            .and_then(|f| row.get(f))
            .and_then(serde_json::Value::as_f64)
        {
            entry.1 += n;
        }
    }
    let total = groups.len();
    let fields = rows.first().map(record_fields).unwrap_or_default();
    let mut sorted: Vec<_> = groups.into_iter().collect();
    sorted.sort_by(|a, b| b.1.0.cmp(&a.1.0).then_with(|| a.0.cmp(&b.0)));
    sorted.truncate(limit);
    let mut lines = vec![format!(
        "{name}：{scope}共 {} 条记录{}，按 {field} 分组（次数{}）：",
        rows.len(),
        args.filter
            .as_deref()
            .map(|f| format!("（筛选 {f}）"))
            .unwrap_or_else(|| "（未筛选）".into()),
        sum_field
            .map(|f| format!(" | {f} 合计"))
            .unwrap_or_default()
    )];
    for (k, (n, s)) in &sorted {
        lines.push(if sum_field.is_some() {
            format!("{k} | {n} | {}", *s as i64)
        } else {
            format!("{k} | {n}")
        });
    }
    if total > limit {
        lines.push(format!("（共 {total} 组，只显示次数最多的 {limit} 组）"));
    }
    lines.push(format!("（记录字段：{fields}）"));
    ToolResult::ok(lines.join("\n"))
}

fn unreadable() -> ToolResult {
    ToolResult::err(
        "本地记录读不出来。 Tell the user, in their language, that BitCat's local records cannot be read right now; do not estimate numbers.",
    )
}

// `字段=值` / `字段!=值` 精确匹配，逗号分隔的条件全部满足才保留；
// 写法不对或字段不存在时不保留任何记录，模型可从字段提示里改正。
fn matches_filter(row: &serde_json::Value, filter: &str) -> bool {
    filter.split(',').all(|condition| {
        let (field, value, negate) = match condition.split_once("!=") {
            Some((f, v)) => (f, v, true),
            None => match condition.split_once('=') {
                Some((f, v)) => (f, v, false),
                None => return false,
            },
        };
        row.get(field)
            .is_some_and(|v| (value_label(v) == value) != negate)
    })
}

/// 记录的字段名，供模型确认可用的分组和筛选字段。
fn record_fields(row: &serde_json::Value) -> String {
    row.as_object()
        .map(|o| o.keys().cloned().collect::<Vec<_>>().join(", "))
        .unwrap_or_default()
}

/// 记录的本地日期；时间字段缺失或无法识别时返回 None（不做时间筛选）。
fn record_date(row: &serde_json::Value) -> Option<chrono::NaiveDate> {
    let obj = row.as_object()?;
    for key in ["timestamp", "at", "time"] {
        if let Some(s) = obj.get(key).and_then(serde_json::Value::as_str) {
            return chrono::NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok();
        }
    }
    let ms = obj.get("at_ms").and_then(serde_json::Value::as_i64)?;
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|t| t.date_naive())
}

/// 分组键的显示文本：字符串原样，其他类型按 JSON 文本。
fn value_label(v: &serde_json::Value) -> String {
    v.as_str()
        .map(str::to_string)
        .unwrap_or_else(|| v.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn dir_with(rows: &[serde_json::Value]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let text: Vec<String> = rows.iter().map(|r| r.to_string()).collect();
        std::fs::write(dir.path().join("token_usage.jsonl"), text.join("\n")).unwrap();
        dir
    }

    fn args(group_by: Option<&str>, days: u32) -> BitcatDataArgs {
        BitcatDataArgs {
            dataset: Dataset::TokenUsage,
            days: Some(days),
            filter: None,
            group_by: group_by.map(str::to_string),
            sum: Some("total_tokens".into()),
            limit: Some(10),
        }
    }

    fn today() -> chrono::NaiveDate {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 21).unwrap()
    }

    #[test]
    fn groups_by_field_sums_numbers_and_honors_days() {
        let dir = dir_with(&[
            json!({"timestamp":"2026-12-19T10:00:00+08:00","model":"a","total_tokens":10}),
            json!({"timestamp":"2026-12-20T10:00:00+08:00","model":"b","total_tokens":5}),
            json!({"timestamp":"2026-12-21T10:00:00+08:00","model":"a","total_tokens":7}),
            json!({"timestamp":"2026-11-01T10:00:00+08:00","model":"old","total_tokens":1000}),
            json!("not json"),
        ]);
        let out = query(dir.path(), &args(Some("model"), 7), today(), "{}").output;
        assert!(
            out.starts_with("token_usage.jsonl：近 7 天共 3 条记录"),
            "{out}"
        );
        assert!(
            out.contains("a | 2 | 17") && out.contains("b | 1 | 5"),
            "{out}"
        );
        assert!(!out.contains("old"), "{out}");
        assert!(
            out.contains("（记录字段：model, timestamp, total_tokens）"),
            "{out}"
        );
    }

    #[test]
    fn filter_keeps_only_matching_rows() {
        let dir = dir_with(&[
            json!({"timestamp":"2026-12-21T10:00:00+08:00","model":"a","ok":true,"total_tokens":10}),
            json!({"timestamp":"2026-12-21T10:00:00+08:00","model":"b","ok":false,"total_tokens":5}),
        ]);
        let mut args = args(Some("model"), 0);
        args.filter = Some("ok=true".into());
        let out = query(dir.path(), &args, today(), "{}").output;
        assert!(
            out.contains("共 1 条记录") && out.contains("a | 1 | 10") && !out.contains("b |"),
            "{out}"
        );

        args.filter = Some("ok!=true".into());
        let out = query(dir.path(), &args, today(), "{}").output;
        assert!(
            out.contains("共 1 条记录") && out.contains("b | 1 | 5"),
            "{out}"
        );

        args.filter = Some("nope=1".into());
        let out = query(dir.path(), &args, today(), "{}").output;
        assert!(out.contains("共 0 条记录"), "{out}");
    }

    #[test]
    fn groups_by_date_and_lists_raw_rows() {
        let dir = dir_with(&[
            // 2026-01-01 00:00 UTC；日期按本机时区换算，但一定早于 12-21。
            json!({"at_ms": 1_767_225_600_000_i64, "model":"a","total_tokens":1}),
            json!({"timestamp":"2026-12-21T10:00:00+08:00","model":"b","total_tokens":2}),
        ]);
        let by_date = query(dir.path(), &args(Some("date"), 0), today(), "{}").output;
        assert_eq!(
            by_date.lines().skip(1).filter(|l| l.contains('|')).count(),
            2,
            "{by_date}"
        );

        let mut raw = args(None, 0);
        raw.limit = Some(1);
        let out = query(dir.path(), &raw, today(), "{}").output;
        assert!(
            out.starts_with("token_usage.jsonl：全部共 2 条记录，最近 1 条"),
            "{out}"
        );
        assert!(
            out.contains("\"model\":\"b\"") && !out.contains("\"model\":\"a\""),
            "{out}"
        );
    }

    #[test]
    fn missing_file_and_settings_are_not_errors() {
        let dir = tempfile::tempdir().unwrap();
        let out = query(dir.path(), &args(None, 7), today(), "{}");
        assert!(
            out.success && out.output.starts_with("暂无记录"),
            "{}",
            out.output
        );

        let settings = BitcatDataArgs {
            dataset: Dataset::Settings,
            days: None,
            filter: None,
            group_by: None,
            sum: None,
            limit: None,
        };
        let out = query(
            dir.path(),
            &settings,
            today(),
            "{\"allow_shell_tool\":true}",
        );
        assert!(out.output.contains("allow_shell_tool"), "{}", out.output);
    }
}
