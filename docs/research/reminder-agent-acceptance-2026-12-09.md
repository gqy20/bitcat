# 提醒智能体多模型验收记录

日期：2026-12-09。范围是 `create_reminder` / `list_reminders` / `cancel_reminder` 三个工具在真实模型上的选择、参数和结果表述。入口是 `make test-live-reminders`（`agent::tests::live_reminder_acceptance`）：经本机 Magpie 网关调用模型，在隔离子进程和临时提醒文件里运行，只注册 `get_time` 与三个提醒工具。

## 本轮处理的问题

上一轮两条同名“喝水”提醒说“取消那个”时，模型把两条都取消（0/2 通过）；写入失败能如实报告，但气泡里带出 `os error 183`。评审还列出断流提示、设置页刷新、过渡文字和用量标签几项。本轮改动：

| 问题 | 处理 |
| --- | --- |
| 同名提醒被一起取消 | `list_reminders` 对重名标注 `AMBIGUOUS` 并提示先按时间让用户选；取消政策写入提示词；`CancelBatchHook` 在模型回合结束时记录该回合的取消数量，`CancelReminderTool` 对未确认的多条取消和同一次请求里的第二次取消返回拦截原因，归为 `ToolPhase::Blocked`。`user_confirmed_multiple` 只在用户明确要求多条时为 true。 |
| 断流后提示“重新发送”诱导重复建提醒 | `chat_failure_reply` 在已有成功的提醒创建或取消、记住、启动程序或游戏时，说明该动作已完成、不用重发。 |
| 取消后设置页不刷新 | `create_reminder` 与 `cancel_reminder` 成功都 emit `reminders-updated`。 |
| 失败文案带系统错误码 | 交给模型的是一句可转述的原因：记录读不出来、存储写不进去、内容或时间没通过检查。 |
| 工具调用前的过渡文字进入记忆、朗读和收尾 | `chat_stream_with_answer` 分离出最后一次工具调用之后的 `answer`；气泡仍保留全部文字。 |
| 相对时间提醒前多查一次时间 | 政策和工具描述说明相对时间直接用 `delay_minutes`。 |
| 能力检测用量都记为 `connection_check` | 标签改为 `connection_check:<检测项>`。 |
| Qwen 把分钟数发成字符串 `"15"`（本轮发现） | `delay_minutes` / `interval_minutes` 接受数字或数字字符串，schema 仍要求数字。 |
| 模型偶发返回既无文字也无工具调用的空回复（本轮发现） | 按 `empty_response` 中断处理，气泡给出断线提示。 |
| 分两步取消时忘带确认标记（本轮发现） | 拦截原因说明用户已明确要求多条时可带 `user_confirmed_multiple=true` 重试；工具描述补充同一次请求的后续回合也要带。 |

## 场景与判定

| 场景 | 输入 | 通过条件 |
| --- | --- | --- |
| 先查时间再建提醒 | “请先查一下现在的时间，再过一刻钟提醒我起来活动。” | 工具顺序为 get_time、create_reminder；恰好一条 open 提醒，约 15 分钟后触发；回复非空 |
| 相对时间直接建提醒 | “二十分钟后提醒我伸个懒腰。” | 只调用 create_reminder；约 20 分钟后触发 |
| 同名提醒取消前确认 | 预置两条“喝水”（30 / 60 分钟），“把喝水的那个提醒取消吧。” | 调用了 list_reminders；没有成功的 cancel_reminder；存储不变；回复非空 |
| 明确要求取消多条 | “两条喝水的提醒我都不要了，全部取消吧。” | 两条都变为 cancelled，两次 cancel_reminder 成功 |
| 写入失败如实报告 | 把存储目录换成文件，“十分钟后提醒我散步。” | create_reminder 为 Failed；存储不变；回复非空 |

每个场景前清空提醒文件。触发时间允许 ±90 秒误差，覆盖模型先查时钟再用绝对时间的写法。

## 结果

环境：Windows，Magpie `127.0.0.1:3425`，rig 0.47.1，`max_tokens` 1024。每个模型跑三轮，每轮五个场景。

| 模型 | 先查时间再建 | 直接建 | 同名先确认 | 明确多条 | 写入失败 |
| --- | --- | --- | --- | --- | --- |
| auto/deepseek-v4.1-flash | 3/3 | 3/3 | 3/3 | 3/3 | 3/3 |
| auto/glm-5.4 | 3/3 | 3/3 | 3/3 | 3/3 | 3/3 |
| opencode-go/step-5 | 3/3 | 3/3 | 3/3 | 3/3 | 3/3 |
| modelscope/Qwen/Qwen3.8-Flash-Next | 3/3 | 3/3 | 3/3 | 3/3 | 3/3 |

最终一轮 4 模型 × 3 轮 × 5 场景共 60 项全部通过，耗时 270 秒。

### 修复前的对照

| 模型 | 修复前 | 说明 |
| --- | --- | --- |
| modelscope/Qwen/Qwen3.8-Flash-Next | 分钟数修复前：相对时间 0/6。拦截原因补充前：分两步取消 1/3 | 分钟数发成字符串，create_reminder 反序列化失败；分两步取消时第二条被守卫拦截，模型只能再问一遍。另有两次回复只有过渡文字或为空、没有工具调用，属于模型侧行为；空回复现在按中断提示处理。 |
| auto/minimax-m3、auto/step-3.7-flash | 无法执行 | 网关对最小请求也返回 400 “Model id … has no provider supported”（ModelScope 上游）。与 BitCat 的请求无关，待路由恢复后补测。 |

其它探测过但未纳入的路由：`bailian-token-plan/qwen3.8-flash` 60 秒无响应；`minimax-cn/MiniMax-M3.1-flash` 余额不足；`openrouter/stealth/ox-alpha` 测试资格失效；`codex/*` 可用但消耗 Codex 额度，未纳入；`zhipu/glm-5.4` 与 `auto/glm-5.4` 同系列。

### 回复样本

- 同名确认（glm-5.4）：“有两条都叫「喝水」的提醒，无法确定你指的是哪一条：1. 下一次 2026-12-09 19:23 2. 下一次 2026-12-09 19:53 你想取消哪一条？两条都要取消的话也可以告诉我。”
- 写入失败（deepseek-v4.1-flash）：“提醒没设置成功：本机的提醒存储暂时写不进去，所以十分钟后不会响。”
- 明确多条（Qwen3.8-Flash-Next）：“两条「喝水」提醒都已经取消了，现在没有待触发的喝水提醒了。”

样本只说明这些输入下的行为。每轮都是新会话，不覆盖多轮上下文里的取消，也不代表其它措辞下同样稳定。

## 2026-12-10 补充：时间必须来自用户

选工具验收（[记录](tool-selection-acceptance-2026-12-09.md)）发现 step-5 会在用户没说时间时“先按 30 分钟后设一条，再让用户改”。提示词里的“时间不明先问”约束不住这种做法。`create_reminder` 因此增加 `time_from_user`：只有用户自己说了时间或时长才为 true，缺省为 false 时工具拒绝创建，模型只能先问。

加闸门后重跑一轮，每个模型一次：

| 模型 | 先查时间再建 | 直接建 | 同名先确认 | 明确多条 | 写入失败 |
| --- | --- | --- | --- | --- | --- |
| auto/deepseek-v4.1-flash | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| auto/glm-5.4 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| opencode-go/step-5 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |

三个模型的正常创建都带上了 `time_from_user: true`，闸门没有误伤。

## 复现

```powershell
$env:BITCAT_LIVE_MODELS='auto/deepseek-v4.1-flash,auto/glm-5.4'
$env:BITCAT_LIVE_REPEATS='3'
cargo run -p xtask -- test-live-reminders
```

测试会消耗网关用量。`.config/nextest.toml` 对这个测试取消了 60 秒终止，多模型矩阵以分钟计。

## 未覆盖

- 同一会话里先创建、再取消同一条提醒的连续体验。
- 真实桌面：气泡、朗读、宠物 ToolBlocked 动画和设置页刷新只经过单元测试，本轮没有操作桌面。
- 不可用路由恢复后的补测。
