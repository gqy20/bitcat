# Invasion Demo Smoke Checklist

Use this checklist after changing `Desktop Invasion`, game input routing, or points/achievement recording. Run it after the D1 permission gate smoke pass so the Demo build is already in a known permission state.

## Launch Paths

- [ ] Start Invasion from the panel action.
- [ ] Start Invasion through AI `start_game(kind=invasion)`.
- [x] Start Invasion through `cmd_start_invasion` in a debug/dev build.
- [x] Restart the app and start Invasion again without stale game state.

## Input Paths

- [ ] Keyboard arrows or WASD move the player.
- [ ] Keyboard confirm/primary attack guards the nearest enemy.
- [x] Keyboard cancel exits the round.
- [ ] 8BitDo D-pad moves the player.
- [ ] 8BitDo A/primary attack guards the nearest enemy.
- [ ] 8BitDo B/cancel exits the round.
- [ ] Game input capture releases after win, lose, and cancel.

## Gameplay Feedback

- [ ] Enemy spawn warning ring is visible.
- [ ] Threat line points from enemy to its target.
- [ ] Guard success shows score/combo feedback.
- [ ] Stolen targets visibly dim and log a `target stolen` event.
- [ ] HUD shows safe targets, defeated count, combo, and remaining seconds.
- [ ] Win overlay appears after the required defended count.
- [ ] Lose overlay appears after enough targets are stolen.
- [x] Starting three rounds in a row does not leave old enemies, effects, or input state.

## Projection Safety

- [ ] Runtime projection loads safe titles only.
- [ ] Long-term memory content appears only as short titles.
- [ ] Reminder message bodies are not exposed to the game.
- [ ] Agent Watch raw hook payloads are not exposed to the game.
- [ ] Fallback projection is used when IPC projection fails.

## Points And Logs

- [x] Starting Invasion writes `GamePlayed` and `InvasionPlayed`.
- [ ] Winning Invasion writes `GameWon` and `InvasionWon`.
- [ ] Flawless win writes `InvasionFlawlessWin`.
- [x] `cmd_game_end` logs result, score, game type, and Invasion details.
- [ ] Frontend logs include spawn, guard success, target stolen, and finish metrics.
- [ ] Settings points view displays the new Invasion event labels.

## 2026-11-29 真机记录

- 生产 debug build、Windows 11、键盘事件与 `cmd_start_invasion` IPC：连续三局启动/取消/状态清理通过。
- 未结束旧局时直接重开：旧局自动记 `restarted` cancel，宠物窗口恢复，新局独立启动。
- 关闭 game 窗口：自动记 `window_closed` cancel。
- 统一账本：三局各一条 `user_cancel`；同 run 重复结束幂等且不新增记录/积分；冲突载荷拒绝。
- 仍待验收：实体 8BitDo 按键、真实 AI `start_game`、完整胜负 overlay、投影 IPC 的 MockRuntime（本机 WebView2 `STATUS_ENTRYPOINT_NOT_FOUND`）。

## Failure Notes

For each failed checkbox, record:

- Commit or build identifier.
- Launch path used.
- Input device used.
- `cmd_game_log` / app log excerpts around the round.
- Whether runtime projection or fallback projection was used.
