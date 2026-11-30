import { describe, it, expect } from 'vitest';
import {
  isRecord,
  parseIpcResult,
  parseStatus,
  parseTrustedDevices,
  parseAppSettings,
  parseClipboardSettings,
  parseFileTransferSettings,
  parseTransfers,
  parseLayout,
  parseDiscoveredPeers,
  type ConnectionState,
} from './ipc';

describe('isRecord', () => {
  it('accepts plain objects and rejects null/arrays/primitives', () => {
    expect(isRecord({})).toBe(true);
    expect(isRecord({ a: 1 })).toBe(true);
    expect(isRecord(null)).toBe(false);
    expect(isRecord(undefined)).toBe(false);
    expect(isRecord([])).toBe(false);
    expect(isRecord('x')).toBe(false);
    expect(isRecord(1)).toBe(false);
    expect(isRecord(NaN)).toBe(false);
  });
});

describe('parseIpcResult', () => {
  it('requires an explicit ok === true', () => {
    expect(parseIpcResult({ ok: true })).toEqual({ ok: true });
    expect(parseIpcResult({ ok: true, error: 'x' })).toEqual({ ok: true, error: 'x' });
    expect(parseIpcResult({ ok: false })).toEqual({ ok: false });
    expect(parseIpcResult({ ok: false, error: 'boom' })).toEqual({ ok: false, error: 'boom' });
    expect(parseIpcResult({ ok: 'true' })).toEqual({ ok: false });
    expect(parseIpcResult({ ok: 1 })).toEqual({ ok: false });
    expect(parseIpcResult({})).toEqual({ ok: false });
    expect(parseIpcResult(null)).toEqual({ ok: false });
    expect(parseIpcResult(undefined)).toEqual({ ok: false });
    expect(parseIpcResult('ok')).toEqual({ ok: false });
  });

  it('only surfaces string errors', () => {
    expect(parseIpcResult({ ok: false, error: 123 })).toEqual({ ok: false });
    expect(parseIpcResult({ ok: false, error: null })).toEqual({ ok: false });
  });
});

describe('parseStatus', () => {
  it('requires a strict boolean connected flag', () => {
    expect(parseStatus({ ok: true, connected: true })).toEqual({ ok: true, connected: true });
    expect(parseStatus({ ok: true, connected: false })).toEqual({ ok: true, connected: false });
    expect(parseStatus({ ok: true, connected: true, deviceId: 'pc-a' }))
      .toEqual({ ok: true, connected: true, deviceId: 'pc-a' });
  });

  it('rejects truthy non-boolean connected values (no accidental Connected)', () => {
    expect(parseStatus({ ok: true, connected: 'true' })).toBeNull();
    expect(parseStatus({ ok: true, connected: 'false' })).toBeNull();
    expect(parseStatus({ ok: true, connected: 1 })).toBeNull();
    expect(parseStatus({ ok: true, connected: 'yes' })).toBeNull();
    expect(parseStatus({ ok: true })).toBeNull();
    expect(parseStatus({ connected: true, ok: false })).toBeNull();
    expect(parseStatus({})).toBeNull();
    expect(parseStatus(null)).toBeNull();
    expect(parseStatus(undefined)).toBeNull();
    expect(parseStatus('connected')).toBeNull();
    expect(parseStatus([])).toBeNull();
  });

  it('drops a non-string deviceId', () => {
    expect(parseStatus({ ok: true, connected: true, deviceId: 5 })).toEqual({ ok: true, connected: true });
  });
});

describe('parseTrustedDevices', () => {
  it('returns [] for non-arrays (no blank-screen crash)', () => {
    expect(parseTrustedDevices(undefined)).toEqual([]);
    expect(parseTrustedDevices(null)).toEqual([]);
    expect(parseTrustedDevices({})).toEqual([]);
    expect(parseTrustedDevices({ devices: [] })).toEqual([]);
    expect(parseTrustedDevices('nope')).toEqual([]);
    expect(parseTrustedDevices(42)).toEqual([]);
  });

  it('keeps valid devices and drops malformed entries', () => {
    const out = parseTrustedDevices([
      { name: 'PC-B', id: 'pc-b' },
      { name: 'PC-C' },
      { id: 'no-name' },
      null,
      'x',
      3,
      { name: 5 },
      {},
    ]);
    expect(out).toEqual([{ name: 'PC-B', id: 'pc-b' }, { name: 'PC-C' }]);
  });

  it('validates capability booleans with safe defaults', () => {
    const [device] = parseTrustedDevices([
      { name: 'PC-B', capabilities: { input: false, clipboard: 'x', files: true, screen: 1 } },
    ]);
    expect(device.capabilities).toEqual({ input: false, clipboard: true, files: true, screen: true });
  });

  it('ignores a non-object capabilities field', () => {
    const [device] = parseTrustedDevices([{ name: 'PC-B', capabilities: 'all' }]);
    expect(device.capabilities).toBeUndefined();
  });
});

describe('parseAppSettings', () => {
  const valid = {
    clipboard: { enabled: true, mode: 'global' },
    file_transfer: { auto_accept: false, save_dir: '', max_transfer_bytes: 104857600 },
    auto_reconnect: true,
    launch_at_start: false,
    quick_drop_enabled: true,
  };

  it('accepts a fully valid settings object', () => {
    expect(parseAppSettings(valid)).toEqual(valid);
  });

  it('rejects malformed shapes instead of producing NaN/blank state', () => {
    expect(parseAppSettings(null)).toBeNull();
    expect(parseAppSettings(undefined)).toBeNull();
    expect(parseAppSettings({})).toBeNull();
    expect(parseAppSettings({ ...valid, clipboard: {} })).toBeNull();
    expect(parseAppSettings({ ...valid, clipboard: { enabled: true, mode: 'nope' } })).toBeNull();
    expect(parseAppSettings({ ...valid, file_transfer: {} })).toBeNull();
    expect(parseAppSettings({ ...valid, auto_reconnect: 'yes' })).toBeNull();
  });

  it('rejects non-finite numbers (NaN/blank screen source)', () => {
    expect(parseAppSettings({
      ...valid,
      file_transfer: { auto_accept: false, save_dir: '', max_transfer_bytes: NaN },
    })).toBeNull();
    expect(parseAppSettings({
      ...valid,
      file_transfer: { auto_accept: false, save_dir: '', max_transfer_bytes: Infinity },
    })).toBeNull();
    expect(parseAppSettings({
      ...valid,
      file_transfer: { auto_accept: false, save_dir: '', max_transfer_bytes: '1000000' },
    })).toBeNull();
    expect(parseAppSettings({
      ...valid,
      file_transfer: { auto_accept: false, save_dir: '', max_transfer_bytes: -1 },
    })).toBeNull();
  });
});

describe('parseClipboardSettings', () => {
  it('validates mode and enabled', () => {
    expect(parseClipboardSettings({ enabled: true, mode: 'cursor_scoped' }))
      .toEqual({ enabled: true, mode: 'cursor_scoped' });
    expect(parseClipboardSettings({ enabled: true, mode: 'global' }))
      .toEqual({ enabled: true, mode: 'global' });
    expect(parseClipboardSettings({ enabled: 'x', mode: 'global' })).toBeNull();
    expect(parseClipboardSettings({ enabled: true, mode: 'nope' })).toBeNull();
    expect(parseClipboardSettings(null)).toBeNull();
  });
});

describe('parseFileTransferSettings', () => {
  it('validates fields and rejects non-finite size', () => {
    expect(parseFileTransferSettings({ auto_accept: true, save_dir: 'C:/x', max_transfer_bytes: 1024 }))
      .toEqual({ auto_accept: true, save_dir: 'C:/x', max_transfer_bytes: 1024 });
    expect(parseFileTransferSettings({ auto_accept: true, save_dir: 'C:/x', max_transfer_bytes: NaN })).toBeNull();
    expect(parseFileTransferSettings({ auto_accept: 'x', save_dir: 'C:/x', max_transfer_bytes: 1024 })).toBeNull();
    expect(parseFileTransferSettings({ auto_accept: true, save_dir: 5, max_transfer_bytes: 1024 })).toBeNull();
    expect(parseFileTransferSettings(null)).toBeNull();
  });
});

describe('parseTransfers', () => {
  const base = {
    transfer_id: 't1',
    direction: 'incoming',
    peer_device_id: 'pc-b',
    name: 'file.txt',
    size: 2048,
    sha256: 'abc',
    state: 'offered',
    bytes_transferred: 512,
    updated_at_ms: 1700000000000,
  };

  it('returns [] for non-arrays', () => {
    expect(parseTransfers(undefined)).toEqual([]);
    expect(parseTransfers(null)).toEqual([]);
    expect(parseTransfers({})).toEqual([]);
    expect(parseTransfers('nope')).toEqual([]);
  });

  it('keeps valid records and drops malformed ones', () => {
    const out = parseTransfers([
      base,
      { ...base, transfer_id: 't2', state: 'weird' },
      { ...base, direction: 'sideways' },
      { name: 'no id' },
      null,
      'x',
      { ...base, transfer_id: '' },
    ]);
    expect(out.map((t) => t.transfer_id)).toEqual(['t1']);
  });

  it('sanitizes non-finite numbers to 0 (no NaN rendering)', () => {
    const [t] = parseTransfers([{ ...base, size: NaN, bytes_transferred: Infinity, updated_at_ms: NaN }]);
    expect(t.size).toBe(0);
    expect(t.bytes_transferred).toBe(0);
    expect(t.updated_at_ms).toBe(0);
    expect(Number.isFinite(t.size)).toBe(true);
  });

  it('clamps negative byte counts and keeps optional fields safe', () => {
    const [t] = parseTransfers([{ ...base, size: -5, bytes_transferred: -1, message: null, path: null }]);
    expect(t.size).toBe(0);
    expect(t.bytes_transferred).toBe(0);
    expect(t.message).toBeNull();
    expect(t.path).toBeNull();
  });

  it('accepts all known transfer states', () => {
    const states = ['offered', 'accepted', 'rejected', 'in_progress', 'completed', 'cancelled', 'failed'];
    const out = parseTransfers(states.map((state, i) => ({ ...base, transfer_id: `t${i}`, state })));
    expect(out).toHaveLength(states.length);
  });
});

describe('parseLayout', () => {
  it('returns empty topology for malformed input', () => {
    expect(parseLayout(undefined)).toEqual({ nodes: [], edges: [] });
    expect(parseLayout(null)).toEqual({ nodes: [], edges: [] });
    expect(parseLayout({})).toEqual({ nodes: [], edges: [] });
    expect(parseLayout({ nodes: 'x', edges: 'y' })).toEqual({ nodes: [], edges: [] });
    expect(parseLayout({ nodes: {}, edges: {} })).toEqual({ nodes: [], edges: [] });
  });

  it('keeps valid nodes/edges and sanitizes non-finite geometry (no NaN in SVG)', () => {
    const out = parseLayout({
      nodes: [
        { deviceId: 'pc-a', monitorIndex: 0, width: 1920, height: 1080 },
        { deviceId: 'pc-b', monitorIndex: NaN, width: NaN, height: Infinity },
        { deviceId: '', monitorIndex: 0, width: 1, height: 1 },
        { monitorIndex: 0, width: 1, height: 1 },
        null,
      ],
      edges: [
        { from: 'pc-a', to: 'pc-b', side: 'right' },
        { from: 'pc-a', to: 'pc-b', side: 'diagonal' },
        { from: 'pc-a', to: 'missing', side: 'left' },
        null,
      ],
    });
    expect(out.nodes).toEqual([
      { deviceId: 'pc-a', monitorIndex: 0, width: 1920, height: 1080 },
      { deviceId: 'pc-b', monitorIndex: 0, width: 0, height: 0 },
    ]);
    // edge to a node that exists in raw input is kept; unknown-side dropped
    expect(out.edges).toEqual([{ from: 'pc-a', to: 'pc-b', side: 'right' }, { from: 'pc-a', to: 'missing', side: 'left' }]);
    for (const n of out.nodes) {
      expect(Number.isFinite(n.width)).toBe(true);
      expect(Number.isFinite(n.height)).toBe(true);
      expect(Number.isFinite(n.monitorIndex)).toBe(true);
    }
  });
});

describe('parseDiscoveredPeers', () => {
  const peer = { id: 'pc-b', name: 'PC-B', address: '192.168.1.20', port: 24800, fingerprint: 'a'.repeat(64) };

  it('returns [] for non-arrays', () => {
    expect(parseDiscoveredPeers(undefined)).toEqual([]);
    expect(parseDiscoveredPeers(null)).toEqual([]);
    expect(parseDiscoveredPeers({})).toEqual([]);
    expect(parseDiscoveredPeers('x')).toEqual([]);
  });

  it('keeps valid peers and drops malformed ones; sanitizes port', () => {
    const out = parseDiscoveredPeers([
      peer,
      { ...peer, id: 'pc-c', port: 24801 },
      { ...peer, id: 'pc-d', port: '24800' },
      { ...peer, id: 'pc-e', port: NaN },
      { ...peer, fingerprint: 5 },
      { id: 'x' },
      null,
    ]);
    expect(out.map((p) => p.id)).toEqual(['pc-b', 'pc-c']);
    expect(out[1].port).toBe(24801);
    expect(Number.isFinite(out[1].port)).toBe(true);
  });
});

describe('ConnectionState', () => {
  it('covers loading/connected/disconnected/error', () => {
    const states: ConnectionState[] = ['loading', 'connected', 'disconnected', 'error'];
    expect(states).toHaveLength(4);
  });
});
