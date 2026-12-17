import { describe, it, expect } from 'vitest';
import {
  safeNumber,
  validateStatus,
  validateDevices,
  validateSettings,
  validateTransfers,
  validateLayout,
  validateDiscoveredPeers,
  validateLocalIdentity,
  validateActionResult,
  validateInputState,
  validateClipboardSettings,
  validateFileTransferSettings,
  validateGeneralSettingsResult,
  parseClipboardSettings,
  scrubNonFinite,
  isPlainObject,
} from './ipcValidation';

describe('isPlainObject', () => {
  it('accepts plain objects only', () => {
    expect(isPlainObject({})).toBe(true);
    expect(isPlainObject({ a: 1 })).toBe(true);
    expect(isPlainObject(null)).toBe(false);
    expect(isPlainObject(undefined)).toBe(false);
    expect(isPlainObject([])).toBe(false);
    expect(isPlainObject('x')).toBe(false);
    expect(isPlainObject(42)).toBe(false);
  });
});

describe('safeNumber', () => {
  it('returns finite numbers and falls back for NaN/Infinity/non-numbers', () => {
    expect(safeNumber(3, 0)).toBe(3);
    expect(safeNumber(0, 9)).toBe(0);
    expect(safeNumber(-1.5, 9)).toBe(-1.5);
    expect(safeNumber(NaN, 7)).toBe(7);
    expect(safeNumber(Infinity, 7)).toBe(7);
    expect(safeNumber(-Infinity, 7)).toBe(7);
    expect(safeNumber(Number.POSITIVE_INFINITY, 7)).toBe(7);
    expect(safeNumber('5', 7)).toBe(7);
    expect(safeNumber(null, 7)).toBe(7);
    expect(safeNumber(undefined, 7)).toBe(7);
    expect(safeNumber({}, 7)).toBe(7);
    // JSON cannot carry NaN, but `1e999` parses to Infinity.
    expect(safeNumber(JSON.parse('1e999'), 7)).toBe(7);
  });
});

describe('validateStatus', () => {
  it('returns ok:false/connected:false for malformed input', () => {
    expect(validateStatus(null)).toEqual({ ok: false, connected: false });
    expect(validateStatus(42)).toEqual({ ok: false, connected: false });
    expect(validateStatus('connected')).toEqual({ ok: false, connected: false });
    expect(validateStatus({})).toEqual({ ok: false, connected: false });
  });

  it('requires strict booleans; rejects truthy strings and NaN', () => {
    expect(validateStatus({ ok: 'yes', connected: 'yes' })).toEqual({ ok: false, connected: false });
    expect(validateStatus({ ok: 1, connected: 1 })).toEqual({ ok: false, connected: false });
    expect(validateStatus({ ok: true, connected: NaN })).toEqual({ ok: true, connected: false });
  });

  it('keeps deviceId only when it is a string', () => {
    expect(validateStatus({ ok: true, connected: true, deviceId: 'pc-a' })).toEqual({
      ok: true, connected: true, deviceId: 'pc-a',
    });
    expect(validateStatus({ ok: true, connected: true, deviceId: 5 })).toEqual({ ok: true, connected: true });
  });
});

describe('validateDevices', () => {
  it('always returns an array (blank-screen safe)', () => {
    expect(validateDevices(null)).toEqual([]);
    expect(validateDevices(undefined)).toEqual([]);
    expect(validateDevices({})).toEqual([]);
    expect(validateDevices('nope')).toEqual([]);
    expect(validateDevices(42)).toEqual([]);
    expect(validateDevices({ length: 2 })).toEqual([]);
  });

  it('filters malformed entries and coerces fields', () => {
    const input = [
      { name: 'PC B', id: 'pc-b', capabilities: { input: true, clipboard: 1, files: 'yes', screen: true } },
      { name: 'no id' },
      { id: 'no-name' },
      null,
      42,
      'x',
      { name: 'ok', id: 7 }, // non-string id dropped
    ];
    expect(validateDevices(input)).toEqual([
      { name: 'PC B', id: 'pc-b', capabilities: { input: true, clipboard: false, files: false, screen: true } },
      { name: 'no id' },
      { name: 'ok' },
    ]);
  });
});

describe('validateSettings', () => {
  it('returns safe defaults for malformed input', () => {
    const s = validateSettings(null);
    expect(s.clipboard).toEqual({ enabled: false, mode: 'global' });
    expect(s.file_transfer.max_transfer_bytes).toBeGreaterThan(0);
    expect(typeof s.file_transfer.save_dir).toBe('string');
    expect(typeof s.auto_reconnect).toBe('boolean');
  });

  it('rejects NaN/Infinity numeric fields', () => {
    const s = validateSettings({
      clipboard: { enabled: true, mode: 'weird' },
      file_transfer: { auto_accept: 'yes', save_dir: 5, max_transfer_bytes: NaN },
    });
    expect(s.clipboard.mode).toBe('global');
    expect(s.file_transfer.auto_accept).toBe(false);
    expect(s.file_transfer.save_dir).toBe('');
    expect(Number.isFinite(s.file_transfer.max_transfer_bytes)).toBe(true);
    expect(s.file_transfer.max_transfer_bytes).toBeGreaterThan(0);
  });

  it('keeps valid nested values', () => {
    const s = validateSettings({
      clipboard: { enabled: false, mode: 'cursor_scoped' },
      file_transfer: { auto_accept: true, save_dir: 'C:\\tmp', max_transfer_bytes: 1234 },
      auto_reconnect: false, launch_at_start: true, quick_drop_enabled: false,
    });
    expect(s.clipboard).toEqual({ enabled: false, mode: 'cursor_scoped' });
    expect(s.file_transfer).toEqual({ auto_accept: true, save_dir: 'C:\\tmp', max_transfer_bytes: 1234 });
    expect(s.auto_reconnect).toBe(false);
    expect(s.launch_at_start).toBe(true);
    expect(s.quick_drop_enabled).toBe(false);
  });
});

describe('validateTransfers', () => {
  it('returns ok:false + empty transfers for malformed input', () => {
    expect(validateTransfers(null)).toEqual({ ok: false, transfers: [] });
    expect(validateTransfers({ ok: true })).toEqual({ ok: false, transfers: [] });
    expect(validateTransfers({ ok: true, transfers: 'x' })).toEqual({ ok: false, transfers: [] });
  });

  it('sanitizes numeric fields (no NaN) and requires strings', () => {
    const r = validateTransfers({
      ok: true,
      transfers: [
        { transfer_id: 't1', name: 'f', direction: 'incoming', state: 'completed', peer_device_id: 'p', sha256: 'h', size: NaN, bytes_transferred: Infinity, updated_at_ms: 'x' },
        { transfer_id: 't2', name: 5, direction: 'sideways', state: 'bogus', peer_device_id: null, sha256: 1, size: 10, bytes_transferred: 3, updated_at_ms: 99 },
        null,
      ],
    });
    expect(r.ok).toBe(true);
    expect(r.transfers).toHaveLength(1);
    const t = r.transfers[0];
    expect(t.transfer_id).toBe('t1');
    expect(Number.isFinite(t.size)).toBe(true);
    expect(Number.isFinite(t.bytes_transferred)).toBe(true);
    expect(Number.isFinite(t.updated_at_ms)).toBe(true);
  });
});

describe('validateLayout', () => {
  it('returns empty layout + ok:false for malformed input', () => {
    expect(validateLayout(null)).toEqual({ ok: false, layout: { nodes: [], edges: [] } });
    expect(validateLayout({ ok: true, layout: null })).toEqual({ ok: false, layout: { nodes: [], edges: [] } });
  });

  it('sanitizes node numerics and filters bad edges', () => {
    const r = validateLayout({
      ok: true,
      layout: {
        nodes: [{ deviceId: 'a', monitorIndex: NaN, width: Infinity, height: 'x' }, null, { deviceId: 1 }],
        edges: [{ from: 'a', to: 'b', side: 'left' }, { from: 'a', to: 'b', side: 'diagonal' }, null, { from: 1, to: 'b', side: 'top' }],
      },
    });
    expect(r.layout.nodes).toEqual([{ deviceId: 'a', monitorIndex: 0, width: 0, height: 0 }]);
    expect(r.layout.edges).toEqual([{ from: 'a', to: 'b', side: 'left' }]);
  });
});

describe('validateDiscoveredPeers', () => {
  it('returns empty + ok:false for malformed input; sanitizes port', () => {
    expect(validateDiscoveredPeers(null)).toEqual({ ok: false, peers: [] });
    expect(validateDiscoveredPeers({ ok: true, peers: 'x' })).toEqual({ ok: false, peers: [] });
    const r = validateDiscoveredPeers({ ok: true, peers: [{ id: 'p', name: 'n', address: 'a', port: NaN, fingerprint: 'f' }, null] });
    expect(r.peers).toEqual([{ id: 'p', name: 'n', address: 'a', port: 0, fingerprint: 'f' }]);
  });
});

describe('validateLocalIdentity', () => {
  it('sanitizes and keeps optional strings only', () => {
    expect(validateLocalIdentity(null)).toEqual({ ok: false });
    const r = validateLocalIdentity({ ok: true, deviceId: 'd', fingerprint: 5, listenPort: Infinity });
    expect(r.ok).toBe(true);
    expect(r.deviceId).toBe('d');
    expect(r.fingerprint).toBeUndefined();
    expect(r.listenPort).toBe(0);
  });
});

describe('parseClipboardSettings', () => {
  it('fail-closed: enabled is true only when explicitly true', () => {
    expect(parseClipboardSettings({ enabled: true }).enabled).toBe(true);
    expect(parseClipboardSettings({ enabled: true, mode: 'cursor_scoped' }).enabled).toBe(true);
  });

  it('missing/unknown enabled => disabled', () => {
    expect(parseClipboardSettings({}).enabled).toBe(false);
    expect(parseClipboardSettings({ mode: 'global' }).enabled).toBe(false);
    expect(parseClipboardSettings({ enabled: false }).enabled).toBe(false);
    expect(parseClipboardSettings({ enabled: 'x' }).enabled).toBe(false);
    expect(parseClipboardSettings({ enabled: 1 }).enabled).toBe(false);
    expect(parseClipboardSettings({ enabled: null }).enabled).toBe(false);
    expect(parseClipboardSettings({ enabled: undefined }).enabled).toBe(false);
    expect(parseClipboardSettings(null).enabled).toBe(false);
    expect(parseClipboardSettings(undefined).enabled).toBe(false);
    expect(parseClipboardSettings(42).enabled).toBe(false);
    expect(parseClipboardSettings('enabled').enabled).toBe(false);
    expect(parseClipboardSettings([]).enabled).toBe(false);
  });

  it('mode is non-security; unknown/missing mode falls back to global', () => {
    expect(parseClipboardSettings({ enabled: true, mode: 'cursor_scoped' }).mode).toBe('cursor_scoped');
    expect(parseClipboardSettings({ enabled: true, mode: 'global' }).mode).toBe('global');
    expect(parseClipboardSettings({ enabled: true }).mode).toBe('global');
    expect(parseClipboardSettings({ enabled: true, mode: 'nope' }).mode).toBe('global');
  });
});

describe('validateSettings', () => {
  it('fail-closed clipboard default for missing/malformed nested clipboard', () => {
    expect(validateSettings({}).clipboard).toEqual({ enabled: false, mode: 'global' });
    expect(validateSettings({ clipboard: { mode: 'global' } }).clipboard.enabled).toBe(false);
    expect(validateSettings({ clipboard: 'x' }).clipboard.enabled).toBe(false);
  });
});

describe('validateClipboardSettings', () => {
  it('requires ok boolean; validates nested', () => {
    expect(validateClipboardSettings(null)).toEqual({ ok: false });
    const r = validateClipboardSettings({ ok: true, settings: { enabled: false, mode: 'cursor_scoped' } });
    expect(r).toEqual({ ok: true, settings: { enabled: false, mode: 'cursor_scoped' } });
    const bad = validateClipboardSettings({ ok: true, settings: { enabled: 'x', mode: 'nope' } });
    expect(bad.settings).toEqual({ enabled: false, mode: 'global' });
  });
});

describe('validateFileTransferSettings', () => {
  it('requires ok boolean; sanitizes max_transfer_bytes', () => {
    expect(validateFileTransferSettings(null)).toEqual({ ok: false });
    const r = validateFileTransferSettings({ ok: true, settings: { auto_accept: true, save_dir: 'd', max_transfer_bytes: NaN } });
    expect(r.ok).toBe(true);
    expect(r.settings?.auto_accept).toBe(true);
    expect(r.settings?.save_dir).toBe('d');
    expect(Number.isFinite(r.settings?.max_transfer_bytes ?? NaN)).toBe(true);
    expect(r.settings?.max_transfer_bytes).toBeGreaterThan(0);
  });
});

describe('validateActionResult', () => {
  it('defaults ok to false; never passes NaN; keeps string error', () => {
    expect(validateActionResult(null)).toEqual({ ok: false });
    expect(validateActionResult({})).toEqual({ ok: false });
    expect(validateActionResult({ ok: 'true' })).toEqual({ ok: false });
    expect(validateActionResult({ ok: true })).toEqual({ ok: true });
    expect(validateActionResult({ ok: false, error: 'nope' })).toEqual({ ok: false, error: 'nope' });
    expect(validateActionResult({ ok: false, error: 5 })).toEqual({ ok: false });
    expect(validateActionResult({ ok: true, error: 'warn' })).toEqual({ ok: true, error: 'warn' });
  });
});

describe('validateInputState', () => {
  it('never fabricates a stopped state on failure', () => {
    // stopInput fallbackEnabled=true: a failed stop must report still-enabled.
    expect(validateInputState(null, true)).toEqual({ ok: false, enabled: true });
    expect(validateInputState({ ok: false }, true)).toEqual({ ok: false, enabled: true });
    expect(validateInputState({ ok: true }, true)).toEqual({ ok: true, enabled: false });
    expect(validateInputState({ ok: true, enabled: true }, true)).toEqual({ ok: true, enabled: true });
    // resumeInput fallbackEnabled=false.
    expect(validateInputState(null, false)).toEqual({ ok: false, enabled: false });
    expect(validateInputState({ ok: true }, false)).toEqual({ ok: true, enabled: true });
  });

  it('keeps explicit boolean enabled and strict ok', () => {
    expect(validateInputState({ ok: true, enabled: 'x' }, true)).toEqual({ ok: true, enabled: false });
    expect(validateInputState({ ok: 'x', enabled: false }, true)).toEqual({ ok: false, enabled: false });
  });
});

describe('scrubNonFinite', () => {
  it('replaces non-finite numbers everywhere with null', () => {
    expect(scrubNonFinite(NaN)).toBe(null);
    expect(scrubNonFinite(Infinity)).toBe(null);
    expect(scrubNonFinite(-Infinity)).toBe(null);
    expect(scrubNonFinite(5)).toBe(5);
    expect(scrubNonFinite({ a: NaN, b: { c: Infinity }, d: [1, NaN, 'x'] })).toEqual({ a: null, b: { c: null }, d: [1, null, 'x'] });
    expect(scrubNonFinite('s')).toBe('s');
    expect(scrubNonFinite(JSON.parse('1e999'))).toBe(null);
  });
});

describe('validateGeneralSettingsResult (D-11)', () => {
  it('returns ok:false for malformed input', () => {
    expect(validateGeneralSettingsResult(null)).toEqual({ ok: false });
    expect(validateGeneralSettingsResult({ ok: false })).toEqual({ ok: false });
    expect(validateGeneralSettingsResult({ ok: false, error: 'disk full' })).toEqual({ ok: false, error: 'disk full' });
    expect(validateGeneralSettingsResult({ ok: true })).toEqual({ ok: false }); // settings missing
    expect(validateGeneralSettingsResult({ ok: true, settings: 'x' })).toEqual({ ok: false });
  });

  it('keeps persisted and launch_at_start_applied as strict booleans, drops unknown fields', () => {
    const r = validateGeneralSettingsResult({
      ok: true,
      settings: { quick_drop_enabled: false, launch_at_start: true },
      persisted: true,
      launch_at_start_applied: false,
      junk: 'drop',
    });
    expect(r.ok).toBe(true);
    expect(r.persisted).toBe(true);
    expect(r.launch_at_start_applied).toBe(false);
    expect(r.settings?.quick_drop_enabled).toBe(false);
    expect(r.settings?.launch_at_start).toBe(true);
    expect('junk' in r).toBe(false);
  });

  it('treats non-boolean flags as false, never as success', () => {
    const r = validateGeneralSettingsResult({
      ok: true,
      settings: {},
      persisted: 'yes',
      launch_at_start_applied: 1,
    });
    expect(r.persisted).toBe(false);
    expect(r.launch_at_start_applied).toBe(false);
  });
});
