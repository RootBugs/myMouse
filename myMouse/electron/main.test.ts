import { describe, it, expect, vi } from 'vitest';

const mocks = vi.hoisted(() => {
  const ipcHandlers = new Map<string, (...args: any[]) => unknown>();
  const childHandlers = new Map<string, (...args: any[]) => void>();
  const notifications: unknown[] = [];
  const child = {
    stdin: { write: vi.fn(() => true) },
    stdout: { on: vi.fn() },
    on: vi.fn((event: string, cb: (...args: any[]) => void) => {
      childHandlers.set(event, cb);
    }),
    kill: vi.fn(),
  };
  const spawn = vi.fn(() => child);
  return { ipcHandlers, childHandlers, notifications, child, spawn };
});

vi.mock('electron', () => {
  class BrowserWindow {
    webContents = { send: (channel: string, message: unknown) => {
      if (channel === 'mymouse:notification') mocks.notifications.push(message);
    } };
    loadFile() {}
    static getAllWindows() {
      return [new BrowserWindow()];
    }
  }
  return {
    app: {
      isPackaged: false,
      whenReady: vi.fn(async () => {}),
      on: vi.fn(),
      quit: vi.fn(),
    },
    BrowserWindow,
    ipcMain: {
      handle: vi.fn((name: string, cb: (...args: any[]) => unknown) => {
        mocks.ipcHandlers.set(name, cb);
      }),
    },
  };
});

vi.mock('node:child_process', () => ({
  spawn: mocks.spawn,
  default: { spawn: mocks.spawn },
}));

describe('Electron main backend lifecycle', () => {
  it('reports a missing backend executable without an unhandled ENOENT', async () => {
    await import('./main');
    await Promise.resolve();

    expect(mocks.childHandlers.has('error')).toBe(true);
    const handler = mocks.childHandlers.get('error');
    const error = Object.assign(new Error('spawn mymouse-backend.exe ENOENT'), { code: 'ENOENT' });

    expect(() => handler?.(error)).not.toThrow();
    expect(mocks.notifications).toContainEqual({
      notification: 'backendError',
      error: expect.stringContaining('ENOENT'),
    });
  });

  it('respawns the backend after it exits, without double-registering mymouse:call', async () => {
    vi.useFakeTimers();
    try {
      vi.resetModules();
      mocks.spawn.mockClear();
      mocks.ipcHandlers.clear();
      mocks.childHandlers.clear();
      mocks.notifications.length = 0;

      await import('./main');
      await Promise.resolve();

      expect(mocks.spawn).toHaveBeenCalledTimes(1);
      expect(mocks.ipcHandlers.has('mymouse:call')).toBe(true);
      const registrations = mocks.ipcHandlers.size;

      // backend process crashes
      mocks.childHandlers.get('exit')?.(1, null);
      expect(mocks.notifications.some((m) => (m as { notification?: string }).notification === 'backendExit')).toBe(true);

      // mymouse:call rejects while the backend is gone (not hang)
      const handler = mocks.ipcHandlers.get('mymouse:call');
      await expect(handler?.({}, 'status', undefined)).rejects.toThrow(/backend exited/i);

      await vi.advanceTimersByTimeAsync(1000);

      expect(mocks.spawn).toHaveBeenCalledTimes(2); // respawned
      expect(mocks.ipcHandlers.size).toBe(registrations); // no double registration
      // backend is usable again after respawn
      mocks.childHandlers.get('spawn')?.();
    } finally {
      vi.useRealTimers();
    }
  });

  it('does not loop forever when a backend spawns then exits immediately (respawn cap holds)', async () => {
    vi.useFakeTimers();
    try {
      vi.resetModules();
      mocks.spawn.mockClear();
      mocks.ipcHandlers.clear();
      mocks.childHandlers.clear();
      mocks.notifications.length = 0;

      await import('./main');
      await Promise.resolve();
      expect(mocks.spawn).toHaveBeenCalledTimes(1);

      // Simulate: process spawns, then exits non-zero repeatedly (e.g. bad config/port).
      // 'spawn' must NOT reset the respawn cap; only a long-lived stable run should.
      for (let i = 0; i < 10; i++) {
        mocks.childHandlers.get('spawn')?.();
        mocks.childHandlers.get('exit')?.(1, null);
        await vi.advanceTimersByTimeAsync(1000);
      }

      // MAX_RESPAWN_ATTEMPTS is 5: initial + 5 respawns = 6 spawns total, then stop.
      expect(mocks.spawn.mock.calls.length).toBeLessThanOrEqual(6);
      expect(mocks.notifications.some((m) => (m as { notification?: string }).notification === 'backendRespawnFailed')).toBe(true);
    } finally {
      vi.useRealTimers();
    }
  });
});
