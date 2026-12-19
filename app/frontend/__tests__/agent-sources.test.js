import { describe, expect, it } from 'vitest';
import { JSDOM } from 'jsdom';
import fs from 'node:fs';
import { resolve } from 'node:path';

// 唯一来源映射的真值测试：settings 与 agent_watch 浮窗都从这里拿展示名，
// 新增 CLI 时本测试强制同步 compact 短名，避免浮窗窄条出现全名截断。
const script = fs.readFileSync(resolve(process.cwd(), 'js/agent_sources.js'), 'utf8');

function load() {
  const dom = new JSDOM('<!doctype html><body></body>', {
    url: 'http://localhost/agent_sources.html',
    runScripts: 'outside-only',
  });
  dom.window.eval(script);
  return dom.window.AgentSources;
}

describe('AgentSources shared mapping', () => {
  it('exposes the six supported connectors in display order', () => {
    const sources = load();
    expect(sources.list.map(item => item.id)).toEqual([
      'claude_code', 'codex', 'zcode', 'pi', 'opencode', 'dsh',
    ]);
  });

  it('maps snake_case ids to display labels with a fallback', () => {
    const sources = load();
    expect(sources.label('claude_code')).toBe('Claude Code');
    expect(sources.label('codex')).toBe('Codex');
    expect(sources.label('zcode')).toBe('ZCode');
    expect(sources.label('pi')).toBe('pi');
    expect(sources.label('dsh')).toBe('DeepSeek Harness');
    expect(sources.compact('DeepSeek Harness')).toBe('DSH');
    expect(sources.label('opencode')).toBe('opencode');
    expect(sources.label('gemini_cli')).toBe('gemini_cli');
    expect(sources.label('')).toBe('Agent');
  });

  it('maps display labels to compact names for the floating window', () => {
    const sources = load();
    expect(sources.compact('Claude Code')).toBe('Claude');
    expect(sources.compact('Codex')).toBe('Codex');
    expect(sources.compact('ZCode')).toBe('ZCode');
    expect(sources.compact('pi')).toBe('pi');
    expect(sources.compact('opencode')).toBe('opencode');
    expect(sources.compact('未知来源')).toBe('未知来源');
    expect(sources.badge('claude_code')).toBe('CC');
    expect(sources.badge('codex')).toBe('CX');
    expect(sources.badge('zcode')).toBe('Z');
    expect(sources.badge('pi')).toBe('PI');
    expect(sources.badge('opencode')).toBe('OC');
  });
});
