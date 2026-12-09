# Agent Watch 会话模型

## 目标

Agent Watch 展示的是**用户需要关注的任务**，不是提供方产生的每一个 session。相同工作区可以同时存在多个真实任务；提供方内部请求不应伪装成用户任务。

## 会话来源

`AgentSessionOrigin` 有三种语义：

- `Interactive`：用户发起的主任务，独立显示。
- `Subagent`：主任务内部的子代理，沿用 `background` 与 `parent_session_id` 聚合。
- `ProviderInternal`：提供方为建议、记忆整理等用途创建的临时会话。

来源只在连接器归一化时判断，前端不识别提供方提示词。

## Codex 内部请求识别

当前 Codex 的 `SessionStart` payload 提供 `source`，`UserPromptSubmit` payload 不提供 origin、parent 或 fork lineage。Codex Desktop 的“下一条消息建议”通过临时 `thread/fork` 创建，并发送固定开头的应用生成提示。

因此 Codex 适配器按以下顺序判断：

1. `SessionStart.source = "fork"` 标记为内部请求；
2. `UserPromptSubmit` 以已知建议或记忆整理提示开头时标记为内部请求；
3. 后续真实用户提示、工具调用、等待或错误会把会话提升为可见；
4. 无法确认时保持 `Interactive`，宁可多显示，也不误隐藏真实任务。

提示词匹配只作为 Codex 适配器的协议兜底，不进入通用 UI 或状态机。

## 可见性与提升

`ProviderInternal` 默认不进入用户快照。以下信号会自动提升：

- 运行过工具；
- `Waiting` 或 `needs_user`；
- `Error`。

来源合并只能提升，不能把已确认的交互任务或子代理降级为内部请求。

## 消费端收口

内部会话在进入以下路径前统一过滤：

- Agent Watch 桌面与远程快照；
- `primary` 选择；
- 数量徽标；
- nudge、通知和宠物事件；
- 宠物 `AgentWork` 忙碌状态。

内部会话仍保留短时间用于诊断，但不参与用户可见状态。

## 持久化与迁移

状态文件使用 `schema_version = 2`。旧版本恢复时：

1. 备份原文件；
2. 将已知 Codex 建议会话迁移为 `ProviderInternal`；
3. 按统一过期规则清理；
4. 写回新版本状态。

未提升的内部请求沉默 30 分钟后清理；提升后的会话使用正常任务生命周期。

## 非目标

- 不按工作区合并真实会话；
- 不在前端按项目名或提示词去重；
- 不因为内部会话隐藏而吞掉等待、错误或工具执行。

## 参考

- Codex `SessionStart` 定义：<https://github.com/openai/codex/blob/main/codex-rs/hooks/src/events/session_start.rs>
- Codex `UserPromptSubmit` 定义：<https://github.com/openai/codex/blob/main/codex-rs/hooks/src/events/user_prompt_submit.rs>
- Codex 建议请求临时 fork 行为：<https://github.com/avenoxai/avenoxbeyin/issues/373>
