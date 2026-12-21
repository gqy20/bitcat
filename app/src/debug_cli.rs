//! `--debug` 下的外部调试入口。
//!
//! 让命令行或其他智能体（如 DeepSeek Harness）不经过界面，直接列出工具、直调工具、跑一轮真实对话，
//! 便于定位工具参数、权限拦截和模型选工具的问题。结果以 JSON 行写到 stdout，运行日志走 stderr。
//! 与 `main.rs`（入口分流）、`bitcat_core::agent`（工具表、对话）交互。

use serde_json::{json, Value};

const USAGE: &str = "用法: bitcat --debug <tools | tool <名称> [参数JSON|-] | chat <消息|-]>";

/// 处理调试子命令并返回退出码；参数里没有子命令时返回 None，调用方继续启动界面。
/// 只在带 `--debug` 时生效。
pub fn run(debug: bool, args: &[String]) -> Option<i32> {
    let words: Vec<&str> = args
        .iter()
        .map(|a| a.as_str())
        .filter(|a| !a.starts_with("--"))
        .collect();
    let command = *words.first()?;
    if !debug {
        eprintln!("子命令 {command} 需要同时带 --debug 才能用");
        return Some(2);
    }
    let rest = &words[1..];
    Some(match command {
        "tools" => {
            for def in bitcat_core::agent::builtin_tool_definitions() {
                println!("{def}");
            }
            0
        }
        "tool" => match rest.first() {
            Some(name) => tauri::async_runtime::block_on(call_tool(name, rest.get(1).copied())),
            None => usage(),
        },
        "chat" => match rest.first() {
            Some(prompt) => tauri::async_runtime::block_on(chat(prompt)),
            None => usage(),
        },
        other => {
            eprintln!("未知子命令 {other}\n{USAGE}");
            2
        }
    })
}

fn usage() -> i32 {
    eprintln!("{USAGE}");
    2
}

/// 读取参数 JSON；`-` 或缺省分别表示从 stdin 读、空对象。
fn read_json(spec: Option<&str>) -> Result<Value, String> {
    match spec {
        None => Ok(json!({})),
        Some("-") => std::io::read_to_string(std::io::stdin())
            .map_err(|e| format!("读 stdin 失败：{e}"))
            .and_then(|text| serde_json::from_str(&text).map_err(|e| format!("JSON 不合法：{e}"))),
        Some(text) => serde_json::from_str(text).map_err(|e| format!("JSON 不合法：{e}")),
    }
}

async fn call_tool(name: &str, spec: Option<&str>) -> i32 {
    let args = match read_json(spec) {
        Ok(args) => args,
        Err(error) => return fail(json!({"error": error})),
    };
    load_exe_env();
    match bitcat_core::agent::call_builtin_tool(name, args).await {
        Some(result) if result["success"] == true => {
            println!("{result}");
            0
        }
        Some(result) => fail(result),
        None => fail(json!({"error": format!("未知工具 {name}，用 tools 子命令查看列表")})),
    }
}

/// 跑一轮真实对话。每个流事件以 JSON 行写到 stderr，最终回答写到 stdout。
async fn chat(spec: &str) -> i32 {
    let message = if spec == "-" {
        match std::io::read_to_string(std::io::stdin()) {
            Ok(text) => text,
            Err(error) => return fail(json!({"error": format!("读 stdin 失败：{error}")})),
        }
    } else {
        spec.to_string()
    };
    load_exe_env();
    let agent = match bitcat_core::ai_config::AiConfig::load()
        .and_then(bitcat_core::agent::PetAgent::from_config)
    {
        Ok(agent) => agent,
        Err(error) => return fail(json!({"error": error})),
    };
    let result = agent
        .chat_stream_with_answer(&message, |event| {
            if let Ok(line) = serde_json::to_string(&event) {
                eprintln!("{line}");
            }
        })
        .await;
    match result {
        Ok(answer) => {
            println!("{}", json!({"ok": true, "answer": answer.text}));
            0
        }
        Err(error) => fail(json!({"error": error.to_string()})),
    }
}

/// 与界面启动一致：只加载 exe 同目录的 .env。
fn load_exe_env() {
    if let Some(path) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(".env")))
    {
        if path.exists() {
            let _ = dotenvy::from_path_override(&path);
        }
    }
}

fn fail(mut value: Value) -> i32 {
    value["ok"] = json!(false);
    println!("{value}");
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn subcommands_need_debug_and_plain_startup_is_untouched() {
        assert_eq!(run(true, &args(&["tool", "get_time"])), Some(0));
        assert_eq!(run(false, &args(&["tools"])), Some(2));
        assert_eq!(run(true, &args(&["tool"]),), Some(2));
        assert_eq!(run(true, &args(&["tool", "nope_xyz"])), Some(1));
        assert_eq!(run(true, &args(&[])), None);
        assert_eq!(run(true, &args(&["--debug"]),), None);
    }
}
