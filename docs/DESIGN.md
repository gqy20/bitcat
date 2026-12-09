# BitCat 前端设计契约

> 状态：baseline（2026-11-28）
> 适用范围：`app/frontend` 的生产 HTML、CSS、JavaScript，以及 Tauri 窗口的展示层。
> 本文规定“怎么实现”；产品目标、入口预算和验收理由仍以 [产品规范](product/design-spec.md) 为准。

## 1. 文档分层

| 文档 | 职责 | 是否事实源 |
|---|---|---|
| [产品规范](product/design-spec.md) | 三时刻模型、四个疑问、入口预算、文案与权限边界 | 产品决策 |
| 本文 `docs/DESIGN.md` | 前端 token、组件配方、布局、交互与检查 | 前端实现 |
| [文字规范](design/typography.md) | 字号、字重、行高和文字角色 | 排版数值 |
| [设置页规范](design/settings-pixel.md) | 设置页 4+1 结构、像素主题与控件细节 | 设置页专题 |
| [ui-tokens.css](../app/frontend/css/ui-tokens.css) | 颜色、圆角、控件高度、阴影、动效 token | 可执行视觉值 |
| [typography.css](../app/frontend/css/typography.css) | 文字角色与完整字体样式 | 可执行排版值 |

冲突时按“产品规范 → 本文 → 专题设计文档 → 既有实现”裁决。既有实现不是绕过规范的理由。

## 2. 设计北极星

- **安静的桌面伙伴**：默认低打扰，不用频繁抢焦点、发光、弹跳或大范围动画证明存在。
- **信息一眼可读**：同一信息只保留一个主要视觉表达；摘要、详情和 tooltip 之间不重复正文。
- **状态可解释**：颜色必须配合文字、图标、形状或位置，不能只靠色相。
- **操作靠近对象**：主要动作和破坏性动作放在它影响的对象旁边，不堆到页面角落。
- **紧凑但不拥挤**：panel、Agent Watch、通知和 Inbox 使用明确密度，不把设置页尺寸强压给所有窗口。
- **用户输入受保护**：异步结果、旧轮询和窗口收起不得覆盖新输入、草稿或阅读位置。

## 3. Token 分层

```text
primitive value → semantic token → component role → state
```

组件只消费语义 token，不散写重复颜色、间距、圆角和阴影。

### 3.1 颜色

| 语义 | 当前来源 | 用途 |
|---|---|---|
| canvas / surface | `--bg-*`、`--surface-*` | 主画布、面板、输入和浮层 |
| ink | `--text-main/secondary/muted/faint` | 标题、正文、辅助信息 |
| border | `--line-subtle/normal/strong` | 结构线，不承担主要强调 |
| accent | `--brand`、`--accent-*-rgb` | 品牌、选中和少量关键强调 |
| agent active | `--agent-active` | 正在运行 |
| agent waiting | `--agent-waiting` | 等待用户 |
| agent success | `--agent-success` | 完成 |
| agent danger | `--agent-danger` | 失败、危险操作 |
| agent muted | `--agent-muted` | 安静、禁用、历史状态 |

规则：

- 状态色只表达明确系统状态，不用于装饰。
- 危险操作使用 danger token，但按钮几何与普通按钮一致。
- 焦点环使用 `--focus-ring` 或明确的 `outline`，不把装饰阴影当焦点。
- 新组件不新增第二个品牌强调色。

### 3.2 字体

唯一数值来源是 [typography.css](../app/frontend/css/typography.css)，角色说明见 [文字规范](design/typography.md)。

- 页面标题：`--type-page`
- 分区标题：`--type-section`
- 条目标题：`--type-item`
- 正文：`--type-body`
- 按钮/紧凑正文：`--type-control`
- 辅助信息：`--type-caption`
- 紧凑窗口：`--type-dense-*`
- 游戏展示数字：`--type-game-display`

新组件优先使用 `--font-page`、`--font-section`、`--font-item`、`--font-body`、`--font-control` 等完整样式。禁止在组件里新增局部数值字号、字重和行高。

### 3.3 间距与几何

目标间距刻度：

```text
4 / 8 / 12 / 16 / 24 / 32 / 48 / 64 px
```

- 紧密关系：4–8px
- 控件内部：8–16px
- 面板内部：16–24px
- 区块之间：24–48px

当前圆角 token：

| 用途 | token | 值 |
|---|---|---|
| 小控件、输入、标签 | `--radius-sm` | 6px |
| 普通卡片 | `--radius` | 8px |
| 面板、浮层 | `--radius-lg` | 12px |

胶囊圆角只用于状态标签、筛选和明确的 pill 控件，不用于普通业务卡片。

当前控件高度 token：

| 角色 | token | 值 | 典型用途 |
|---|---|---:|---|
| 主操作 | `--control-h` | 42px | 保存、确认、主 CTA |
| 标准按钮 | `--control-h-sm` | 36px | 表单、工具栏、卡片操作 |
| compact 头部控件 | `--control-h-xs` | 28px | 状态徽标 + 删除等同排控件 |
| 图标按钮 | `--control-h-icon` | 40px | 纯图标操作，必须有 aria-label |

水平 padding 对应使用 `--control-px`、`--control-px-sm`、`--control-px-xs`。同一排的状态徽标和操作按钮必须共享几何 token，不能一个 24px、一个 36px。

### 3.4 阴影与动效

- 常驻面板以表面、边框和间距表达层级，不叠加大范围柔光。
- Modal、Popover、确认框可用一层克制结构阴影，如 `--shadow` 或 `--shadow-raised`。
- 动效使用 `--motion-fast` / `--motion-medium`，只解释状态变化。
- `prefers-reduced-motion` 下关闭非必要动画。

## 4. 组件配方

### 4.1 Button

| 变体 | 语义 | 视觉 |
|---|---|---|
| `primary` | 当前区域唯一主操作 | 实底深色/品牌色，视觉最强 |
| 默认 | 普通操作 | 白底细边 |
| `ghost` | 次操作、低风险操作 | 透明底、弱文字 |
| `danger` | 删除、停止等破坏性或不可逆操作 | danger 色文字/细边，hover 才强化 |

规则：

- 每个可视区域最多一个 primary。
- 按钮文字使用“动词 + 对象”或明确短动词，如“保存设置”“停止提醒”“删除”。
- 加载态保持原宽度，并说明正在执行的动作。
- 同一动作全局只用一个名称和一种图标。
- 正式操作不使用 emoji、字符箭头或 `...` 代替图标。
- 纯图标按钮必须有 `aria-label` 和 tooltip。

### 4.2 Status badge 与 action button

两者是不同的组件角色，即使并排也不应混淆：

- badge 表达“现在是什么状态”，不执行动作；
- button 表达“点击后会发生什么”；
- 并排时共享高度、最小宽度、padding、圆角和字重，只保留语义色差异。

当前 reminder 头部是标准示例：状态和删除共享 `--control-h-xs` / `--control-px-xs`，状态用 success/muted，删除用 danger。

### 4.3 列表与卡片

- 列表项优先使用标题、元信息、分隔线和留白，不自动包装成大卡片。
- 禁止卡片套卡片；次级信息用分组、折叠或分隔线。
- 条目标题、状态和主要操作在同一头部解决，避免操作单独占一行。
- 已完成/已取消条目不显示无意义的活跃操作。
- 长文本允许折行；元信息使用 tooltip 提供完整值，不靠无限省略号。

### 4.4 Dialog / Confirm

- 浅色设置页使用浅色居中卡片，不复用通知岛的深色胶囊外观。
- 标题说明对象，正文说明后果，按钮使用明确动词。
- 危险操作默认聚焦“取消/保留”，Esc 和遮罩点击等价于取消。
- Tab 焦点限制在对话框内，关闭后恢复触发控件焦点。
- 删除文案必须说明“从列表移除、不再触发、无法撤销”等实际后果，不夸大技术范围。

### 4.5 Tooltip、Empty、Error、Loading

- tooltip 只补主视图没有的信息，不重复整张卡片。
- empty 说明为什么为空和合理下一步。
- error 使用三段式：发生了什么、为什么、怎么办。
- loading 使用匹配最终尺寸的骨架，不显示错误的占位数据。

## 5. 窗口 Profiles

| 窗口 | 基准 | 设计重点 |
|---|---|---|
| pet | 128×128 | Canvas 像素动画，透明，低打扰 |
| bubble | 动态高度 | 阅读优先，保护输入和草稿，正文 14px |
| panel | 360×290 | 主视图 1 个主推游戏 + 1 个游戏库；方向键导航；无关闭按钮，失焦/Esc/B 关闭 |
| 游戏库 | panel 二级视图 | 两列、76px 行高、8px 间距；选中态轻量 |
| settings | 1040×720 | 4+1 信息架构；照料时刻；像素主题只覆盖设置页 |
| agent-watch | 紧凑浮动任务栈 | 状态图标 + 文字 + 颜色；chip 只显计数，tooltip 给明细 |
| notification | 顶部通知岛 | 队列、去重、短文本，不重复上下文 |
| pet-inbox | 紧凑待查看列表 | 需要处理的信息优先，元信息只显示一次 |
| game | 透明全屏 | 输入独占；Canvas/DOM HUD 单一来源；结算浮层高于 HUD |

### 5.1 游戏 HUD

- 每种游戏只能有一个实时 HUD 事实源。
- 专用 Canvas HUD 存在时，通用 DOM HUD 要么隐藏，要么只展示不重复的标题/分数。
- 游戏类型切换必须清理 body class；当前正常切换通过重载页面完成。
- 初始化阶段隐藏通用 HUD，首次真实更新后再显示，避免 `Mini Game / 0 / 0` 闪现。
- 结算 overlay 的 z-index 必须高于所有常驻 HUD。

## 6. 交互与无障碍

- 所有功能可通过键盘完成，焦点清晰可见且不被 sticky HUD 遮挡。
- 状态不能只靠颜色；同时提供文字、图标、形状或位置。
- 正文对比度目标 WCAG AA；非文本控件和焦点环至少 3:1。
- 桌面 compact 控件使用 28/36/42px 三档；触摸/网页场景不应直接套用 compact 尺寸。
- 支持中文 IME、200% 文字放大、Windows DPI 缩放和减少动态效果。
- 危险操作靠近对象，确认文案说明实际后果；不引入额外确认层级。

## 7. 内容与信息密度

- 同一信息只保留一个主要视觉表达。
- 标题直接表达对象或任务，不在上方堆同义副标题。
- 用户区零工程术语；完整对照见产品规范 §4.1。
- 数字使用 `font-variant-numeric: tabular-nums`。
- 截图、日志、路径等诊断信息默认折叠或 tooltip，不占主视觉。
- 动画不承载唯一状态说明。

## 8. 检查清单

修改生产前端后至少运行：

```bash
cd app/frontend
pnpm run check:typography
pnpm vitest run
```

涉及 Rust、配置或窗口行为时：

```bash
make test
make build
```

提交前检查：

- [ ] 无重复 DOM id
- [ ] 无局部数值字号/字重/行高
- [ ] 状态不只靠颜色
- [ ] 同一排控件几何一致
- [ ] 主要动作唯一，危险动作有明确后果
- [ ] 键盘焦点、Esc、遮罩关闭行为正确
- [ ] 关键窗口尺寸下手动 smoke：panel 360×290、settings 1040×720、窄设置页、Agent Watch 折叠/展开、游戏开始/结束

## 9. 迁移原则与已知债务

以下问题不在本文创建时一次性重写，但新增组件必须遵守新规则：

- `settings.css` 目前存在重复 `.btn` 定义；后续应收敛到共享 `controls.css`。
- `settings-pixel.css` 应只承担设置页主题和结构覆盖，不重新发明按钮几何。
- 旧组件存在 7/10/14px 等非刻度间距；新组件使用 4px 刻度，旧组件在触碰时逐步迁移。
- 后续增加 `check:design`，把重复 ID、token 使用和关键组件几何变成可执行门禁。

## 10. 变更模板

用户可见改动在提交或 PR 中附产品自检：

```text
## 产品自检（用户可见改动必填）
- 时刻：陪伴 / 互动 / 照料 / 不涉及用户界面
- 四个疑问：本改动让哪个疑问的答案更清晰？
- 预算：控件/入口 变化 = +x / -y
- 文案：新术语是否已进 §4.1 对照表
- 恐慌测试：结论 / 不涉及
```

## 参考

本文的分层方法参考了 [quick-template 的共享设计契约](https://github.com/gqy20/quick-template/blob/main/shared/DESIGN.md)，但保留 BitCat 自己的产品规范、字体、配色和桌面窗口密度，不直接套用网页工作台尺寸。
