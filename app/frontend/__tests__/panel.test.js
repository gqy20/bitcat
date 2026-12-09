import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { JSDOM } from 'jsdom';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

const MAIN_ACTIONS = [
  { id: 'invasion', label: '桌面保卫战', icon: '🛡', enabled: true },
  { id: 'gamelib', label: '游戏库', icon: '🎲', enabled: true },
];
const LIBRARY_ACTIONS = [
  { id: 'game', label: '单词贪吃蛇', icon: '🎮', enabled: true },
  { id: 'memory', label: '翻牌配对', icon: 'M', enabled: false },
  { id: 'catch', label: '接食物', icon: 'C', enabled: true },
];

async function loadPanel({ invoke: providedInvoke, waitForReady = true } = {}) {
  const dom = new JSDOM(
    `<!doctype html>
    <html>
      <head><style>${readFileSync(resolve(process.cwd(), 'css/panel.css'), 'utf8')}</style></head>
      <body>
        <main class="panel">
          <header class="panel-header">
            <div class="heading-group">
              <button class="back-button hidden" id="panel-back" type="button">‹ 返回</button>
              <h1 class="title" id="panel-title">玩一会儿</h1>
            </div>
            <div class="header-actions">
              <span class="hint" id="panel-hint"></span>
            </div>
          </header>
          <div class="grid" id="grid" role="listbox"></div>
          <div class="feedback hidden" id="panel-feedback" role="status"></div>
        </main>
      </body>
    </html>`,
    {
      url: 'http://localhost/panel.html',
      runScripts: 'outside-only',
    },
  );
  const invocations = [];
  dom.window.__TAURI__ = {
    core: {
      invoke: (cmd, args) => {
        invocations.push({ cmd, args });
        if (providedInvoke) return providedInvoke(cmd, args);
        if (cmd === 'cmd_get_panel_actions') {
          return Promise.resolve({ actions: MAIN_ACTIONS, library: LIBRARY_ACTIONS });
        }
        return Promise.resolve();
      },
    },
    event: { listen: () => Promise.resolve(() => {}) },
  };
  const script = readFileSync(resolve(process.cwd(), 'js/panel.js'), 'utf8');
  dom.window.eval(script);
  if (waitForReady) {
    await vi.waitFor(() => {
      if (dom.window.__panelTest.viewState() === 'loading') throw new Error('panel still loading');
    });
  }
  return { dom, calls: invocations };
}

describe('panel game library', () => {
  let dom;
  let test;
  let calls;

  beforeEach(async () => {
    ({ dom, calls } = await loadPanel());
    test = dom.window.__panelTest;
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
    expect(dom.window.document.getElementById('panel-close')).toBeNull();
    expect(dom.window.document.getElementById('panel-back').classList.contains('hidden')).toBe(true);
  });

  it('game library entry swaps to the secondary view with a clickable back control', () => {
    test.showLibrary();
    expect(test.currentActions()).toEqual(['game', 'memory', 'catch']);
    expect(dom.window.document.querySelectorAll('.cell')).toHaveLength(3);
    expect(dom.window.document.getElementById('panel-title').textContent).toBe('游戏库');
    expect(dom.window.document.getElementById('panel-hint').textContent).toBe('方向键选择 · A 打开');
    const back = dom.window.document.getElementById('panel-back');
    expect(back.classList.contains('hidden')).toBe(false);
    back.click();
    expect(test.currentActions()).toEqual(['invasion', 'gamelib']);
  });

  it('B key returns to main view before closing the panel', async () => {
    test.showLibrary();
    await test.closePanel();
    expect(test.currentActions()).toEqual(['invasion', 'gamelib']);
    expect(calls.some(({ cmd }) => cmd === 'cmd_hide_panel')).toBe(false);
  });

  it('uses different compact heights for the main and library views', () => {
    expect(test.viewportHeight()).toBe(290);
    test.showLibrary();
    expect(test.viewportHeight()).toBe(234);
  });

  it('fits the default seven-game library in four uncropped rows', () => {
    const library = Array.from({ length: 7 }, (_, index) => ({
      id: `game-${index}`,
      label: `游戏 ${index}`,
      enabled: true,
    }));
    test.setActions(MAIN_ACTIONS, library);
    test.showLibrary();

    const grid = dom.window.document.getElementById('grid');
    const style = dom.window.getComputedStyle(grid);
    expect(dom.window.document.querySelectorAll('.cell')).toHaveLength(7);
    expect(style.gap).toBe('8px');
    expect(style.gridAutoRows).toBe('76px');
    // 74px chrome + 4 * 76px rows + 3 * 8px gaps.
    expect(test.viewportHeight()).toBe(402);
  });

  it('keeps the loading view at the main-view height', async () => {
    dom.window.close();
    let resolveLoad;
    const pending = new Promise((resolve) => { resolveLoad = resolve; });
    ({ dom, calls } = await loadPanel({
      invoke: (cmd) => (cmd === 'cmd_get_panel_actions' ? pending : Promise.resolve()),
      waitForReady: false,
    }));
    test = dom.window.__panelTest;

    expect(test.viewState()).toBe('loading');
    expect(test.viewportHeight()).toBe(290);
    expect(calls.find(({ cmd }) => cmd === 'cmd_resize_panel')?.args.height).toBe(290);
    resolveLoad({ actions: MAIN_ACTIONS, library: LIBRARY_ACTIONS });
    await vi.waitFor(() => expect(test.viewState()).toBe('ready'));
    expect(test.viewportHeight()).toBe(290);
  });

  it('caches actions on focus without reloading or resetting the library view', async () => {
    test.showLibrary();
    test.moveSelection(0, -1);
    expect(test.selectedIndex()).toBe(2);
    const resizeCalls = calls.filter(({ cmd }) => cmd === 'cmd_resize_panel').length;

    dom.window.dispatchEvent(new dom.window.Event('focus'));
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(calls.filter(({ cmd }) => cmd === 'cmd_get_panel_actions')).toHaveLength(1);
    expect(calls.filter(({ cmd }) => cmd === 'cmd_resize_panel')).toHaveLength(resizeCalls);
    expect(test.currentActions()).toEqual(['game', 'memory', 'catch']);
    expect(test.selectedIndex()).toBe(2);
    expect(dom.window.document.getElementById('panel-title').textContent).toBe('游戏库');
  });

  it('shares one initial request when focus arrives before loading finishes', async () => {
    dom.window.close();
    let resolveLoad;
    const pending = new Promise((resolve) => { resolveLoad = resolve; });
    ({ dom, calls } = await loadPanel({
      invoke: (cmd) => (cmd === 'cmd_get_panel_actions' ? pending : Promise.resolve()),
      waitForReady: false,
    }));
    test = dom.window.__panelTest;

    dom.window.dispatchEvent(new dom.window.Event('focus'));
    expect(calls.filter(({ cmd }) => cmd === 'cmd_get_panel_actions')).toHaveLength(1);
    resolveLoad({ actions: MAIN_ACTIONS, library: LIBRARY_ACTIONS });
    await vi.waitFor(() => expect(test.viewState()).toBe('ready'));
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

  it('keeps the panel open and shows retry feedback when game launch fails', async () => {
    dom.window.close();
    ({ dom, calls } = await loadPanel({
      invoke: (cmd) => {
        if (cmd === 'cmd_get_panel_actions') {
          return Promise.resolve({ actions: MAIN_ACTIONS, library: LIBRARY_ACTIONS });
        }
        if (cmd === 'cmd_execute_panel_action') return Promise.reject(new Error('launch failed'));
        return Promise.resolve();
      },
    }));
    test = dom.window.__panelTest;

    dom.window.document.querySelector('.cell').click();
    const feedback = dom.window.document.getElementById('panel-feedback');
    await vi.waitFor(() => expect(feedback.classList.contains('error')).toBe(true));
    expect(feedback.classList.contains('error')).toBe(true);
    expect(feedback.textContent).toContain('没能打开这个游戏');
    expect(feedback.textContent).toContain('重试');
    expect(calls.some(({ cmd }) => cmd === 'cmd_hide_panel')).toBe(false);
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
