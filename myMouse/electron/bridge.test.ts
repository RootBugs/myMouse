import { describe, it, expect, vi } from 'vitest';
import { EventEmitter } from 'node:events';
import { Bridge, type IpcProcess } from './bridge';

function makeMockBackend(): IpcProcess & { emitLine: (line: string) => void; exit: () => void } {
  const emitter = new EventEmitter();
  const exitCallbacks: Array<() => void> = [];
  const proc = {
    stdin: {
      write: (line: string) => {
        const request = JSON.parse(line.trim());
        process.nextTick(() => {
          emitter.emit('data', JSON.stringify({ id: request.id, result: { ok: true } }) + '\n');
        });
        return true;
      },
    },
    stdout: emitter as unknown as IpcProcess['stdout'],
    onExit: (cb: () => void) => {
      exitCallbacks.push(cb);
    },
    emitLine: (line: string) => {
      emitter.emit('data', line + '\n');
    },
    exit: () => {
      for (const cb of exitCallbacks) cb();
    },
  };
  return proc;
}

describe('Bridge', () => {
  it('round trips a status request', async () => {
    const bridge = new Bridge(makeMockBackend());
    await expect(bridge.send('status')).resolves.toMatchObject({ ok: true });
  });

  it('resolves a scalar pairing URI result from the real backend shape', async () => {
    const backend = makeMockBackend();
    backend.stdin.write = () => true;
    const bridge = new Bridge(backend, { timeoutMs: 50 });
    const uri = 'mymouse://pair?code=123456&id=pc-a';
    const pending = bridge.send('pairingUri', { peerId: 'pc-a', fingerprint: 'abc' });
    backend.emitLine(JSON.stringify({ id: 1, result: uri }));

    await expect(pending).resolves.toBe(uri);
  });

  it('delivers a discoveredPeer notification with a string device id', () => {
    const backend = makeMockBackend();
    const bridge = new Bridge(backend);
    const notifications: unknown[] = [];
    bridge.onNotification((message) => notifications.push(message));

    const discovered = {
      notification: 'discoveredPeer',
      id: 'pc-b',
      name: 'PC B',
      address: '127.0.0.1',
      port: 8443,
      fingerprint: 'abc123',
    };
    backend.emitLine(JSON.stringify(discovered));

    expect(notifications).toEqual([discovered]);
  });

  it('notifies on invalid JSON lines instead of silently dropping them', () => {
    const backend = makeMockBackend();
    backend.stdin.write = () => true;
    const bridge = new Bridge(backend);
    const notifications: unknown[] = [];
    bridge.onNotification((message) => notifications.push(message));

    expect(() => {
      backend.emitLine('this is not json');
      backend.emitLine('{"id":1,"result":'); // truncated
    }).not.toThrow();

    expect(notifications).toHaveLength(2);
    for (const message of notifications) {
      expect(message).toMatchObject({ notification: 'malformedIpcMessage' });
    }
  });

  it('rejects a pending send immediately when its reply is malformed (missing result)', async () => {
    const backend = makeMockBackend();
    backend.stdin.write = () => true;
    const bridge = new Bridge(backend, { timeoutMs: 10_000 });

    const pending = bridge.send('status');
    backend.emitLine(JSON.stringify({ id: 1 })); // valid JSON, no `result`

    await expect(pending).rejects.toThrow(/malformed/i);
  });

  it('rejects a pending send immediately when its reply has a null result', async () => {
    const backend = makeMockBackend();
    backend.stdin.write = () => true;
    const bridge = new Bridge(backend, { timeoutMs: 10_000 });

    const pending = bridge.send('status');
    backend.emitLine(JSON.stringify({ id: 1, result: null }));

    await expect(pending).rejects.toThrow(/malformed/i);
  });

  it('rejects a pending send on an unparseable reply for its id instead of hanging ~30s', async () => {
    const backend = makeMockBackend();
    backend.stdin.write = () => true;
    const bridge = new Bridge(backend, { timeoutMs: 10_000 });

    const pending = bridge.send('status');
    backend.emitLine('{"id":1,"result":{"ok":true'); // truncated / invalid JSON

    await expect(pending).rejects.toThrow(/malformed/i);
  });

  it('rejects pending sends when the backend exits', async () => {
    const backend = makeMockBackend();
    const bridge = new Bridge(backend);
    const pending = bridge.send('status');

    backend.exit();

    await expect(pending).rejects.toThrow(/backend exited/i);
    await expect(bridge.send('status')).rejects.toThrow(/backend exited/i);
  });

  it('rejects a pending send after the configured timeout', async () => {
    const backend = makeMockBackend();
    backend.stdin.write = () => true;
    const bridge = new Bridge(backend, { timeoutMs: 20 });

    await expect(bridge.send('slow')).rejects.toThrow(/timed out/i);
  });

  it('ignores malformed replies and does not resolve duplicate ids twice', async () => {
    const backend = makeMockBackend();
    const bridge = new Bridge(backend);
    const notifications: unknown[] = [];
    bridge.onNotification((message) => notifications.push(message));

    await expect(bridge.send('status')).resolves.toMatchObject({ ok: true });
    expect(() => {
      backend.emitLine('null');
      backend.emitLine('42');
      backend.emitLine(JSON.stringify({ id: 'not-a-number', result: { ok: true } }));
      backend.emitLine(JSON.stringify({ id: 1, result: { ok: false, error: 'duplicate' } }));
    }).not.toThrow();

    expect(notifications).toHaveLength(4);
    for (const message of notifications) {
      expect(message).toMatchObject({ notification: 'malformedIpcMessage' });
    }
  });
});
