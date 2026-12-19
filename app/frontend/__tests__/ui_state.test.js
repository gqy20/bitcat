import { describe, expect, it } from 'vitest';
import { JSDOM } from 'jsdom';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

function loadUiState() {
  const dom = new JSDOM('<!doctype html>', { runScripts: 'outside-only' });
  dom.window.eval(readFileSync(resolve(process.cwd(), 'js/ui_state.js'), 'utf8'));
  return dom.window.UiState;
}

describe('shared UI state', () => {
  it('uses one music vocabulary and never exposes raw audio errors', () => {
    const UiState = loadUiState();
    expect(UiState.musicMode({ enabled: true, phase: 'listening' })).toMatchObject({
      title: '聆听音乐',
      detail: '等待系统声音',
      notice: true,
    });
    expect(UiState.musicMode({ enabled: true, phase: 'reacting' }).title).toBe('跟随音乐中');
    expect(UiState.musicMode({ enabled: true, phase: 'silent' }).title).toBe('等待音乐');
    const error = UiState.musicMode({
      enabled: true,
      phase: 'error',
      last_error: 'WASAPI internal initialization failed',
    });
    expect(error.title).toBe('音乐舞动启动失败');
    expect(error.detail).not.toContain('WASAPI');
  });

  it('lets the explicit disabled setting override a stale runtime error', () => {
    const UiState = loadUiState();
    expect(UiState.musicMode({ enabled: false, phase: 'error' })).toMatchObject({
      title: '音乐舞动已关闭',
      tone: 'muted',
    });
    expect(UiState.musicMenu({ enabled: false, phase: 'reacting' })).toEqual({
      label: '音乐舞动（设置中已关闭）',
      enabled: false,
      action: 'none',
    });
  });

  it('maps music menu actions from runtime phase rather than performance state', () => {
    const UiState = loadUiState();
    expect(UiState.musicMenu({ enabled: true, phase: 'off' }).action).toBe('start');
    expect(UiState.musicMenu({ enabled: true, phase: 'error' }).action).toBe('start');
    for (const phase of ['listening', 'reacting', 'silent']) {
      expect(UiState.musicMenu({ enabled: true, phase }).action).toBe('stop');
    }
  });

  it('sorts agent sessions by attention and then age without mutating the input', () => {
    const UiState = loadUiState();
    const sessions = [
      { id: 'done', status: 'done', age_sec: 1 },
      { id: 'work', status: 'working', age_sec: 30 },
      { id: 'wait', status: 'waiting', age_sec: 90 },
      { id: 'error', status: 'error', age_sec: 20 },
    ];
    expect(UiState.sortAgentSessions(sessions).map((session) => session.id)).toEqual([
      'error',
      'wait',
      'work',
      'done',
    ]);
    expect(sessions[0].id).toBe('done');
    expect(UiState.agentStatusLabel('working')).toBe('处理中');
    expect(UiState.agentStatusLabel('waiting')).toBe('待处理');
  });
});
