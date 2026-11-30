# BitCat 剩余路线图

> **范围**：只记录未实现、未完成或待决策事项。已完成事项从本文删除，结果写入 [CHANGELOG.md](../CHANGELOG.md)；当前架构写入 `docs/architecture/`；详细设计写入 `docs/plan/`。
>
> **最后复审**：2026-11-29，基线 `a798b20`。
>
> **产品原则与验收标准**：[docs/product/design-spec.md](product/design-spec.md)。roadmap 只回答“接下来做什么、为什么优先、怎样算完成”，不重复产品原则、实现现状或历史验证。

## 状态定义

- **待办**：范围明确，尚未开始。
- **进行中**：已有实现或正在推进，但验收未完成。
- **阻塞**：缺少外部条件或前置决策。
- **条件触发**：达到数据、规模或风险阈值后再排期。
- **后置**：当前发布闸门不需要，暂不投入。

---

<a id="release-gates"></a>
## 发布闸门总览

| 闸门 | 目标 | 退出证据 |
|---|---|---|
| **Steam Demo** | 在干净 Windows 环境提供可信、可离线游玩、可重复重开、进度可恢复的核心切片 | 可信开关真实生效；Invasion 真机 smoke 全通过；统一游戏结果账本可用；数据权利与收权路径闭环；Demo 包可上传并启动 |
| **Early Access** | 让本地成长、成就和 Steam 进度形成长期闭环 | 成长解锁不绕过权限；Achievements/Stats/Cloud 幂等同步；Agent Watch 真实链路稳定 |
| **Demo / EA 之后** | 在核心循环成立后扩展内容、创作工具和渲染能力 | 以真实使用数据决定扩展顺序，不提前堆叠系统 |

**当前最短路径**：Invasion 真机收口 → 数据权利与收权 → Steam Demo 包 → 成长与 Steam 进度；通知免打扰与 Agent Watch 真实开关回归并行收口。

---

<a id="p0-steam-demo"></a>
## P0 — Steam Demo

<a id="p0-01"></a>
### P0-01 通知免打扰与 Agent Watch 开关真机回归（D3 / F3）

- **状态**：进行中
- **剩余范围**：
  - 游戏或全屏状态下，通知岛降级为静默计数，退出后恢复；默认保持静音。
  - 在普通模式真实关闭 Agent Watch，确认 hook 不再进入会话/日志/浮窗/宠物状态，重启后保持关闭。
  - 复核诊断关闭期间非阻塞日志队列的有界 drain，不无限期继续落盘。
- **验收**：通知不会打断游戏或全屏操作；普通模式关闭看管后没有新增会话诊断；重新开启可恢复；诊断重新开启后继续记录。
- **依赖**：[产品设计规范](product/design-spec.md) §1、§5、§6。

<a id="p0-02"></a>
### P0-02 设置页信息架构与成本可信度（F1 / D3）

- **状态**：待办
- **剩余范围**：
  - 按统一计数规则清理用户区控件，包含动态猫咪预设和卡片式按钮，使总数 ≤20。
  - 首屏直接回答权限、记忆、本月金额、最近行为四个疑问。
  - 成本页区分 token 用量与金额；无法取得可靠价格时明确显示“无法估算”，不伪造金额。
  - 新增控件必须同步移除或移入专家模式。
- **验收**：静态与动态控件计数均通过预算；首屏四问各有明确答案；金额展示可解释来源和缺失状态；设置页没有重复入口。
- **依赖**：[产品设计规范](product/design-spec.md) §2、§3、§4。

<a id="p0-03"></a>
### P0-03 Invasion 真机收口（D4 / D6）

- **状态**：进行中
- **剩余范围**：
  - 在真实 Windows 桌面与 8BitDo 手柄上执行完整 smoke checklist。
  - 在 CI 或可用 WebView2 的测试环境执行投影 IPC 测试；本机 MockRuntime 当前报 `STATUS_ENTRYPOINT_NOT_FOUND`。
  - 验证真实 AI `start_game(kind=invasion)` 启动路径。
  - 继续调整目标反馈和敌人节奏，确保无 API Key 时核心玩法仍可完整游玩。
- **验收**：[Invasion Demo Smoke Checklist](release/invasion-demo-smoke-checklist.md) 全部勾选，并记录 build、Windows 版本、输入设备和失败复现；投影不包含 reminder message、raw hook 或记忆正文。
- **依赖**：P0-01 的通知与权限边界。

<a id="p0-05"></a>
### P0-05 数据权利与权限收回（D3）

- **状态**：待办
- **剩余范围**：
  - 为 memory、screenshots、camera、logs、points、reminders、Agent Watch 数据提供统一的查看、导出和删除入口。
  - 明确硬删除或软删除语义，并在删除后验证结果。
  - 将“全部收权”压缩到 ≤2 次点击内实际生效，不要求额外保存。
  - 保留诊断包导出，但不把它当作完整数据权利入口。
- **验收**：每类数据都能定位、导出、删除；删除后 UI 与实际文件一致；重启后仍保持收权；敏感数据不会进入 Steam Cloud 默认同步集。
- **依赖**：[产品设计规范](product/design-spec.md) §3.6、§6。

<a id="p0-06"></a>
### P0-06 发布前依赖维护

- **状态**：进行中
- **剩余范围**：处理开放 Dependabot PR；优先修复 CI 失败项，审查全绿项是否与当前 API 用法兼容。
- **验收**：发布候选分支没有未解释的依赖 CI 失败；升级后完整 CI、Demo smoke 和打包通过；无法升级的依赖有明确原因与回退路径。

<a id="p0-07"></a>
### P0-07 SteamPipe 与 Demo 上传链路（D1 / D2）

- **状态**：阻塞
- **剩余范围**：
  - 获取 BitCat 专属 AppID、Partner/depot 配置和上传凭据。
  - 生成 Demo depot staging、上传清单和 VDF，支持 default / beta / internal。
  - 排除 `.env`、密钥、PDB、测试产物和开发配置。
  - 验证 Steam 客户端存在、缺失 AppID、缺少 DLL 三种模式。
- **验收**：Demo build 可上传到测试分支并由 Steam 客户端启动；上传清单可审查；仓库和产物中无凭据或开发数据。
- **阻塞**：Steam 后台权限与 AppID/depot 决策。

<a id="p0-08"></a>
### P0-08 商店披露、素材与干净机验收（D5 / D6）

- **状态**：待办
- **剩余范围**：
  - 定稿运行时 AI、外部服务、截图/摄像头、记忆与工具权限披露。
  - 制作 capsule、截图、预告片、长短描述、标签和系统需求。
  - 在干净 Windows 用户目录执行首次向导、AI fallback、游戏、数据清理和重启验证。
  - 商店承诺逐条对应实际 UI 与 build 行为。
- **验收**：[Demo Smoke Checklist](release/demo-smoke-checklist.md) 全部通过；商店页、隐私/AI 披露、设置页和实际 build 一致；不把未完成的数据权利或金额统计写成已具备。
- **依赖**：P0-01、P0-03、P0-05 至 P0-07。

---

<a id="p1-early-access"></a>
## P1 — Early Access

| ID | 任务 | 剩余范围 | 验收 | 依赖 |
|---|---|---|---|---|
| **P1-01** | 成长与能力解锁（B7） | 接入成长上下文和低风险能力 overlay；优先外观、动作和游戏内容 | 边界等级有测试；解锁不绕过用户权限；用户能理解“为什么解锁”和“如何关闭” | 无 |
| **P1-02** | Steam Achievements / Stats / Cloud（D2） | 稳定 ID 映射、离线队列、重启重试、幂等解锁；Cloud allowlist | 断网期间事件不丢；重启后不重复解锁；Cloud 默认排除 memory/screenshots/camera/logs/Agent Watch | P0-05 |
| **P1-03** | Agent Watch 监听可靠性（E1） | JSONL watcher、PID 存活检测、五类连接器真实宿主端到端回归 | hook 丢失、compact、ESC、进程异常退出时可纠正 stuck 状态；hook 与 watcher 同报不抖动；安装/修复幂等 | 无 |
| **P1-04** | Agent Watch 入口与交互收敛（E2） | 决定 panel 页签还是保留浮窗；按会话静音、用户置顶、Start/Select 手柄映射 | 同一会话 ack 状态一致；静音不隐藏任务；置顶重启保留；game/panel 可见时手柄事件不串台 | P0-01 |
| **P1-05** | Agent 窄控制与审计（E3） | 聚焦终端前端；打开目录/聚焦终端审计；其余控制动作先过产品准入 | 每个动作有工作区、来源、确认要求、结果和耗时；失败有反馈；远程 viewer 不能控制外部 Agent | P1-03 |
| **P1-06** | 远程心跳与项目历史（E4） | 用户可配置远程失联阈值；B5 项目/会话短摘要召回 | 多 repo/多设备不串会话；超阈值显示连接中断且不计运行徽章；恢复后状态正确；摘要可 grep，不存 raw hook | P1-03 |
| **P1-07** | Invasion 内容深度 | 每日防守、连击里程碑、敌人节奏和更多目标组合 | 连续游玩仍有目标变化；失败后可快速重开；新增内容不暴露隐私正文 | P0-03、P1-01 |

详细设计：[Agent Watch 计划](plan/claude-code-agent-watch.md)、[成长系统计划](plan/progression-capability-unlock.md)。

---

<a id="p2-followups"></a>
## P2 — Demo / EA 后打磨

| ID | 任务 | 剩余范围 | 验收 / 触发条件 |
|---|---|---|---|
| **P2-01** | GameDef 预设与 `perform_game`（A2） | GameDef 跨重启保存/加载/删除、用户预设、AI 结构化提交与校验 | 非法定义在开窗口和发积分前拒绝；有版本/迁移策略；不生成任意代码 |
| **P2-02** | 前端交互第三批 | 长通知可读性、Agent Watch 空态/折叠/刷新新鲜度、通知队列控制、Pet Inbox 异步状态真实性、宠物点击延迟与可发现性、语音焦点争抢 | 键盘/手柄/鼠标路径一致；失败状态不伪装成功；无重复信息；通过 [前端设计规范](DESIGN.md) |
| **P2-03** | 记忆候选压缩与按需召回（B5） | 减少默认上下文、候选压缩、Agent Watch 项目摘要召回 | 真实 token 日志证明上下文预算改善；召回仍可解释、可 grep |
| **P2-04** | 提醒与通知打磨（B6） | 批量到期、失败诊断、费用/频率门控、是否开放 complete/snooze 工具 | 同时到期不阻塞操作；失败可定位；AI 润色费用有上限 |
| **P2-05** | 宠物资源包发布打磨 | 用户目录加载、资源诊断、体积预算、外部包/DLC 分层 | 自定义包失败有明确 UI；bundled 清单与包体预算可审查 |
| **P2-06** | 音乐响应舞动 | 状态机、fake source 诊断、节奏/静音/强拍/高潮回落 | 有可重复调试数据和真实设备回归 |
| **P2-07** | 常驻资源复审 | 按 `resource_usage.jsonl` 决定下一轮窗口、WebView、轮询和内存优化 | 有连续代表性样本；优化前后资源指标可比较 |
| **P2-08** | 观察提示（plan-only） | ObservationHint / Store、截图观察与设置页审查 | 先完成设计准入和隐私边界，再进入实现 |

---

<a id="conditional"></a>
## 条件触发

### C-01 F2 第二轮使用审计

- **触发条件**：至少两周代表性日常数据，且排除 `test-model` 等测试来源。
- **剩余范围**：修正 `--days` 时间基准、数据目录参数、缺失文件语义；游戏库打开率必须有真实埋点，否则删除该指标。
- **验收**：报告区分“样本不足”和“从未使用”；产出可执行的“砍 / 藏 / 留”清单。

### C-02 工具 token 预算与 dynamic tools（B4）

- **触发条件**：真实日志显示固定 schema 或上下文注入成为明显成本/延迟瓶颈。
- **剩余范围**：评估 schema 预算、显式能力包或 dynamic tools。
- **验收**：有前后对比数据；feature flag 可回滚；不引入关键词意图分类。

### C-03 AgentReaction 日志与本地决策模型（B8）

- **触发条件**：先完成 AgentReaction 输入/输出 JSONL；语料达到数千条后，再评估本地模型。
- **剩余范围**：日志 schema、复盘查询、测评集；本地模型仅在准确率、隐私和成本收益明确后集成。
- **验收**：标签来自真实 Extractor 输出；测评线达成；更新 [design-tradeoffs.md](architecture/design-tradeoffs.md) 后再实施。

---

<a id="deferred"></a>
## 后置与明确不做

以下事项当前不阻塞 Demo / EA，只有在前置闸门完成且重新评估后才恢复：

- **A3 内容生态**：更多游戏、舞蹈编辑器、Workshop、上下文驱动工具选择。
- **C1 / C2 / C3 渲染升级**：桌宠 3D 体素化、Three.js Points、3D 舞蹈与游戏生成。
- **E4 SSH 编排**：当前不把手工 sidecar 扩展成自动 SSH 部署；先验证远程看管价值。
- **DLC / Workshop 商业化**：见 [Steam DLC 策略](plan/steam-dlc-strategy.md)。
- **俯视 RPG / 营地 / 地牢**：见 [topdown RPG 计划](plan/topdown-rpg-ai.md)，当前不作为主玩法。
- **完整 Agent 控制面**：不做通用远程遥控；只保留 P1-05 的窄动作与审计。

---

<a id="decisions"></a>
## 待决策与外部阻塞

| 决策 | 需要谁 / 什么 | 影响 |
|---|---|---|
| Agent Watch 是否进入 panel | 产品与交互负责人 | P1-04；决定是否维护重复入口 |
| BitCat AppID、Partner、depot 与上传凭据 | Steam 后台 | P0-07；阻塞 Demo 上传 |
| 买断价格与 API 费用披露 | 产品与商业负责人 | P0-08；需刷新现有市场调研 |
| GameDef / `perform_game` 是否进入 EA | 核心玩法验证结果 | P2-01；不阻塞 Demo |
| Workshop 放在 EA 还是正式版 | Demo / EA 留存数据 | 后置内容生态 |

---

<a id="dependencies"></a>
## 关键依赖

```text
P0-01 通知免打扰 ───────────→ P0-03 / P0-08
P0-03 Invasion 真机 ────────→ P1-07 内容深度
P1-01 成长 ─────────────────→ P1-02 Steam Stats / Cloud
P0-05 数据权利 ────────────→ P1-02 Cloud allowlist → P0-08 商店披露
P0-06 依赖维护 ────────────→ P0-07 / P0-08 发布候选
P1-03 监听可靠性 ──────────→ P1-04 / P1-05 / P1-06
真实使用样本 ─────────────→ C-01 F2 复审 → P2 功能砍藏留
AgentReaction 日志 ───────→ C-03 本地模型评估
```

---

## 维护规则

1. 任务完成后从 roadmap 删除，把结果写入 CHANGELOG；不要保留 Done 行。
2. 当前实现、数据流和技术栈写入 `docs/architecture/`，不在 roadmap 复述。
3. 详细方案写入 `docs/plan/`，roadmap 只保留优先级、剩余范围和验收标准。
4. 新增任务必须写清“为什么现在做”和“怎样算完成”；没有验收标准的想法先留在研究文档。
5. 每次发布闸门变化时更新本文顶部复审日期，并检查所有 inbound 链接。
