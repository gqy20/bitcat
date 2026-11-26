import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import { JSDOM } from 'jsdom';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

function loadPanel() {
  const dom = new JSDOM(
    `<!doctype html>
    <main class="panel">
      <header class="panel-header">
        <div class="heading-group">
          <button class="back-button hidden" id="panel-back" type="button">‹ 返回</button>
          <h1 class="title" id="panel-title">玩一会儿</h1>
        </div>
        <div class="header-actions">
          <span class="hint" id="panel-hint"></span>
          <button class="close-button" id="panel-close" type="button">×</button>
        </div>
      </header>
      <div class="grid" id="grid" role="listbox"></div>
      <div class="feedback hidden" id="panel-feedback" role="status"></div>
    </main>`,
    {
      url: 'http://localhost/panel.html',
      runScripts: 'outside-only',
    },
  );
  const script = readFileSync(resolve(process.cwd(), 'js/panel.js'), 'utf8');
  dom.window.eval(script);
  return dom;
}

const MAIN_ACTIONS = [
  { id: 'invasion', label: '桌面保卫战', icon: '🛡', enabled: true },
  { id: 'gamelib', label: '游戏库', icon: '🎲', enabled: true },
];
const LIBRARY_ACTIONS = [
  { id: 'game', label: '毛线球大作战', icon: '🎮', enabled: true },
  { id: 'memory', label: '翻牌配对', icon: 'M', enabled: false },
  { id: 'catch', label: '接食物', icon: 'C', enabled: true },
];

describe('panel game library', () => {
  let dom;
  let test;

  beforeEach(() => {
    dom = loadPanel();
    test = dom.window.__panelTest;
    test.setActions(MAIN_ACTIONS, LIBRARY_ACTIONS);
  });

  afterEach(() => {
    dom?.window?.close();
  });

  it('main view shows only the primary game and library entry', () => {
    expect(test.currentActions()).toEqual(['invasion', 'gamelib']);
    const cells = [...dom.window.document.querySelectorAll('.cell')];
    expect(cells).toHaveLength(2);
    expect(cells[0].classList.contains('primary')).toBe(true);
    expect(cells[1].classList.contains('secondary')).toBe(true);
    expect(cells[0].querySelector('.description').textContent).toContain('守住桌面');
    expect(dom.window.document.getElementById('panel-title').textContent).toBe('玩一会儿');
    expect(dom.window.document.getElementById('panel-back').classList.contains('hidden')).toBe(true);
  });

  it('game library entry swaps to the secondary view with a clickable back control', () => {
    test.showLibrary();
    expect(test.currentActions()).toEqual(['game', 'memory', 'catch']);
    expect(dom.window.document.querySelectorAll('.cell')).toHaveLength(3);
    expect(dom.window.document.getElementById('panel-title').textContent).toBe('游戏库');
    expect(dom.window.document.getElementById('panel-hint').textContent).toBe('B 返回');
    const back = dom.window.document.getElementById('panel-back');
    expect(back.classList.contains('hidden')).toBe(false);
    back.click();
    expect(test.currentActions()).toEqual(['invasion', 'gamelib']);
  });

  it('B key returns to main view before closing the panel', async () => {
    test.showLibrary();
    await test.closePanel();
    expect(test.currentActions()).toEqual(['invasion', 'gamelib']);
  });

  it('uses different compact heights for the main and library views', () => {
    expect(test.viewportHeight()).toBe(290);
    test.showLibrary();
    expect(test.viewportHeight()).toBe(252);
  });

  it('skips disabled games during directional navigation', () => {
    test.showLibrary();
    expect(test.selectedIndex()).toBe(0);
    test.moveSelection(0, -1);
    expect(test.selectedIndex()).toBe(2);
    test.moveSelection(0, 1);
    expect(test.selectedIndex()).toBe(0);
  });

  it('does not move gamepad selection merely because the pointer enters a cell', () => {
    const cells = dom.window.document.querySelectorAll('.cell');
    cells[1].dispatchEvent(new dom.window.MouseEvent('mouseenter', { bubbles: true }));
    expect(test.selectedIndex()).toBe(0);
  });

  it('shows recoverable feedback when an action cannot be invoked', () => {
    dom.window.document.querySelector('.cell').click();
    const feedback = dom.window.document.getElementById('panel-feedback');
    expect(feedback.classList.contains('error')).toBe(true);
    expect(feedback.textContent).toContain('现在不能打开游戏');
    expect(feedback.textContent).toContain('重试');
    expect(test.viewState()).toBe('ready');
  });

  it('shows a human-readable recoverable error when no actions are available', () => {
    test.setActions([], []);
    const feedback = dom.window.document.getElementById('panel-feedback');
    expect(feedback.classList.contains('error')).toBe(true);
    expect(feedback.textContent).toContain('没能准备游戏面板');
    expect(feedback.textContent).toContain('重试');
    expect(feedback.textContent).not.toContain('invoke');
  });
});
