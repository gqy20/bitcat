import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

// 生产 game_engine.js 是浏览器端 IIFE，这里对 HUD 接线做源码级回归，
// 防止通用 DOM HUD 再次与 Canvas 或 Arena 专用 HUD 重复显示。
const engineSource = readFileSync(resolve(process.cwd(), 'js/game_engine.js'), 'utf8');
const gameCss = readFileSync(resolve(process.cwd(), 'css/game.css'), 'utf8');
const arenaSource = readFileSync(resolve(process.cwd(), 'js/games/arena.js'), 'utf8');
const gomokuSource = readFileSync(resolve(process.cwd(), 'js/games/gomoku.js'), 'utf8');
const panelConfig = readFileSync(resolve(process.cwd(), '../../config/panel_action.yml'), 'utf8');
const minigameSource = readFileSync(resolve(process.cwd(), '../../core/src/minigame.rs'), 'utf8');

function updateHudSource() {
  const start = engineSource.indexOf('function updateHud()');
  const end = engineSource.indexOf('function tick(', start);
  expect(start).toBeGreaterThanOrEqual(0);
  expect(end).toBeGreaterThan(start);
  return engineSource.slice(start, end);
}

describe('Game HUD regression', () => {
  it('uses only the Canvas HUD for Battle', () => {
    const updateHud = updateHudSource();

    expect(updateHud).toContain("classList.toggle('battle-active', isBattle)");
    expect(updateHud).toContain('if (isBattle)');
    expect(updateHud).not.toContain('instanceof BattleEngine');
    expect(gameCss).toMatch(/body\.battle-active\s+\.hud\s*\{\s*display:\s*none;/);
  });

  it('keeps Gomoku status solely in its Canvas panels', () => {
    const updateHud = updateHudSource();
    const genericWrite = updateHud.lastIndexOf('titleEl.textContent = engine.config.title');
    const gomokuBranch = updateHud.indexOf('if (isGomoku)');

    expect(gomokuBranch).toBeGreaterThanOrEqual(0);
    expect(gomokuBranch).toBeLessThan(genericWrite);
    expect(updateHud).toContain("classList.add('gomoku-active')");
    expect(updateHud).toContain("titleEl.textContent = engine.config.title");
    expect(gameCss).toMatch(/body\.gomoku-active\s+#length\s*\{\s*display:\s*none;/);
    expect(gomokuSource).not.toContain('hudText()');
  });

  it('reveals the generic HUD only after its first real update', () => {
    const updateHud = updateHudSource();
    const genericWrite = updateHud.lastIndexOf('titleEl.textContent = engine.config.title');
    const reveal = updateHud.lastIndexOf("classList.add('hud-ready')");

    expect(gameCss).toMatch(/\.hud\s*\{[^}]*display:\s*none;/s);
    expect(gameCss).toMatch(/body\.hud-ready\s+\.hud\s*\{\s*display:\s*block;/);
    expect(genericWrite).toBeGreaterThanOrEqual(0);
    expect(reveal).toBeGreaterThan(genericWrite);
  });

  it('routes Arena through its dedicated HUD before generic writes', () => {
    const updateHud = updateHudSource();
    const genericWrite = updateHud.lastIndexOf('titleEl.textContent = engine.config.title');
    const arenaBranch = updateHud.indexOf('if (isArena)');

    expect(arenaBranch).toBeGreaterThanOrEqual(0);
    expect(arenaBranch).toBeLessThan(genericWrite);
    expect(updateHud).not.toContain('--arena-');
    expect(engineSource).toContain('data-arena-combo');
    expect(engineSource).toContain('data-arena-ai');
    expect(engineSource).toContain('data-arena-assist');
    expect(arenaSource).toContain('comboLabel:');
    expect(arenaSource).toContain('aiIntentLabel:');
    expect(arenaSource).toContain('assistLabel:');
    expect(arenaSource).not.toContain('metaLabel:');
  });

  it('keeps the Arena background only in CSS and removes dead pseudo HUD rules', () => {
    expect(gameCss).toMatch(/body\.arena-active\s*\{[^}]*temple-arena\.png/s);
    expect(arenaSource).not.toContain('ARENA_BACKGROUND_URL');
    expect(arenaSource).not.toContain('createImageBackdrop');
    expect(arenaSource).not.toContain('new THREE.TextureLoader');
    expect(gameCss).not.toMatch(/var\(--arena-(?:left|right|timer)/);
    expect(gameCss).not.toContain('content: none');
  });

  it('places the overlay above the Arena HUD', () => {
    const arenaHud = gameCss.match(/body\.arena-active\s+\.arena-hud\s*\{([^}]*)\}/s)?.[1];
    const overlay = gameCss.match(/\.overlay\s*\{([^}]*)\}/s)?.[1];
    const arenaZ = Number(arenaHud?.match(/z-index:\s*(\d+)/)?.[1]);
    const overlayZ = Number(overlay?.match(/z-index:\s*(\d+)/)?.[1]);

    expect(arenaZ).toBeGreaterThan(0);
    expect(overlayZ).toBeGreaterThan(arenaZ);
  });

  it('keeps the Snake panel and browser fallback title aligned', () => {
    expect(panelConfig).toContain('label: 单词贪吃蛇');
    expect(engineSource).toContain("title: '单词贪吃蛇'");
    expect(engineSource).not.toContain("title: '毛线球大作战'");
  });

  it('keeps the Battle panel entry name aligned with the internal game title', () => {
    expect(panelConfig).toContain('label: 守护召唤战');
    expect(minigameSource).toContain('title: "守护召唤战".into()');
  });
});
