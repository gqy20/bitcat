# AGENTS.md

本文件为 OpenAI Codex (codex.openai.com) 提供项目指导。编码规范、测试规范、架构说明与 CLAUDE.md 保持同步。

## 构建与测试命令（通过 Makefile）

```bash
make build          # cargo build + 复制 yml 配置到 target
make release        # cargo build --release（opt-level=z, LTO, strip）

# ───── 测试（nextest 必装：cargo install cargo-nextest --locked）─────
make test-fast      # 最快反馈：core + 跳过 proptest（PROPTEST_CASES=32）
make test-core      # 只跑 core crate（跳过 SDL2/Tauri 编译，~20s）
make test-app       # 只跑 app crate
make test           # 完整 workspace（core + app，app 首次编译较慢）
make nextest        # 同 make test
make test-live-reminders  # 真实模型提醒验收（本机网关，产生用量；BITCAT_LIVE_MODELS / BITCAT_LIVE_REPEATS）
make test-live-tools      # 真实模型选工具验收（替身执行，不碰桌面；同样的环境变量）

# 前端测试（Vitest + jsdom）
cd app/frontend && pnpm vitest run     # 运行全部前端测试
cd app/frontend && pnpm vitest         # 监听模式

# Arena 3D 角色资源（Blender 固定安装在 D:/tools）
& "D:\tools\Blender\Blender_5.1\blender.exe" --background --python app/frontend/scripts/generate_arena_glb.py -- --out-dir app/frontend/assets/arena --variant all
& "D:\tools\Blender\Blender_5.1\blender.exe" --background --python app/frontend/scripts/generate_arena_glb.py -- --out-dir app/frontend/assets/arena --variant player
& "D:\tools\Blender\Blender_5.1\blender.exe" --background --python app/frontend/scripts/generate_arena_glb.py -- --out-dir app/frontend/assets/arena --variant enemy

# 运行单个测试 / 模块
cargo nextest run -p bitcat-core -E 'test(~pet::)'        # 按名字过滤
cargo nextest run -p bitcat-core -E 'test(/test_walk_/)'  # 按正则过滤
cargo test -p bitcat-app --features ipc-tests             # Tauri IPC 集成测试（需 WebView2）

# Insta 快照工作流
cargo insta test       # 运行测试，生成 .snap.new（未审查的快照）
cargo insta review     # 交互式审查，逐个接受/拒绝快照变更
cargo insta accept     # 一键接受所有新快照
```

**Windows/PowerShell 兼容性**：`make test` / `make test-core` / `make test-fast` / `make test-app` 不再直接使用 `mkdir -p`、`cp`、`PROPTEST_CASES=32 cargo ...` 这类 POSIX shell 写法；Makefile 会委托 `xtask` 执行跨平台的配置复制与测试命令。因此在 Windows PowerShell、cmd、Git Bash 下都应优先继续使用 `make`。如果需要绕过 Makefile，可直接运行等价命令：

```powershell
cargo run -p xtask -- test-core
cargo run -p xtask -- test-fast
cargo run -p xtask -- test-app
cargo run -p xtask -- test
```

普通 `make test*` 由 xtask 注入临时配置，日志、记忆和提醒随测试目录清理。测试不得启动桌面程序。真实模型验收使用单独的隔离入口。

**nextest 配置**：见 [.config/nextest.toml](.config/nextest.toml)。`default` profile 用于本地（安静输出 + slow-timeout 保护），`ci` profile 用于 GitHub Actions（JUnit 输出 + fail-fast）。`PROPTEST_CASES` 环境变量可覆盖 proptest 用例数（默认 256，CI 用 64）。

**Git hooks（cargo-husky）**：首次 `cargo test` 或 `make install-hooks` 会自动把 [.cargo-husky/hooks/](.cargo-husky/hooks/) 里的脚本写入 `.git/hooks/`：
- **pre-commit**：`cargo fmt --all -- --check`（仅当暂存区有 `.rs` 变更时跑，秒级）
- **pre-push**：fmt + `cargo clippy --workspace -- -D warnings` + `make test-fast`（约 30s-1min）

跳过单次：`git commit --no-verify` / `git push --no-verify`。完全禁用安装：`CARGO_HUSKY_DONT_INSTALL_HOOKS=true cargo test`。

**提交信息规范**：使用约定式提交，格式为 `<type>(<scope>): <summary>`；scope 可省略，但 type 必须清晰。优先沿用历史风格，例如 `feat(action-bus): ...`、`test(ai_config): ...`、`docs(changelog): ...`、`fix(clippy): ...`、`refactor(action-bus): ...`。常用 type：`feat`（功能）、`fix`（修复）、`test`（测试）、`docs`（文档）、`refactor`（重构）、`chore`（工程杂项）、`ci`（CI/发布流程）。summary 用简短祈使句或中文短句描述实际变化，避免无前缀的泛泛提交信息。

**Windows SDL2 构建必须设置环境变量**（VS2026 + 新 CMake 兼容）：
```powershell
$env:CMAKE_POLICY_VERSION_MINIMUM="3.5"; make build
```

### 当前推荐开发习惯

`Makefile` 会导出 `CMAKE_POLICY_VERSION_MINIMUM=3.5`，所以日常优先走 `make`，不要直接手写零散的 `cargo build` + 复制配置 + 压缩命令。

- 快速改 core 逻辑：`make test-core` 或 `make test-fast`
- 改 app/Tauri/SDL2 相关逻辑：`make build`，提交前再跑 `make test-app` 或 `make test`
- 本地运行：`make run`；需要完整静态 SDL2 构建前，可先跑 `make build`
- 便携包：`make dist`，会先 `make release`，再通过 `xtask` 生成 `bitcat-<version>-windows-x64-portable.zip`
- UPX 便携包：`make dist-upx`，只建议用于 portable zip；安装包保持 Tauri bundle 原样
- CI 发布：`.github/workflows/release.yml` 也调用同一个 `xtask package-portable`，本地和 CI 的 portable 清单保持一致

portable zip 标准内容：`bitcat.exe` + `config/*.yml`。SDL2 通过 `sdl2 = { features = ["bundled", "static-link"] }` 静态链接进 exe，不再随包复制 `SDL2.dll`。如需直接使用 Cargo 命令绕过 Makefile，Windows 下仍需手动设置：

```powershell
$env:CMAKE_POLICY_VERSION_MINIMUM="3.5"
cargo check -p bitcat-app
```

### 打包工具约定

仓库使用 `xtask` 承载项目级维护命令，避免把发布逻辑散落在 shell/PowerShell 里。

```bash
cargo run -p xtask -- copy-config --out-dir target/debug
cargo run -p xtask -- test-core
cargo run -p xtask -- test-fast
cargo run -p xtask -- package-portable --version v0.1.0 --release-dir target/release --out-dir .
cargo run -p xtask -- audit-usage --days 14   # F2 功能使用审计：读 ~/.bitcat/logs/ 埋点出报告
cargo run -p xtask -- logs analyze <zip>   # 分析其他设备导出的诊断包（导出入口：托盘「更多 → 导出诊断」）
```

`make build` / `make release` 的配置复制、`make test*` 的测试入口、`make clean` 的 dist 清理、`make dist` / `make dist-upx` 和 GitHub Release workflow 都必须调用这条 Rust 工具链路径；不要新增第二套 shell/PowerShell 复制或 zip 逻辑。

### 快速定位与检索约定

本仓库在 Windows 下偶尔会出现 shell 启动、递归枚举或大范围搜索卡住；排查时优先“窄路径、明确文件、短超时、必要时非 login shell”。如果 `git status --short`、`Get-ChildItem`、`Get-Content` 这类简单命令超过 8-10 秒，下一步不要原样重试或扩大范围，改用非 login shell、明确文件路径和更小输出。

常用入口先看这些文件，减少重复搜索：

| 场景 | 优先入口 |
|------|----------|
| 设置页 / 覆盖层配置 | `app/frontend/settings.html`、`app/frontend/js/settings.js`、`app/frontend/css/settings.css`、`app/src/settings.rs`、`core/src/app_settings.rs` |
| 摄像头 / 截图观察 | `app/src/camera.rs`、`app/src/screenshot.rs`、`core/src/camera_observation.rs`、`core/src/screenshot.rs`、`core/src/vision.rs` |
| Agent Watch / 通知 | `app/src/agent_monitor.rs`、`app/src/dsh_watch.rs`、`app/src/agent_watch_window.rs`、`app/src/notification_window.rs`、`core/src/agent_session.rs`、`core/src/agent_nudge.rs` |
| 小游戏 / AI 启动游戏 | `app/frontend/game.html`、`app/frontend/js/game_engine.js`、`app/frontend/js/games/`、`app/src/game.rs`、`core/src/minigame.rs`、`core/src/game_request.rs` |
| Steam / 发布 / 打包 | `docs/roadmap.md`、`app/src/steam.rs`、`app/tauri.conf.json`、`Makefile`、`xtask/src` |
| 记忆 / 提醒 / 工具权限 | `core/src/memory.rs`、`core/src/reminder.rs`、`core/src/tools.rs`、`core/src/permission_hook.rs`、`app/src/reminder_scheduler.rs` |
| 产品 / 设置页 / 用户文案 | `docs/product/design-spec.md`（验收标准）、`docs/roadmap.md`（产品视角节）、`app/frontend/settings.html`、`app/src/settings.rs` |

推荐搜索模板：

```powershell
rg -n "pattern" app/src core/src app/frontend/js app/frontend/css app/frontend/*.html config docs `
  -g "*.rs" -g "*.js" -g "*.css" -g "*.html" -g "*.yml" -g "*.md" `
  --glob "!app/frontend/js/vendor/**" `
  --glob "!app/frontend/assets/**" `
  --glob "!app/gen/**" `
  --glob "!app/frontend/pnpm-lock.yaml"
```

大范围调研先用 `rg -l "pattern" ...` 找文件名，再读具体文件；不要直接把 `app/gen/schemas`、`vendor/three`、`pnpm-lock.yaml` 或大型资源目录扫进全文输出。读取中文 Markdown、Rust 注释或历史记录时，PowerShell 统一加 `-Encoding utf8`，例如 `Get-Content docs\roadmap.md -Encoding utf8 -TotalCount 220`、`Select-String -Path AGENTS.md -Encoding utf8 -Pattern "搜索"`。

静态前端调试优先在 `app/frontend` 起本地服务，不必先启动完整 Tauri：

```powershell
$port=4178
Start-Process -FilePath python -ArgumentList @('-m','http.server',"$port",'--bind','127.0.0.1') -WorkingDirectory 'D:\C\Desktop\ai\8bit\app\frontend' -WindowStyle Hidden
Invoke-WebRequest -Uri "http://127.0.0.1:$port/settings.html" -UseBasicParsing -TimeoutSec 5
```

随后再用 in-app browser 打开对应页面，并核对 `location.href`、`document.title` 和关键 DOM 数量后再截图或下结论。

## 架构

Rust workspace（`core` + `app` + `xtask`），Tauri 2.0 多窗口桌面应用。无前端打包器，pnpm 仅管理测试/工具依赖；前端是纯静态 HTML/JS/CSS。

### Workspace 结构

| Crate | 职责 | 关键依赖 |
|-------|------|----------|
| **core**（`bitcat-core`） | 纯逻辑，零 UI 依赖，可独立单测 | rig-core(AI), serde_yaml, windows-sys |
| **app**（`bitcat-app`） | Tauri 2.0 壳：窗口管理、手柄循环、IPC、托盘 | tauri 2, sdl2(bundled + static-link), tokio |
| **xtask** | 仓库维护工具：portable zip 打包等项目级命令 | zip |

### 核心数据流

```
SDL2 手柄输入 → gamepad_loop() [80ms tick, lib.rs]
  ├── bridge::handle_button_press() → PetCommand
  │     └── ActionBus → 对话 FIFO → chat_loop → agent.chat_stream() → bubble 窗口
  ├── voice 按住/释放 → voice.rs（generation 防残留）→ 同一对话 FIFO
  ├── bubble 文字输入 → ActionBus → 同一对话 FIFO
  ├── panel 导航 → panel.rs（方向键/A/B 独占）
  └── config/actions.yml 热键/启动 → hotkey.rs SendInput

截图观察线程 → screenshot_loop() [screenshot.rs, 独立线程]
  ├── BitBlt 截屏 → 熄屏/黑屏检测 → dHash 去重 → 缩放 → JPEG 编码
  ├── vision.rs → Vision API 分析 → 描述文本 → bubble 显示
  └── 存储 ~/.bitcat/screenshots/YYYY-MM-DD/（7 天自动清理）

摄像头观察 → camera.html getUserMedia（默认关闭）
  ├── 隐藏 WebView 低频采样 JPEG data URL
  ├── camera.rs 节流、业务避让、Vision API 分析
  └── 存储 ~/.bitcat/camera/YYYY-MM-DD/（默认只存分析 JSON）
```

### 多窗口模型（主要 WebView2 窗口）

- **pet** — 128×128 透明窗口，Canvas 像素精灵动画
- **bubble** — 动态高度透明窗口，AI 流式文本渲染。前端可拖拽调整，Rust follower 会跟随宠物定位
- **panel** — 默认 360×290 紧凑玻璃面板，主视图 1 个主推游戏 + 1 个游戏库入口，方向键导航，布局来自 `config/panel_action.yml`
- **voice** — 280×40 录音条，textarea 接收 IME 注入（预创建在屏幕外）
- **settings** — 1040×720 设置窗口，覆盖层配置、记忆/提醒审查、用量统计和 Agent Watch 管理
- **game** — 透明置顶小游戏窗口，支持 Snake / Memory / Catch / Battle / Gomoku / Arena / Beads / Invasion
- **agent-watch** — 只读任务看管浮窗，展示 Claude Code / Codex / ZCode / pi / opencode / DeepSeek Harness 会话
- **notification** — Agent Watch 与提醒共用的顶部通知窗口
- **camera** — 屏幕外隐藏摄像头采样窗口，使用浏览器 `getUserMedia`
- **pet-inbox / glow** — 宠物 Inbox 与贴边吸附竖条辅助窗口

### Agent Watch 事件接收

连接脚本与 DSH 统一通过 `agent_monitor::receive_event` 更新会话、持久化并判断是否提醒。DSH 只接受本机来源。启用看管后每 2 秒检查 `$DSH_HOME/sessions`（默认 `~/.dsh/sessions`）下的 `session.v4.jsonl.zstd`，按完整帧增量处理。启动时只静默恢复 5 分钟内仍活跃且文件不超过 16 MiB 的会话。按 parentSession 归组子任务，保留会话标题、子任务标签和文件名，不保存命令正文及文件内容。中止和子任务完成静默，授权和错误沿用现有提醒策略。可用 `cargo test -p bitcat-app --lib replay_local_dsh -- --ignored --nocapture` 只读回放本机历史，结果只输出汇总，不触发通知。

### Voice 输入防残留机制

`SharedVoice` 使用 `VoiceEntry { text, generation }` 结构。每次 `open_voice_capture()` 递增 generation 并清空；`cmd_voice_update_text()` 写入时附带当前 gen；`take_voice_text()` 只接受 `entry.generation == current_gen` 的文本，旧会话残留会被 warn 日志拒绝。

### IPC 通信模式

- Rust→JS：`app.emit("event-name", payload)` — JS 用 `window.__TAURI__.event.listen()` 接收
- JS→Rust：`window.__TAURI__.core.invoke("cmd_xxx", args)` — Rust 用 `#[tauri::command]` 注册
- 共享状态：`tauri::State<'_, SharedXxx>` + `Mutex<T>` 在命令间传递

### 对话气泡协议

文字、语音和手柄请求统一经 ActionBus 入 FIFO，由单一 `chat_loop` 顺序执行。接收时分配 `request_id`；`bubble-queued` / `bubble-start` 携带请求编号、`user_text` 和 `source`，工具、结束及 `cmd_get_bubble_snapshot` 同样绑定编号，结束保留不可变最终正文。前端只在实际开始时切换当前问题，旧事件和旧轮询不得覆盖新一轮。`cmd_consume_bubble_text` 仅消费普通通知；通知与对话快照分离，不进入问答历史。主动会话保留输入与草稿，收起只结束交互。停止使用包含端点的请求截止编号，取消当时已接收的排队及在途回复，保留之后的新请求；已经开始的外部动作可能继续完成。完整约定见 [对话执行架构](docs/architecture/chat-runtime.md)，Windows 原生验证状态见 [验收记录](docs/research/chat-native-validation-2026-10-03.md)。

### 宠物语义事件

宠物窗口只接收 tagged `PetEvent` 协议，不再接收裸视觉状态。上游只表达“发生了什么”，前端 `PetStateMachine` 再映射到具体动画。

- `Notify`：短生命周期通知，包含 `AiThinking` / `AiWriting` / `ToolPreparing` / `ToolRunning` / `ToolBlocked` / `ToolFailed` / `Listening` / `ScreenshotObserving`。
- `React`：对话结束后的最终情绪，由 `AgentReaction` 生成，并由 `MoodPolicy` 补 TTL、做优先级覆盖和节流。
- `SetMode`：长生命周期模式，如 `Sleep` / `GamePlay`。
- `WalkTo` / `ShowBubble` / `PlayDance` / `Exit`：明确动作命令。

app 层通过 `SharedPetEventBus` 统一发送 `pet-event`，集中处理去重、节流、日志和 `MoodPolicy`。设置页“用量统计”里的“宠物事件”区域可查看最近 50 条事件决策：`sent` / `deduplicated` / `throttled` / `emit_failed`。

### AI Agent

AI 连接字段优先级：`~/.bitcat/app_settings.json` 覆盖层 > exe 同目录 `.env` > `~/.claude/settings.json` > 进程环境变量 > 默认值，各字段独立回退。通过设置切换服务后，手动密钥仅在其原地址使用；选择本机 Magpie 或 Claude Code 中转时，由所选服务提供凭据。设置按地址保留手动连接，按来源保留 Magpie 和 Claude Code 连接。模型与路由组支持搜索和手填，Claude Code 可显式跟随当前地址与模型。能力检测按需发送文字、流式、工具格式或合成图片请求。GLM 型号继承的尾部 `[1m]` 只在请求时移除，不改写来源文件或其他模型名。当前通过 rig `AgentBuilder` 注册 19 个内置 Tool：`launch_program` / `shell` / `read_file` / `get_time` / `bitcat_data`（只读查询 BitCat 自身的用量、工具事件和权限记录，不受权限开关限制） / `recent_screenshots` / `search_memory` / `remember` / `create_reminder` / `list_reminders` / `cancel_reminder` / `send_hotkey` / `read_clipboard` / `agent_watch` / `list_windows` / `force_foreground` / `perform_dance` / `play_dance` / `start_game`。官方服务未配置型号时使用 `claude-sonnet-5-5`，聊天单次输出默认 8192，已有显式模型和兼容服务按原配置解析。已知官方型号的出参按 Rig 模型上限限制。新对话读取最新连接配置。

主对话使用 `prompt(...).max_turns(MAX_AGENT_TURNS).stream()`。`PetAgent::chat_stream()` 将 rig 的 `MultiTurnStreamItem` 拆成三类 app 可消费事件：`Text` 流式写入 bubble；`Tool` 携带 `ToolRuntimeEvent` 表达 planned / blocked / finished / failed；`Status` 从文本 delta 和 tool-call item 派生 `AiWriting` / `ToolPreparing`。`PermissionHook` 同时检查八类工具的用户授权与危险 shell 命令，在 rig `AgentHook::on_dispatch` 中通过 `DispatchAction::skip` 把拦截原因返回给模型。`CancelBatchHook` 在每次 run 开始时重置取消守卫，在每个模型回合结束时记录该回合的 `cancel_reminder` 数量；`CancelReminderTool` 对未确认的多条取消、以及同一次请求里的第二次取消返回拦截原因，并归为 `ToolPhase::Blocked`，让模型先向用户确认。`launch_program` 默认直接启动，`terminal=true` 只用于需要在终端窗口里运行的命令行程序。

`chat_stream_with_answer` 把最后一次工具调用之后的正文作为 `answer`；气泡保留全部流式文字，短期记忆、朗读和情绪收尾只用 `answer`，工具调用前的过渡文字（如“我先查一下”）不进入这些后续环节。正文完成先同步保存短期上下文，再交给 `chat_reaction` 的单一有界后台 worker 用 rig `Extractor<AgentReaction>` 提取最终 `PetMood`、可选 speech 和 `memory_candidates`，不等待提取就可执行下一句。提取超时 8 秒，失败 fallback 到 `Idle`；新请求已接收、请求被停止或距正文完成超过 10 秒时不再发布旧反应。自动画像聚合也由该 worker 空闲时运行，`aggregation_interval_min` 单位为分钟，0 关闭；失败按同一间隔冷却重试。

流式正文先经过 `core/src/reasoning_text.rs`：网关留在文本里的推理标签（`<think>…</think>`、`</think_xxxx>`）不进入气泡、朗读和记忆，被分块切断的标签等下一块再判断；没闭合的推理按正文保留，避免整条回复丢失。

对话以错误结束时的用户提示由 `chat_failure_reply` 生成。本次已有成功的副作用工具（提醒创建或取消、记住、启动程序或游戏）时，提示会说明该动作已完成、不用重新发送这句话，避免用户重试造成重复提醒；其余错误按类别给出连接、认证、限流、长度上限等原因；既无文字也无工具调用的空回复按 `empty_response` 中断处理。工具失败结果交给模型时说明发生了什么并要求不要谎报成功：存储和系统错误只给一句可转述的原因，参数校验错误保留具体原因；OS 错误码和保存路径不进入模型上下文。

任务状态和窗口查找默认分别关闭。`agent_watch` 只查当前可见任务的项目名、来源、状态、最近活动时间，未确认任务返回 unknown。`list_windows` 只在本机按非空标题片段匹配并返回编号，窗口切换仍需单独授权。验收可用 `BITCAT_LIVE_SCENARIOS=b11_watch,b12_find_then_switch` 限定场景。b11、b12 使用替身，禁止在测试中真实切换窗口。

### 程序化提醒

AI Agent 通过 `create_reminder` / `list_reminders` / `cancel_reminder` Tool 管理确定性的提醒任务。完成、稍后和删除由通知窗口与设置页提供，不暴露为 Agent Tool。提醒持久化到系统数据目录下的 `bitcat/reminders/reminders.json`（Windows 通常是 `%APPDATA%/bitcat/reminders/reminders.json`），格式是当前版本的 JSON 数组；不要在主路径里静默兼容旧格式、BOM 或半写入文件，解析失败应明确暴露并写入诊断日志。

提醒写入使用临时文件 + 原子替换，Windows 下通过 `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)` 刷盘替换。调度器每 5 秒扫描到期提醒，通过统一通知窗口弹出；通知窗口和设置页的完成、稍后、取消、删除操作都会更新 store，并 emit `reminders-updated` 让设置页刷新。`create_reminder` 工具创建失败时必须告诉模型“提醒没有创建成功”，避免 AI 口头承诺但本地没有任务。存储失败时交给模型的是一句可转述的原因（记录读不出来 / 存储写不进去），不带系统错误码；参数校验失败时保留具体原因，让模型能改正参数或向用户确认。

`list_reminders` 对同名提醒追加 `AMBIGUOUS` 标记和提示，要求模型先按时间让用户选择；`cancel_reminder` 的 `user_confirmed_multiple` 只有用户明确要求取消多条时才为 true，否则一次请求只取消一条。`once + at` 的时间早于当前时间（留 1 分钟余量）会被拒绝，结果里带上当前本地时间，让模型确认是今天还是明天。取消已结束的提醒不改 store 也不记事件。`create_reminder` 的 `time_from_user` 只有用户自己说了时间或时长才为 true；缺省为 false 时工具拒绝创建，让模型先问时间，避免模型按默认时间先建一条再让用户改。`delay_minutes` / `interval_minutes` 的 schema 要求数字，解析时也接受数字字符串（`core/src/lenient.rs`），因为部分网关模型会发 `"15"`。智能体创建或取消提醒成功后都会 emit `reminders-updated`。

提醒事件写入 `~/.bitcat/logs/reminder_events.jsonl`，生命周期包括 `created` / `create_failed` / `fired` / `completed` / `snoozed` / `cancelled` / `deleted`，存储异常包括 `store_read_failed` / `store_write_failed`。事件记录应保留 `reminder_id`、`source`、`ui_source`、`store_path`、`error`、`file_size`、`head_bytes` 等诊断字段，便于复盘 Hook、通知和设置页之间的问题。

真实模型验收入口：`make test-live-reminders`（或 `cargo run -p xtask -- test-live-reminders`），运行 `agent::tests::live_reminder_acceptance`，经本机 Magpie 调用模型并产生用量；`BITCAT_LIVE_MODELS` 逗号分隔模型，`BITCAT_LIVE_REPEATS` 指定每个模型的轮数。场景覆盖先查时间再建提醒、相对时间直接建提醒、同名提醒取消前先确认、明确要求取消多条、写入失败如实报告。结果记录在 `docs/research/reminder-agent-acceptance-2026-12-09.md`。

选工具验收 `make test-live-tools`（`agent::selection_acceptance::live_tool_selection_acceptance`）用真实模型、记录型替身和真实 `PermissionHook`：桌面类与表演类工具的名称、描述和 schema 与生产一致，只按生产校验器检查参数并记录调用，不执行；权限由隔离设置文件逐场景开关。场景分克制（不该调就不调）、选对工具且参数合法、被拦截后的反应、提醒种类、多轮澄清五组，并统计每个场景的模型调用数。场景、判定和各模型结果见 `docs/research/tool-selection-acceptance-2026-12-09.md`。

### 截图观察系统

独立线程定时截图（默认 30s），流程：BitBlt 捕获 → 熄屏检测（`SM_MONITORISOFF` + 全黑帧采样）→ dHash 去重 → 缩放到 max_width → JPEG 编码 → Vision API（Anthropic Messages）分析 → 结果通过 bubble 显示并保存到 `~/.bitcat/screenshots/`。多显示器按单个显示器独立分析和保存，再按显示器顺序汇总到气泡。配置在 `config/prompts.yml` 的 `vision` / `screen_summary` 段。

### 摄像头观察系统

摄像头观察默认关闭，由设置页 `appearance.camera_observation_enabled` 控制。开启后，`camera.html` 在屏幕外隐藏 WebView 中用 `getUserMedia` 获取权限并按 `camera_observation_interval_sec` 采样；`app/src/camera.rs` 接收 JPEG data URL、做节流和业务避让，再复用 `vision.rs` 结构化分析。提示词在 `config/prompts.yml` 的 `camera.prompt` 段，要求保守描述、禁止身份识别和敏感属性推断。记录保存到 `~/.bitcat/camera/YYYY-MM-DD/`，默认只保存分析 JSON，`camera_save_frames` 打开后才保存帧图片。

### 记忆系统

`MemoryStore` 维护滚动窗口对话记忆，默认不按条数淘汰（`memory.max_entries: 0`），由 `max_context_chars` 控制注入长度；持久化到 `~/.bitcat/memory/chat_summary.json`。每次 AI 对话后记录 user_msg + ai_reply（按字符截断），下次对话时通过 `build_context()` 注入 prompt。配置在 `config/prompts.yml` 的 `memory` 段。

当前默认单条截断为 user 500 字符、AI reply 1000 字符；不要用字节切片处理中文。

长期记忆由 `AgentReaction.memory_candidates` 或 `remember` 工具驱动写入 `LongTermMemory`，不再使用关键词式 `should_store` 判断。结构化条目保留 `summary` / `tags` / `importance` / `source`，并提供 `retrieve_with()` 按 text/tag/source/min_importance 过滤，以及 `review_entries()` / `review_markdown()` 供设置页审查和人工删除。

长期记忆写入统一使用 `LongTermMemory::update_latest()`：进程内锁保护读取最新记录、变更和原子替换 JSONL；`remember`、后台候选和设置页删除不得保存旧缓存覆盖最新文件。`load_checked()` 明确返回读取或解析错误，禁止在读取失败后按空文件覆盖。派生 Markdown 失败写诊断，主 JSONL 已成功则不伪报保存失败。此锁只协调当前进程，不提供多实例写入保护。

长期记忆检索坚持 **grep-first**：优先使用一行一条的 JSONL record / Markdown / 稳定字段，让记忆可以被 `rg`、人工审查和大模型共同读取。当前长期记忆主文件是 `~/.bitcat/memory/long_term.jsonl`，保存当前有效记录并同步生成 `long_term.md` 审查视图，通过 `deleted: true` 软删除，不做 tombstone event sourcing。不要引入 Embeddings / Vector RAG / 向量数据库作为主线方案；当前取舍见 `docs/architecture/design-tradeoffs.md`。需要召回历史时，先用文本、来源、标签、重要度等可解释条件筛出候选，再交给大模型判断和压缩。`search_memory` 的文字检索没有命中时，结果会附上用户明确让记住的笔记（最多 5 条），避免换个说法就答“没有记录”。

### 用户画像

`UserProfile` 从 `config/user.yml` 加载用户显式声明的身份信息（name/role/preferences/context/language），通过 `build_context()` 生成 `[关于主人]...[/关于主人]` 注入 prompt。**优先级高于** `ProfileStore` 的自动聚合画像：user.yml 有内容时直接使用，全空时才回退到聚合结果。设置窗口可编辑，支持重置为默认。

### Prompts 配置

`config/prompts.yml` 统一管理 `agent.preamble`（AI 人设）、`vision.prompt`/`vision.prompt_multi`（截图分析提示词，强调反幻觉）、`camera.prompt`（摄像头观察提示词）、`memory`/`memory_v2`（记忆窗口、长期记忆和聚合配置）、`screen_summary`（截图摘要注入配置）、`reminder_personalizer`（到期提醒文案润色）和 `aggregation`（画像聚合）。所有字段有编译时默认值，YAML 可选覆盖。运行时从 exe 同目录/config/ 加载，构建时需 cp 到 target/config/。

### 日志与 .env

日志双写：stderr（带颜色）+ 文件 `~/.bitcat/logs/`（按日滚动，默认 `bitcat_app=info,bitcat_core=debug`）。`.env` 多级加载：exe 同目录 → CWD → 项目根目录（兜底 target/debug 向上两级）。

### 外部调试入口

`bitcat.exe --debug <子命令>` 不启动界面，供命令行或其他智能体（如 DeepSeek Harness）直接调试，结果以 JSON 行输出到 stdout，运行日志走 stderr：

- `--debug tools`：列出全部内置工具的名称、说明和参数 schema。
- `--debug tool <名称> [参数JSON|-]`：不经过模型直接执行一个工具；`-` 表示从 stdin 读参数。权限关闭和危险命令的拦截规则与模型调用一致。
- `--debug chat <消息|->`：用真实模型跑一轮对话，流事件逐行写到 stderr，最终回答写到 stdout。不注入用户画像、记忆和屏幕摘要，桌面类工具会真实执行。

不带 `--debug` 时子命令不生效，正常启动界面。`call_builtin_tool` 的工具名单由测试 `debug_dispatch_matches_registered_tools` 保证与 `TOOL_SPECS` 一致，新增工具时两处都要加。

## 产品与用户界面规范

**任何用户可见的改动（窗口界面、设置项、文案、通知、默认值、入口数量）必须先读 [docs/product/design-spec.md](docs/product/design-spec.md)**——那是验收标准；判断基准（为什么）见 [docs/roadmap.md](docs/roadmap.md) 的「产品视角」节。前端 token、组件配方与实现规则见 [docs/DESIGN.md](docs/DESIGN.md)。硬规则摘要：

- **三时刻模型**：陪伴(~95%)/互动/照料(<1% 但决定信任与留存)；改动先声明属于哪个时刻。照料时刻围绕四个疑问组织：它在偷看屏幕吗 / 记住了我什么 / 花了多少钱 / 刚才干了什么。
- **设置页已落地 4+1 信息架构（F1，2026-09-09）**：四个疑问分区 + 折叠专家模式，用户区控件 ≤20 且 zero-sum（加一个必须移除一个）；新设置项一律归入对应疑问分区或专家模式。
- **用户文案零工程术语**（token→用量、Hook→连接、宠物事件→它的反应；完整对照表见规范 §4.1）；错误消息三段式：发生了什么/为什么/怎么办。
- **默认值必须过恐慌测试**（规范 §5.1）：每个能力 = 一句人话解释 + 显式开关 + 默认值倾向用户；截图观察已改为默认关闭、首次由三步信任向导让用户亲手开启（F3/D1，2026-09-11 落地）。
- **新功能过准入清单**（规范 §7）：一句话人话解释、时刻归属、预算证明、收回路径 ≤2 次点击；无 F2 使用数据支撑的新功能默认进专家模式。砍掉功能是合法贡献。
- **产品决策以本地 JSONL 为事实来源**（规范 §8），不引入 analytics/遥测服务。提交用户可见改动时附「产品自检」模板（规范附录 B）。

## 编码规范

- **日志**：统一用 `tracing` crate（info/warn/error/debug），不用 `eprintln!`
- **中文处理**：Rust 中字符串切片必须按字符边界（`.chars().take(n)`），不可用字节索引
- **前端**：无框架，IIFE 模块，通过 `window.__TAURI__` API 与后端通信
- **配置**：`config/actions.yml`、`config/buttons.yml`、`config/panel_action.yml`、`config/prompts.yml` 运行时从 exe 同目录/config/ 加载，构建时需 cp 到 target/config/
- **Windows FFI 代码**：所有 `#[cfg(target_os = "windows")]` 代码在 Linux/macOS 本地**完全不参与编译**，CI（Windows）是它第一次被编译的地方。改动 windows-sys 相关代码后，推送前必须用"最小 crate 交叉验证"：临时目录建 crate（`edition` 与所在 crate 一致，`windows-sys` 版本/features 照抄），把待验证函数原样拷入，`cargo check --target x86_64-pc-windows-msvc`（windows-sys 是纯 bindings 无 build script，可交叉；整个 workspace 因 `ring`/`aws-lc-sys` build script 无法交叉）。两个高频坑：`HWND`/句柄是 `*mut c_void` 而非 `isize`（对外接口需要 isize 时在边界转换）；edition 2024 下 `unsafe extern fn` 体内的解引用和 FFI 调用仍需显式 `unsafe {}` 块（`unsafe_op_in_unsafe_fn` 是硬错误）。
- **模块文档**：每个 `.rs` 文件顶部应有 `//!` 模块文档（3 句话：做什么、为什么这样设计、与谁交互）。公共函数/结构体应有 `///` 注释说明用途和约束。新增模块时必须补齐；修改模块时同步更新。
- **意图理解**：大模型擅长的简单任务不要做关键词匹配、正则分类或”小分类器”前置判断；让模型在普通对话里自行选择工具，Rust 只负责 schema、校验、权限和执行。
- **模型填写的数值字段**：工具参数里由模型填写的整数和小数，用 `core/src/lenient.rs` 的解析器（`optional_u32`、`f64_or_string` 等）做 `deserialize_with`，因为部分网关模型会把数字发成 `"4"` 这样的字符串。schema 仍然要求数字，非数字文本继续拒绝；新增数值字段时照此处理。
- **结构化输出对齐**：使用 rig `Extractor<T>` 或工具 schema 时，Rust schema、提示词、候选/事实表、示例文本和校验逻辑必须同词同格式。提示词里出现的枚举值必须全部是 schema 可接受值；候选表字段名应直接使用模型要返回的字段名（如 `reason=` 而不是另起 `role=`）。坐标、点位等结构化字段不要在同一链路里混用对象、字符串和数组；若 schema 期望 `[x,y]`，提示词和候选表也必须展示 `[x,y]`，不要写成 `(x, y)` 或 `"x,y"`。可由 Rust 从候选报告反推的解释字段不要让模型重复硬填；若必须硬填，应拆成语义明确的字段（如 `blocked_immediate_wins`、`blocked_forks`），并在无适用项时明确要求 `[]` 或 `null`。新增或修改结构化输出后，必须补覆盖 schema/prompt/校验一致性的回归测试，并在失败路径写入可复盘的诊断日志。
- **记忆检索**：默认用可 grep 的结构化文本，不做 Embeddings / Vector RAG。若未来有人想重新评估，必须先更新 `docs/architecture/design-tradeoffs.md` 说明收益大于复杂度。
- **临时产物**：浏览器自动化截图/快照等会话级临时文件放在 `.playwright-cli/`（已 gitignore）。调研等需要留存的文档放 `docs/research/`，不要散落在项目根目录。`--filename` 参数的 playwright-cli 快照输出到 `.playwright-cli/` 目录内，不要写到项目根。
- **搜索与文件枚举**：遵循上方“快速定位与检索约定”。优先用高频入口表和带排除项的 `rg` 模板；大范围调研先 `rg -l` 再读具体文件；避免递归扫 `target/`、`node_modules/`、`app/frontend/js/vendor/`、`app/frontend/assets/`、`app/gen/`、`pnpm-lock.yaml` 和 `.playwright-cli/`。
- **浏览器调试三步**：本地页面先按上方静态前端调试流程启动服务，并用 `Invoke-WebRequest` 确认 HTTP 200 和关键 HTML 内容。使用 in-app browser 前必须核对 `tab.url()`、`tab.title()`、`evaluate(() => location.href)`、`document.title` 一致，且关键 DOM 节点数量符合预期。只有上下文对齐后才截图、读 DOM 或下 UI 结论；若进入 `about:blank#codex-browser-sidebar...`，先重新附着/导航，不要把空白上下文当作页面结果。

## 测试规范

### 测试框架

| 框架 | 用途 | 所在 crate |
|------|------|-----------|
| `insta`（yaml+redactions） | 快照测试：serde 序列化、API 请求体、配置解析 | core |
| `rstest` | 参数化测试 + 测试夹具，替代重复的 test 函数 | core |
| `wiremock` | HTTP mock：模拟 Anthropic API 响应 | core |
| `proptest` | 属性测试：状态机、边界条件 | core |
| `tauri::test` | MockRuntime IPC 测试，需 `ipc-tests` feature | app |
| `vitest` + `jsdom` | 前端单元测试 | frontend |

### 写测试的规则

1. **序列化/反序列化测试用 insta 快照**，不要手写 `assert!(json.contains(...))`。快照自动捕获完整结构，字段增删一目了然。
   ```rust
   // 正确：快照捕获完整结构
   insta::assert_yaml_snapshot!(record);
   // 正确：动态字段用 redaction 替换
   insta::assert_yaml_snapshot!(body, { ".messages[0].content[0].text" => "[prompt]" });
   // 错误：手动逐字段断言，新增字段时不会报警
   assert_eq!(body["model"], "claude-sonnet-4-20250514");
   ```

2. **同函数多输入的测试用 rstest 参数化**，不要写 N 个 `#[test] fn test_parse_X`。
   ```rust
   #[rstest]
   #[case(&["ctrl", "win"], vec![0x11, 0x5B])]
   #[case(&["enter"], vec![0x0D])]
   fn test_parse_keys(#[case] keys: &[&str], #[case] expected: Vec<u16>) { ... }
   ```

3. **外部 API 调用用 wiremock mock**，不要跳过测试或依赖真实网络。wiremock 测试用 `#[tokio::test]`，client 需加 `.no_proxy()` 避免 Windows 系统代理干扰 localhost。
   ```rust
   let server = MockServer::start().await;
   let client = reqwest::Client::builder().no_proxy().build().unwrap();
   ```

4. **状态机/边界测试用 proptest 属性测试**，已有 `pet::prop_tests` 模块。适用于"对任意合法输入都不 panic"的场景。

5. **insta 快照文件（`*.snap`）必须提交到 git**，它们是测试的基线。`.snap.new` 文件不应提交（已在 `.gitignore`）。修改序列化格式后运行 `cargo insta review` 审查变更。

6. **测试内联在源文件底部**（`#[cfg(test)] mod tests`），不单独建 `tests/` 目录。快照文件在 `core/src/snapshots/`。

### 测试性能最佳实践

1. **日常只跑 core**：`make test-core`（~20s），app crate 依赖 SDL2/Tauri 编译慢，提交前再跑 `make test`。
2. **async 测试用 `#[tokio::test]`**，不要手动 `Runtime::new().unwrap().block_on(...)`——每个测试新建 runtime 有额外开销，代码也更冗长。
3. **nextest fail-fast 默认开启**：本地调试失败时加 `--no-fail-fast` 看全部失败，别误以为"只有一个测试失败"。
4. **proptest 用例数可配**：本地 `make test-fast` 会通过 `xtask` 设置 `PROPTEST_CASES=32`；CI 默认 64，完整回归 256（默认）。需要手动覆盖时按当前 shell 设置环境变量后直接跑 `cargo nextest`。
5. **改了 `wiremock` 相关测试记得 `.no_proxy()`**：Windows 系统代理会劫持 `localhost`，不加会 hang。
6. **环境变量相关测试自动进串行组**：[.config/nextest.toml](.config/nextest.toml) 的 `serial-env` test-group 已经把 `*from_env*` / `*env_overrides*` 的测试串行化，新增此类测试会自动受益，无需手动加 `#[serial]`。

## 关键文件

- `app/src/lib.rs` — 主入口，gamepad_loop（~520 行）+ 右键菜单（Win32 TrackPopupMenu）+ .env 加载 + 全局热键注册
- `app/src/main.rs` — --debug 控制台分配 + 日志双写（stderr + `~/.bitcat/logs/` 按日滚动）
- `app/src/screenshot.rs` — 截图观察线程：BitBlt 截屏 + 熄屏检测 + 缩放 JPEG + Vision API 调用 + 存储/清理
- `app/src/camera.rs` — 隐藏摄像头窗口、帧接收、Vision 分析和记录持久化
- `app/src/agent_monitor.rs` — Claude Code / Codex 本地与远程 hook 事件看管
- `app/src/agent_watch_window.rs` — Agent Watch 浮窗生命周期和定位
- `app/src/audio_reactive.rs` — fake/WASAPI 音乐响应表演数据源
- `core/src/pet.rs` — 宠物状态机（6 状态，帧动画，proptest 属性测试）
- `core/src/agent.rs` — AI Agent 流式对话 + 16 个 Tool 定义 + rig stream status 派生
- `core/src/agent_session.rs` — Agent Watch 会话状态归一模型
- `core/src/agent_nudge.rs` — Agent Watch 离开、等待和完成提醒策略
- `core/src/agent_reaction.rs` — rig Extractor 结构化收尾，生成 mood/speech/memory_candidates
- `core/src/pet_event.rs` — tagged PetEvent 协议与 Rig/Tool 状态映射
- `core/src/mood_policy.rs` — React TTL、情绪优先级覆盖和低优先级节流
- `core/src/bridge.rs` — 按键→命令映射，PetCommand 序列化
- `core/src/screenshot.rs` — 截图类型定义、dHash 感知哈希、resize/JPEG 编码、截图存储 + 清理
- `core/src/camera_observation.rs` — 摄像头观察记录存储与最近上下文构建
- `core/src/vision.rs` — Vision API 请求构建/响应解析（Anthropic Messages 图片分析）
- `core/src/memory.rs` — 短期/长期记忆、grep-first 检索、结构化 memory candidates 持久化与 review/delete
- `core/src/points.rs` — 积分、等级、连续活跃和成就薄片
- `core/src/gomoku_ai.rs` — 五子棋 AI 走法、候选事实表和结构化 commentary 校验
- `core/src/game_request.rs` — AI `start_game` 工具到 app ActionBus 的请求桥
- `core/src/reminder.rs` — 程序化提醒 store、原子写入、生命周期操作与 JSONL 事件日志
- `core/src/prompts.rs` — 统一提示词配置加载（agent/vision/memory），prompts.yml 解析
- `core/src/user_profile.rs` — 用户画像配置（name/role/preferences），user.yml 解析，优先于自动聚合画像
- `app/src/reminder_scheduler.rs` — 到期提醒轮询调度，触发统一通知窗口
- `app/src/notification_window.rs` — Agent Watch 与提醒共用的灵动岛式通知窗口和提醒动作回写
- `app/src/voice.rs` — 语音输入窗口 + generation 防残留
- `app/src/bubble.rs` — 独立气泡窗口 + 请求编号、正文快照及通知隔离
- `app/src/chat_reaction.rs` — 单 worker 后台情绪提取、候选记忆事务与空闲画像聚合
- `app/src/pet_event_bus.rs` — 统一 pet-event 发送入口、事件去重/节流、最近事件诊断日志
- `app/frontend/js/app.js` — 宠物窗口主逻辑（拖拽、状态同步、精灵渲染）
