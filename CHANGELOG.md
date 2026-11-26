# 更新日志

项目使用带 `v` 前缀的语义化版本标签，格式参考 [Keep a Changelog](https://keepachangelog.com/)。

## [Unreleased]

### 新增

- **ZCode 连接**：编程助手看管新增 ZCode 用户级连接，复用现有 hook 解析器展示会话、工具、权限和完成状态；只转发本地事件，不修改项目配置或绕过 ZCode 权限确认。

### 修复

- **一次性提醒需要用户确认**：到点通知后进入 `pending_ack`，只有点击「完成」/「10 分钟后」/「取消」或设置页操作才会结束；忽略通知后每 1 分钟重新提醒，避免提醒随通知自动消失被悄悄吞掉。设置页新增「待确认」状态与高亮。
- **Agent Watch hook 不再拖慢会话**：Claude Code / Codex hook 改为单次 250ms 超时连接；监控未运行时由状态文件把探测降到 45 秒一次，不再每条事件都等待连接失败。
- **后台 Shell 不再误报子任务**：Claude Code 的 `run_in_background` Bash 没有可靠的完成 Hook，BitCat 不再把它合成为常驻子任务；真实 Agent/Task 子代理仍通过 `SubagentStop` / `TaskCompleted` 正常跟踪。
- **Agent Watch 僵尸会话分级清理**：主会话沉默 6 小时、后台子代理 1 小时、Waiting 7 天后自动移除；ZCode 子会话 id 改为来源专属前缀，避免与 Claude 会话混淆。
- **Agent Watch 预览清洗与图标对齐**：展示层移除 Markdown 粗体/反引号/列表符号，Agent 图标改为四角星，动作行按视觉基线对齐。
- **Agent Watch 视觉语言统一**：标题行改为状态符号+数字徽标；任务卡默认两行（项目/软件/设备/年龄 + 场景/状态/动作预览），长内容截断并在悬浮时显示完整预览；具体动作文案去掉“正在”前缀，无具体动作时只显示图标；后台任务通知只提取 summary，子任务徽标缩短为「N 运行中 / N 完成」，不再展示 task-id XML；新增共享线性图标与低饱和状态色，通知岛和设置页复用同一套阶段文案，移除无限呼吸并支持减弱动效。
- **重装 hook 时清理旧安装**：同时识别 ai-pad 旧标记与旧脚本路径，远程安装脚本也清理 `ai-pad-remote-watch`，避免残留 hook 反复失败。
- **音乐响应控制层**：新增设置页音乐舞动开关、灵敏度和动作强度三个控件；托盘和宠物右键菜单按真实运行状态合并为「跟随 / 停止 / 重试」入口，关闭时显示原因；设置页概览区复用共享状态文案（聆听 / 跟随 / 等待 / 异常）。
- **交互入口收敛**：托盘与宠物右键菜单均收敛为 8 项，系统操作收进「系统与帮助」；快捷面板移除音乐入口，只保留「桌面保卫战」主卡与「游戏库」副卡，按视图动态调整高度，并提供加载、失败重试与可点击返回。
- **跨窗口交互一致性**：音乐状态文案与 Agent Watch 排序集中到共享模块；统一增强焦点环，面板支持减弱动效并跳过不可用游戏；设置页危险确认默认聚焦取消、限制 Tab 焦点、仅确认当前聚焦按钮并在关闭后恢复焦点。
- **Invasion 启动渲染修复**：游戏引擎统一使用 `x/y/cell` 布局坐标，Invasion 不再把缺失的 `offsetX/offsetY` 传入 Canvas 渐变；补充渲染有限值与指针坐标回归测试。
- **Agent Watch 会话来源模型**：区分交互任务、子代理和提供方内部请求；Codex 的建议/记忆整理会话不再进入卡片、计数、通知或宠物忙碌状态，出现工具、等待或错误时自动提升。旧状态自动迁移并备份，内部请求使用 30 分钟诊断保留期。

---

## [0.2.0] - 2026-09-16

> 本版本汇总 0.1.6 以来约 120 个提交，主题是**产品可理解性与信任**（Track F）+ 常驻资源治理。
>
> **升级注意**：截图/摄像头观察与高风险 AI 工具默认改为关闭，首次启动（含从 0.1.6 升级）会出现一次 3 步信任向导，由你亲手开启想要的观察能力；**此前已显式保存过的开关不受影响**（默认值只对缺失配置生效）。8BitDo Micro 请继续使用 D-Input 模式。

### 新增

**产品可理解性与信任（Track F）**
- **设置页 4+1 重组（F1）**：11 个按代码模块命名的 tab 收敛为四个"用户疑问"分区（它能做什么 / 它记住了我什么 / 它花了多少钱 / 它怎么陪着我）+ 折叠专家模式；专家模式按任务分组，随后多轮打磨（视觉系统、对比度、toast/保存指示、MiSans 字体）。
- **首次启动权限向导 + 默认收权（F3/D1）**：截图观察不再默认开启，首次由用户在 3 步信任向导（它是谁 → 会什么 / 不会什么 → 随时可收回什么）中亲手开启；新增发布版权限 gate。
- **功能使用审计（F2）**：新增 `xtask audit-usage`，读取本地 points/tool/token/reminder JSONL 出真实使用报告；panel 8 个游戏入口收敛为「桌面保卫战主推 + 游戏库二级入口」。
- **产品设计规范**：新增 `docs/product/design-spec.md` 作为用户可见改动的验收标准（三时刻模型、文案术语对照表、恐慌测试、功能准入清单）。

**小游戏（A2/D4）**
- **桌面保卫战（Invasion）**：新增 BitCat 语义化核心玩法——小怪偷取记忆/提醒/Agent 任务的**安全投影目标**（不含隐私正文与真实控制权）；接入真实数据投影，后续升级局内反馈与结束详情。
- **Pixel Beads**：像素拼贴小游戏（调色 / 放置 / 撤销）。
- **猫猫擂台（Arena）**：3D 对战训练原型与资产管线，多轮可读性打磨。
- **五子棋 AI 讲解**：AI 思路与结构化 commentary，输出带稳定校验。
- **Snake 词汇学习模式**：词汇答题玩法与 live harness。
- **AI `start_game` 工具**：AI 可在对话中启动内置小游戏，走 `game_request` 安全桥。

**Agent Watch（E1/E2）**
- 接入 **pi 与 opencode** 会话看管。
- 子任务聚合进主卡片，消除子代理横条刷屏；短命会话降噪。
- 用量可见、宠物感知与免打扰、等待体验打磨。
- 远程 viewer 移动端 LAN 视图与 PWA shell。

**AI Agent 可靠性**
- **流错误分类与兜底**：可恢复错误进入用户友好 fallback 文案，不再空白失败。
- **Bubble 阅读态与工具状态 UI**：阅读模式、工具状态条、表演型工具退场体验。
- GLM max tokens 上限与 provider 错误透出；StepFun fallback；快捷提示直接发送。

**积分与记忆**
- **积分 / 等级 / 成就系统（B7）**：互动积分、等级、连续活跃和 12 个内置成就；明细写 `points_events.jsonl`，聚合状态原子落盘，设置页展示。
- 画像聚合改为结构化 patch。

**诊断与观测**
- **诊断包导出 / 分析闭环**：托盘「导出诊断包」+ `xtask logs analyze <zip>` 分析其他设备的诊断包；chat 链路锚点日志。
- **常驻资源自监控**：`resource_usage.jsonl` 按 60s 采样进程内存 / CPU / 窗口数。

### 性能

- **常驻资源瘦身**：隐藏 WebView 节流 + 宠物脏检查渲染。
- **热路径 I/O 缓存 + 轮询事件化 + 会话淘汰**：降低常驻开销与无效轮询。
- **IPC 事件广播改定向**：跨窗口事件按窗口定向发送；前端全局错误捕获落盘。

### 修复

- Windows FFI：`find_window_by_pid` 回调签名对齐 windows-sys `HWND` 类型，并补显式 `unsafe` 块。
- shell 超时支持环境变量覆盖，修复 CI 高负载下的测试偶发超时。
- 修复 GB18030 编码乱码残留；修复 pre-push 脚本。
- 内置舞蹈目录改为三级回退，便携包补上 `dances/`；修复其回退顺序测试在本地 `make test-fast` 下必挂的问题（xtask 会把整个 config/ 复制到 core/config，断言改为锁定"返回第一个真实存在候选"的契约）。

### 变更

- 宠物资源收敛为 15 个精修 `cat-*` 品种，旧非猫形象从前端资源移除。
- 应用视觉系统整体刷新；Sarasa Mono SC 等宽中文接入全部窗口。
- 本地数据目录可配置；grep-first 记忆检索调优。
- 品牌残余清理：hooks、包输出、core/app 命名统一 BitCat。

### 工具链

- **跨平台开发落地**：core / app 可在 Linux 编译测试。
- **CI 5 job 护栏**：Windows 全量 + Linux core + 前端 vitest + dev-build workflow（手动触发 4-7 分钟出可运行产物，含 BUILD_INFO）；GitHub Actions 升级 Node 24；clippy 门禁升级 `--all-targets` 并清理既存 lint。
- crates.io 镜像移出仓库，改由 `CARGO_HOME` 提供；前端 bundle 瘦身并恢复宠物运行时资产。

### 文档

- 新增产品设计规范（design-spec）并接入 AGENTS / CLAUDE 验收流程。
- roadmap 引入产品视角与 Track F；后续新增 A4「上班金币掉落」构想。
- 沉淀 Windows FFI 最小 crate 交叉验证规范；远程移动端 viewer 使用指南。

---


## [0.1.6] - 2026-05-18

> 2026-05-24 release prep addendum: public project naming, GitHub repository
> metadata, and release artifact names are now unified under **BitCat**.

### Brand and release

- **Brand rename to BitCat**: README, user guides, roadmap, GDD, research docs, app window titles, settings UI, and frontend page titles now use BitCat.
- **GitHub and artifacts renamed**: repository URL is `gqy20/bitcat`; GitHub Release artifacts now use `bitcat-<tag>-windows-x64.*`; portable packages expose `bitcat.exe`.
- **App metadata updated**: Tauri `productName` is `BitCat`, and the app identifier is `com.bitcat.app`.
- **Local data and hook names migrated**: user data, logs, screenshots, memory, reminders, Agent Watch hook filenames, markers, and envelope schema now use `.bitcat`, `bitcat-*`, and `bitcat.agent-hook.v1`.
- **No project-level 8bit wording**: old 8bit-facing project wording was removed; `8BitDo` remains only as the gamepad hardware brand.
0.1.6 聚焦小游戏可玩性、美术资源质量、宠物资源包升级和远程 Agent Watch 体验优化。

### 新增

- **飞机守护战玩法**：将原守护战改为飞行射击玩法，支持方向持续移动、A / Space 发射、X/Y 技能、L1 防护、HP 和目标进度 HUD。
- **小游戏爽感反馈**：Snake / Memory / Catch / Battle 增加 combo、弹字、粒子、爆炸、屏幕震动、BOOST 状态和更明确的成功/失败反馈。
- **小游戏计分体系**：翻牌记录 flips / moves / misses 并按通关效率追加奖励；接食物连续接住加分、漏掉扣分；飞机战连续击杀加分、受伤扣分；Snake 加速吃到食物得分更高。
- **Cat v2 资源包**：内置 `cat` 升级为 192×208、64 帧、高分辨率 v2 companion 资源包，并新增可重复生成脚本。
- **额外角色资源包**：新增 `byte-bun`、`mossbot`、`moonbit`、`sparkle` 等内置角色资源包，资源 catalog 覆盖更多可选宠物风格。
- **Steam 本地 SDK 探测**：新增本地 Steam SDK / DLC 策略相关探测与规划文档，为后续能力解锁和商店集成做准备。

### 修复

- 修复飞机守护战手柄方向只触发一次、长按无法持续左右移动的问题；方向松开时现在会发送停止输入。
- 修复接食物和飞机战横向区域过宽导致移动跟不上的问题，二者都收敛为居中半宽赛道/航道。
- 修复飞机战旧圆圈背景和技能块残留，改为更贴近飞行射击的航道背景、飞机、敌人、子弹和 HUD。
- 修复 Catch 速度偏快的问题，默认速度和掉落节奏更适合手柄操作。
- 修复 Agent Watch 远程安装、任务卡和 session context 的若干展示与安全检查细节。

### 变更

- 弹出面板默认收敛为 2×2 小游戏面板，只保留毛线球大作战、翻牌配对、接食物、飞机守护战四个入口。
- Snake 默认网格从 30×20 提高到 48×32，胜利长度和速度同步重调，渲染改为圆润连续身体、曲线转弯、强化边框和高亮食物。
- Snake 前 20 个食物优先刷在中间区域，降低开局贴边和长距离折返压力；按住 A / Space / Enter 可临时加速。
- 飞机守护战目标从 20 提高到 50，漏怪和碰撞会明确扣 HP、扣分并打断 combo。
- 接食物改为半宽赛道、篮子造型和 combo 反馈；翻牌卡片改为圆角卡牌、符号图案和匹配/失败反馈。
- 宠物资源默认与 catalog 继续向 WebP spritesheet + manifest v2 收敛，旧 PNG sheet 路径移除。

### 工具链

- 更新 core / app / xtask / Tauri 版本号到 0.1.6。
- 新增和更新小游戏、sprite loader、pet fixture、Agent Watch、Steam SDK 探测相关测试。
- 新增 `generate-cat-pack.cjs` 和额外 pet pack 生成脚本，便于稳定复现内置资源。

### 文档

- 更新 README 的发布 tag 示例、弹出面板、迷你游戏和宠物资源包说明，反映 0.1.6 的实际默认体验。
- 补充 top-down RPG AI、能力解锁、Steam DLC 策略等规划文档。
- 更新 Agent Watch / Remote Agent Watch 文档，覆盖远程安装、安全检查和任务卡细节。

---

## [0.1.5] - 2026-05-17

0.1.5 聚焦 Remote Agent Watch、宠物 v2 资源包和语义短动作反馈，强化远程看管与桌宠表现。

### 新增

- **Remote Agent Watch viewer**：新增远程 Agent 看管 viewer，远程 Mac/Linux 可通过 `5342` 上报 hook envelope，并通过 `5344 /watch` 查看只读状态。
- **远程一键安装入口**：设置页 Agent 看管区域新增远程安装命令、watch URL、远程设备列表和复制按钮，远程机器可直接从 `5344 /remote-install.sh` 拉取安装脚本，不需要检出本仓库。
- **远程 endpoint 发现**：远程安装命令生成已拆到 `app/src/remote_endpoint.rs`，支持 LAN、Tailscale/tailnet、VPN 和其他可达地址候选，并通过 `--hosts` 支持多地址回传重试。
- **Claude background task 看管**：Agent Watch 支持 Claude Code background task 信号，任务栈可展示后台任务、完成态和折叠状态。
- **宠物 v2-only 资源包**：清理 v1/硬编码 fallback 路径，默认宠物、cat 和 catalog 资源均通过 manifest + spritesheet 加载。
- **高精 `piggy` 资源包**：默认内置小猪升级为 192×208 原始帧、高分辨率 PNG sheet，显示尺寸收敛到 74×80，并新增可重复生成脚本。
- **宠物资源分层**：所有内置资源包补充 `qualityTier`、`assetClass`、`releaseTier`、`recommendedUse` 等 metadata；设置页按推荐、终端状态、角色、经典资源分组展示。
- **语义短动作反馈**：`manifest.actions` 支持 timeline，`PetStateMachine` 新增 action overlay，`piggy` 提供 `observe` / `nudge` / `acknowledge` / `blocked` / `dragging` 动作。

### 修复

- 修复 Agent Watch 设置页远程设备区域中文乱码和破损 `<p>` 标签。
- 修复远程看管 URL 可能错误选择 `198.18/15` 虚拟/benchmark 网段的问题；现在会按 endpoint 类型排序，并把 tailnet/CGNAT `100.64/10` 纳入候选。
- 修复 Agent Watch 折叠任务栈和任务摘要展示细节，使完成、等待和运行中的任务层级更稳定。
- 修复 Agent Watch viewer response 的 clippy warning，确保发布前 Rust 检查干净。

### 变更

- 默认内置资源包从旧 `default-cat` 收敛为普通 `cat` 可选包，`piggy` 成为默认 v2 资源入口。
- 配置了外部宠物资源包时加载失败会直接暴露错误，不再静默回退到旧内置小猫。
- 宠物截图、输入、拖拽交互会播放一次性语义动作，不重置当前 `working` / `waiting` 等基础状态。
- Agent Watch 任务排序更偏向需要用户注意的完成/等待/运行状态，低优先级任务可折叠。
- Agent Watch 设置页默认脱敏展示远程 endpoint 标签，复制安装命令和 watch URL 时才包含完整地址。

### 工具链

- 更新 core / app / xtask / Tauri 版本号到 0.1.5。
- 新增 pet action overlay、piggy fixture、sprite-loader action timeline、资源 catalog 和 Agent Monitor IP 选择测试。
- 远程看管 endpoint 选择逻辑增加 Windows `ipconfig` 解析、tailnet/CGNAT 排序、Tailscale adapter hint 和多地址安装命令测试。

### 文档

- 更新 README，补充宠物资源包、语义短动作、远程 Agent Watch 和 0.1.5 发布 tag 示例。
- 更新 Remote Agent Watch 用户指南，说明 endpoint 发现、多地址重试、无需重启、健康检查和 `5342`/`5344` 防火墙排查。
- 补充 Codex CLI hook trust 操作说明：出现 `hooks need review` 时进入 `/hooks`，逐个进入 BitCat hook 并按 `T` 信任。
- 更新 Claude Code Agent Watch 计划、宠物资源包计划和 roadmap，记录远程看管 IP 选择、v2 资源包和语义 action overlay 进展。

---

## [0.1.4] - 2026-05-16

0.1.4 聚焦 Agent Watch 接入、小游戏模式扩展、宠物外部资产加载和发布工具链修复，增强桌宠协作与可玩性。

### 新增

- **Agent Watch 会话模型**：新增 `AgentSession`、`AgentNudge`、Claude Code 事件解析和 app settings 监控配置，为桌宠看管长任务提供核心状态层。
- **Claude Code hook 监控**：新增 Claude Code 只读 hook 安装、事件转发和设置页入口，hook payload 会进入本地 Agent Watch TCP monitor。
- **Agent Watch 浮动任务栈**：新增独立 `agent-watch` 窗口、前端 HUD、capabilities 权限和窗口生命周期管理，能够展示当前任务状态、hook 事件、运行中命令和离开提醒。
- **Codex hook 监控**：新增 Codex hook 安装与事件转发，和 Claude Code hook 共用 Agent Watch TCP monitor 与浮动任务栈。
- **Hook doctor 修复**：新增 hook 配置诊断与修复逻辑，可清理旧的 BitCat hook、重建脚本并恢复缺失事件。
- **Agent Watch 设置页集成**：设置窗口新增 Claude / Codex hook 状态、安装/修复控制和 Agent Watch 打开入口。
- **宠物外部资产 fixture loader**：新增 spritesheet fixture loader、默认猫 fixture、导出脚本和前端测试，支持通过 manifest + sprites.png 载入宠物资源并覆盖默认帧。
- **小游戏 Memory 模式**：新增翻牌配对模式，复用 `GameDef`、`game` 窗口、ActionBus 和手柄/键盘输入通道。
- **小游戏 Catch 模式**：新增接食物模式，复用同一套小游戏生命周期，并在 HUD 中显示接取进度和失误次数。
- **面板小游戏入口扩展**：弹出面板扩展到 3×4，新增“翻牌”和“接食物”入口，默认面板可直接启动 Snake / Memory / Catch / Battle。

### 修复

- 修复 Agent Watch HUD 控件和 hook 事件展示细节，使会话状态与只读 hook payload 更稳定。
- 修复 Claude hook schema 兼容问题，避免监控事件解析失败。
- 修复 Agent Watch hook 事件中 source、session 和命令字段的兼容展示问题。
- 修复小游戏默认 Snake 太快结束的问题，默认胜利长度从 20 提高到 80。
- 修复新版 clippy 在发布前检查中暴露的 workspace warning，包括 `Path` 参数、冷却判断和整数倍数判断。

### 变更

- Agent Watch 会话看管从规划文档进入可运行路径，设置页、浮窗和 hook 安装器共享后端状态。
- Claude / Codex hook 脚本均采用 BitCat marker 管理，便于重复安装、修复和人工排查。
- Snake `rules.win_length` 校验上限从 200 提高到 500，允许更长的小游戏局。
- `MinigameType` 扩展为 `snake` / `memory` / `catch` / `battle`，前端 `createEngine` 改为注册式分发，后续新增模式更容易复用同一窗口生命周期。
- 面板配置默认尺寸从 480×420 调整为 480×520，以容纳更多内置入口。
- pre-commit hook 改为检查整个 workspace 的 Rust 格式，减少发布前才发现格式漂移的概率。
- Release workflow 不再保存测试 cache，避免发布构建上传不必要缓存。

### 工具链

- 更新 core / app / xtask / Tauri 版本号到 0.1.4。
- 新增 Agent Watch、Claude hook、Codex hook 和 pet asset loader 相关前端/后端测试覆盖。
- 更新面板动作测试，覆盖新增 `memory` / `catch` 入口和 3×4 布局。
- pre-push 验证通过 `cargo fmt --all -- --check`、`cargo clippy --workspace -- -D warnings` 和 `cargo nextest run`。

### 文档

- 新增 Agent Watch hook 用户指南，说明 Claude Code / Codex hook 安装、修复和排障。
- 新增 Codex monitoring plan、Bongo Cat 竞品分析、Steam 评论采集脚本和评论 JSONL 研究材料。
- 更新 Claude Code Agent Watch 计划、pet spritesheet manifest 计划、roadmap 和配置指南，反映 0.1.4 的实际落地范围。
- 更新 README 的面板、小游戏、通信架构、线程模型、技术栈和发布说明，反映 0.1.4 的 Agent Watch 与小游戏扩展。
- 更新 CHANGELOG 供 GitHub Release workflow 按 `v0.1.4` 自动抽取发布说明。

---

## [0.1.3] - 2026-05-15

0.1.3 聚焦 AI 语义事件、长期记忆、音乐响应舞动、守护战斗模式和宠物动画表现，提升桌宠的智能反馈能力。

### 新增

- **宠物语义事件**：新增 tagged `PetEvent` 协议，主链路从旧的裸视觉 state 迁移到 `Notify` / `React` / `SetMode` / `WalkTo` / `ShowBubble` / `PlayDance` 等语义事件。
- **Rig 生命周期状态**：对话流新增 `AiWriting`、`ToolPreparing`、`ToolRunning`、`ToolBlocked`、`ToolFailed` 等通知，宠物动画可跟随模型写作和工具执行状态变化。
- **AgentReaction 收尾**：对话结束后用结构化输出生成最终情绪、speech 和长期记忆候选，不再依赖回复文本关键词猜测。
- **长期记忆工具**：新增 `search_memory` 与 `remember` 工具，长期记忆支持按文本、标签、来源、重要度进行 grep-first 检索。
- **长期记忆 JSONL 存储**：长期记忆主文件切换为 `~/.bitcat/memory/long_term.jsonl`，一行一条记录，包含稳定 id、标签、重要度、来源和软删除字段。
- **宠物事件总线**：新增 `PetEventBus` 和 `MoodPolicy`，集中处理事件去重、低优先级节流、情绪 TTL、覆盖规则和最近事件日志。
- **事件诊断面板**：设置页新增宠物事件诊断，可查看最近 50 条事件的发送、去重、节流和失败原因。
- **记忆审查面板**：设置页新增长期记忆审查和删除入口，便于人工查看、清理和校正 AI 记住的内容。
- **资源诊断**：设置页新增进程内存和系统内存使用情况。
- **音乐响应舞动**：新增 fake source 与 WASAPI loopback 音乐舞动数据源，后端发送 energy / bass / onset / silence 帧，前端以 sprite-only 方式驱动宠物动作。
- **音乐舞动控制**：设置页、托盘菜单和宠物右键菜单新增音乐舞动启动/停止入口与诊断显示。
- **统一表演管线**：新增 performance session / timeline player / performer host，舞蹈和音乐响应动作复用统一播放宿主。
- **宠物右键菜单**：新增宠物窗口上下文菜单，并补充停止舞动、设置等常用入口。
- **小游戏守护战斗模式**：新增 Guardian Battle 模式、战斗输入热点、战斗事件结构化和战斗事件到宠物反应的映射。
- **面板游戏入口增强**：面板配置加入守护战斗入口，小游戏窗口和手柄输入支持战斗状态下的专用处理。
- **专注与准备动画帧**：前端新增 `focused` 和 `preparing` 精灵帧，用于专注观察和工具准备状态。
- **宠物 idle ambient variants**：前端 idle 状态新增耳朵动和左右看的偶发动画，长时间待机不再只循环基础眨眼。
- **宠物外部资产草案**：新增 spritesheet manifest 设计草案，规划 `manifest.json` + `sprites.png` 的外部宠物资产格式。

### 修复

- 修复面板 `launch` 入口在 Windows 上无法可靠启动 URL、目录或 shell 关联项的问题，改为走 Windows shell fallback。
- 修复音乐响应舞动停止与切换时的稳定性问题，避免旧 session 残留继续推送帧。
- 修复小游戏战斗模式下宠物窗口被错误覆盖或丢失状态的问题。
- 修复守护战斗输入热点捕获不稳定的问题。
- 修复战斗事件和宠物反应之间的映射遗漏，使胜负、受击和阶段变化能正确驱动宠物表现。
- 修复表演自然结束或被宠物硬事件中断后恢复语义状态不够即时的问题，恢复时会立刻重绘当前宠物帧。

### 变更

- AI 主链路移除旧 `SetState` 视觉事件路径，宠物前端统一消费 tagged 语义事件。
- 删除 `resolve_agent_response()` 关键词情绪推断和 `should_store()` 关键词记忆规则，相关判断改由结构化 `AgentReaction` 与 `memory_candidates` 驱动。
- `perform_dance` / `play_dance` 纳入统一 performance session，舞蹈播放期间的状态、停止和诊断更加一致。
- 设置页重构为更密集的控制台式布局，记忆、用量、资源和音乐诊断信息集中呈现。
- 气泡、宠物和设置页的工具/表演状态文案收敛为更稳定的生命周期表现。
- 前端宠物测试入口改用语义事件样例；`pet.js`、`sprite.js` 开始导出模块，`pet.html` / `test.html` 改用 module script。
- 宠物表演期间的事件优先级明确化：工具阻塞、工具失败、睡眠和退出会中断表演，普通 AI 写作/工具运行/情绪事件作为后台语义状态等待恢复。

### 性能

- 音乐响应舞动默认只做 canvas 内 sprite 动作，不高频移动真实桌面窗口，降低 WebView、设置页和右键菜单卡顿风险。
- 宠物事件总线对重复通知和低优先级情绪做去重/节流，减少前端无意义状态刷新。
- 设置页音乐诊断做低频刷新，避免音频帧高频重绘 DOM。

### 移除

- 移除旧的裸 `SetState` IPC 主路径和对应快照，保留明确动作类事件。
- 移除长期记忆关键词式 `should_store` 规则。
- 移除舞蹈播放中分散的旧动作会话逻辑，改由统一 performance 管线承接。

### 工具链

- 新增前端性能/舞动相关 Vitest 覆盖，验证 timeline dance、music reactive player 和宠物事件状态机。
- 前端宠物和精灵测试改为直接导入真实 `pet.js` / `sprite.js` 实现，避免测试复制旧状态机导致失真。
- 增加 `sysinfo` 等运行诊断依赖，用于设置页资源统计。

### 文档

- 新增宠物语义事件架构文档，说明 `PetEvent`、`PetEventBus`、`MoodPolicy`、AgentReaction 和前端状态优先级。
- 新增 Claude Code 桌宠看管计划，规划只读 hook、会话状态和后续权限控制路线。
- 新增音乐响应舞动调研与实现计划，梳理 WASAPI、fake source、舞感状态机和窗口摆动边界。
- 新增宠物动画视觉路线图和研究补充。
- 新增宠物 spritesheet manifest 计划，梳理外部宠物资产布局、schema、loader fallback、校验规则和迁移阶段。
- 重写 `docs/guide` 用户指南，使入门、配置、AI 对话、手柄、截图、舞蹈/音乐/小游戏和排障与当前代码一致。
- 梳理 `docs/plan`：新增计划索引，将 token tracking、日志规范、宠物语义事件、结构化输出和 rig capability roadmap 等已完成方案移入 `docs/plan/archive/`。
- 更新 README、roadmap、AGENTS.md、CLAUDE.md 和记忆取舍文档，补充长期记忆 JSONL、语义事件、音乐舞动和计划归档说明。

---

## [0.1.2] - 2026-05-14

0.1.2 聚焦面板配置化、多屏观察性能和桌宠位置/设置稳定性，改善日常桌面使用体验。

### 新增

**弹出面板**
- 新增 `config/panel_action.yml`，弹出面板的窗口尺寸、网格行列、按钮数量、按钮图标、排序和启用状态均可通过 YAML 配置。
- 面板新增后端 ViewModel：前端通过 `cmd_get_panel_actions` 动态渲染按钮，不再硬编码 3×3 按钮列表。
- 面板动作支持 `launch`、`script` 和 `builtin` 三类，默认内置 VSCode、浏览器、资源管理器、PowerShell、记事本、跳舞、游戏、设置、聊天入口。

**截图观察**
- 多显示器截图分析改为按显示器独立分析和保存，bubble 会按显示器标签汇总结果。
- 多显示器 Vision 分析支持并行请求：多个可见显示器会并发调用 Vision API，再按原显示器顺序汇总。

### 修复

- 修复吸附条在恢复时缺少 `snap_edge` 会默认显示到左侧的问题；现在缺少方向时保持隐藏，等待 Rust 注入真实方向。
- 修复桌宠拖拽位置重启后不保留的问题；位置会写入 `app_settings.json`，启动时按当前显示器工作区校正后恢复。
- 修复 Win32 工作区获取失败时可能返回空矩形的问题，改为回退到 Tauri monitor 信息。
- 修复面板首次创建和再次显示大小不一致的问题；重设已有面板窗口尺寸时使用逻辑像素，避免高 DPI 屏幕下被压成半高。
- 修复 `app_settings.json` 并发保存时可能抢占同一个临时文件的问题，临时文件名改为进程/线程/时间戳唯一。
- 修复 `app_settings.json` 读写竞争导致偶发读到空文件或半写入文件的问题，读写路径统一加进程内锁。
- 修复 TTS 默认行为文档与代码不一致的问题；TTS 默认关闭，仅在设置中开启后朗读。
- 修复游戏窗口启动时焦点、桌宠位置和输入占用状态不稳定的问题。
- 修复截图观察在显示器空闲/游戏忙碌等状态下仍可能误触发的问题。

### 变更

- 面板按钮执行统一由后端处理，前端只负责渲染 ViewModel 和提交动作 id。
- `config/actions.yml` 回归只管理手柄/键盘动作，面板快捷入口独立到 `config/panel_action.yml`。
- 配置文件查找/保存路径解析抽到 `core::config`，`actions.yml`、`buttons.yml`、`panel_action.yml` 复用同一套规则。
- 截图观察从旧的多屏拼接说明调整为逐显示器分析存储，减少多屏拼接导致的小字不可读问题。

### 性能

- 多屏 Vision API 请求由串行改为并发，双屏场景下等待时间接近最慢单屏请求，而不是两个请求耗时相加。

### 移除

### 工具链

### 文档

- 更新 README：同步 0.1.2 的配置化面板、多屏并行截图、默认关闭 TTS、项目结构和配置说明。
- 更新配置和手柄指南：补充 `panel_action.yml`、面板按钮来源、TTS 默认关闭和 app settings 保存行为。
- 更新 AGENTS.md / CLAUDE.md，补充 `config/panel_action.yml` 为运行时配置文件。

---

## [0.1.1] - 2026-05-13

0.1.0 后的稳定性与体验更新，重点补齐用量观测、工具状态、手动截图、迷你游戏和 Windows 打包链路。

### 新增

**截图与观察**
- 新增手动截图入口：系统托盘、宠物左眼双击、`actions.yml` 的 `screenshot` 动作和 `keyboard_shortcut` 全局热键均可立即触发 Vision 分析。
- 默认 `R2` 绑定为立即截图，默认热键为 `CommandOrControl+Alt+S`。
- 截图记录升级为结构化存储，保存分析状态、摘要和上下文，方便后续检索与摘要注入。
- 多显示器截图按虚拟桌面坐标排序拼接，避免左右屏顺序错乱。

**小游戏**
- 新增可玩的 Snake 迷你游戏切片（`game` 窗口、`game_engine.js`、`GameDef` schema）。
- 面板可启动内置「毛线球大作战」，游戏中宠物进入 `GamePlay` 状态，结束后根据胜负切换表现。
- 新增小游戏配置校验，限制网格、速度、胜利长度和主题枚举，防止异常配置卡死或越界。

**Token 与工具观测**
- AI 调用开始记录 token 用量到 `~/.bitcat/logs/token_usage.jsonl`，并聚合最近会话到 `token_sessions.json`。
- 设置窗口新增「用量」视图，展示今日汇总、最近 session、Chat/Vision/ScreenSummary/MemoryAggregation 分类统计。
- Agent 工具调用新增运行时事件：计划、完成、失败、被阻止等状态可推送到气泡窗口。
- 工具事件审计日志写入 `~/.bitcat/logs/tool_events.jsonl`，便于排查工具链行为。

**气泡与交互**
- 气泡窗口支持手动拖拽调整大小，并保留用户手动尺寸偏好。
- 气泡可在 AI 调用工具期间展示工具状态，性能类工具（如舞蹈）会有阶段提示。
- 系统托盘右键菜单文案优化，截图、折叠、置顶、设置等入口更清晰。

**设置与外观**
- 设置窗口进行视觉打磨，新增本地字体资源，信息层级和表单布局更精致。
- 设置窗口动作编辑器支持 `screenshot` 动作类型和键盘热键字段。

### 修复

- 修复气泡手动 resize 后定位和尺寸偏好丢失的问题。
- 修复气泡在工具调用期间过早结束流式状态的问题。
- 修复气泡在多显示器环境中的放置和宠物遮挡问题。
- 修复贴边吸附只支持左右边的问题，扩展为四边吸附。
- 修复默认 TTS 行为：默认关闭，并尊重 `tts_enabled` 设置。
- 修复舞蹈 repeat 步骤未被正确播放的问题，并放大默认舞蹈动作幅度。
- 修复 Vision 结构化状态的 JsonSchema 生成问题，避免 `oneOf` 兼容性风险。
- 修复无 API key 的配置测试在 CI 中失败的问题，改为优雅跳过。
- 修复 pre-commit hook 对未暂存 Rust 文件也跑 fmt 的问题。

### 变更

- ActionBus 归一化三路输入，手柄、面板、快捷键等动作走统一分发路径。
- Agent 工具参数 schema 改为由类型派生，减少手写 JSON schema 样板。
- Vision、屏幕摘要、记忆画像改为走 rig extractor 的结构化输出路径，并移除旧 extractor fallback。
- 宠物动画引擎支持非均匀帧时长、瞬态 repeat 和 fallback 状态。
- 日志输出进一步规范化，降低聊天、截图、ActionBus 等高频路径噪声。
- `play_dance` / `perform_dance` 的 schema 文案收敛，减少 prompt token 占用。

### 工具链

- portable zip 打包统一迁移到 `xtask package-portable`，`make dist` / `make dist-upx` / Release workflow 共用同一条 Rust 路径。
- `make test-core` / `make test-fast` / `make test-app` / `make test` 统一委托 `xtask`，兼容 PowerShell/cmd/Git Bash。
- `make run` 标准化，日常运行优先通过 Makefile。
- 新增/更新 cargo-husky、nextest、提交信息规范和 Windows SDL2 构建说明。

### 文档

- 新增用户指南：AI 对话、配置、舞蹈、手柄、入门、截图、排障。
- 新增 grep-first 记忆检索取舍说明，明确不把 Embeddings / Vector RAG 作为当前主线。
- 新增 structured vision cleanup、rig capability roadmap、tool runtime、动画优化和小游戏计划文档。
- 新增 Steam 桌宠竞品分析、代码审查报告、临时产物目录约定。
- 为 core/app 源文件补齐模块文档和公共 API 注释。

---

## [0.1.0] - 2026-05-13

首个公开版本。

### 新增

**舞蹈系统**
- AI 工具调用生成舞蹈定义（`create_dance` tool）+ YML 持久化到 `~/.bitcat/dances/`
- 前端 dancePlayer 播放器：按时间轴切换 sprite 动作帧（jump/spin/wave/shake/idle），支持循环和时长参数
- 手柄 Y 键 / Panel 按钮直接触发舞蹈，播放期间自动暂停截图管线
- 窗口级动画（screen-ratio 相对坐标，不再依赖绝对像素）

**记忆与画像**
- 两层存储记忆系统：短期滚动窗口（默认 20 条）+ 长期 AI 聚合画像（`~/.bitcat/memory/chat_summary.json`）
- 用户画像配置 `config/user.yml`：显式声明 name/role/preferences，优先于自动聚合结果
- 截图原始分析记录注入 prompt（最近 10 条），屏幕活动摘要定时总结并注入上下文

**设置系统**
- 独立设置窗口（Tauri 多窗口）：按键绑定编辑、按钮目录展示、app_settings 运行时覆盖层
- 按键绑定支持未绑定状态可视化，button_catalog 展示完整手柄按钮集
- 配置文件嵌入 exe 二进制 + 多路径查找（exe 同目录 → CWD → 项目根目录）

**语音合成**
- Windows SAPI TTS 语音合成，AI 回复完成后自动朗读

**吸附增强**
- 吸附预览（拖近边缘时实时预览竖条形态）+ Crossfade 平滑过渡动画
- snap_edge 状态同步：吸附/展开/折叠状态在多窗口间一致
- 多层发光效果 + hover 热区扩展 + 品牌色统一

**AI 对话改进**
- 对话消费从手柄循环解耦为独立 `chat_loop` 线程，不再阻塞 80ms tick
- 输入焦点检测（`cmd_enter_chat` / `cmd_exit_chat`）：聊天期间自动锁定截图管线
- Agent max_turns=16 启用多轮工具调用

**工具系统扩展**
- 扩展至 9 个工具：新增 clipboard / foreground / recent_screenshots / create_dance / play_dance
- PermissionHook 安全加固：危险操作（shell/launch/hotkey）需用户确认

**可观测性**
- Agent tracing span：完整记录工具调用链路（输入参数 → 执行 → 输出结果）
- 结构化日志规范（`.claude/rules/logging.md`）：五级定义 + 大文本截断规则 + instrument 指南

### 修复

- **光标残留系列**：用 streaming 标志位彻底消除拖拽后光标残留（4 次递进修复）
- **气泡显示**：第二次不显示（eval 替代 emit_to）、首次创建文本丢失（init 先消费 pending_text）、自动隐藏延长至 15s
- **截图气泡链路**：首次显示文本丢失、WM_MOUSEWHEEL 转发（Win32 Subclass）、键盘滚动兜底
- **语音输入**：文本累积修复（generation 防残留机制）
- **拖拽坐标**：DPI 缩放修正
- **测试期望**：3 个本地测试用例断言值修正
- **Clippy**：全 workspace clippy warning 清零（unblock pre-push）

### 变更

- **配置重构**：yml 文件归入 `config/` 子目录；prompts 全部消除硬编码默认值，单一数据源来自 YAML
- **代码拆分**：lib.rs 和 screenshot.rs 大文件拆分（snap.rs / screenshot_tests.rs 独立）
- **气泡 UI**：CSS 精简 + JS 交互增强（Markdown 渲染 / 滚动 / 点击交互）

### 工具链

- **Git Hooks**：cargo-husky 接入 — pre-commit 做 fmt 检查，pre-push 做 clippy + test（~30s）
- **CI/CD**：GitHub Actions release 工作流 — workflow_dispatch 手动触发、并发控制、checksum、CHANGELOG 自动解析、Tauri 多平台打包
- **测试体系**：insta 快照 / rstest 参数化 / wiremock mock / proptest 属性测试 / Vitest 前端（293 tests passed）
- **Makefile**：重构为统一构建入口（build/release/test-fast/test-core/test-app）

### 文档

- **Roadmap**：重组为 Track A/B/C/D 四轨战略总览，覆盖所有 plan 文档方向
- **设计文档**：
  - 结构化输出设计（rig TypedPrompt 路径：DanceDef / GameDef）
  - Rig 能力升级路线图（Extractor / dynamic_tools / Embeddings RAG）
  - Token 全链路追踪方案
  - 日志体系规范化设计
  - 3D 体素架构方案（Three.js + 组合式部位模型）
  - Prompt Token Budget 分析
  - Vision API 设计文档
- **GDD 系列**：世界观、战斗系统、玩家角色、评分体系、数据架构、社区体系、Hub World 训练场
