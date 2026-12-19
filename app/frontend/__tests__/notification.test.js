import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { JSDOM } from 'jsdom';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

const script = readFileSync(resolve(process.cwd(), 'js/notification.js'), 'utf8');
const iconsScript = readFileSync(resolve(process.cwd(), 'js/agent_icons.js'), 'utf8');

function createDom(invoke = vi.fn().mockResolvedValue(undefined)) {
  const dom = new JSDOM(`<!doctype html>
    <main id="notification" class="notification hidden" aria-live="polite" aria-hidden="true" inert>
      <span id="notificationIcon" class="notification-icon"></span>
      <section class="notification-copy">
        <div class="notification-title" id="notificationTitle"></div>
        <div class="notification-body" id="notificationBody"></div>
        <div class="notification-actions" id="notificationActions"></div>
      </section>
    </main>`, {
    url: 'http://localhost/notification.html',
    runScripts: 'outside-only',
  });
  dom.window.__TAURI__ = {
    core: { invoke },
    event: { listen: vi.fn().mockResolvedValue(() => {}) },
  };
  dom.window.setTimeout = (fn) => {
    dom.window.__lastTimeout = fn;
    return 1;
  };
  dom.window.clearTimeout = vi.fn();
  dom.window.eval(iconsScript);
  dom.window.eval(script);
  return { dom, invoke };
}

describe('notification island', () => {
  let dom;
  let invoke;

  beforeEach(() => {
    ({ dom, invoke } = createDom());
  });

  afterEach(() => {
    dom?.window?.close();
  });

  it('restores keyboard access when a hidden notification is shown', () => {
    const root = dom.window.document.getElementById('notification');
    expect(root.classList.contains('hidden')).toBe(true);
    expect(root.hasAttribute('inert')).toBe(true);
    expect(root.getAttribute('aria-hidden')).toBe('true');

    dom.window.__notificationShow({
      title: '喝水',
      tone: 'warning',
      actions: [{ id: 'snooze_10', label: '10 分钟后' }],
    });

    expect(root.classList.contains('hidden')).toBe(false);
    expect(root.hasAttribute('inert')).toBe(false);
    expect(root.getAttribute('aria-hidden')).toBe('false');
    const button = dom.window.document.querySelector('.notification-action');
    button.focus();
    expect(dom.window.document.activeElement).toBe(button);
  });

  it('blocks hidden actions and clears focus and controls after exit', () => {
    dom.window.__notificationShow({
      title: '喝水',
      tone: 'warning',
      actions: [{ id: 'complete', label: '完成' }],
    });
    const root = dom.window.document.getElementById('notification');
    const actions = dom.window.document.getElementById('notificationActions');
    const button = actions.querySelector('.notification-action');
    button.focus();
    expect(dom.window.document.activeElement).toBe(button);

    root.click();
    dom.window.__lastTimeout();

    expect(root.classList.contains('hidden')).toBe(true);
    expect(root.hasAttribute('inert')).toBe(true);
    expect(root.getAttribute('aria-hidden')).toBe('true');
    button.click();
    expect(invoke).not.toHaveBeenCalledWith('cmd_notification_action', expect.anything());

    dom.window.__lastTimeout();

    expect(dom.window.document.activeElement).not.toBe(button);
    expect(actions.children).toHaveLength(0);
    button.focus();
    button.click();
    expect(dom.window.document.activeElement).not.toBe(button);
    expect(invoke).not.toHaveBeenCalledWith('cmd_notification_action', expect.anything());
  });

  it('renders reminder payload with calm expanded actions', () => {
    dom.window.__notificationShow({
      title: '喝水',
      body: '该喝水了',
      tone: 'warning',
      source: 'reminder',
      ttl_ms: 12000,
      reminder_id: 'rem_1',
      actions: [{ id: 'snooze_10', label: '10 分钟后' }],
    });

    const root = dom.window.document.getElementById('notification');
    expect(root.classList.contains('hidden')).toBe(false);
    expect(root.classList.contains('expanded')).toBe(true);
    expect(root.classList.contains('tone-warning')).toBe(true);
    expect(dom.window.document.getElementById('notificationTitle').textContent).toBe('喝水');
    expect(dom.window.document.querySelector('.notification-icon svg')).not.toBeNull();
    expect(dom.window.document.querySelector('.notification-action').textContent).toBe('10 分钟后');
  });

  it('disables the action while waiting and fades only after ipc succeeds', async () => {
    let resolveAction;
    const actionResult = new Promise((resolve) => {
      resolveAction = resolve;
    });
    invoke.mockImplementation((command) => (
      command === 'cmd_notification_action' ? actionResult : Promise.resolve()
    ));
    dom.window.__notificationShow({
      title: '喝水',
      tone: 'warning',
      reminder_id: 'rem_1',
      actions: [{ id: 'complete', label: '完成' }],
    });
    const root = dom.window.document.getElementById('notification');
    const button = dom.window.document.querySelector('.notification-action');
    button.click();

    expect(invoke).toHaveBeenCalledWith('cmd_notification_action', {
      action: 'complete',
      reminderId: 'rem_1',
    });
    expect(button.disabled).toBe(true);
    expect(root.classList.contains('hidden')).toBe(false);

    resolveAction();
    await vi.waitFor(() => {
      expect(root.classList.contains('hidden')).toBe(true);
    });
  });

  it('keeps a failed reminder action visible and retries it successfully', async () => {
    let rejectAction;
    invoke.mockImplementation((command) => {
      if (command !== 'cmd_notification_action') return Promise.resolve();
      return new Promise((resolve, reject) => {
        rejectAction = reject;
      });
    });
    dom.window.__notificationShow({
      title: '喝水',
      body: '该喝水了',
      tone: 'warning',
      reminder_id: 'rem_1',
      actions: [{ id: 'complete', label: '完成' }],
    });
    const root = dom.window.document.getElementById('notification');
    const body = dom.window.document.getElementById('notificationBody');
    const button = dom.window.document.querySelector('.notification-action');
    button.click();
    rejectAction(new Error('save failed'));

    await vi.waitFor(() => {
      expect(body.textContent).toBe('完成没有成功，请重试。');
    });
    expect(root.classList.contains('hidden')).toBe(false);
    expect(root.classList.contains('tone-danger')).toBe(true);
    expect(button.textContent).toBe('重试');
    expect(button.disabled).toBe(false);

    invoke.mockResolvedValue(undefined);
    button.click();

    await vi.waitFor(() => {
      expect(root.classList.contains('hidden')).toBe(true);
    });
    expect(invoke.mock.calls.filter(([command]) => command === 'cmd_notification_action')).toHaveLength(2);
  });

  it('dismisses quickly when the notification body is clicked', () => {
    dom.window.__notificationShow({
      title: 'Agent completed',
      tone: 'success',
      ttl_ms: 12000,
    });

    dom.window.document.getElementById('notification').click();
    dom.window.__lastTimeout();

    expect(dom.window.document.getElementById('notification').classList.contains('hidden')).toBe(true);
    expect(invoke).not.toHaveBeenCalledWith('cmd_notification_action', expect.anything());
  });

  it('double click expands and extends the notification instead of dismissing', () => {
    dom.window.__notificationShow({
      title: 'Agent completed',
      body: 'bitcat · Codex',
      tone: 'success',
      ttl_ms: 12000,
    });

    const root = dom.window.document.getElementById('notification');
    root.click();
    root.dispatchEvent(new dom.window.MouseEvent('dblclick', { bubbles: true }));

    expect(root.classList.contains('hidden')).toBe(false);
    expect(root.classList.contains('expanded')).toBe(true);
  });

  it('does not hide a fresh notification during the previous exit animation', () => {
    const win = dom.window;
    win.__notificationShow({ id: 'first', title: '旧任务' });
    win.document.getElementById('notification').click();
    win.__lastTimeout();
    const oldExit = win.__lastTimeout;
    win.__notificationShow({ id: 'next', title: '新任务' });
    oldExit();
    expect(win.document.getElementById('notificationTitle').textContent).toBe('新任务');
    expect(invoke).not.toHaveBeenCalledWith('cmd_notification_hide');
  });

  it('reports rendered IDs once and only after a queued item becomes visible', () => {
    const win = dom.window;
    const frames = [];
    win.requestAnimationFrame = fn => frames.push(fn);
    const drain = () => { while (frames.length) frames.shift()(); };
    for (const id of ['a', 'a', 'b']) win.__notificationShow({ id, title: id });
    const reports = () => invoke.mock.calls.filter(([cmd]) => cmd === 'cmd_notification_rendered').map(([, args]) => args.id);
    expect(reports()).toEqual([]);
    drain();
    expect(reports()).toEqual(['a']);
    win.document.getElementById('notification').click();
    win.__lastTimeout();
    win.__lastTimeout();
    drain();
    expect(reports()).toEqual(['a', 'b']);
  });

  it('queues notifications instead of replacing the visible one', () => {
    dom.window.__notificationShow({ title: 'First', tone: 'warning', ttl_ms: 12000 });
    dom.window.__notificationShow({ title: 'Second', tone: 'success', ttl_ms: 12000 });

    expect(dom.window.document.getElementById('notificationTitle').textContent).toBe('First');

    dom.window.document.getElementById('notification').click();
    dom.window.__lastTimeout();
    dom.window.__lastTimeout();

    expect(dom.window.document.getElementById('notificationTitle').textContent).toBe('Second');
    expect(dom.window.document.getElementById('notification').classList.contains('hidden')).toBe(false);
  });

  it('asks the host window to resize for expanded content', () => {
    dom.window.__notificationShow({
      title: 'Drink water',
      body: 'Three minutes are up',
      tone: 'warning',
      ttl_ms: 12000,
      actions: [{ id: 'complete', label: 'Done' }],
    });

    expect(invoke).toHaveBeenCalledWith('cmd_notification_resize', { height: expect.any(Number) });
  });

  it('deduplicates the same notification id from event and eval delivery', () => {
    dom.window.__notificationShow({ id: 'agent-watch-s1-42', title: 'Done', tone: 'success', ttl_ms: 12000 });
    dom.window.__notificationShow({ id: 'agent-watch-s1-42', title: 'Done', tone: 'success', ttl_ms: 12000 });

    expect(dom.window.document.getElementById('notificationTitle').textContent).toBe('Done');

    dom.window.document.getElementById('notification').click();
    dom.window.__lastTimeout();
    dom.window.__lastTimeout();

    expect(dom.window.document.getElementById('notification').classList.contains('hidden')).toBe(true);
    expect(dom.window.document.getElementById('notificationTitle').textContent).toBe('Done');
  });
});
