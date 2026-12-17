import { describe, it, expect, vi, beforeEach } from 'vitest';

const mocks = vi.hoisted(() => ({
  exposed: {} as Record<string, (...args: unknown[]) => Promise<unknown>>,
  invoke: vi.fn(),
  on: vi.fn(),
  removeListener: vi.fn(),
}));

vi.mock('electron', () => ({
  contextBridge: {
    exposeInMainWorld: (_name: string, api: Record<string, (...args: unknown[]) => Promise<unknown>>) => {
      mocks.exposed = api;
    },
  },
  ipcRenderer: {
    invoke: mocks.invoke,
    on: mocks.on,
    removeListener: mocks.removeListener,
  },
}));

async function loadApi(): Promise<Record<string, (...args: unknown[]) => Promise<unknown>>> {
  vi.resetModules();
  await import('./preload');
  return mocks.exposed;
}

beforeEach(() => {
  mocks.invoke.mockReset();
});

describe('preload bridge: no silent failure + safe fallbacks (findings 1, 2)', () => {
  it('status resolves disconnected when IPC rejects (backend crash)', async () => {
    mocks.invoke.mockRejectedValue(new Error('backend exited'));
    const api = await loadApi();

    await expect(api.status()).resolves.toEqual({ ok: false, connected: false });
  });

  it('renderer refresh (Promise.all over 5 calls) still resolves + disconnected after backend crash', async () => {
    mocks.invoke.mockRejectedValue(new Error('backend exited'));
    const api = await loadApi();

    const [status, devices, settings, transfers, layout] = await Promise.all([
      api.status(),
      api.devices(),
      api.getSettings(),
      api.listTransfers(),
      api.getLayout(),
    ]);

    expect(status).toEqual({ ok: false, connected: false });
    expect(devices).toEqual([]);
    expect(transfers).toEqual({ ok: false, transfers: [] });
    expect((layout as { ok: boolean }).ok).toBe(false);
    expect((settings as { ok: boolean }).ok).toBe(false);
  });

  it('devices always resolves an array (blank-screen safe)', async () => {
    const api = await loadApi();

    mocks.invoke.mockResolvedValueOnce(null);
    await expect(api.devices()).resolves.toEqual([]);
    mocks.invoke.mockResolvedValueOnce({ length: 2 });
    await expect(api.devices()).resolves.toEqual([]);
    mocks.invoke.mockResolvedValueOnce([{ name: 'ok' }, null, 42, { id: 'no-name' }]);
    await expect(api.devices()).resolves.toEqual([{ name: 'ok' }]);
    mocks.invoke.mockRejectedValueOnce(new Error('down'));
    await expect(api.devices()).resolves.toEqual([]);
  });

  it('emergency-stop never rejects and never fabricates a stopped state', async () => {
    const api = await loadApi();

    mocks.invoke.mockRejectedValueOnce(new Error('backend exited'));
    await expect(api.emergencyStop()).resolves.toEqual({ ok: false, enabled: true });
    mocks.invoke.mockRejectedValueOnce(new Error('backend exited'));
    await expect(api.stopInput()).resolves.toEqual({ ok: false, enabled: true });
    mocks.invoke.mockRejectedValueOnce(new Error('backend exited'));
    await expect(api.resumeInput()).resolves.toEqual({ ok: false, enabled: false });
  });

  it('a failed stopInput reports still-enabled, never silently stopped', async () => {
    const api = await loadApi();

    mocks.invoke.mockResolvedValueOnce({ ok: false }); // backend ran, refused
    await expect(api.stopInput()).resolves.toEqual({ ok: false, enabled: true });
    mocks.invoke.mockResolvedValueOnce({ ok: true, enabled: false });
    await expect(api.stopInput()).resolves.toEqual({ ok: true, enabled: false });
  });

  it('send / clipboard calls never reject; return {ok:false,error} on failure', async () => {
    const api = await loadApi();

    mocks.invoke.mockRejectedValueOnce(new Error('backend exited'));
    await expect(api.sendClipboard('hi')).resolves.toEqual({ ok: false });
    mocks.invoke.mockRejectedValueOnce(new Error('backend exited'));
    await expect(api.setClipboardSettings({ enabled: true })).resolves.toEqual({ ok: false });
    mocks.invoke.mockRejectedValueOnce(new Error('backend exited'));
    await expect(api.offerFile('C:\\x', 'p')).resolves.toEqual({ ok: false });
    mocks.invoke.mockResolvedValueOnce({ ok: false, error: 'no peer' });
    await expect(api.sendClipboard('hi')).resolves.toEqual({ ok: false, error: 'no peer' });
  });
});

describe('preload bridge: runtime validation (finding 5, no NaN / blank screen)', () => {
  it('status requires strict booleans', async () => {
    const api = await loadApi();

    mocks.invoke.mockResolvedValueOnce({ ok: 'yes', connected: 'yes' });
    await expect(api.status()).resolves.toEqual({ ok: false, connected: false });
    mocks.invoke.mockResolvedValueOnce({ ok: true, connected: true, deviceId: 'pc-a' });
    await expect(api.status()).resolves.toEqual({ ok: true, connected: true, deviceId: 'pc-a' });
    mocks.invoke.mockResolvedValueOnce('connected');
    await expect(api.status()).resolves.toEqual({ ok: false, connected: false });
  });

  it('getSettings returns validated settings, drops malformed inner values', async () => {
    const api = await loadApi();

    mocks.invoke.mockResolvedValueOnce({
      ok: true,
      settings: {
        clipboard: { enabled: 'x', mode: 'nope' },
        file_transfer: { auto_accept: 'x', save_dir: 5, max_transfer_bytes: NaN },
      },
    });
    const res = (await api.getSettings()) as { ok: boolean; settings: { clipboard: { enabled: boolean; mode: string }; file_transfer: { max_transfer_bytes: number } } };
    expect(res.ok).toBe(true);
    expect(res.settings.clipboard.mode).toBe('global');
    expect(res.settings.clipboard.enabled).toBe(false);
    expect(Number.isFinite(res.settings.file_transfer.max_transfer_bytes)).toBe(true);
    expect(res.settings.file_transfer.max_transfer_bytes).toBeGreaterThan(0);
  });

  it('setGeneralSettings validates the full result, keeps honesty flags, never rejects (D-11)', async () => {
    const api = await loadApi();

    mocks.invoke.mockResolvedValueOnce({
      ok: true,
      settings: { quick_drop_enabled: false, junk: 1 },
      persisted: true,
      launch_at_start_applied: false,
      extra: 'drop me',
    });
    const res = (await api.setGeneralSettings({ quick_drop_enabled: false })) as Record<string, unknown>;
    expect(mocks.invoke).toHaveBeenCalledWith('mymouse:call', 'setGeneralSettings', { quick_drop_enabled: false });
    expect(res.ok).toBe(true);
    expect(res.persisted).toBe(true);
    expect(res.launch_at_start_applied).toBe(false);
    expect('extra' in res).toBe(false);
    expect((res.settings as { quick_drop_enabled: boolean }).quick_drop_enabled).toBe(false);

    mocks.invoke.mockRejectedValueOnce(new Error('backend exited'));
    await expect(api.setGeneralSettings({})).resolves.toEqual({ ok: false });
    mocks.invoke.mockResolvedValueOnce({ ok: true }); // ok without settings is malformed
    await expect(api.setGeneralSettings({})).resolves.toEqual({ ok: false });
    mocks.invoke.mockResolvedValueOnce({ ok: false, error: 'disk full' });
    await expect(api.setGeneralSettings({})).resolves.toEqual({ ok: false, error: 'disk full' });
  });

  it('cancelTransfer keeps the peerNotified/sendError honesty flags, drops extras, never rejects (D-18)', async () => {
    const api = await loadApi();

    mocks.invoke.mockResolvedValueOnce({
      ok: true,
      peerNotified: false,
      sendError: 'peer offline',
      transfer: { transfer_id: 't1', state: 'cancelled' },
      extra: 'drop me',
    });
    const res = (await api.cancelTransfer('t1', 'cancelled by user')) as Record<string, unknown>;
    expect(mocks.invoke).toHaveBeenCalledWith('mymouse:call', 'cancelTransfer', {
      transferId: 't1',
      reason: 'cancelled by user',
    });
    expect(res).toEqual({ ok: true, peerNotified: false, sendError: 'peer offline' });
    expect('transfer' in res).toBe(false);
    expect('extra' in res).toBe(false);

    // A non-boolean peerNotified must not be trusted into the UI.
    mocks.invoke.mockResolvedValueOnce({ ok: true, peerNotified: 'yes' });
    await expect(api.cancelTransfer('t1')).resolves.toEqual({ ok: true });

    mocks.invoke.mockRejectedValueOnce(new Error('backend exited'));
    await expect(api.cancelTransfer('t1')).resolves.toEqual({ ok: false });
    mocks.invoke.mockResolvedValueOnce({ ok: false, error: 'unknown or already-finished transfer' });
    await expect(api.cancelTransfer('t1')).resolves.toEqual({
      ok: false,
      error: 'unknown or already-finished transfer',
    });
  });

  it('listTransfers sanitizes numeric fields (no NaN) and filters malformed records', async () => {
    const api = await loadApi();

    mocks.invoke.mockResolvedValueOnce({
      ok: true,
      transfers: [
        { transfer_id: 't1', name: 'f', direction: 'incoming', state: 'completed', peer_device_id: 'p', sha256: 'h', size: NaN, bytes_transferred: Infinity, updated_at_ms: 'x' },
        { transfer_id: 't2', name: 5 },
        null,
      ],
    });
    const res = (await api.listTransfers()) as { ok: boolean; transfers: Array<Record<string, unknown>> };
    expect(res.ok).toBe(true);
    expect(res.transfers).toHaveLength(1);
    expect(Number.isFinite(res.transfers[0].size)).toBe(true);
    expect(Number.isFinite(res.transfers[0].bytes_transferred)).toBe(true);
    expect(Number.isFinite(res.transfers[0].updated_at_ms)).toBe(true);
  });

  it('getLayout sanitizes node numerics (no NaN) and returns arrays', async () => {
    const api = await loadApi();

    mocks.invoke.mockResolvedValueOnce({
      ok: true,
      layout: { nodes: [{ deviceId: 'a', monitorIndex: NaN, width: Infinity, height: 'x' }, null], edges: 'nope' },
    });
    const res = (await api.getLayout()) as { ok: boolean; layout: { nodes: unknown[]; edges: unknown[] } };
    expect(res.layout.nodes).toEqual([{ deviceId: 'a', monitorIndex: 0, width: 0, height: 0 }]);
    expect(res.layout.edges).toEqual([]);
  });

  it('discoveredPeers + localIdentity sanitize numerics', async () => {
    const api = await loadApi();

    mocks.invoke.mockResolvedValueOnce({ ok: true, peers: [{ id: 'p', name: 'n', address: 'a', port: NaN, fingerprint: 'f' }] });
    await expect(api.discoveredPeers()).resolves.toEqual({ ok: true, peers: [{ id: 'p', name: 'n', address: 'a', port: 0, fingerprint: 'f' }] });
    mocks.invoke.mockResolvedValueOnce({ ok: true, deviceId: 'd', listenPort: Infinity });
    await expect(api.localIdentity()).resolves.toEqual({ ok: true, deviceId: 'd', listenPort: 0 });
  });
});
