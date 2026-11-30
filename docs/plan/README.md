# Plan 索引

`docs/plan/` 只保留仍需要决策、实现或持续打磨的计划。已经落地的阶段性方案移入 `docs/plan/archive/`，作为历史设计、实现索引和回归检查材料。

> **2026-11-29 校准**：优先级以 [roadmap 的 P0 — Steam Demo](../roadmap.md#p0-steam-demo) 为准；用户界面按 [产品规范](../product/design-spec.md) 的 4+1 分区与控件预算验收。旧计划里的新增 tab、全屏反馈和功能规模需要重新过准入清单，不能直接作为实现指令。

## 活跃计划

| 文档 | 状态 | 下一步 |
|------|------|--------|
| [minigame-system.md](minigame-system.md) | Phase 1 已完成；内置游戏启动与 AI `start_game` 工具已落地 | 收敛 GameDef 持久化、分数持久化、AI 生成游戏配置；`perform_game` 仍是未来扩展 |
| [game-direction-review-2026-05.md](game-direction-review-2026-05.md) | 方向评估已形成；Invasion MVP 已落地 | 优先完成 Invasion 真机回归与 Demo 玩法收尾；完整 RPG / 3D 继续后置 |
| [pet-asset-packaging.md](pet-asset-packaging.md) | v2 打包已落地；15 个原版猫包 + 11 个像素试用包，默认 `cat-pixel-tabby` | 补资源包体积预算、用户目录加载和资源诊断 |
| [progression-capability-unlock.md](progression-capability-unlock.md) | 积分/等级/成就第一片已落地；能力解锁主线仍活跃 | 把现有 `points` 体系与成长上下文、权限 gate、商店/每日任务计划对齐 |
| [music-reactive-dance-research.md](music-reactive-dance-research.md) | 第一版可用，舞感状态机仍活跃 | 扩展音乐状态机、fake source 模式、后端特征字段和调参入口 |
| [claude-code-agent-watch.md](claude-code-agent-watch.md) | 五类连接器与本地/远程只读看管 MVP 已落地，Phase 2 活跃 | 补 JSONL watcher、PID 存活、真实宿主联调、panel 收敛和控制动作审计 |
| [observation-hints.md](observation-hints.md) | 设计草案，未开始实现 | 先做 ObservationHint / ObservationHintStore，再接入截图观察和设置页审查 |
| [steam-dlc-strategy.md](steam-dlc-strategy.md) | 规划中，未开始 | Steam 免费本体 + DLC 捆绑包策略，内容分割与技术实现 |
| [topdown-rpg-ai.md](topdown-rpg-ai.md) | 规划中，未开始 | 俯视角 RPG + AI NPC 对话 / AI 关卡生成，Phase 1 MVP |
| [3d-architecture.md](3d-architecture.md) | 规划中，未开始 | 等 2D 桌宠/游戏主线稳定后再评估 Three.js/voxel 迁移 |

## 阶段完成后的打磨队列

这些项主体已经落地，不再作为“从零实现”的活跃计划；但仍有体验、诊断或产品化收尾，需要在对应文档中继续跟踪。

| 领域 | 已完成 | 需要打磨 | 跟踪位置 |
|------|--------|----------|----------|
| 程序化提醒与顶部通知 | create/list/cancel 工具、scheduler、顶部通知、提示音、AI 提醒润色 | 真实使用后的费用/频率门控、批量到期体验、失败诊断、是否暴露 complete/snooze 工具 | [../roadmap.md](../roadmap.md#p2-followups) P2-04 |
| Agent Watch | 五类连接器、Remote LAN ingest/viewer、浮动任务栈、顶部通知 | JSONL watcher、PID 存活检测、代码片段级预览、panel 收敛、按会话静音/置顶 | [claude-code-agent-watch.md](claude-code-agent-watch.md) |
| 工具运行时 | 生命周期事件、bubble 状态 UI、审计日志、首轮 schema 压缩 | 真实 token 统计驱动的 schema 预算、能力包/dynamic tools 是否值得启用 | [../roadmap.md](../roadmap.md#conditional) C-02 |
| grep-first 记忆 | JSONL/id/软删除/search_memory 主链路 | 默认上下文瘦身、候选压缩、Agent Watch 项目摘要召回 | [../roadmap.md](../roadmap.md#p2-followups) P2-03 |
| AI 启动内置游戏 | `start_game(kind)` 工具、game request bridge、ActionBus 内置游戏映射、统一结果账本 | GameDef 持久化、AI 生成/配置游戏参数 | [minigame-system.md](minigame-system.md) |
| 积分与成就薄片 | `core/src/points.rs`、points JSONL/状态、设置页展示、对话/游戏/舞蹈/观察等奖励 hook | 能力解锁上下文、权限 gate、商店、每日任务、心情系统 | [progression-capability-unlock.md](progression-capability-unlock.md) |
| v2 宠物资源包 | v2 manifest loader、默认 `cat-pixel-tabby`、15 个原版猫包 + 11 个像素试用包 | bundle 体积预算、外部用户目录加载、资源诊断和发布分层 | [pet-asset-packaging.md](pet-asset-packaging.md) |
| 音乐响应舞动 | WASAPI/fake source 到 sprite-only 音乐表演链路 | 舞感状态机、后端特征字段、调参入口、静音/强拍/高潮回落表现 | [music-reactive-dance-research.md](music-reactive-dance-research.md) |

## 已归档

| 文档 | 归档原因 |
|------|----------|
| [archive/pet-animation-visual-roadmap.md](archive/pet-animation-visual-roadmap.md) | 前端真实状态机测试、语义状态帧、表演优先级和 idle variants 主线已落地或被 v2 资源包主线取代 |
| [archive/pet-spritesheet-manifest.md](archive/pet-spritesheet-manifest.md) | v1/v2 迁移设计已完成；当前代码已进入 v2-only 资源包模式 |
| [archive/token-tracking.md](archive/token-tracking.md) | Token 明细、会话汇总和设置页统计已落地 |
| [archive/logging-standardization.md](archive/logging-standardization.md) | 第一轮日志规范化已完成，剩余作为回归检查基线 |
| [archive/rig-pet-semantic-events.md](archive/rig-pet-semantic-events.md) | PetEvent、PetEventBus、MoodPolicy、AgentReaction 和事件诊断已落地 |
| [archive/structured-output-design.md](archive/structured-output-design.md) | 舞蹈 tool-native 结构化参数已落地；游戏部分已拆到活跃 minigame 计划 |
| [archive/rig-capability-roadmap.md](archive/rig-capability-roadmap.md) | P0/P1.5/宠物语义事件主线已完成；剩余方向已并入活跃计划或 roadmap |
| [archive/remote-agent-monitor.md](archive/remote-agent-monitor.md) | Remote Agent Watch LAN ingest/viewer MVP 已落地；用户说明转入 `docs/guide/remote-agent-watch.md` |

归档不是删除：后续需要查设计取舍、实现阶段或历史背景时，仍优先引用 archive 中的原文。
