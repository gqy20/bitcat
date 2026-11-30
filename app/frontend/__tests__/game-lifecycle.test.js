import { readFileSync } from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { beforeEach, describe, expect, it } from 'vitest';

const engineSource = readFileSync(path.join(process.cwd(), 'js/game_engine.js'), 'utf8');
const gameHtml = readFileSync(path.join(process.cwd(), 'game.html'), 'utf8');
const body = gameHtml.match(/<body[^>]*>([\s\S]*)<\/body>/i)?.[1] || '';

const flush = async () => {
  await Promise.resolve();
  await Promise.resolve();
  await Promise.resolve();
};

describe('production game lifecycle run protocol', () => {
  let calls;
  let runCounter;
  let failNextEnd;

  beforeEach(() => {
    calls = [];
    runCounter = 0;
    failNextEnd = false;
    document.body.innerHTML = body;
    window.BitCatGames = {};
    window.requestAnimationFrame = () => 0;
    window.__TAURI__ = {
      core: {
        invoke: async (command, args = {}) => {
          calls.push({ command, args });
          if (command === 'cmd_get_current_game') {
            return {
              game_type: 'test',
              title: 'Lifecycle Test',
              grid: { width: 10, height: 8, cell_size: 24 },
              player: { speed_ms: 100, initial_length: 2 },
              rules: { walls_kill: true, self_kill: true, food_count: 1, speed_ramp: 1, win_length: 3 },
              theme: { head: 'cat', body: 'trail', food: 'fish', trail_alpha: 1 },
              dialogue: { start: 'start', win: 'win', lose: 'lose' },
            };
          }
          if (command === 'cmd_game_run_start') {
            runCounter += 1;
            return { run_id: `run-${runCounter}`, instance_id: 'instance-1', attempt: runCounter, started_at_ms: runCounter * 1000 };
          }
          if (command === 'cmd_game_end' && failNextEnd) {
            failNextEnd = false;
            throw new Error('temporary IPC failure');
          }
          return null;
        },
      },
      event: { listen: async () => () => {} },
    };
    HTMLCanvasElement.prototype.getContext = () => new Proxy({}, {
      get: (_target, property) => {
        if (property === 'canvas') return document.getElementById('gameCanvas');
        return () => {};
      },
    });
    class TestEngine {
      constructor(config) {
        this.config = config;
        this.state = 'ready';
        this.score = 7;
      }
      update() {}
      render() {}
      getState() { return this.state; }
      handleInput() {}
      endDetails() { return { defeated: 1 }; }
      endText() { return 'ended'; }
    }
    window.BitCatGames.test = (config, host) => new TestEngine(config, host);
    const instrumented = engineSource.replace(
      'window.GameEngineTest = { MemoryEngine, CatchEngine, BattleEngine };',
      `window.GameEngineTest = { MemoryEngine, CatchEngine, BattleEngine };
       window.__gameLifecycleTest = { reportEnd, restartGame, closeEndedGame, getRunId: () => currentRunId };`,
    );
    vm.runInThisContext(instrumented);
  });

  it('settles the ended run before starting the next attempt', async () => {
    await flush();
    expect(window.__gameLifecycleTest.getRunId()).toBe('run-1');

    window.__gameLifecycleTest.reportEnd('win');
    await window.__gameLifecycleTest.restartGame();
    await flush();

    const endIndex = calls.findIndex((call) => call.command === 'cmd_game_end');
    const secondRunIndex = calls.findIndex((call, index) => index > endIndex && call.command === 'cmd_game_run_start');
    expect(endIndex).toBeGreaterThanOrEqual(0);
    expect(secondRunIndex).toBeGreaterThan(endIndex);
    expect(calls[endIndex].args).toMatchObject({ runId: 'run-1', result: 'win', score: 7 });
    expect(window.__gameLifecycleTest.getRunId()).toBe('run-2');
  });

  it('keeps a failed terminal report retryable without losing the run id', async () => {
    await flush();
    failNextEnd = true;
    window.__gameLifecycleTest.reportEnd('cancel');
    await flush();

    expect(window.__gameLifecycleTest.getRunId()).toBe('run-1');
    expect(document.getElementById('overlayActions').classList.contains('hidden')).toBe(false);

    await window.__gameLifecycleTest.closeEndedGame('cancel');
    const successfulEnds = calls.filter((call) => call.command === 'cmd_game_end' && call.args.runId === 'run-1');
    expect(successfulEnds).toHaveLength(2);
    expect(window.__gameLifecycleTest.getRunId()).toBeNull();
  });
});
