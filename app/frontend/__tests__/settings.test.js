import { describe, expect, it } from 'vitest';
import { JSDOM } from 'jsdom';
import fs from 'node:fs';
import { resolve } from 'node:path';

// 用运行时本地时区把 Date 序列化成 RFC3339（带本地偏移）。
//
// 为什么需要它：formatDateTime 走 new Date(v).toLocaleString(...)，输出必然是
// “本地时区的墙上时间”。如果 fixture 写死 `+08:00`，在 TZ=UTC 的 CI runner 上
// 就会渲染成 01:30 而断言失败（只能靠在 CI 里钉 TZ 绕过）。让输入按本地时区
// 构造，期望值就能继续写死，测试也就与运行环境时区彻底解耦。
function localRfc3339(date) {
  const pad = (n) => String(n).padStart(2, '0');
  const offsetMin = -date.getTimezoneOffset(); // 东八区 → +480，UTC → 0，纽约 → -300
  const sign = offsetMin < 0 ? '-' : '+';
  const abs = Math.abs(offsetMin);
  return (
    `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}` +
    `T${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}` +
    `${sign}${pad(Math.floor(abs / 60))}:${pad(abs % 60)}`
  );
}

function loadSettings(body = '', invoke = null) {
  const dom = new JSDOM(`<!doctype html><body>${body}</body>`, {
    url: 'http://localhost/settings.html',
    runScripts: 'outside-only',
  });
  const addEventListener = dom.window.document.addEventListener.bind(dom.window.document);
  dom.window.document.addEventListener = (type, listener, options) => {
    if (type === 'DOMContentLoaded') return;
    addEventListener(type, listener, options);
  };
  if (invoke) dom.window.__TAURI__ = { core: { invoke } };
  // settings.js 依赖 agent_sources.js 提供的 window.AgentSources（与页面加载顺序一致）。
  dom.window.eval(fs.readFileSync(resolve(process.cwd(), 'js/agent_sources.js'), 'utf8'));
  dom.window.eval(fs.readFileSync(resolve(process.cwd(), 'js/agent_icons.js'), 'utf8'));
  dom.window.eval(fs.readFileSync(resolve(process.cwd(), 'js/ui_state.js'), 'utf8'));
  const script = fs.readFileSync(resolve(process.cwd(), 'js/settings.js'), 'utf8');
  dom.window.eval(script);
  return { dom, helpers: dom.window.__settingsTest };
}

function loadSettingsPage(invoke = null) {
  const html = fs.readFileSync(resolve(process.cwd(), 'settings.html'), 'utf8');
  return loadSettings(html, invoke);
}

describe('tray navigation', () => {
  it('opens task watch directly from another settings page', async () => {
    const { dom, helpers } = loadSettingsPage();
    try {
      helpers.openWatchSettings();
      await new Promise(resolve => setTimeout(resolve, 0));
      const doc = dom.window.document;
      expect(doc.querySelector('[data-pane="expert"]').classList.contains('hidden')).toBe(false);
      expect(doc.getElementById('expert-tab-agent-watch').getAttribute('aria-selected')).toBe('true');
      expect(doc.getElementById('expert-panel-agent-watch').classList.contains('hidden')).toBe(false);
    } finally {
      dom.window.close();
    }
  });
});

describe('settings reminder formatting', () => {
  it('uses the in-app island confirmation instead of browser confirm', async () => {
    const { dom, helpers } = loadSettings(`
      <div id="confirm-layer" class="confirm-layer hidden" aria-hidden="true">
        <div class="confirm-island" role="dialog">
          <span id="confirm-dot" class="confirm-dot"></span>
          <strong id="confirm-title"></strong>
          <span id="confirm-message"></span>
          <button id="confirm-cancel" type="button"></button>
          <button id="confirm-ok" type="button"></button>
        </div>
      </div>
    `);
    let browserConfirmCalled = false;
    dom.window.confirm = () => {
      browserConfirmCalled = true;
      return false;
    };

    const result = helpers.confirmDialog({
      title: '删除提醒',
      message: '删除后，这条提醒会从列表移除，也不再触发。此操作无法撤销。',
      okText: '删除',
      cancelText: '保留',
    });
    expect(dom.window.document.getElementById('confirm-layer').classList.contains('hidden')).toBe(false);
    expect(dom.window.document.getElementById('confirm-layer').dataset.tone).toBe('danger');
    expect(dom.window.document.getElementById('confirm-dot').textContent).toBe('!');
    expect(dom.window.document.getElementById('confirm-title').textContent).toBe('删除提醒');
    expect(dom.window.document.getElementById('confirm-cancel').textContent).toBe('保留');
    dom.window.document.getElementById('confirm-ok').click();

    await expect(result).resolves.toBe(true);
    expect(browserConfirmCalled).toBe(false);
    expect(dom.window.document.getElementById('confirm-layer').classList.contains('hidden')).toBe(true);
  });

  it('focuses cancel for dangerous actions and restores the triggering control', async () => {
    const { dom, helpers } = loadSettings(`
      <button id="trigger" type="button">删除</button>
      <div id="confirm-layer" class="confirm-layer hidden" aria-hidden="true">
        <div class="confirm-island" role="dialog">
          <strong id="confirm-title"></strong>
          <span id="confirm-message"></span>
          <button id="confirm-cancel" type="button"></button>
          <button id="confirm-ok" type="button"></button>
        </div>
      </div>
    `);
    const trigger = dom.window.document.getElementById('trigger');
    trigger.focus();
    const result = helpers.confirmDialog({ title: '删除提醒', okText: '删除' });
    await new Promise((resolve) => setTimeout(resolve, 0));

    const cancel = dom.window.document.getElementById('confirm-cancel');
    expect(dom.window.document.activeElement).toBe(cancel);
    dom.window.dispatchEvent(new dom.window.KeyboardEvent('keydown', { key: 'Enter', cancelable: true }));

    await expect(result).resolves.toBe(false);
    expect(dom.window.document.activeElement).toBe(trigger);
  });

  it('traps tab focus and only confirms the focused button', async () => {
    const { dom, helpers } = loadSettings(`
      <div id="confirm-layer" class="confirm-layer hidden" aria-hidden="true">
        <div class="confirm-island" role="dialog">
          <strong id="confirm-title"></strong>
          <span id="confirm-message"></span>
          <button id="confirm-cancel" type="button"></button>
          <button id="confirm-ok" type="button"></button>
        </div>
      </div>
    `);
    const result = helpers.confirmDialog({ title: '删除提醒', okText: '删除' });
    await new Promise((resolve) => setTimeout(resolve, 0));
    const cancel = dom.window.document.getElementById('confirm-cancel');
    const ok = dom.window.document.getElementById('confirm-ok');

    cancel.dispatchEvent(new dom.window.KeyboardEvent('keydown', { key: 'Tab', shiftKey: true, bubbles: true, cancelable: true }));
    expect(dom.window.document.activeElement).toBe(ok);
    dom.window.dispatchEvent(new dom.window.KeyboardEvent('keydown', { key: 'Tab', bubbles: true, cancelable: true }));
    expect(dom.window.document.activeElement).toBe(cancel);
    ok.focus();
    dom.window.dispatchEvent(new dom.window.KeyboardEvent('keydown', { key: 'Enter', cancelable: true }));

    await expect(result).resolves.toBe(true);
  });

  it('refuses dangerous confirmation when the in-app dialog is unavailable', async () => {
    const { dom, helpers } = loadSettings();
    let browserConfirmCalled = false;
    dom.window.confirm = () => {
      browserConfirmCalled = true;
      return true;
    };
    await expect(helpers.confirmDialog({ title: '删除提醒', okText: '删除' })).resolves.toBe(false);
    expect(browserConfirmCalled).toBe(false);
  });

  it('keeps one-shot schedule compact and avoids repeating the fire time', () => {
    const { helpers } = loadSettings();
    const fireAt = localRfc3339(new Date(2026, 5, 2, 19, 45, 17));

    expect(
      helpers.formatReminderSchedule({
        schedule_label: `一次 · ${fireAt}`,
        next_fire_at: fireAt,
      }),
    ).toBe('一次');
  });

  it('does not use schedule text as the card description', () => {
    const { helpers } = loadSettings();
    const scheduleLabel = `一次 · ${localRfc3339(new Date(2026, 5, 2, 19, 45, 17))}`;

    expect(
      helpers.reminderDescription({
        message: null,
        schedule_label: scheduleLabel,
      }),
    ).toBe('');
    expect(
      helpers.reminderDescription({
        message: '  茶叶放温再喝  ',
        schedule_label: scheduleLabel,
      }),
    ).toBe('茶叶放温再喝');
  });

  it('formats embedded RFC3339 times without seconds or timezone noise', () => {
    const { helpers } = loadSettings();
    // 本地 06/02 09:30:17；偏移随运行环境时区变化，渲染结果不变
    const at = localRfc3339(new Date(2026, 5, 2, 9, 30, 17));

    const label = helpers.formatReminderSchedule({ schedule_label: `每天 · ${at}` });

    expect(label).toBe('每天 · 06/02 09:30');
    // 秒、原始 ISO 的 T、以及时区偏移都不应该出现在展示文案里
    expect(label).not.toContain(':17');
    expect(label).not.toContain('T');
    expect(label).not.toMatch(/[+-]\d{2}:?\d{2}/);
  });

  it('renders one-shot reminders without a duplicate schedule description', () => {
    const { dom, helpers } = loadSettings(`
      <div id="reminder-status"></div>
      <div id="reminder-review"></div>
    `);

    const fireAt = localRfc3339(new Date(2026, 5, 2, 19, 45, 17));

    helpers.renderReminders({
      generated_at: localRfc3339(new Date(2026, 5, 2, 20, 0, 0)),
      active_count: 1,
      total_entries: 1,
      store_path: '',
      events_path: '',
      entries: [{
        id: 'rem_test',
        title: '泡茶',
        message: null,
        status: 'active',
        schedule_label: `一次 · ${fireAt}`,
        next_fire_at: fireAt,
        last_fired_at: null,
        fire_count: 0,
      }],
    });

    const card = dom.window.document.querySelector('.reminder-entry');
    expect(card?.querySelector('p')).toBeNull();
    expect(card?.textContent).toContain('一次');
    expect(card?.textContent).toContain('下次 06/02 19:45');
    // 原始 RFC3339 的时区偏移、秒和 ISO 形式都不应该泄露到卡片上
    expect(card?.textContent).not.toMatch(/[+-]\d{2}:\d{2}/);
    expect(card?.textContent).not.toContain('2026-06-02T19:45:17');

    const meta = dom.window.document.querySelector('#reminder-review .memory-meta');
    expect(meta?.textContent).toContain('更新于');
    expect(meta?.textContent).not.toContain('活跃');
    expect(meta?.querySelectorAll('span')).toHaveLength(1);
    expect(dom.window.document.getElementById('reminder-status')?.textContent).toBe('1 个活跃 / 1 个总计');
  });

  it('shows concise status-aware reminder actions', () => {
    const { dom, helpers } = loadSettings(`
      <div id="reminder-status"></div>
      <div id="reminder-review"></div>
    `);
    const fireAt = localRfc3339(new Date(2026, 5, 2, 19, 45, 17));
    const entry = {
      id: 'rem_active', title: '泡茶', message: null, status: 'active',
      schedule_label: `一次 · ${fireAt}`, next_fire_at: fireAt,
      last_fired_at: null, fire_count: 0,
    };
    helpers.renderReminders({
      generated_at: fireAt, active_count: 1, total_entries: 1,
      store_path: '', events_path: '', entries: [entry],
    });
    const card = dom.window.document.querySelector('.reminder-entry');
    expect(card.querySelector('.reminder-complete')?.textContent).toBe('完成');
    expect(card.querySelector('.reminder-snooze')?.textContent).toBe('10 分钟后');
    expect(card.querySelector('.reminder-cancel')?.textContent).toBe('停止提醒');
    expect(card.querySelector('.memory-entry-head .reminder-delete')?.textContent).toBe('删除');
    expect(card.querySelector('.reminder-actions .reminder-delete')).toBeNull();
    expect(card.textContent).not.toContain('🗑');
  });

  it('only offers delete for finished or cancelled reminders', () => {
    const { dom, helpers } = loadSettings(`
      <div id="reminder-status"></div>
      <div id="reminder-review"></div>
    `);
    const fireAt = localRfc3339(new Date(2026, 5, 2, 19, 45, 17));
    helpers.renderReminders({
      generated_at: fireAt, active_count: 0, total_entries: 2,
      store_path: '', events_path: '',
      entries: ['done', 'cancelled'].map((status) => ({
        id: `rem_${status}`, title: status, message: null, status,
        schedule_label: `一次 · ${fireAt}`, next_fire_at: fireAt,
        last_fired_at: null, fire_count: 1,
      })),
    });
    const cards = [...dom.window.document.querySelectorAll('.reminder-entry')];
    expect(cards).toHaveLength(2);
    for (const card of cards) {
      expect(card.querySelector('.reminder-complete')).toBeNull();
      expect(card.querySelector('.reminder-snooze')).toBeNull();
      expect(card.querySelector('.reminder-cancel')).toBeNull();
      expect(card.querySelector('.reminder-actions')).toBeNull();
      expect(card.querySelector('.memory-entry-head .reminder-delete')?.textContent).toBe('删除');
    }
  });
});

describe('settings companion section', () => {
  it('shares compact control geometry between reminder status and delete', () => {
    const css = fs.readFileSync(resolve(process.cwd(), 'css/settings.css'), 'utf8');
    const tokens = fs.readFileSync(resolve(process.cwd(), 'css/ui-tokens.css'), 'utf8');
    expect(tokens).toContain('--control-h-xs: 28px');
    expect(css).toMatch(
      /\.reminder-entry \.reminder-head-actions \.reminder-status-pill,\s*\.reminder-entry \.reminder-head-actions \.reminder-delete\s*\{[^}]*height:\s*var\(--control-h-xs\)/s,
    );
  });

  it('uses a statistics heading while keeping the duration row label', () => {
    const html = fs.readFileSync(resolve(process.cwd(), 'settings.html'), 'utf8');
    const dom = new JSDOM(html);
    const heading = [...dom.window.document.querySelectorAll('h3')]
      .find((node) => node.textContent === '陪伴统计');

    expect(heading).toBeDefined();
    const panel = heading.closest('.section-panel');
    expect(panel.querySelector('label')?.textContent).toBe('陪伴时长');
    dom.window.close();
  });
});

describe('settings expert tabs', () => {
  it('connects every tab to its labelled tabpanel', () => {
    const html = fs.readFileSync(resolve(process.cwd(), 'settings.html'), 'utf8');
    const dom = new JSDOM(html);
    const doc = dom.window.document;
    const tabs = [...doc.querySelectorAll(".expert-subnav [role='tab']")];
    const panels = [...doc.querySelectorAll(".expert-page[role='tabpanel']")];

    expect(doc.querySelector(".expert-subnav").getAttribute('role')).toBe('tablist');
    expect(doc.querySelector(".expert-subnav").getAttribute('aria-label')).toBe('专家模式功能');
    expect(tabs).toHaveLength(5);
    expect(panels).toHaveLength(5);
    for (const tab of tabs) {
      const panel = doc.getElementById(tab.getAttribute('aria-controls'));
      expect(panel).not.toBeNull();
      expect(panel.getAttribute('role')).toBe('tabpanel');
      expect(panel.getAttribute('aria-labelledby')).toBe(tab.id);
      expect(tab.getAttribute('aria-selected')).toBe(String(tab.classList.contains('active')));
      expect(tab.tabIndex).toBe(tab.classList.contains('active') ? 0 : -1);
    }
    expect(panels.filter(panel => !panel.classList.contains('hidden'))).toHaveLength(1);
    dom.window.close();
  });

  it('activates tabs with arrows, Home and End while keeping one tab stop', async () => {
    const { dom, helpers } = loadSettingsPage(async () => null);
    helpers.bindExpertTabs();
    const doc = dom.window.document;
    const tabs = [...doc.querySelectorAll(".expert-subnav [role='tab']")];
    const key = (tab, value) => tab.dispatchEvent(new dom.window.KeyboardEvent('keydown', {
      key: value, bubbles: true, cancelable: true,
    }));
    const expectSelected = (index) => {
      expect(tabs[index].getAttribute('aria-selected')).toBe('true');
      expect(tabs[index].tabIndex).toBe(0);
      expect(tabs.filter(tab => tab.tabIndex === 0)).toHaveLength(1);
      expect(doc.getElementById(tabs[index].getAttribute('aria-controls')).classList.contains('hidden')).toBe(false);
    };

    tabs[0].focus();
    key(tabs[0], 'ArrowRight');
    expect(doc.activeElement).toBe(tabs[1]);
    expectSelected(1);
    key(tabs[1], 'ArrowLeft');
    expect(doc.activeElement).toBe(tabs[0]);
    expectSelected(0);
    key(tabs[0], 'ArrowLeft');
    expect(doc.activeElement).toBe(tabs.at(-1));
    expectSelected(4);
    key(tabs[4], 'ArrowRight');
    expect(doc.activeElement).toBe(tabs[0]);
    expectSelected(0);
    key(tabs[0], 'ArrowDown');
    expect(doc.activeElement).toBe(tabs[1]);
    expectSelected(1);
    key(tabs[1], 'Home');
    expect(doc.activeElement).toBe(tabs[0]);
    expectSelected(0);
    key(tabs[0], 'End');
    expect(doc.activeElement).toBe(tabs[4]);
    expectSelected(4);
    key(tabs[4], 'Home');
    expect(doc.activeElement).toBe(tabs[0]);
    expectSelected(0);

    await new Promise(resolve => setTimeout(resolve, 0));
    dom.window.close();
  });
});

describe('onboarding wizard', () => {
  const WIZARD_HTML = `
    <div id="onboarding-wizard">
      <span data-dot="1"></span><span data-dot="2"></span><span data-dot="3"></span>
      <section class="wizard-step hidden" data-wizard-step="1"></section>
      <section class="wizard-step hidden" data-wizard-step="2"></section>
      <section class="wizard-step hidden" data-wizard-step="3"></section>
      <input id="wiz-screenshot" type="checkbox" />
      <input id="wiz-camera" type="checkbox" />
      <input id="wiz-tools" type="checkbox" />
    </div>
    <input id="perm-onboarding-completed" type="checkbox" />
    <input id="perm-steam-demo" type="checkbox" />
    <input id="perm-screenshot" type="checkbox" />
    <input id="perm-camera" type="checkbox" />
    <input id="perm-shell" type="checkbox" />
    <input id="perm-read-file" type="checkbox" />
    <input id="perm-clipboard" type="checkbox" />
    <input type="checkbox" id="perm-window-query" /><input type="checkbox" id="perm-agent-watch" /><input id="perm-foreground" type="checkbox" />
    <input id="perm-launch" type="checkbox" />
    <input id="perm-hotkey" type="checkbox" />
    <input id="perm-agent-remote" type="checkbox" />
    <input id="perm-diagnostics" type="checkbox" />
    <div id="perm-onboarding"><button id="perm-complete"></button></div>
    <strong id="perm-gate-title"></strong>
    <span id="perm-gate-summary"></span>
    <span id="perm-status-screenshot"></span>
    <span id="perm-status-camera"></span>
    <span id="perm-status-tools"></span>
    <span id="perm-status-remote"></span>
    <strong id="perm-tools-summary"></strong>
    <button id="perm-tools-jump"></button>
  `;

  it('steps forward and back with progress dots', () => {
    const { dom, helpers } = loadSettings(WIZARD_HTML);
    helpers.setWizardStep(2);
    const doc = dom.window.document;
    expect(doc.querySelector('[data-wizard-step="2"]').classList.contains('hidden')).toBe(false);
    expect(doc.querySelector('[data-wizard-step="1"]').classList.contains('hidden')).toBe(true);
    expect(doc.querySelector('[data-dot="1"]').classList.contains('done')).toBe(true);
    expect(doc.querySelector('[data-dot="2"]').classList.contains('active')).toBe(true);
    helpers.setWizardStep(0);
    expect(doc.querySelector('[data-wizard-step="1"]').classList.contains('hidden')).toBe(false);
  });

  it('moves focus into the wizard, traps Tab and restores the trigger on close', () => {
    const { dom, helpers } = loadSettingsPage();
    helpers.setupWizard();
    const doc = dom.window.document;
    const trigger = doc.getElementById('perm-complete');
    trigger.focus();

    helpers.showWizard();
    const wizard = doc.getElementById('onboarding-wizard');
    const background = [
      doc.querySelector('.shell > .shell-close'),
      doc.querySelector('.shell > .body'),
      doc.querySelector('.shell > .actionsbar'),
    ];
    expect(wizard.getAttribute('aria-hidden')).toBe('false');
    for (const element of background) {
      expect(element.inert).toBe(true);
      expect(element.hasAttribute('inert')).toBe(true);
    }
    expect(wizard.contains(doc.activeElement)).toBe(true);

    const skip = wizard.querySelector('[data-wizard-skip]');
    const firstStepNext = wizard.querySelector('[data-wizard-step="1"] [data-wizard-next]');
    const later = doc.getElementById('wizard-later');
    expect(doc.activeElement).toBe(firstStepNext);
    later.focus();
    const forward = new dom.window.KeyboardEvent('keydown', { key: 'Tab', bubbles: true, cancelable: true });
    later.dispatchEvent(forward);
    expect(forward.defaultPrevented).toBe(true);
    expect(doc.activeElement).toBe(skip);
    skip.focus();
    const backward = new dom.window.KeyboardEvent('keydown', { key: 'Tab', shiftKey: true, bubbles: true, cancelable: true });
    skip.dispatchEvent(backward);
    expect(backward.defaultPrevented).toBe(true);
    expect(doc.activeElement).toBe(later);

    firstStepNext.click();
    expect(doc.activeElement).toBe(wizard.querySelector('[data-wizard-step="2"] [data-wizard-next]'));
    helpers.hideWizard();
    expect(wizard.classList.contains('hidden')).toBe(true);
    expect(wizard.getAttribute('aria-hidden')).toBe('true');
    for (const element of background) {
      expect(element.inert).toBe(false);
      expect(element.hasAttribute('inert')).toBe(false);
    }
    expect(doc.activeElement).toBe(trigger);
    dom.window.close();
  });

  it('keeps the existing Escape behavior while the wizard is open', () => {
    const commands = [];
    const { dom, helpers } = loadSettingsPage(async command => {
      commands.push(command);
      return null;
    });
    helpers.setupWizard();
    helpers.bindGlobal();
    helpers.showWizard();
    const wizard = dom.window.document.getElementById('onboarding-wizard');
    wizard.dispatchEvent(new dom.window.KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));

    expect(wizard.classList.contains('hidden')).toBe(false);
    expect(commands).not.toContain('cmd_settings_close');
    helpers.hideWizard();
    dom.window.close();
  });

  it('finish merges wizard choices into existing permissions', async () => {
    const saved = [];
    const tauri = {
      core: {
        invoke: async (command, args) => {
          if (command === 'cmd_settings_save_permissions') saved.push(args.payload);
          return null;
        },
      },
    };
    const dom = new JSDOM(`<!doctype html><body>${WIZARD_HTML}<div id="toast"></div></body>`, {
      url: 'http://localhost/settings.html',
      runScripts: 'outside-only',
    });
    const addEventListener = dom.window.document.addEventListener.bind(dom.window.document);
    dom.window.document.addEventListener = (type, listener, options) => {
      if (type === 'DOMContentLoaded') return;
      addEventListener(type, listener, options);
    };
    dom.window.__TAURI__ = tauri;
    const script = fs.readFileSync(resolve(process.cwd(), 'js/settings.js'), 'utf8');
    dom.window.eval(script);
    const doc = dom.window.document;
    // 闭包内 SNAPSHOT 只能通过测试钩子写入（顶层 let 不在全局词法环境）。
    dom.window.__settingsTest.setSnapshot({
      permissions: { allow_agent_watch_remote: true, diagnostics_enabled: true },
    });
    doc.getElementById('wiz-screenshot').checked = true;
    doc.getElementById('wiz-tools').checked = true;
    doc.getElementById('wiz-camera').checked = false;
    await dom.window.__settingsTest.finishWizard();
    expect(saved).toHaveLength(1);
    const payload = saved[0];
    expect(payload.onboarding_completed).toBe(true);
    expect(payload.allow_screenshot_observation).toBe(true);
    expect(payload.allow_camera_observation).toBe(false);
    expect(payload.allow_shell_tool).toBe(true);
    expect(payload.allow_hotkey_tool).toBe(true);
    // 未在向导里出现的项保留原值。
    expect(payload.allow_agent_watch_remote).toBe(true);
    expect(payload.diagnostics_enabled).toBe(true);
    expect(doc.getElementById('onboarding-wizard').classList.contains('hidden')).toBe(true);
  });
});

describe('settings pet preview', () => {
  it('keeps the latest cat when an earlier image finishes loading later', async () => {
    const { dom, helpers } = loadSettings('<canvas id="preview" width="192" height="192"></canvas>');
    const pending = new Map();
    dom.window.fetch = (url) => new Promise(resolve => pending.set(url, resolve));
    dom.window.Image = class {
      decode() { return Promise.resolve(); }
    };
    const drawn = [];
    const canvas = dom.window.document.getElementById('preview');
    canvas.getContext = () => ({
      clearRect() {},
      drawImage(image) { drawn.push(image.src); },
    });
    const oldRequest = helpers.renderPetAssetPreview(canvas, '/old-cat');
    const newRequest = helpers.renderPetAssetPreview(canvas, '/new-cat');
    const response = () => ({ ok: true, json: async () => ({ sprite: { frameWidth: 32, frameHeight: 32, columns: 1 } }) });
    pending.get('/new-cat/manifest.json')(response());
    await newRequest;
    pending.get('/old-cat/manifest.json')(response());
    await oldRequest;
    expect(drawn).toEqual(['/new-cat/spritesheet.webp']);
    dom.window.close();
  });

  it('fits the sprite to a large preview without changing the thumbnail size', () => {
    const { dom, helpers } = loadSettings();
    const sizes = [];
    const asset = { manifest: { sprite: { frameWidth: 64, frameHeight: 64, columns: 1 } }, image: {} };
    for (const size of [38, 192]) {
      const canvas = { width: size, height: size, getContext: () => ({
        clearRect() {},
        drawImage(...args) { sizes.push(args.slice(-2)); },
      }) };
      helpers.drawPetAssetPreview(canvas, asset);
    }
    expect(sizes).toEqual([[32, 32], [186, 186]]);
    dom.window.close();
  });
});

describe('long-term memory deletion', () => {
  it('explains that deletion is permanent and cannot be undone before deleting', async () => {
    const calls = [];
    const { dom, helpers } = loadSettings(`
      <div id="ov-memory-total"></div>
      <div id="memory-review"></div>
      <div id="toast" class="toast hidden"></div>
      <div id="confirm-layer" class="confirm-layer hidden" aria-hidden="true">
        <div class="confirm-island" role="dialog">
          <strong id="confirm-title"></strong>
          <span id="confirm-message"></span>
          <button id="confirm-cancel" type="button"></button>
          <button id="confirm-ok" type="button"></button>
        </div>
      </div>
    `, async (command, args) => {
      calls.push([command, args]);
      return { entries: [], total_entries: 0 };
    });
    helpers.renderMemoryReview({
      total_entries: 1,
      entries: [{
        id: 'mem_test', title: '喜欢清咖啡', summary: '',
        user_msg: '我喜欢清咖啡', ai_reply: '记住了', source: 'user',
        created_at: '2026-11-28T10:00:00+08:00', tags: [], importance: 3,
      }],
    });
    const trigger = dom.window.document.querySelector('.memory-delete');
    trigger.focus();
    trigger.click();
    const doc = dom.window.document;
    expect(doc.getElementById('confirm-title').textContent).toBe('删除长期记忆');
    expect(doc.getElementById('confirm-message').textContent).toBe('删除后，这条记忆会被永久删除。此操作无法撤销。');
    expect(doc.getElementById('confirm-cancel').textContent).toBe('保留');
    expect(calls).toEqual([]);

    doc.getElementById('confirm-cancel').click();
    await new Promise(resolve => setTimeout(resolve, 0));
    expect(calls).toEqual([]);
    expect(doc.activeElement).toBe(trigger);

    trigger.click();
    doc.getElementById('confirm-ok').click();
    await new Promise(resolve => setTimeout(resolve, 0));
    expect(calls).toEqual([['cmd_delete_memory_entry', { id: 'mem_test', limit: 20 }]]);
    dom.window.close();
  });
});

describe('memory importance accessibility', () => {
  it.each([1, 3, 5])('exposes level %s while keeping the score visually compact', (level) => {
    const { dom, helpers } = loadSettings();
    dom.window.document.body.innerHTML = helpers.renderMemoryImportance(level);
    const meter = dom.window.document.querySelector('[role="meter"]');
    expect(meter.getAttribute('aria-valuenow')).toBe(String(level));
    expect(meter.getAttribute('aria-valuemin')).toBe('1');
    expect(meter.getAttribute('aria-valuemax')).toBe('5');
    expect(meter.textContent).toBe('');
    expect(meter.querySelectorAll('.filled')).toHaveLength(level);
    dom.window.close();
  });

  it.each([null, undefined, 0, 6, '3'])('does not misrepresent an unscored value (%s) as a rating', (value) => {
    const { dom, helpers } = loadSettings();
    dom.window.document.body.innerHTML = helpers.renderMemoryImportance(value);
    expect(dom.window.document.querySelector('[role="meter"]')).toBeNull();
    expect(dom.window.document.querySelector('[role="img"]').getAttribute('aria-label')).toContain('尚未评估');
    expect(dom.window.document.querySelectorAll('.filled')).toHaveLength(0);
    dom.window.close();
  });
});

describe('usage distribution chart', () => {
  it('shows a neutral empty ring before any usage is recorded', () => {
    const { dom, helpers } = loadSettings('<div id="usage-breakdown"></div>');
    helpers.renderUsageBreakdown({});
    expect(dom.window.document.querySelector('.usage-donut').getAttribute('aria-label')).toBe('今日暂无用量');
    expect(dom.window.document.querySelectorAll('circle')).toHaveLength(1);
    expect([...dom.window.document.querySelectorAll('.usage-percent')].map(x => x.textContent)).toEqual(['0%', '0%', '0%', '0%']);
    dom.window.close();
  });

  it('accounts for usage outside the known categories', () => {
    const { dom, helpers } = loadSettings('<div id="usage-breakdown"></div>');
    helpers.renderUsageBreakdown({ total_tokens: 100, chat_total_tokens: 60, vision_total_tokens: 20 });
    const rows = [...dom.window.document.querySelectorAll('.usage-legend li')];
    expect(rows.at(-1).querySelector('.usage-category').textContent).toBe('其他');
    expect(rows.at(-1).querySelector('strong').textContent).toBe('20');
    const segments = [...dom.window.document.querySelectorAll('circle[pathLength]')];
    expect(segments.reduce((sum, el) => sum + Number(el.getAttribute('stroke-dasharray').split(' ')[0]), 0)).toBe(100);
    dom.window.close();
  });
});

describe('AI connection draft lifecycle', () => {
  const ai = () => ({
    overlay: { base_url: 'https://api.anthropic.com', model: 'saved-model' },
    effective: { base_url: 'https://api.anthropic.com', model: 'saved-model', max_tokens: 256000 },
    has_effective_key: true, has_saved_key: true,
  });
  function connectionPage(invoke) {
    const html = fs.readFileSync(resolve(process.cwd(), 'settings.html'), 'utf8');
    const loaded = loadSettings(html, invoke);
    loaded.helpers.setSnapshot({ ai: ai() });
    loaded.helpers.renderAi(ai());
    loaded.helpers.bindConnection();
    return loaded;
  }

  it('keeps a saved secret out of the input and preserves it in the edit payload', () => {
    const { dom, helpers } = connectionPage();
    expect(dom.window.document.getElementById('ai-key').value).toBe('');
    expect(helpers.collectConnectionDraft().api_key).toBeNull();
    expect(helpers.collectConnectionDraft().clear_saved_key).toBe(false);
    dom.window.document.getElementById('ai-clear-key').click();
    expect(helpers.collectConnectionDraft().clear_saved_key).toBe(true);
    dom.window.document.getElementById('ai-cancel').click();
    expect(helpers.collectConnectionDraft().clear_saved_key).toBe(false);
    dom.window.close();
  });

  it('discovers Magpie, lists its routes, and applies the chosen model to the draft', async () => {
    const calls = [];
    const { dom, helpers } = connectionPage(async (command, args) => {
      calls.push([command, args]);
      if (command === 'cmd_settings_discover_ai_gateways') return [
        { key_source: 'magpie', base_url: 'http://127.0.0.1:3425', model: 'auto/default[1m]' },
        { key_source: 'claude_code', base_url: 'https://relay.example.com/anthropic', model: 'route/default' },
      ];
      return [{ id: 'group/fast', label: 'Fast', channel: 'routing' }];
    });
    const $ = id => dom.window.document.getElementById(id);
    await $('ai-edit').onclick();
    expect([...$('ai-provider').options].map(option => option.value))
      .toEqual(['official', 'custom', 'magpie', 'claude_code']);
    expect(helpers.getDirty().ai).toBe(false);
    $('ai-key').value = 'unsaved-official-key';
    $('ai-provider').value = 'magpie';
    await $('ai-provider').onchange();
    expect(calls[1]).toEqual(['cmd_settings_list_ai_models', { payload: expect.objectContaining({
      key_source: 'magpie', base_url: 'http://127.0.0.1:3425', api_key: null,
    }) }]);
    expect($('ai-model').value).toBe('auto/default[1m]');
    expect($('ai-model-catalog').querySelector('optgroup').label).toBe('自动路由');
    $('ai-model-catalog').value = 'group/fast';
    $('ai-model-catalog').onchange();
    expect(helpers.collectConnectionDraft().model).toBe('group/fast');
    expect(helpers.getDirty().ai).toBe(true);

    const saved = ai();
    saved.overlay = { ...helpers.collectConnectionDraft() };
    helpers.setSnapshot({ ai: saved });
    helpers.renderAi(saved);
    $('ai-provider').value = 'official';
    $('ai-provider').onchange();
    $('ai-provider').value = 'magpie';
    await $('ai-provider').onchange();
    expect($('ai-model').value).toBe('group/fast');
    dom.window.close();
  });

  it('refreshes a moved Magpie endpoint, highlights aliases and searches metadata', async () => {
    let requested;
    const { dom, helpers } = connectionPage(async (command, args) => {
      if (command === 'cmd_settings_discover_ai_gateways') return [
        { key_source: 'magpie', base_url: 'http://127.0.0.1:5425' },
      ];
      requested = args.payload.base_url;
      return [
        { id: 'auto/default', images: true, context_window: 8192, max_output_tokens: 4096 },
        { id: 'alt/model', channel: 'other' },
      ];
    });
    const $ = id => dom.window.document.getElementById(id);
    const saved = ai();
    saved.overlay = { key_source: 'magpie', base_url: 'http://127.0.0.1:3425', model: 'auto/default[1m]' };
    helpers.setSnapshot({ ai: saved });
    helpers.renderAi(saved);
    await $('ai-edit').onclick();
    expect(requested).toBe('http://127.0.0.1:5425');
    expect($('ai-model-catalog').value).toBe('auto/default');
    expect($('ai-model-info').textContent).toContain('支持图片');
    $('ai-search').value = 'other';
    $('ai-search').oninput();
    expect([...$('ai-model-catalog').options].map(o => o.value)).toEqual(['', 'alt/model']);
    expect(helpers.collectConnectionDraft().model).toBe('auto/default[1m]');
    dom.window.close();
  });

  it('switches from following Claude Code to a fixed route and clears stale probe results', async () => {
    const { dom, helpers } = connectionPage(async command => {
      if (command === 'cmd_settings_discover_ai_gateways') return [
        { key_source: 'claude_code', base_url: 'https://relay.example.com', model: 'group/one' },
      ];
      if (command === 'cmd_settings_test_ai') return { status: 'verified' };
      return [{ id: 'group/one' }];
    });
    const $ = id => dom.window.document.getElementById(id);
    await $('ai-edit').onclick();
    $('ai-provider').value = 'claude_code';
    await $('ai-provider').onchange();
    $('ai-follow').checked = true;
    $('ai-follow').onchange();
    expect(helpers.collectConnectionDraft().follow_claude).toBe(true);
    expect($('ai-model').readOnly).toBe(true);
    $('ai-probe').value = 'stream';
    await $('ai-probe-run').onclick();
    expect($('ai-probe-results').textContent).toContain('流式回复');
    $('ai-follow').checked = false;
    $('ai-follow').onchange();
    expect($('ai-probe-results').textContent).toBe('');
    expect(helpers.collectConnectionDraft().follow_claude).toBe(false);
    dom.window.close();
  });

  it('restores an inactive connection without exposing its key in the draft', async () => {
    const { dom, helpers } = connectionPage(async () => []);
    const saved = ai();
    saved.profiles = [{ base_url: 'https://two.example.com', model: 'two',
      api_key_base_url: 'https://two.example.com/v1/messages', max_tokens: 1024 }];
    helpers.setSnapshot({ ai: saved });
    helpers.renderAi(saved);
    const $ = id => dom.window.document.getElementById(id);
    $('ai-profiles').value = '0';
    await $('ai-profiles').onchange();
    expect(helpers.collectConnectionDraft()).toMatchObject({
      base_url: 'https://two.example.com', model: 'two', max_tokens: 1024, api_key: null,
    });
    expect($('ai-key-current').textContent).toBe('已保存在本机');
    dom.window.close();
  });

  it('discards a stale catalog response after switching to a new service address', async () => {
    let resolveCatalog;
    const { dom } = connectionPage(command => {
      if (command === 'cmd_settings_list_ai_models') {
        return new Promise(resolve => { resolveCatalog = resolve; });
      }
      return Promise.resolve([]);
    });
    const $ = id => dom.window.document.getElementById(id);
    $('ai-provider').value = 'custom';
    $('ai-provider').onchange();
    $('ai-baseurl').value = 'https://old.example.com';
    const pending = $('ai-list-models').onclick();
    $('ai-baseurl').value = 'https://new.example.com';
    $('ai-baseurl').oninput();
    $('ai-model').value = 'new/custom-model';
    $('ai-model').oninput();
    resolveCatalog([{ id: 'old/model' }]);
    await pending;
    expect($('ai-model').value).toBe('new/custom-model');
    expect($('ai-model-catalog').classList.contains('hidden')).toBe(true);
    expect($('ai-list-models').disabled).toBe(false);
    dom.window.close();
  });

  it('keeps manual input when the service does not list models', async () => {
    const { dom, helpers } = connectionPage(async () => { throw 'model_unavailable'; });
    const $ = id => dom.window.document.getElementById(id);
    await $('ai-list-models').onclick();
    expect($('ai-catalog-status').textContent).toContain('可以直接填写模型名称');
    expect(helpers.collectConnectionDraft().model).toBe('saved-model');
    dom.window.close();
  });

  it('saves only the connection and retains another section’s unsaved edits', async () => {
    const calls = [];
    const { dom, helpers } = connectionPage(async (command, args) => {
      calls.push([command, args]);
      return command === 'cmd_settings_load' ? { ai: ai() } : null;
    });
    helpers.markDirty('user');
    const model = dom.window.document.getElementById('ai-model');
    model.value = 'new-model';
    model.dispatchEvent(new dom.window.Event('input'));
    expect(await helpers.saveAiConnection()).toBe(true);
    expect(calls.map(x => x[0])).toEqual(['cmd_settings_save_ai', 'cmd_settings_apply', 'cmd_settings_load']);
    expect(calls[0][1].payload.model).toBe('new-model');
    expect(calls[0][1].payload.api_key).toBeNull();
    expect(helpers.getDirty().user).toBe(true);
    expect(helpers.getDirty().ai).toBe(false);
    dom.window.close();
  });

  it('restores connection dirty state when a later batch apply fails', async () => {
    const calls = [];
    const { dom, helpers } = connectionPage(async (command, args) => {
      calls.push([command, args]);
      if (command === 'cmd_settings_load') return { ai: ai() };
      if (command === 'cmd_settings_apply') throw new Error('apply failed');
      return null;
    });
    helpers.markDirty('user');
    const model = dom.window.document.getElementById('ai-model');
    model.value = 'new-model';
    model.dispatchEvent(new dom.window.Event('input'));

    await helpers.saveAll();

    expect(calls.filter(([command]) => command !== 'cmd_settings_log').map(([command]) => command)).toEqual([
      'cmd_settings_save_ai',
      'cmd_settings_load',
      'cmd_settings_save_user',
      'cmd_settings_apply',
    ]);
    expect(helpers.getDirty()).toMatchObject({ ai: true, user: true });
    const toast = dom.window.document.getElementById('toast');
    expect(toast.classList.contains('err')).toBe(true);
    expect(toast.textContent).toContain('还没有生效');
    expect(toast.textContent).not.toBe('已保存');
    dom.window.close();
  });

  it('includes the saved connection in partial-save feedback when a later section fails', async () => {
    const { dom, helpers } = connectionPage(async command => {
      if (command === 'cmd_settings_load') return { ai: ai() };
      if (command === 'cmd_settings_save_user') throw new Error('user failed');
      return null;
    });
    helpers.markDirty('user');
    const model = dom.window.document.getElementById('ai-model');
    model.value = 'new-model';
    model.dispatchEvent(new dom.window.Event('input'));

    await helpers.saveAll();

    expect(helpers.getDirty()).toMatchObject({ ai: true, user: true });
    const toast = dom.window.document.getElementById('toast');
    expect(toast.classList.contains('err')).toBe(true);
    expect(toast.textContent).toContain('连接已保存');
    expect(toast.textContent).toContain('还有设置未完成');
    expect(toast.textContent).not.toBe('已保存');
    dom.window.close();
  });

  it('invalidates a successful check after the draft changes, without saving during a check', async () => {
    const calls = [];
    const { dom, helpers } = connectionPage(async command => {
      calls.push(command);
      return { status: 'verified', elapsed_ms: 25 };
    });
    await helpers.testAiConnection();
    expect(calls).toEqual(['cmd_settings_test_ai']);
    expect(dom.window.document.getElementById('connection-status').dataset.state).toBe('verified');
    const model = dom.window.document.getElementById('ai-model');
    model.value = 'different-model';
    model.dispatchEvent(new dom.window.Event('input'));
    expect(dom.window.document.getElementById('connection-status').dataset.state).toBe('unverified');
    dom.window.close();
  });

  it('keeps a failed check from overwriting a later render', async () => {
    let resolveCheck;
    const { dom, helpers } = connectionPage(() => new Promise(resolve => { resolveCheck = resolve; }));
    const pending = helpers.testAiConnection();
    helpers.renderAi(ai());
    resolveCheck({ status: 'unauthorized' });
    await pending;
    expect(dom.window.document.getElementById('connection-status').dataset.state).toBe('unverified');
    expect(dom.window.document.getElementById('connection-fields').disabled).toBe(false);
    dom.window.close();
  });

  it('requires a valid custom endpoint and a whole-number reply limit', () => {
    const { dom, helpers } = connectionPage();
    dom.window.document.getElementById('ai-provider').value = 'custom';
    dom.window.document.getElementById('ai-baseurl').value = 'https://example.com?key=secret';
    expect(() => helpers.collectConnectionDraft()).toThrow('服务地址无效');
    dom.window.document.getElementById('ai-baseurl').value = 'https://example.com';
    dom.window.document.getElementById('ai-maxtokens').value = '1.5';
    expect(() => helpers.collectConnectionDraft()).toThrow('正整数');
    dom.window.close();
  });
});

describe('settings save and reset lifecycle', () => {
  function settingsPage(invoke) {
    const html = fs.readFileSync(resolve(process.cwd(), 'settings.html'), 'utf8');
    return loadSettings(html, invoke);
  }

  it('keeps sections dirty when applying the saved settings fails', async () => {
    const calls = [];
    const { dom, helpers } = settingsPage(async command => {
      calls.push(command);
      if (command === 'cmd_settings_apply') throw new Error('apply failed');
      return null;
    });
    helpers.markDirty('user');
    helpers.markDirty('actions');

    await helpers.saveAll();

    expect(calls.filter(command => command !== 'cmd_settings_log')).toEqual([
      'cmd_settings_save_user',
      'cmd_settings_save_actions',
      'cmd_settings_apply',
    ]);
    expect(helpers.getDirty()).toMatchObject({ user: true, actions: true });
    expect(dom.window.document.getElementById('btn-save').disabled).toBe(false);
    const toast = dom.window.document.getElementById('toast');
    expect(toast.classList.contains('err')).toBe(true);
    expect(toast.textContent).toContain('还没有生效');
    expect(toast.textContent).toContain('再点一次保存');
    expect(toast.textContent).not.toBe('已保存');
    dom.window.close();
  });

  it('reports a partial save accurately and leaves the whole batch retryable', async () => {
    const calls = [];
    const { dom, helpers } = settingsPage(async command => {
      calls.push(command);
      if (command === 'cmd_settings_save_actions') throw new Error('actions failed');
      return null;
    });
    helpers.markDirty('user');
    helpers.markDirty('actions');

    await helpers.saveAll();

    expect(calls.filter(command => command !== 'cmd_settings_log')).toEqual([
      'cmd_settings_save_user',
      'cmd_settings_save_actions',
    ]);
    expect(helpers.getDirty()).toMatchObject({ user: true, actions: true });
    const toast = dom.window.document.getElementById('toast');
    expect(toast.classList.contains('err')).toBe(true);
    expect(toast.textContent).toContain('你告诉它的已保存');
    expect(toast.textContent).toContain('还有设置未完成');
    expect(toast.textContent).toContain('未完成的部分会重试');
    expect(toast.textContent).not.toBe('已保存');
    dom.window.close();
  });

  it('does not reset appearance from the diagnostics page', async () => {
    const calls = [];
    const { dom, helpers } = settingsPage(async (command, args) => {
      calls.push([command, args]);
      return null;
    });
    helpers.setCurrentPage('expert', 'diagnostics');

    const resetting = helpers.resetCurrent();
    const layer = dom.window.document.getElementById('confirm-layer');
    if (!layer.classList.contains('hidden')) {
      dom.window.document.getElementById('confirm-ok').click();
    }
    await resetting;

    expect(calls.filter(([command]) => command === 'cmd_settings_reset')).toEqual([]);
    expect(calls.filter(([command]) => command === 'cmd_settings_save_appearance')).toEqual([]);
    expect(layer.classList.contains('hidden')).toBe(true);
    expect(dom.window.document.getElementById('toast').textContent).not.toBe('已重置');
    dom.window.close();
  });

  it('does not report cancelled changes when reloading them fails', async () => {
    const calls = [];
    const { dom, helpers } = loadSettings('<div id="toast" class="toast hidden"></div>', async command => {
      calls.push(command);
      if (command === 'cmd_settings_load') throw new Error('load failed');
      return null;
    });

    await helpers.cancelChanges();

    expect(calls.filter(command => command !== 'cmd_settings_log')).toEqual(['cmd_settings_load']);
    const toast = dom.window.document.getElementById('toast');
    expect(toast.classList.contains('err')).toBe(true);
    expect(toast.textContent).toContain('加载配置失败');
    expect(toast.textContent).not.toContain('已取消修改');
    dom.window.close();
  });
});

describe('interactive cat preview', () => {
  const asset = () => ({
    image: {}, manifest: { sprite: { frameWidth: 32, frameHeight: 32, columns: 4, rows: 2, frameCount: 8 },
      states: { idle: { frames: [{ sprite: 0, duration: 100 }] },
        happy: { frames: [{ sprite: 2, duration: 100 }, { sprite: 3, duration: 200 }] },
        sleep: { frames: [{ sprite: 6, duration: 400 }] } } },
  });

  it('uses real manifest frame indices and durations, including loop boundaries', () => {
    const { dom, helpers } = loadSettings();
    const frames = helpers.petPreviewFrames(asset(), 'happy');
    expect([0, 99, 100, 299, 300].map(time => helpers.petPreviewFrameAt(frames, time))).toEqual([2, 2, 3, 3, 2]);
    expect(helpers.availablePetPreviewStates(asset()).map(x => x[0])).toEqual(['idle', 'happy', 'sleep']);
    expect(helpers.petPreviewFrames({ manifest: { states: { idle: { frames: {} } } } }, 'idle')).toEqual([]);
    dom.window.close();
  });

  it('cycles only available states without saving or marking settings dirty', () => {
    const calls = [];
    const { dom, helpers } = loadSettings('<button id="pet-preview-play"><canvas id="pet-large-preview" width="192" height="192"></canvas></button><span id="pet-preview-state"></span>', command => calls.push(command));
    const drawn = [];
    dom.window.document.querySelector('canvas').getContext = () => ({ clearRect() {}, drawImage(...args) { drawn.push(args.slice(1, 3)); } });
    helpers.bindPetPreview();
    helpers.setPetPreviewAsset(asset());
    const button = dom.window.document.getElementById('pet-preview-play');
    button.click();
    expect(dom.window.document.getElementById('pet-preview-state').textContent).toBe('开心');
    button.click();
    expect(dom.window.document.getElementById('pet-preview-state').textContent).toBe('打个盹');
    expect(drawn).toEqual([[64, 0], [64, 32]]);
    expect(calls).toEqual([]);
    expect(Object.values(helpers.getDirty()).some(Boolean)).toBe(false);
    helpers.stopPetPreview();
    expect(dom.window.document.getElementById('pet-preview-state').textContent).toBe('安静待着');
    dom.window.close();
  });
});

describe('agent connectors panel', () => {
  const statuses = [
    { source: 'claude_code', installed: true, path: '~/.claude/settings.json' },
    { source: 'codex', installed: true, path: '~/.codex/config.toml' },
    { source: 'zcode', installed: false, path: '~/.zcode/cli/config.json' },
    { source: 'pi', installed: false, path: '~/.pi/agent/extensions/bitcat-watch.ts' },
    { source: 'opencode', installed: true, path: '~/.config/opencode/plugins/bitcat-watch.js' },
  ];

  function loadConnectors(sessions = []) {
    const { dom, helpers } = loadSettings('<div id="aw-connectors"></div>');
    helpers.setConnectorStatuses(statuses);
    helpers.setLatestAgentSnapshot({ sessions });
    helpers.renderConnectors();
    return { dom, helpers };
  }

  it('renders one row per source and shows the repair button only for missing ones', () => {
    const { dom } = loadConnectors();
    const rows = [...dom.window.document.querySelectorAll('.connector-row')];
    expect(rows.map(row => row.dataset.source)).toEqual(['claude_code', 'codex', 'zcode', 'pi', 'opencode']);
    expect(rows.map(row => row.querySelector('strong').textContent))
      .toEqual(['Claude Code', 'Codex', 'ZCode', 'pi', 'opencode']);
    const repairButtons = dom.window.document.querySelectorAll('[data-repair-source]');
    expect(repairButtons.length).toBe(2);
    expect([...repairButtons].map(button => button.dataset.repairSource)).toEqual(['zcode', 'pi']);
    dom.window.close();
  });

  it('marks rows connected only with a recent event, otherwise idle', () => {
    const now = Date.now();
    const { dom, helpers } = loadConnectors([
      { source: 'claude_code', updated_at_ms: now - 60_000 },
      { source: 'codex', updated_at_ms: now - 3 * 24 * 60 * 60 * 1000 },
    ]);
    const stateOf = source =>
      dom.window.document.querySelector(`[data-source="${source}"] .connector-icon`).dataset.state;
    expect(stateOf('claude_code')).toBe('ready');
    expect(stateOf('codex')).toBe('idle');
    expect(stateOf('zcode')).toBe('missing');
    expect(stateOf('pi')).toBe('missing');
    expect(stateOf('opencode')).toBe('idle');
    expect(helpers.connectorState({ source: 'dsh', installed: true }, 0, now).hint).toContain('只读本机任务状态');
    expect(helpers.connectorState({ source: 'pi', installed: false }, 0, now)).toEqual({
      state: 'missing', icon: 'error', hint: '未接入',
    });
    dom.window.close();
  });
});

describe('agent session rows', () => {
  it('uses the shared scene icon and backend headline', () => {
    const { dom, helpers } = loadSettings('<div id="aw-sessions"></div>');
    helpers.renderAgentSessions({
      sessions: [{
        session_id: 's1',
        source: 'claude_code',
        machine: 'QY',
        workspace: 'E:\\ai\\8bit',
        workspace_name: '8bit',
        status: 'tool_running',
        status_label: '工具运行中',
        tool_name: 'Bash',
        display: { action_label: 'Shell', headline: '正在执行' },
      }],
    });

    const row = dom.window.document.querySelector('.agent-session');
    expect(row.querySelector('.agent-session-icon svg')).not.toBeNull();
    expect(row.querySelector('.agent-session-status')?.textContent).toBe('正在执行');
    expect(row.querySelector('.agent-session-meta')?.textContent).toContain('Claude Code');
    expect(row.querySelector('.agent-session-meta')?.textContent).toContain('Bash');
    dom.window.close();
  });
});

describe('action key rows', () => {
  const catalogBtn = { name: 'A', label: '确认', position: '面键-右下', order: 2 };
  const launchDef = { type: 'launch', program: 'D:\\tools\\obs.exe', args: '', workdir: '', terminal: true };

  it('merges position into the key meta as a parenthetical', () => {
    const { helpers } = loadSettings('<div></div>');
    expect(helpers.positionLabel('面键-右下')).toBe('右下面键');
    expect(helpers.positionLabel('左上边缘')).toBe('左上边缘');
    expect(helpers.keyMetaText(catalogBtn, '')).toBe('确认（右下面键）');
    expect(helpers.keyMetaText({ name: 'X', label: '', position: '' }, 'Select + ↑'))
      .toBe('触发 Select + ↑');
  });

  it('renders unbound rows without a summary and collapsed', () => {
    const { dom, helpers } = loadSettings('<div id="holder"></div>');
    const row = helpers.renderActionItem(catalogBtn, null);
    dom.window.document.getElementById('holder').appendChild(row);
    expect(row.classList.contains('unbound')).toBe(true);
    expect(row.querySelector('.key-meta').textContent).toBe('确认（右下面键）');
    expect(row.querySelector('.action-summary').textContent).toBe('');
    // 隐藏靠 CSS 的 .unbound 规则（jsdom 不加载外部样式表），这里断言类契约。
    expect(row.classList.contains('expanded')).toBe(false);
    dom.window.close();
  });

  it('shows a one-line summary for bound rows and expands the form on click', () => {
    const { dom, helpers } = loadSettings('<div id="holder"></div>');
    const row = helpers.renderActionItem(catalogBtn, launchDef);
    dom.window.document.getElementById('holder').appendChild(row);
    expect(row.classList.contains('unbound')).toBe(false);
    // 类型已由右侧下拉框表达，摘要只说"做什么"，不重复类型名。
    expect(row.querySelector('.action-summary').textContent).toBe('打开 D:\\tools\\obs.exe');
    expect(row.classList.contains('expanded')).toBe(false);

    row.querySelector('.action-summary').click();
    expect(row.classList.contains('expanded')).toBe(true);
    expect(row.querySelector('.action-summary').getAttribute('aria-expanded')).toBe('true');
    const labels = [...row.querySelectorAll('.ai-body label')].map(l => l.textContent);
    expect(labels).toContain('键盘快捷键');
    expect(row.querySelector('.row.with-hint .row-hint').textContent).toContain('留空关闭');
    dom.window.close();
  });

  it('auto-expands when a type is picked and collapses back on unbind', () => {
    const { dom, helpers } = loadSettings('<div id="holder"></div>');
    const row = helpers.renderActionItem(catalogBtn, null);
    dom.window.document.getElementById('holder').appendChild(row);
    const select = row.querySelector('.a-type');
    select.value = 'screenshot';
    select.dispatchEvent(new dom.window.Event('change'));
    expect(row.classList.contains('expanded')).toBe(true);
    expect(row.querySelector('.action-summary').textContent).toBe('立即截图分析');

    select.value = 'unbound';
    select.dispatchEvent(new dom.window.Event('change'));
    expect(row.classList.contains('expanded')).toBe(false);
    expect(row.classList.contains('unbound')).toBe(true);
    dom.window.close();
  });
});

describe('connector headline', () => {
  const head = '<div id="aw-connectors"></div><span id="aw-connectors-status"></span><button id="aw-connectors-check"></button>';

  it('summarizes counts in the section head and de-emphasizes the check button when all connected', () => {
    const { dom, helpers } = loadSettings(head);
    const status = dom.window.document.getElementById('aw-connectors-status');
    const check = dom.window.document.getElementById('aw-connectors-check');

    helpers.setConnectorStatuses([
      { source: 'claude_code', installed: true },
      { source: 'codex', installed: true },
      { source: 'pi', installed: false },
      { source: 'opencode', installed: true },
    ]);
    helpers.renderConnectorHeadline();
    expect(status.textContent).toBe('3 已接入 · 1 未接入');
    expect(status.dataset.state).toBe('missing');
    expect(check.classList.contains('ghost')).toBe(false);

    helpers.setConnectorStatuses([
      { source: 'claude_code', installed: true },
      { source: 'codex', installed: true },
      { source: 'pi', installed: true },
      { source: 'opencode', installed: true },
    ]);
    helpers.renderConnectorHeadline();
    expect(status.textContent).toBe('4 已接入');
    expect(status.dataset.state).toBe('ready');
    expect(check.classList.contains('ghost')).toBe(true);
    dom.window.close();
  });

  it('keeps the error path when statuses cannot be read', () => {
    const { dom, helpers } = loadSettings(head);
    helpers.setConnectorStatuses(null);
    helpers.renderConnectorHeadline();
    const status = dom.window.document.getElementById('aw-connectors-status');
    expect(status.textContent).toBe('读取失败');
    expect(status.dataset.state).toBe('error');
    dom.window.close();
  });
});

describe('shortcut keycaps', () => {
  it('maps accelerator tokens to platform keycap labels', () => {
    const { helpers } = loadSettings('<div></div>');
    // jsdom 非 Mac 环境：CommandOrControl 译为 Ctrl。
    expect(helpers.shortcutChips('CommandOrControl+Alt+Space')).toEqual(['Ctrl', 'Alt', '空格']);
    expect(helpers.shortcutChips('Ctrl+Shift+Z')).toEqual(['Ctrl', 'Shift', 'Z']);
    expect(helpers.shortcutChips('cmd+left')).toEqual(['⌘', '←']);
    expect(helpers.shortcutChips('')).toEqual([]);
  });

  it('renders one keycap per subcommand with visible separation', () => {
    const { dom, helpers } = loadSettings(
      '<div class="shortcut-field" id="shortcut-field"><div id="a-shortcut-chips"></div><input id="a-shortcut" value="CommandOrControl+Alt+Space" /></div>'
    );
    helpers.renderShortcutChips();
    const keys = [...dom.window.document.querySelectorAll('#a-shortcut-chips kbd')];
    expect(keys.map(k => k.textContent)).toEqual(['Ctrl', 'Alt', '空格']);
    dom.window.close();
  });
});

describe('permission gate strip', () => {
  const gateDom = `
    <input type="checkbox" id="perm-onboarding-completed" checked />
    <input type="checkbox" id="perm-screenshot" checked />
    <input type="checkbox" id="perm-camera" />
    <input type="checkbox" id="perm-shell" checked />
    <input type="checkbox" id="perm-read-file" />
    <input type="checkbox" id="perm-clipboard" />
    <input type="checkbox" id="perm-window-query" /><input type="checkbox" id="perm-agent-watch" /><input type="checkbox" id="perm-foreground" />
    <input type="checkbox" id="perm-launch" />
    <input type="checkbox" id="perm-hotkey" />
    <input type="checkbox" id="perm-agent-remote" />
    <h3 id="perm-gate-title"></h3>
    <p id="perm-gate-summary"></p>
    <span class="connector-dot" id="perm-dot-screenshot"></span><strong id="perm-status-screenshot"></strong>
    <span class="connector-dot" id="perm-dot-camera"></span><strong id="perm-status-camera"></strong>
    <span class="connector-dot" id="perm-dot-tools"></span><strong id="perm-status-tools"></strong>
    <span class="connector-dot" id="perm-dot-remote"></span><strong id="perm-status-remote"></strong>
  `;

  it('uses the unified vocabulary and dot states', () => {
    const { dom, helpers } = loadSettings(gateDom);
    helpers.updatePermissionGateSummary();
    const doc = dom.window.document;
    expect(doc.getElementById('perm-gate-title').textContent).toBe('首次说明已确认');
    expect(doc.getElementById('perm-gate-summary').textContent).not.toContain('app_settings.json');
    expect(doc.getElementById('perm-status-screenshot').textContent).toBe('开启');
    expect(doc.getElementById('perm-dot-screenshot').dataset.state).toBe('ready');
    expect(doc.getElementById('perm-status-camera').textContent).toBe('关闭');
    expect(doc.getElementById('perm-dot-camera').dataset.state).toBe('idle');
    expect(doc.getElementById('perm-status-tools').textContent).toBe('部分允许 1/6');
    expect(doc.getElementById('perm-dot-tools').dataset.state).toBe('missing');
    dom.window.close();
  });

  it('reports 拦截 when no high-risk tool is enabled', () => {
    const { dom, helpers } = loadSettings(gateDom);
    dom.window.document.getElementById('perm-shell').checked = false;
    helpers.updatePermissionGateSummary();
    expect(dom.window.document.getElementById('perm-status-tools').textContent).toBe('拦截');
    expect(dom.window.document.getElementById('perm-dot-tools').dataset.state).toBe('missing');
    dom.window.close();
  });
});

describe('memory relative time', () => {
  it('refuses year-less display strings instead of letting V8 default to 2001', () => {
    const { helpers } = loadSettings('<div></div>');
    // "05-30 20:25" 无年份：V8 legacy 解析会补 2001 年 → 九千多天前；现在原样返回。
    expect(helpers.memoryRelativeTime('05-30 20:25')).toBe('05-30 20:25');
    const threeDaysAgo = new Date(Date.now() - 3 * 86400000).toISOString();
    expect(helpers.memoryRelativeTime(threeDaysAgo)).toBe('3 天前');
    expect(helpers.memoryRelativeTime('')).toBe('时间未记录');
  });
});
